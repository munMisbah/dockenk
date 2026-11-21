use std::collections::{HashMap, HashSet};
use std::os::unix::fs::FileTypeExt;
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use bollard::Docker;
use bollard::container::{
    KillContainerOptions, ListContainersOptions, LogOutput, LogsOptions, RemoveContainerOptions,
    RestartContainerOptions, StatsOptions, StopContainerOptions,
};
use bollard::exec::{CreateExecOptions, ResizeExecOptions, StartExecResults};
use bollard::image::{CreateImageOptions, ListImagesOptions, RemoveImageOptions};
use bollard::models::{ContainerInspectResponse, EventMessage};
use bollard::system::EventsOptions;
use futures_util::StreamExt;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;
use tokio::task::AbortHandle;

use crate::compose::{ComposeAction, ContainerSummary, build_compose_args};
use crate::logs::sanitize_untrusted_text;
use crate::stats::{ContainerStatsSnapshot, format_bytes, from_bollard_stats};

const DEFAULT_DOCKER_SOCKET: &str = "unix:///var/run/docker.sock";

/// Summary of a local Docker image displayed in the `[4] Images` Bento card.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ImageSummary {
    pub id: String,
    pub short_id: String,
    pub repo_tag: String,
    pub size_bytes: u64,
    pub in_use: bool,
    pub dangling: bool,
}

/// Network interface and port mapping attachment displayed in `[5] Networks & Mounts`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NetworkAttachment {
    pub network_name: String,
    pub driver: String,
    pub ipv4: String,
    pub gateway: String,
    pub mac: String,
    pub ports: Vec<String>,
}

/// Volume or bind mount metadata displayed in `[5] Networks & Mounts` and `Inspect/Mounts`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MountPointInfo {
    pub kind: String,
    pub source: String,
    pub destination: String,
    pub rw: bool,
}

/// Sanitized container environment variable entry with automatic sensitivity detection.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EnvVarEntry {
    pub key: String,
    pub value: String,
    pub is_sensitive: bool,
}

/// Detailed container inspection payload for `Env`, `Inspect/Mounts`, and `Networks & Mounts`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ContainerInspectDetail {
    pub container_id: String,
    pub env_vars: Vec<EnvVarEntry>,
    pub networks: Vec<NetworkAttachment>,
    pub mounts: Vec<MountPointInfo>,
    pub command: String,
    pub image_id: String,
    pub restart_policy: String,
    pub raw_json_pretty: String,
}

/// Per-layer download/extract progress for image pulls in `[6] Tasks & Pulling`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LayerProgress {
    pub layer_id: String,
    pub status: String,
    pub current: u64,
    pub total: u64,
}

/// Lifecycle state of an asynchronous background task.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum TaskStatus {
    Running,
    Completed,
    Failed,
    Cancelled,
}

/// Background job tracked in the `[6] Tasks & Pulling` Bento card.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BackgroundTask {
    pub id: u64,
    pub title: String,
    pub status: TaskStatus,
    pub progress_percent: Option<u8>,
    pub layers: Vec<LayerProgress>,
    pub last_output: String,
}

/// Container lifecycle operation executed asynchronously against the Docker Engine API.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum LifecycleAction {
    Start,
    Stop,
    Restart,
    Pause,
    Unpause,
    Kill,
    Remove { force: bool, remove_volumes: bool },
}

/// Command sent from the synchronous UI loop (`app.rs`) to the async Docker worker.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BackendCommand {
    RefreshAll,
    SelectContainer {
        container_id: Option<String>,
        generation: u64,
    },
    ContainerLifecycle {
        container_id: String,
        action: LifecycleAction,
    },
    RunCompose {
        project: String,
        working_dir: Option<String>,
        config_files: Option<String>,
        action: ComposeAction,
    },
    PullImage {
        reference: String,
        task_id: u64,
    },
    RemoveImage {
        image_id: String,
        force: bool,
    },
    PruneUnused,
    CancelTask {
        task_id: u64,
    },
    OpenPty {
        container_id: String,
        container_name: String,
        rows: u16,
        cols: u16,
    },
    PtyInput {
        container_id: String,
        data: Vec<u8>,
    },
    ResizePty {
        container_id: String,
        rows: u16,
        cols: u16,
    },
    ClosePty {
        container_id: String,
    },
    Shutdown,
}

/// Asynchronous event streamed from the Docker worker back to the UI state (`app.rs`).
#[derive(Clone, Debug)]
pub enum BackendEvent {
    DaemonConnected {
        host: String,
        version: String,
    },
    DaemonError {
        host: String,
        message: String,
    },
    SnapshotUpdated {
        containers: Vec<ContainerSummary>,
        images: Vec<ImageSummary>,
        reclaimable_bytes: u64,
    },
    ContainerInspectLoaded {
        generation: u64,
        detail: ContainerInspectDetail,
    },
    ContainerStatsSample {
        generation: u64,
        sample: ContainerStatsSnapshot,
    },
    ContainerLogLine {
        generation: u64,
        timestamp: Option<String>,
        line: String,
        is_stderr: bool,
    },
    TaskUpdated(BackgroundTask),
    StatusNotice {
        message: String,
        is_error: bool,
    },
    PtyOpened {
        container_id: String,
        container_name: String,
        shell: String,
        rows: u16,
        cols: u16,
    },
    PtyOutput {
        container_id: String,
        bytes: Vec<u8>,
    },
    PtyExited {
        container_id: String,
        reason: String,
    },
}

/// Returns `true` when an environment variable key matches common secret patterns.
pub fn is_sensitive_env_key(key: &str) -> bool {
    const SENSITIVE_PATTERNS: &[&str] = &[
        "PASSWORD",
        "SECRET",
        "TOKEN",
        "KEY",
        "PASS",
        "CREDENTIAL",
        "AUTH",
        "PRIVATE",
    ];
    let upper = key.to_ascii_uppercase();
    SENSITIVE_PATTERNS.iter().any(|pat| upper.contains(pat))
}

/// Parses and sanitizes a `KEY=VALUE` environment variable string from Docker inspect data.
pub fn parse_env_entry(raw: &str) -> EnvVarEntry {
    let (raw_key, raw_val) = match raw.split_once('=') {
        Some((k, v)) => (k, v),
        None => (raw, ""),
    };
    let key = sanitize_untrusted_text(raw_key);
    let value = sanitize_untrusted_text(raw_val);
    let is_sensitive = is_sensitive_env_key(&key);
    EnvVarEntry {
        key,
        value,
        is_sensitive,
    }
}

/// Splits an image pull reference into `(repository, tag)` (defaulting tag to `"latest"`).
pub fn split_image_reference(reference: &str) -> Result<(String, String), String> {
    let trimmed = reference.trim();
    if trimmed.is_empty() {
        return Err("Image reference must not be empty".to_string());
    }
    if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(
            "Image reference must not contain whitespace or control characters".to_string(),
        );
    }

    if let Some((repo, _digest)) = trimmed.split_once('@') {
        if repo.is_empty() {
            return Err("Invalid digest image reference".to_string());
        }
        return Ok((trimmed.to_string(), String::new()));
    }

    // Only treat ':' as tag separator when it appears after the final '/'.
    let last_slash = trimmed.rfind('/');
    let last_colon = trimmed.rfind(':');
    match (last_slash, last_colon) {
        (Some(slash), Some(colon)) if colon > slash => {
            let repo = &trimmed[..colon];
            let tag = &trimmed[colon + 1..];
            if repo.is_empty() || tag.is_empty() {
                return Err(format!("Invalid image reference '{trimmed}'"));
            }
            Ok((repo.to_string(), tag.to_string()))
        }
        (None, Some(colon)) => {
            let repo = &trimmed[..colon];
            let tag = &trimmed[colon + 1..];
            if repo.is_empty() || tag.is_empty() {
                return Err(format!("Invalid image reference '{trimmed}'"));
            }
            Ok((repo.to_string(), tag.to_string()))
        }
        _ => Ok((trimmed.to_string(), "latest".to_string())),
    }
}

/// Extracts an optional RFC3339 timestamp prefix from a Docker log line.
pub fn split_docker_log_timestamp(raw: &str) -> (Option<String>, String) {
    let trimmed = raw.trim_end_matches(['\r', '\n']);
    if let Some((first, rest)) = trimmed.split_once(' ') {
        // Docker RFC3339Nano timestamps look like "2026-11-20T16:40:01.123456789Z".
        if first.len() >= 19
            && first.as_bytes().get(4) == Some(&b'-')
            && first.as_bytes().get(7) == Some(&b'-')
            && (first.as_bytes().get(10) == Some(&b'T') || first.as_bytes().get(10) == Some(&b't'))
        {
            let short_ts = first.get(11..19).unwrap_or(first).to_string();
            return (Some(short_ts), rest.to_string());
        }
    }
    (None, trimmed.to_string())
}

fn short_hash(id: &str) -> String {
    let stripped = id.strip_prefix("sha256:").unwrap_or(id);
    stripped.chars().take(12).collect()
}

fn resolve_docker_host(explicit_host: Option<String>) -> String {
    if let Some(h) = explicit_host
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        return h;
    }
    if let Ok(env_host) = std::env::var("DOCKER_HOST") {
        let trimmed = env_host.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    DEFAULT_DOCKER_SOCKET.to_string()
}

/// Validates and opens a `bollard::Docker` client for the configured endpoint URI.
fn connect_docker_endpoint(uri: &str) -> Result<Docker, String> {
    let trimmed = uri.trim();
    if let Some(sock_path) = trimmed
        .strip_prefix("unix://")
        .or_else(|| trimmed.starts_with('/').then_some(trimmed))
    {
        let path = Path::new(sock_path);
        if !path.is_absolute() {
            return Err(format!(
                "Unix Docker socket path must be absolute: {sock_path}"
            ));
        }
        match std::fs::metadata(path) {
            Ok(meta) => {
                if !meta.file_type().is_socket() {
                    return Err(format!(
                        "Docker endpoint '{sock_path}' is not a Unix domain socket"
                    ));
                }
            }
            Err(err) => {
                return Err(format!("Cannot access Docker socket '{sock_path}': {err}"));
            }
        }
        Docker::connect_with_unix(sock_path, 120, bollard::API_DEFAULT_VERSION)
            .map_err(|e| format!("Failed to connect to Unix socket '{sock_path}': {e}"))
    } else if trimmed.starts_with("http://") || trimmed.starts_with("tcp://") {
        let http_uri = if let Some(rest) = trimmed.strip_prefix("tcp://") {
            format!("http://{rest}")
        } else {
            trimmed.to_string()
        };
        Docker::connect_with_http(&http_uri, 120, bollard::API_DEFAULT_VERSION)
            .map_err(|e| format!("Failed to connect to HTTP Docker host '{trimmed}': {e}"))
    } else if trimmed.starts_with("https://") {
        Docker::connect_with_defaults()
            .map_err(|e| format!("Failed to connect to HTTPS Docker host '{trimmed}': {e}"))
    } else {
        Err(format!(
            "Unsupported Docker host URI scheme '{trimmed}' (expected unix://, http://, or https://)"
        ))
    }
}

struct ActivePty {
    exec_id: String,
    stdin_tx: mpsc::Sender<Vec<u8>>,
    abort_handles: Vec<AbortHandle>,
}

impl ActivePty {
    fn abort(&self) {
        for handle in &self.abort_handles {
            handle.abort();
        }
    }
}

/// Spawns the asynchronous Docker Engine, Compose, and PTY worker task on the current Tokio runtime.
pub fn spawn_docker_worker(
    host: Option<String>,
    cmd_rx: mpsc::Receiver<BackendCommand>,
    evt_tx: mpsc::Sender<BackendEvent>,
) {
    tokio::spawn(async move {
        run_docker_worker(host, cmd_rx, evt_tx).await;
    });
}

async fn run_docker_worker(
    explicit_host: Option<String>,
    mut cmd_rx: mpsc::Receiver<BackendCommand>,
    evt_tx: mpsc::Sender<BackendEvent>,
) {
    let host_uri = resolve_docker_host(explicit_host);
    let mut docker: Option<Docker> = None;
    let mut events_handle: Option<AbortHandle> = None;
    let mut active_telemetry: Vec<AbortHandle> = Vec::new();
    let mut running_tasks: HashMap<u64, AbortHandle> = HashMap::new();
    let mut active_ptys: HashMap<String, ActivePty> = HashMap::new();
    let mut internal_task_id: u64 = 10_000;

    let (internal_refresh_tx, mut internal_refresh_rx) = mpsc::channel::<()>(8);

    // Attempt initial connection cleanly without ever panicking.
    try_connect_and_bootstrap(
        &host_uri,
        &mut docker,
        &mut events_handle,
        &internal_refresh_tx,
        &evt_tx,
    )
    .await;

    loop {
        tokio::select! {
            maybe_cmd = cmd_rx.recv() => {
                let Some(cmd) = maybe_cmd else {
                    break;
                };
                match cmd {
                    BackendCommand::Shutdown => {
                        break;
                    }
                    BackendCommand::RefreshAll => {
                        if docker.is_none() {
                            try_connect_and_bootstrap(
                                &host_uri,
                                &mut docker,
                                &mut events_handle,
                                &internal_refresh_tx,
                                &evt_tx,
                            )
                            .await;
                        } else if let Some(client) = docker.clone() {
                            let tx = evt_tx.clone();
                            let uri = host_uri.clone();
                            tokio::spawn(async move {
                                if let Err(err) = refresh_snapshot(&client, &tx).await {
                                    let _ = tx.send(BackendEvent::DaemonError {
                                        host: uri,
                                        message: err,
                                    }).await;
                                }
                            });
                        }
                    }
                    BackendCommand::SelectContainer { container_id, generation } => {
                        // Cancel previous container's Stats, Logs, and Inspect streams immediately.
                        for handle in active_telemetry.drain(..) {
                            handle.abort();
                        }

                        let Some(id) = container_id else {
                            continue;
                        };
                        let Some(client) = docker.clone() else {
                            continue;
                        };

                        // 1. Inspect container (Env, Networks, Mounts, Metadata)
                        let inspect_client = client.clone();
                        let inspect_tx = evt_tx.clone();
                        let inspect_id = id.clone();
                        let inspect_task = tokio::spawn(async move {
                            if let Ok(resp) = inspect_client.inspect_container(&inspect_id, None).await {
                                let detail = map_inspect_detail(&inspect_id, &resp);
                                let _ = inspect_tx.send(BackendEvent::ContainerInspectLoaded {
                                    generation,
                                    detail,
                                }).await;
                            }
                        });
                        active_telemetry.push(inspect_task.abort_handle());

                        // 2. Logs stream (tail 500 + follow)
                        let logs_client = client.clone();
                        let logs_tx = evt_tx.clone();
                        let logs_id = id.clone();
                        let logs_task = tokio::spawn(async move {
                            stream_container_logs(logs_client, logs_id, generation, logs_tx).await;
                        });
                        active_telemetry.push(logs_task.abort_handle());

                        // 3. Stats stream (only stays active while container is running)
                        let stats_client = client.clone();
                        let stats_tx = evt_tx.clone();
                        let stats_id = id.clone();
                        let stats_task = tokio::spawn(async move {
                            stream_container_stats(stats_client, stats_id, generation, stats_tx).await;
                        });
                        active_telemetry.push(stats_task.abort_handle());
                    }
                    BackendCommand::ContainerLifecycle { container_id, action } => {
                        let Some(client) = docker.clone() else {
                            let _ = evt_tx.send(BackendEvent::StatusNotice {
                                message: "Docker daemon is not connected".to_string(),
                                is_error: true,
                            }).await;
                            continue;
                        };
                        let tx = evt_tx.clone();
                        let refresh = internal_refresh_tx.clone();
                        tokio::spawn(async move {
                            let result = run_container_lifecycle(&client, &container_id, action).await;
                            match result {
                                Ok(msg) => {
                                    let _ = tx.send(BackendEvent::StatusNotice {
                                        message: msg,
                                        is_error: false,
                                    }).await;
                                    let _ = refresh.try_send(());
                                }
                                Err(err) => {
                                    let _ = tx.send(BackendEvent::StatusNotice {
                                        message: sanitize_untrusted_text(&err),
                                        is_error: true,
                                    }).await;
                                }
                            }
                        });
                    }
                    BackendCommand::RunCompose { project, working_dir, config_files, action } => {
                        internal_task_id = internal_task_id.saturating_add(1);
                        let task_id = internal_task_id;
                        let tx = evt_tx.clone();
                        let refresh = internal_refresh_tx.clone();
                        let handle = tokio::spawn(async move {
                            run_compose_task(
                                task_id,
                                project,
                                working_dir,
                                config_files,
                                action,
                                tx,
                                refresh,
                            )
                            .await;
                        })
                        .abort_handle();
                        running_tasks.insert(task_id, handle);
                    }
                    BackendCommand::PullImage { reference, task_id } => {
                        let Some(client) = docker.clone() else {
                            let _ = evt_tx.send(BackendEvent::TaskUpdated(BackgroundTask {
                                id: task_id,
                                title: format!("pull {}", sanitize_untrusted_text(&reference)),
                                status: TaskStatus::Failed,
                                progress_percent: None,
                                layers: Vec::new(),
                                last_output: "Docker daemon is not connected".to_string(),
                            })).await;
                            continue;
                        };
                        let tx = evt_tx.clone();
                        let refresh = internal_refresh_tx.clone();
                        let handle = tokio::spawn(async move {
                            run_pull_image_task(client, reference, task_id, tx, refresh).await;
                        })
                        .abort_handle();
                        running_tasks.insert(task_id, handle);
                    }
                    BackendCommand::RemoveImage { image_id, force } => {
                        let Some(client) = docker.clone() else {
                            let _ = evt_tx.send(BackendEvent::StatusNotice {
                                message: "Docker daemon is not connected".to_string(),
                                is_error: true,
                            }).await;
                            continue;
                        };
                        let tx = evt_tx.clone();
                        let refresh = internal_refresh_tx.clone();
                        tokio::spawn(async move {
                            let opts = RemoveImageOptions {
                                force,
                                noprune: false,
                            };
                            match client.remove_image(&image_id, Some(opts), None).await {
                                Ok(_) => {
                                    let _ = tx.send(BackendEvent::StatusNotice {
                                        message: format!("Removed image {}", short_hash(&image_id)),
                                        is_error: false,
                                    }).await;
                                    let _ = refresh.try_send(());
                                }
                                Err(err) => {
                                    let _ = tx.send(BackendEvent::StatusNotice {
                                        message: sanitize_untrusted_text(&format!(
                                            "Failed to remove image: {err}"
                                        )),
                                        is_error: true,
                                    }).await;
                                }
                            }
                        });
                    }
                    BackendCommand::PruneUnused => {
                        let Some(client) = docker.clone() else {
                            let _ = evt_tx.send(BackendEvent::StatusNotice {
                                message: "Docker daemon is not connected".to_string(),
                                is_error: true,
                            }).await;
                            continue;
                        };
                        let tx = evt_tx.clone();
                        let refresh = internal_refresh_tx.clone();
                        tokio::spawn(async move {
                            run_prune_unused(&client, &tx).await;
                            let _ = refresh.try_send(());
                        });
                    }
                    BackendCommand::CancelTask { task_id } => {
                        if let Some(handle) = running_tasks.remove(&task_id) {
                            handle.abort();
                            let _ = evt_tx.send(BackendEvent::TaskUpdated(BackgroundTask {
                                id: task_id,
                                title: format!("Task #{task_id}"),
                                status: TaskStatus::Cancelled,
                                progress_percent: None,
                                layers: Vec::new(),
                                last_output: "Cancelled by user".to_string(),
                            })).await;
                        }
                    }
                    BackendCommand::OpenPty { container_id, container_name, rows, cols } => {
                        if let Some(old) = active_ptys.remove(&container_id) {
                            old.abort();
                        }
                        let Some(client) = docker.clone() else {
                            let _ = evt_tx.send(BackendEvent::PtyExited {
                                container_id,
                                reason: "Docker daemon is not connected".to_string(),
                            }).await;
                            continue;
                        };
                        match open_pty_session(
                            client,
                            container_id.clone(),
                            container_name,
                            rows,
                            cols,
                            evt_tx.clone(),
                        )
                        .await
                        {
                            Ok(active) => {
                                active_ptys.insert(container_id, active);
                            }
                            Err(reason) => {
                                let safe_reason = sanitize_untrusted_text(&reason);
                                let _ = evt_tx.send(BackendEvent::PtyExited {
                                    container_id,
                                    reason: safe_reason.clone(),
                                }).await;
                                let _ = evt_tx.send(BackendEvent::StatusNotice {
                                    message: safe_reason,
                                    is_error: true,
                                }).await;
                            }
                        }
                    }
                    BackendCommand::PtyInput { container_id, data } => {
                        if let Some(pty) = active_ptys.get(&container_id) {
                            let _ = pty.stdin_tx.try_send(data);
                        }
                    }
                    BackendCommand::ResizePty { container_id, rows, cols } => {
                        if let (Some(client), Some(pty)) =
                            (docker.clone(), active_ptys.get(&container_id))
                        {
                            let exec_id = pty.exec_id.clone();
                            tokio::spawn(async move {
                                let _ = client
                                    .resize_exec(
                                        &exec_id,
                                        ResizeExecOptions {
                                            width: cols.max(1),
                                            height: rows.max(1),
                                        },
                                    )
                                    .await;
                            });
                        }
                    }
                    BackendCommand::ClosePty { container_id } => {
                        if let Some(pty) = active_ptys.remove(&container_id) {
                            pty.abort();
                        }
                    }
                }
            }
            Some(()) = internal_refresh_rx.recv() => {
                if let Some(client) = docker.clone() {
                    let tx = evt_tx.clone();
                    tokio::spawn(async move {
                        let _ = refresh_snapshot(&client, &tx).await;
                    });
                }
            }
        }
    }

    // Clean shutdown: abort all background tasks, event monitors, telemetry streams, and PTYs.
    if let Some(handle) = events_handle {
        handle.abort();
    }
    for handle in active_telemetry {
        handle.abort();
    }
    for (_, handle) in running_tasks {
        handle.abort();
    }
    for (_, pty) in active_ptys {
        pty.abort();
    }
}

async fn try_connect_and_bootstrap(
    host_uri: &str,
    docker_slot: &mut Option<Docker>,
    events_handle: &mut Option<AbortHandle>,
    refresh_tx: &mpsc::Sender<()>,
    evt_tx: &mpsc::Sender<BackendEvent>,
) {
    match connect_docker_endpoint(host_uri) {
        Ok(client) => match client.version().await {
            Ok(ver) => {
                let version = ver.version.unwrap_or_else(|| "unknown".to_string());
                *docker_slot = Some(client.clone());
                let _ = evt_tx
                    .send(BackendEvent::DaemonConnected {
                        host: host_uri.to_string(),
                        version: sanitize_untrusted_text(&version),
                    })
                    .await;

                if let Err(err) = refresh_snapshot(&client, evt_tx).await {
                    let _ = evt_tx
                        .send(BackendEvent::StatusNotice {
                            message: sanitize_untrusted_text(&err),
                            is_error: true,
                        })
                        .await;
                }

                if let Some(old) = events_handle.take() {
                    old.abort();
                }
                let ev_client = client.clone();
                let ev_refresh = refresh_tx.clone();
                let handle = tokio::spawn(async move {
                    watch_docker_events(ev_client, ev_refresh).await;
                })
                .abort_handle();
                *events_handle = Some(handle);
            }
            Err(err) => {
                *docker_slot = None;
                let _ = evt_tx
                    .send(BackendEvent::DaemonError {
                        host: host_uri.to_string(),
                        message: sanitize_untrusted_text(&format!("Docker ping failed: {err}")),
                    })
                    .await;
            }
        },
        Err(err) => {
            *docker_slot = None;
            let _ = evt_tx
                .send(BackendEvent::DaemonError {
                    host: host_uri.to_string(),
                    message: sanitize_untrusted_text(&err),
                })
                .await;
        }
    }
}

async fn watch_docker_events(client: Docker, refresh_tx: mpsc::Sender<()>) {
    let mut stream = client.events(Some(EventsOptions::<String>::default()));
    let mut last_refresh = Instant::now()
        .checked_sub(Duration::from_secs(5))
        .unwrap_or_else(Instant::now);

    while let Some(item) = stream.next().await {
        match item {
            Ok(ev) => {
                if is_inventory_event(&ev) && last_refresh.elapsed() >= Duration::from_millis(300) {
                    last_refresh = Instant::now();
                    let _ = refresh_tx.try_send(());
                }
            }
            Err(_) => {
                tokio::time::sleep(Duration::from_secs(2)).await;
                break;
            }
        }
    }
}

fn is_inventory_event(ev: &EventMessage) -> bool {
    matches!(
        ev.action.as_deref(),
        Some(
            "create"
                | "start"
                | "stop"
                | "die"
                | "kill"
                | "pause"
                | "unpause"
                | "destroy"
                | "rename"
                | "pull"
                | "delete"
                | "tag"
                | "untag"
                | "prune"
                | "health_status"
        )
    )
}

async fn refresh_snapshot(
    client: &Docker,
    evt_tx: &mpsc::Sender<BackendEvent>,
) -> Result<(), String> {
    let raw_containers = client
        .list_containers(Some(ListContainersOptions::<String> {
            all: true,
            ..Default::default()
        }))
        .await
        .map_err(|e| format!("Failed to list containers: {e}"))?;

    let mut used_images: HashSet<String> = HashSet::new();
    let mut containers = Vec::with_capacity(raw_containers.len());

    for c in raw_containers {
        let id = c.id.unwrap_or_default();
        let short_id = short_hash(&id);
        let raw_name = c
            .names
            .as_ref()
            .and_then(|v| v.first())
            .map(|n| n.trim_start_matches('/'))
            .unwrap_or(&short_id);
        let name = sanitize_untrusted_text(raw_name);
        let image = sanitize_untrusted_text(c.image.as_deref().unwrap_or("<unknown>"));
        if let Some(img_id) = &c.image_id {
            used_images.insert(img_id.clone());
        }
        used_images.insert(image.clone());

        let state = sanitize_untrusted_text(c.state.as_deref().unwrap_or("unknown"));
        let status = sanitize_untrusted_text(c.status.as_deref().unwrap_or(""));
        let healthy_or_zero_exit = if state.eq_ignore_ascii_case("running") {
            !status.to_ascii_lowercase().contains("unhealthy")
        } else {
            status.contains("Exited (0)")
        };

        let ports_summary = c
            .ports
            .as_deref()
            .map(format_ports_summary)
            .unwrap_or_default();

        let labels = c.labels.unwrap_or_default();
        let compose_project = labels
            .get("com.docker.compose.project")
            .map(|s| sanitize_untrusted_text(s))
            .filter(|s| !s.is_empty());
        let compose_service = labels
            .get("com.docker.compose.service")
            .map(|s| sanitize_untrusted_text(s))
            .filter(|s| !s.is_empty());
        let compose_working_dir = labels
            .get("com.docker.compose.project.working_dir")
            .map(|s| sanitize_untrusted_text(s))
            .filter(|s| !s.is_empty());
        let compose_config_files = labels
            .get("com.docker.compose.project.config_files")
            .map(|s| sanitize_untrusted_text(s))
            .filter(|s| !s.is_empty());

        containers.push(ContainerSummary {
            id,
            short_id,
            name,
            image,
            state,
            status,
            healthy_or_zero_exit,
            ports_summary,
            compose_project,
            compose_service,
            compose_working_dir,
            compose_config_files,
        });
    }

    let raw_images = client
        .list_images(Some(ListImagesOptions::<String> {
            all: false,
            ..Default::default()
        }))
        .await
        .map_err(|e| format!("Failed to list images: {e}"))?;

    let mut images = Vec::with_capacity(raw_images.len());
    for img in raw_images {
        let id = img.id;
        let short_id = short_hash(&id);
        let size_bytes = img.size.max(0) as u64;
        let first_tag = img.repo_tags.first().map(String::as_str);
        let (repo_tag, dangling) = match first_tag {
            Some(tag) if !tag.is_empty() && tag != "<none>:<none>" => {
                (sanitize_untrusted_text(tag), false)
            }
            _ => ("<none>:<none>".to_string(), true),
        };
        let in_use = img.containers > 0
            || used_images.contains(&id)
            || (!dangling && used_images.contains(&repo_tag));

        images.push(ImageSummary {
            id,
            short_id,
            repo_tag,
            size_bytes,
            in_use,
            dangling,
        });
    }
    images.sort_by(|a, b| a.repo_tag.cmp(&b.repo_tag).then_with(|| a.id.cmp(&b.id)));

    let reclaimable_bytes = match tokio::time::timeout(Duration::from_secs(3), client.df()).await {
        Ok(Ok(df_resp)) => estimate_reclaimable_bytes(&df_resp),
        _ => images
            .iter()
            .filter(|i| !i.in_use || i.dangling)
            .map(|i| i.size_bytes)
            .sum(),
    };

    let _ = evt_tx
        .send(BackendEvent::SnapshotUpdated {
            containers,
            images,
            reclaimable_bytes,
        })
        .await;

    Ok(())
}

fn format_ports_summary(ports: &[bollard::models::Port]) -> String {
    let mut parts = Vec::new();
    let mut seen = HashSet::new();
    for p in ports {
        let proto = p
            .typ
            .as_ref()
            .map(|t| t.to_string().to_ascii_lowercase())
            .unwrap_or_else(|| "tcp".to_string());
        let entry = match p.public_port {
            Some(pub_port) => format!("{pub_port}->{}/{proto}", p.private_port),
            None => format!("{}/{proto}", p.private_port),
        };
        if seen.insert(entry.clone()) {
            parts.push(entry);
        }
    }
    parts.join(", ")
}

fn estimate_reclaimable_bytes(df_resp: &bollard::models::SystemDataUsageResponse) -> u64 {
    let Ok(val) = serde_json::to_value(df_resp) else {
        return 0;
    };
    let mut total: u64 = 0;

    if let Some(images) = val.get("Images").and_then(|v| v.as_array()) {
        for img in images {
            let containers = img.get("Containers").and_then(|v| v.as_i64()).unwrap_or(0);
            let size = img.get("Size").and_then(|v| v.as_i64()).unwrap_or(0).max(0) as u64;
            if containers <= 0 {
                total = total.saturating_add(size);
            }
        }
    }
    if let Some(caches) = val.get("BuildCache").and_then(|v| v.as_array()) {
        for cache in caches {
            let in_use = cache
                .get("InUse")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let size = cache
                .get("Size")
                .and_then(|v| v.as_i64())
                .unwrap_or(0)
                .max(0) as u64;
            if !in_use {
                total = total.saturating_add(size);
            }
        }
    }
    total
}

fn map_inspect_detail(
    container_id: &str,
    resp: &ContainerInspectResponse,
) -> ContainerInspectDetail {
    let mut env_vars: Vec<EnvVarEntry> = resp
        .config
        .as_ref()
        .and_then(|c| c.env.as_ref())
        .map(|list| list.iter().map(|s| parse_env_entry(s)).collect())
        .unwrap_or_default();
    env_vars.sort_by(|a, b| a.key.cmp(&b.key));

    let mut ports_list: Vec<String> = Vec::new();
    if let Some(ports_map) = resp
        .network_settings
        .as_ref()
        .and_then(|ns| ns.ports.as_ref())
    {
        for (container_port, bindings) in ports_map {
            let safe_cport = sanitize_untrusted_text(container_port);
            if let Some(list) = bindings {
                for b in list {
                    let hip = b.host_ip.as_deref().unwrap_or("0.0.0.0");
                    let hport = b.host_port.as_deref().unwrap_or("");
                    if !hport.is_empty() {
                        ports_list.push(sanitize_untrusted_text(&format!(
                            "{hip}:{hport} -> {safe_cport}"
                        )));
                    }
                }
            } else {
                ports_list.push(safe_cport);
            }
        }
    }
    ports_list.sort();

    let mut networks: Vec<NetworkAttachment> = resp
        .network_settings
        .as_ref()
        .and_then(|ns| ns.networks.as_ref())
        .map(|map| {
            map.iter()
                .map(|(net_name, ep)| NetworkAttachment {
                    network_name: sanitize_untrusted_text(net_name),
                    driver: "bridge".to_string(),
                    ipv4: sanitize_untrusted_text(ep.ip_address.as_deref().unwrap_or("")),
                    gateway: sanitize_untrusted_text(ep.gateway.as_deref().unwrap_or("")),
                    mac: sanitize_untrusted_text(ep.mac_address.as_deref().unwrap_or("")),
                    ports: ports_list.clone(),
                })
                .collect()
        })
        .unwrap_or_default();
    networks.sort_by(|a, b| a.network_name.cmp(&b.network_name));

    let mounts: Vec<MountPointInfo> = resp
        .mounts
        .as_ref()
        .map(|list| {
            list.iter()
                .map(|m| MountPointInfo {
                    kind: m
                        .typ
                        .as_ref()
                        .map(|t| sanitize_untrusted_text(&t.to_string()))
                        .unwrap_or_else(|| "volume".to_string()),
                    source: sanitize_untrusted_text(m.source.as_deref().unwrap_or("")),
                    destination: sanitize_untrusted_text(m.destination.as_deref().unwrap_or("")),
                    rw: m.rw.unwrap_or(true),
                })
                .collect()
        })
        .unwrap_or_default();

    let mut cmd_parts: Vec<String> = Vec::new();
    if let Some(ep) = resp.config.as_ref().and_then(|c| c.entrypoint.as_ref()) {
        cmd_parts.extend(ep.iter().map(|s| sanitize_untrusted_text(s)));
    }
    if let Some(cmd) = resp.config.as_ref().and_then(|c| c.cmd.as_ref()) {
        cmd_parts.extend(cmd.iter().map(|s| sanitize_untrusted_text(s)));
    }
    let command = cmd_parts.join(" ");

    let image_id = sanitize_untrusted_text(resp.image.as_deref().unwrap_or(""));
    let restart_policy = resp
        .host_config
        .as_ref()
        .and_then(|hc| hc.restart_policy.as_ref())
        .and_then(|rp| rp.name.as_ref())
        .map(|n| sanitize_untrusted_text(&n.to_string()))
        .unwrap_or_else(|| "no".to_string());

    // Produce sanitized JSON with sensitive env values redacted for safe display in Inspect.
    let raw_json_pretty = match serde_json::to_value(resp) {
        Ok(mut val) => {
            if let Some(env_arr) = val
                .pointer_mut("/Config/Env")
                .and_then(|v| v.as_array_mut())
            {
                for item in env_arr {
                    if let Some(s) = item.as_str() {
                        let parsed = parse_env_entry(s);
                        if parsed.is_sensitive {
                            *item = serde_json::Value::String(format!("{}=••••••••", parsed.key));
                        }
                    }
                }
            }
            let pretty = serde_json::to_string_pretty(&val).unwrap_or_default();
            pretty
                .lines()
                .map(sanitize_untrusted_text)
                .collect::<Vec<_>>()
                .join("\n")
        }
        Err(_) => String::new(),
    };

    ContainerInspectDetail {
        container_id: container_id.to_string(),
        env_vars,
        networks,
        mounts,
        command,
        image_id,
        restart_policy,
        raw_json_pretty,
    }
}

async fn stream_container_logs(
    client: Docker,
    container_id: String,
    generation: u64,
    evt_tx: mpsc::Sender<BackendEvent>,
) {
    let mut stream = client.logs(
        &container_id,
        Some(LogsOptions::<String> {
            follow: true,
            stdout: true,
            stderr: true,
            timestamps: true,
            tail: "500".to_string(),
            ..Default::default()
        }),
    );

    while let Some(item) = stream.next().await {
        match item {
            Ok(output) => {
                let (bytes, is_stderr) = match output {
                    LogOutput::StdOut { message } => (message, false),
                    LogOutput::StdErr { message } => (message, true),
                    LogOutput::Console { message } => (message, false),
                    LogOutput::StdIn { .. } => continue,
                };
                let chunk = String::from_utf8_lossy(&bytes);
                for raw_line in chunk.lines() {
                    let (timestamp, line) = split_docker_log_timestamp(raw_line);
                    if evt_tx
                        .send(BackendEvent::ContainerLogLine {
                            generation,
                            timestamp,
                            line,
                            is_stderr,
                        })
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
            }
            Err(_) => break,
        }
    }
}

async fn stream_container_stats(
    client: Docker,
    container_id: String,
    generation: u64,
    evt_tx: mpsc::Sender<BackendEvent>,
) {
    // Avoid keeping a stats stream open for stopped/exited containers.
    if let Ok(inspect) = client.inspect_container(&container_id, None).await {
        let running = inspect.state.and_then(|s| s.running).unwrap_or(false);
        if !running {
            return;
        }
    }

    let mut stream = client.stats(
        &container_id,
        Some(StatsOptions {
            stream: true,
            one_shot: false,
        }),
    );

    let mut prev_net: Option<(u64, u64)> = None;
    let mut prev_time: Option<Instant> = None;

    while let Some(item) = stream.next().await {
        match item {
            Ok(raw_stats) => {
                let now = Instant::now();
                let elapsed = prev_time
                    .map(|t| now.duration_since(t).as_secs_f64())
                    .unwrap_or(0.0);
                let sample = from_bollard_stats(&raw_stats, prev_net, elapsed);
                prev_net = Some((sample.net_rx_bytes, sample.net_tx_bytes));
                prev_time = Some(now);

                if evt_tx
                    .send(BackendEvent::ContainerStatsSample { generation, sample })
                    .await
                    .is_err()
                {
                    return;
                }
            }
            Err(_) => break,
        }
    }
}

async fn run_container_lifecycle(
    client: &Docker,
    container_id: &str,
    action: LifecycleAction,
) -> Result<String, String> {
    let short = short_hash(container_id);
    match action {
        LifecycleAction::Start => {
            client
                .start_container::<String>(container_id, None)
                .await
                .map_err(|e| format!("Start failed ({short}): {e}"))?;
            Ok(format!("Started container {short}"))
        }
        LifecycleAction::Stop => {
            client
                .stop_container(container_id, Some(StopContainerOptions { t: 10 }))
                .await
                .map_err(|e| format!("Stop failed ({short}): {e}"))?;
            Ok(format!("Stopped container {short}"))
        }
        LifecycleAction::Restart => {
            client
                .restart_container(container_id, Some(RestartContainerOptions { t: 10 }))
                .await
                .map_err(|e| format!("Restart failed ({short}): {e}"))?;
            Ok(format!("Restarted container {short}"))
        }
        LifecycleAction::Pause => {
            client
                .pause_container(container_id)
                .await
                .map_err(|e| format!("Pause failed ({short}): {e}"))?;
            Ok(format!("Paused container {short}"))
        }
        LifecycleAction::Unpause => {
            client
                .unpause_container(container_id)
                .await
                .map_err(|e| format!("Unpause failed ({short}): {e}"))?;
            Ok(format!("Unpaused container {short}"))
        }
        LifecycleAction::Kill => {
            client
                .kill_container(
                    container_id,
                    Some(KillContainerOptions { signal: "SIGKILL" }),
                )
                .await
                .map_err(|e| format!("Kill failed ({short}): {e}"))?;
            Ok(format!("Killed container {short}"))
        }
        LifecycleAction::Remove {
            force,
            remove_volumes,
        } => {
            client
                .remove_container(
                    container_id,
                    Some(RemoveContainerOptions {
                        force,
                        v: remove_volumes,
                        ..Default::default()
                    }),
                )
                .await
                .map_err(|e| format!("Remove failed ({short}): {e}"))?;
            Ok(format!("Removed container {short}"))
        }
    }
}

async fn run_compose_task(
    task_id: u64,
    project: String,
    working_dir: Option<String>,
    config_files: Option<String>,
    action: ComposeAction,
    evt_tx: mpsc::Sender<BackendEvent>,
    refresh_tx: mpsc::Sender<()>,
) {
    let title = format!(
        "compose {} ({})",
        action.label(),
        sanitize_untrusted_text(&project)
    );

    let args = match build_compose_args(
        &project,
        working_dir.as_deref(),
        config_files.as_deref(),
        action,
    ) {
        Ok(a) => a,
        Err(err) => {
            let safe_err = sanitize_untrusted_text(&err);
            let _ = evt_tx
                .send(BackendEvent::TaskUpdated(BackgroundTask {
                    id: task_id,
                    title,
                    status: TaskStatus::Failed,
                    progress_percent: None,
                    layers: Vec::new(),
                    last_output: safe_err.clone(),
                }))
                .await;
            let _ = evt_tx
                .send(BackendEvent::StatusNotice {
                    message: safe_err,
                    is_error: true,
                })
                .await;
            return;
        }
    };

    // Runtime filesystem validation per SECURITY.md §5: verify working_dir and config_files exist.
    if let Some(dir) = working_dir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && !Path::new(dir).is_dir()
    {
        let msg = format!("Compose working_dir is not an existing directory: {dir}");
        let _ = evt_tx
            .send(BackendEvent::TaskUpdated(BackgroundTask {
                id: task_id,
                title,
                status: TaskStatus::Failed,
                progress_percent: None,
                layers: Vec::new(),
                last_output: sanitize_untrusted_text(&msg),
            }))
            .await;
        return;
    }
    if let Some(files) = config_files
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        for f in files.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            if !Path::new(f).is_file() {
                let msg = format!("Compose config file does not exist: {f}");
                let _ = evt_tx
                    .send(BackendEvent::TaskUpdated(BackgroundTask {
                        id: task_id,
                        title,
                        status: TaskStatus::Failed,
                        progress_percent: None,
                        layers: Vec::new(),
                        last_output: sanitize_untrusted_text(&msg),
                    }))
                    .await;
                return;
            }
        }
    }

    let mut task = BackgroundTask {
        id: task_id,
        title,
        status: TaskStatus::Running,
        progress_percent: None,
        layers: Vec::new(),
        last_output: "Starting docker compose...".to_string(),
    };
    let _ = evt_tx.send(BackendEvent::TaskUpdated(task.clone())).await;

    // Never invoke sh -c: execute binary directly with explicit argv vector and null stdin.
    let mut cmd = Command::new("docker");
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    if let Some(dir) = working_dir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        cmd.current_dir(dir);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) => {
            task.status = TaskStatus::Failed;
            task.last_output = sanitize_untrusted_text(&format!("Failed to spawn docker: {err}"));
            let _ = evt_tx.send(BackendEvent::TaskUpdated(task.clone())).await;
            let _ = evt_tx
                .send(BackendEvent::StatusNotice {
                    message: task.last_output,
                    is_error: true,
                })
                .await;
            return;
        }
    };

    let (line_tx, mut line_rx) = mpsc::channel::<String>(64);
    if let Some(stdout) = child.stdout.take() {
        let tx = line_tx.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if tx.send(line).await.is_err() {
                    break;
                }
            }
        });
    }
    if let Some(stderr) = child.stderr.take() {
        let tx = line_tx.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if tx.send(line).await.is_err() {
                    break;
                }
            }
        });
    }
    drop(line_tx);

    while let Some(raw_line) = line_rx.recv().await {
        let clean = sanitize_untrusted_text(&raw_line);
        if !clean.is_empty() {
            task.last_output = clean;
            let _ = evt_tx.send(BackendEvent::TaskUpdated(task.clone())).await;
        }
    }

    match child.wait().await {
        Ok(status) if status.success() => {
            task.status = TaskStatus::Completed;
            task.progress_percent = Some(100);
            if task.last_output == "Starting docker compose..." {
                task.last_output = "Completed".to_string();
            }
            let _ = evt_tx.send(BackendEvent::TaskUpdated(task.clone())).await;
            let _ = evt_tx
                .send(BackendEvent::StatusNotice {
                    message: format!("Finished {}", task.title),
                    is_error: false,
                })
                .await;
            let _ = refresh_tx.try_send(());
        }
        Ok(status) => {
            task.status = TaskStatus::Failed;
            task.last_output = format!(
                "{} (exit {:?})",
                task.last_output,
                status.code().unwrap_or(-1)
            );
            let _ = evt_tx.send(BackendEvent::TaskUpdated(task.clone())).await;
            let _ = evt_tx
                .send(BackendEvent::StatusNotice {
                    message: format!("Failed {}: {}", task.title, task.last_output),
                    is_error: true,
                })
                .await;
        }
        Err(err) => {
            task.status = TaskStatus::Failed;
            task.last_output = sanitize_untrusted_text(&format!("Wait failed: {err}"));
            let _ = evt_tx.send(BackendEvent::TaskUpdated(task.clone())).await;
        }
    }
}

async fn run_pull_image_task(
    client: Docker,
    reference: String,
    task_id: u64,
    evt_tx: mpsc::Sender<BackendEvent>,
    refresh_tx: mpsc::Sender<()>,
) {
    let safe_ref = sanitize_untrusted_text(&reference);
    let mut task = BackgroundTask {
        id: task_id,
        title: format!("pull {safe_ref}"),
        status: TaskStatus::Running,
        progress_percent: Some(0),
        layers: Vec::new(),
        last_output: "Resolving image manifest...".to_string(),
    };

    let (from_image, tag) = match split_image_reference(&reference) {
        Ok(pair) => pair,
        Err(err) => {
            task.status = TaskStatus::Failed;
            task.last_output = sanitize_untrusted_text(&err);
            let _ = evt_tx.send(BackendEvent::TaskUpdated(task)).await;
            return;
        }
    };

    let _ = evt_tx.send(BackendEvent::TaskUpdated(task.clone())).await;

    let mut stream = client.create_image(
        Some(CreateImageOptions {
            from_image,
            tag,
            ..Default::default()
        }),
        None,
        None,
    );

    let mut layer_positions: HashMap<String, usize> = HashMap::new();
    let mut last_emit = Instant::now()
        .checked_sub(Duration::from_secs(1))
        .unwrap_or_else(Instant::now);

    while let Some(item) = stream.next().await {
        match item {
            Ok(info) => {
                if let Some(err) = info.error {
                    task.status = TaskStatus::Failed;
                    task.last_output = sanitize_untrusted_text(&err);
                    let _ = evt_tx.send(BackendEvent::TaskUpdated(task.clone())).await;
                    let _ = evt_tx
                        .send(BackendEvent::StatusNotice {
                            message: format!("Pull failed ({safe_ref}): {}", task.last_output),
                            is_error: true,
                        })
                        .await;
                    return;
                }

                let status_str =
                    sanitize_untrusted_text(info.status.as_deref().unwrap_or("Pulling"));
                if let Some(raw_id) = info.id.filter(|s| !s.is_empty()) {
                    let layer_id = sanitize_untrusted_text(&raw_id);
                    let (current, total) = info
                        .progress_detail
                        .as_ref()
                        .map(|d| {
                            (
                                d.current.unwrap_or(0).max(0) as u64,
                                d.total.unwrap_or(0).max(0) as u64,
                            )
                        })
                        .unwrap_or((0, 0));

                    if let Some(&idx) = layer_positions.get(&layer_id) {
                        if let Some(layer) = task.layers.get_mut(idx) {
                            layer.status = status_str.clone();
                            if total > 0 {
                                layer.current = current;
                                layer.total = total;
                            } else if status_str.eq_ignore_ascii_case("Pull complete")
                                || status_str.eq_ignore_ascii_case("Already exists")
                            {
                                layer.current = layer.total.max(1);
                                layer.total = layer.total.max(1);
                            }
                        }
                    } else {
                        let idx = task.layers.len();
                        layer_positions.insert(layer_id.clone(), idx);
                        let (c, t) = if total > 0 {
                            (current, total)
                        } else if status_str.eq_ignore_ascii_case("Pull complete")
                            || status_str.eq_ignore_ascii_case("Already exists")
                        {
                            (1, 1)
                        } else {
                            (0, 0)
                        };
                        task.layers.push(LayerProgress {
                            layer_id,
                            status: status_str.clone(),
                            current: c,
                            total: t,
                        });
                    }
                    task.progress_percent = compute_layers_progress(&task.layers);
                }

                task.last_output = status_str;
                if last_emit.elapsed() >= Duration::from_millis(80) {
                    last_emit = Instant::now();
                    let _ = evt_tx.send(BackendEvent::TaskUpdated(task.clone())).await;
                }
            }
            Err(err) => {
                task.status = TaskStatus::Failed;
                task.last_output = sanitize_untrusted_text(&format!("Pull error: {err}"));
                let _ = evt_tx.send(BackendEvent::TaskUpdated(task.clone())).await;
                let _ = evt_tx
                    .send(BackendEvent::StatusNotice {
                        message: format!("Pull failed ({safe_ref}): {}", task.last_output),
                        is_error: true,
                    })
                    .await;
                return;
            }
        }
    }

    task.status = TaskStatus::Completed;
    task.progress_percent = Some(100);
    task.last_output = format!("Pulled {safe_ref}");
    let _ = evt_tx.send(BackendEvent::TaskUpdated(task)).await;
    let _ = evt_tx
        .send(BackendEvent::StatusNotice {
            message: format!("Pulled image {safe_ref}"),
            is_error: false,
        })
        .await;
    let _ = refresh_tx.try_send(());
}

fn compute_layers_progress(layers: &[LayerProgress]) -> Option<u8> {
    if layers.is_empty() {
        return None;
    }
    let mut sum_cur: u64 = 0;
    let mut sum_tot: u64 = 0;
    for l in layers {
        if l.total > 0 {
            sum_cur = sum_cur.saturating_add(l.current.min(l.total));
            sum_tot = sum_tot.saturating_add(l.total);
        } else if l.status.eq_ignore_ascii_case("Pull complete")
            || l.status.eq_ignore_ascii_case("Already exists")
        {
            sum_cur = sum_cur.saturating_add(100);
            sum_tot = sum_tot.saturating_add(100);
        } else {
            sum_tot = sum_tot.saturating_add(100);
        }
    }
    if sum_tot == 0 {
        return Some(0);
    }
    let pct = ((sum_cur as f64 / sum_tot as f64) * 100.0).round() as u8;
    Some(pct.min(100))
}

async fn run_prune_unused(client: &Docker, evt_tx: &mpsc::Sender<BackendEvent>) {
    let mut reclaimed: u64 = 0;
    let mut errors: Vec<String> = Vec::new();

    match client.prune_containers::<String>(None).await {
        Ok(res) => {
            reclaimed = reclaimed.saturating_add(res.space_reclaimed.unwrap_or(0).max(0) as u64);
        }
        Err(err) => errors.push(format!("containers: {err}")),
    }
    match client.prune_images::<String>(None).await {
        Ok(res) => {
            reclaimed = reclaimed.saturating_add(res.space_reclaimed.unwrap_or(0).max(0) as u64);
        }
        Err(err) => errors.push(format!("images: {err}")),
    }
    if let Err(err) = client.prune_networks::<String>(None).await {
        errors.push(format!("networks: {err}"));
    }

    if errors.is_empty() {
        let _ = evt_tx
            .send(BackendEvent::StatusNotice {
                message: format!(
                    "Pruned unused resources (reclaimed {})",
                    format_bytes(reclaimed)
                ),
                is_error: false,
            })
            .await;
    } else {
        let _ = evt_tx
            .send(BackendEvent::StatusNotice {
                message: sanitize_untrusted_text(&format!(
                    "Prune completed with errors (reclaimed {}): {}",
                    format_bytes(reclaimed),
                    errors.join("; ")
                )),
                is_error: true,
            })
            .await;
    }
}

async fn open_pty_session(
    client: Docker,
    container_id: String,
    container_name: String,
    rows: u16,
    cols: u16,
    evt_tx: mpsc::Sender<BackendEvent>,
) -> Result<ActivePty, String> {
    let shells = ["/bin/bash", "/bin/sh"];
    let mut last_error = String::from("No interactive shell available");

    for shell in shells {
        match try_start_shell_exec(&client, &container_id, shell, rows, cols).await {
            Ok((exec_id, initial_bytes, mut output, mut input)) => {
                let _ = evt_tx
                    .send(BackendEvent::PtyOpened {
                        container_id: container_id.clone(),
                        container_name: container_name.clone(),
                        shell: shell.to_string(),
                        rows: rows.max(1),
                        cols: cols.max(1),
                    })
                    .await;

                if !initial_bytes.is_empty() {
                    let _ = evt_tx
                        .send(BackendEvent::PtyOutput {
                            container_id: container_id.clone(),
                            bytes: initial_bytes,
                        })
                        .await;
                }

                let (stdin_tx, mut stdin_rx) = mpsc::channel::<Vec<u8>>(128);
                let write_task = tokio::spawn(async move {
                    while let Some(chunk) = stdin_rx.recv().await {
                        if input.write_all(&chunk).await.is_err() {
                            break;
                        }
                        if input.flush().await.is_err() {
                            break;
                        }
                    }
                    let _ = input.shutdown().await;
                });

                let read_tx = evt_tx.clone();
                let read_cid = container_id.clone();
                let read_task = tokio::spawn(async move {
                    let mut exit_reason = "Shell exited".to_string();
                    while let Some(item) = output.next().await {
                        match item {
                            Ok(log_out) => {
                                let bytes = match log_out {
                                    LogOutput::StdOut { message }
                                    | LogOutput::StdErr { message }
                                    | LogOutput::Console { message } => message.to_vec(),
                                    LogOutput::StdIn { .. } => continue,
                                };
                                if !bytes.is_empty()
                                    && read_tx
                                        .send(BackendEvent::PtyOutput {
                                            container_id: read_cid.clone(),
                                            bytes,
                                        })
                                        .await
                                        .is_err()
                                {
                                    return;
                                }
                            }
                            Err(err) => {
                                exit_reason =
                                    sanitize_untrusted_text(&format!("PTY stream error: {err}"));
                                break;
                            }
                        }
                    }
                    let _ = read_tx
                        .send(BackendEvent::PtyExited {
                            container_id: read_cid,
                            reason: exit_reason,
                        })
                        .await;
                });

                return Ok(ActivePty {
                    exec_id,
                    stdin_tx,
                    abort_handles: vec![write_task.abort_handle(), read_task.abort_handle()],
                });
            }
            Err(err) => {
                last_error = err;
            }
        }
    }

    Err(format!(
        "Could not start /bin/bash or /bin/sh in container: {last_error}"
    ))
}

type PtyOutputStream = std::pin::Pin<
    Box<dyn futures_util::Stream<Item = Result<LogOutput, bollard::errors::Error>> + Send>,
>;
type PtyInputSink = std::pin::Pin<Box<dyn tokio::io::AsyncWrite + Send>>;

async fn try_start_shell_exec(
    client: &Docker,
    container_id: &str,
    shell: &str,
    rows: u16,
    cols: u16,
) -> Result<(String, Vec<u8>, PtyOutputStream, PtyInputSink), String> {
    let created = client
        .create_exec(
            container_id,
            CreateExecOptions {
                attach_stdin: Some(true),
                attach_stdout: Some(true),
                attach_stderr: Some(true),
                tty: Some(true),
                env: Some(vec!["TERM=xterm-256color", "COLORTERM=truecolor"]),
                cmd: Some(vec![shell]),
                ..Default::default()
            },
        )
        .await
        .map_err(|e| format!("create_exec({shell}) failed: {e}"))?;

    let started = client
        .start_exec(&created.id, None)
        .await
        .map_err(|e| format!("start_exec({shell}) failed: {e}"))?;

    let (mut output, input) = match started {
        StartExecResults::Attached { output, input } => (output, input),
        StartExecResults::Detached => {
            return Err(format!(
                "exec({shell}) started in detached mode unexpectedly"
            ));
        }
    };

    let _ = client
        .resize_exec(
            &created.id,
            ResizeExecOptions {
                width: cols.max(1),
                height: rows.max(1),
            },
        )
        .await;

    // Peek briefly to catch immediate OCI binary-not-found errors (e.g., Alpine without /bin/bash).
    let mut initial_bytes = Vec::new();
    match tokio::time::timeout(Duration::from_millis(120), output.next()).await {
        Ok(Some(Ok(log_out))) => match log_out {
            LogOutput::StdOut { message }
            | LogOutput::StdErr { message }
            | LogOutput::Console { message } => {
                initial_bytes.extend_from_slice(&message);
            }
            LogOutput::StdIn { .. } => {}
        },
        Ok(Some(Err(err))) => {
            return Err(format!("exec({shell}) failed immediately: {err}"));
        }
        Ok(None) => {
            return Err(format!("shell {shell} exited immediately"));
        }
        Err(_) => {
            // Timed out waiting for first prompt; shell process is alive and waiting.
        }
    }

    if let Ok(inspect) = client.inspect_exec(&created.id).await
        && inspect.running == Some(false)
        && matches!(inspect.exit_code, Some(126) | Some(127))
    {
        return Err(format!(
            "shell {shell} unavailable (exit code {:?})",
            inspect.exit_code
        ));
    }

    Ok((created.id, initial_bytes, output, input))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensitive_env_detection_and_sanitization() {
        assert!(is_sensitive_env_key("POSTGRES_PASSWORD"));
        assert!(is_sensitive_env_key("JWT_SECRET"));
        assert!(is_sensitive_env_key("API_TOKEN"));
        assert!(is_sensitive_env_key("AWS_ACCESS_KEY_ID"));
        assert!(is_sensitive_env_key("DB_PASS"));
        assert!(is_sensitive_env_key("GOOGLE_CREDENTIALS"));
        assert!(is_sensitive_env_key("OAUTH_CLIENT"));
        assert!(is_sensitive_env_key("PRIVATE_PEM"));
        assert!(!is_sensitive_env_key("APP_PORT"));
        assert!(!is_sensitive_env_key("RUST_LOG"));

        let parsed = parse_env_entry("DB_SECRET=\x1b]52;c;abc\x07supersecret");
        assert_eq!(parsed.key, "DB_SECRET");
        assert_eq!(parsed.value, "supersecret");
        assert!(parsed.is_sensitive);
    }

    #[test]
    fn split_image_reference_handles_tags_ports_and_digests() {
        assert_eq!(
            split_image_reference("alpine").unwrap(),
            ("alpine".to_string(), "latest".to_string())
        );
        assert_eq!(
            split_image_reference("postgres:16-alpine").unwrap(),
            ("postgres".to_string(), "16-alpine".to_string())
        );
        assert_eq!(
            split_image_reference("localhost:5000/org/app").unwrap(),
            ("localhost:5000/org/app".to_string(), "latest".to_string())
        );
        assert_eq!(
            split_image_reference("localhost:5000/org/app:v2").unwrap(),
            ("localhost:5000/org/app".to_string(), "v2".to_string())
        );
        assert!(split_image_reference("").is_err());
        assert!(split_image_reference("bad image").is_err());
    }

    #[test]
    fn split_docker_log_timestamp_parses_rfc3339() {
        let (ts, msg) =
            split_docker_log_timestamp("2026-11-20T16:40:01.123456789Z INFO listening on :8080");
        assert_eq!(ts.as_deref(), Some("16:40:01"));
        assert_eq!(msg, "INFO listening on :8080");

        let (ts2, msg2) = split_docker_log_timestamp("plain message without timestamp");
        assert!(ts2.is_none());
        assert_eq!(msg2, "plain message without timestamp");
    }

    #[tokio::test]
    async fn worker_reports_daemon_error_cleanly_when_socket_missing() {
        let (cmd_tx, cmd_rx) = mpsc::channel(8);
        let (evt_tx, mut evt_rx) = mpsc::channel(16);

        spawn_docker_worker(
            Some("unix:///nonexistent/dockenk-test-missing.sock".to_string()),
            cmd_rx,
            evt_tx,
        );

        let first_evt = tokio::time::timeout(Duration::from_secs(2), evt_rx.recv())
            .await
            .expect("worker should emit DaemonError quickly")
            .expect("event channel should stay open");

        assert!(matches!(first_evt, BackendEvent::DaemonError { .. }));

        cmd_tx
            .send(BackendCommand::Shutdown)
            .await
            .expect("shutdown should send cleanly");
    }
}
