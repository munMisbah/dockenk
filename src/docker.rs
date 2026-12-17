use std::collections::{HashMap, HashSet};
use std::io;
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
use bollard::models::{ContainerInspectResponse, EventMessage, EventMessageTypeEnum};
use bollard::system::EventsOptions;
use futures_util::StreamExt;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, watch};
use tokio::task::AbortHandle;

use crate::compose::{ComposeAction, ContainerSummary, build_compose_args};
use crate::logs::{MAX_SINGLE_LINE_BYTES, TRUNCATED_SUFFIX, sanitize_untrusted_text};
use crate::stats::{ContainerStatsSnapshot, format_bytes, from_bollard_stats};

mod endpoint;
mod inventory;
use endpoint::{configure_docker_command, connect_docker_endpoint, display_docker_host};

const DEFAULT_DOCKER_SOCKET: &str = "unix:///var/run/docker.sock";
const DOCKER_RECONNECT_DELAY: Duration = Duration::from_secs(2);
const DOCKER_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const DOCKER_SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(10);
const INVENTORY_REFRESH_INTERVAL: Duration = Duration::from_millis(300);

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
    pub ipv6: String,
    pub gateway: String,
    pub mac: String,
    pub dns_names: Vec<String>,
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
    pub ports: Vec<String>,
    pub command: String,
    pub image_id: String,
    pub working_dir: String,
    pub user: String,
    pub privileged: bool,
    pub added_capabilities: Vec<String>,
    pub healthcheck: String,
    pub health_status: String,
    pub restart_policy: String,
}

/// Disk usage breakdown from `/system/df` shown in `[6] Tasks & Pulling`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DiskUsage {
    pub images: u64,
    pub containers: u64,
    pub volumes: u64,
    pub build_cache: u64,
}

/// Per-layer download/extract progress for image pulls in `[6] Tasks & Pulling`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LayerProgress {
    pub layer_id: String,
    pub status: String,
    pub current: u64,
    pub total: u64,
}

/// Domain of a background task; never infer this from untrusted display titles.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum TaskKind {
    Compose,
    ImagePull,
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
    pub kind: TaskKind,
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
        task_id: u64,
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
    Prune {
        images: bool,
        containers: bool,
        networks: bool,
    },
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
        disk_usage: Option<DiskUsage>,
    },
    ResourceInventoryUpdated(crate::resources::ResourceSnapshot),
    ContainerStateChanged {
        container_id: String,
    },
    ContainerInspectLoaded {
        generation: u64,
        detail: Box<ContainerInspectDetail>,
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
    if let Some(host) = explicit_host {
        return host.trim().to_string();
    }
    if let Ok(env_host) = std::env::var("DOCKER_HOST") {
        let trimmed = env_host.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    DEFAULT_DOCKER_SOCKET.to_string()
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
        run_docker_worker(host, cmd_rx, evt_tx, DOCKER_RECONNECT_DELAY).await;
    });
}

async fn run_docker_worker(
    explicit_host: Option<String>,
    mut cmd_rx: mpsc::Receiver<BackendCommand>,
    evt_tx: mpsc::Sender<BackendEvent>,
    reconnect_delay: Duration,
) {
    let host_uri = resolve_docker_host(explicit_host);
    let mut docker: Option<Docker> = None;
    let mut active_telemetry: Vec<AbortHandle> = Vec::new();
    let mut running_tasks: HashMap<u64, (TaskKind, AbortHandle)> = HashMap::new();
    let mut active_ptys: HashMap<String, ActivePty> = HashMap::new();

    let (internal_refresh_tx, internal_refresh_rx) = mpsc::channel::<()>(8);
    let (docker_tx, mut docker_rx) = watch::channel(None);
    let connection_task = tokio::spawn(supervise_docker_connection(
        host_uri.clone(),
        internal_refresh_rx,
        docker_tx,
        evt_tx.clone(),
        reconnect_delay,
    ));

    loop {
        tokio::select! {
            biased;
            changed = docker_rx.changed() => {
                if changed.is_err() {
                    break;
                }
                docker = docker_rx.borrow_and_update().clone();
                if docker.is_none() {
                    for handle in active_telemetry.drain(..) {
                        handle.abort();
                    }
                }
            }
            maybe_cmd = cmd_rx.recv() => {
                let Some(cmd) = maybe_cmd else {
                    break;
                };
                reap_finished_tasks(&mut running_tasks);
                match cmd {
                    BackendCommand::Shutdown => {
                        break;
                    }
                    BackendCommand::RefreshAll => {
                        let _ = internal_refresh_tx.try_send(());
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
                                    detail: Box::new(detail),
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
                    BackendCommand::RunCompose { task_id, project, working_dir, config_files, action } => {
                        if docker.is_none() {
                            let _ = evt_tx.send(BackendEvent::TaskUpdated(BackgroundTask {
                                id: task_id,
                                kind: TaskKind::Compose,
                                title: format!("compose {} ({})", action.label(), sanitize_untrusted_text(&project)),
                                status: TaskStatus::Failed,
                                progress_percent: None,
                                layers: Vec::new(),
                                last_output: "Docker daemon is not connected".to_string(),
                            })).await;
                            let _ = evt_tx.send(BackendEvent::StatusNotice {
                                message: "Docker daemon is not connected".to_string(),
                                is_error: true,
                            }).await;
                            continue;
                        }
                        let tx = evt_tx.clone();
                        let refresh = internal_refresh_tx.clone();
                        let host_uri = host_uri.clone();
                        let handle = tokio::spawn(async move {
                            run_compose_task(
                                task_id,
                                project,
                                working_dir,
                                config_files,
                                action,
                                ComposeTaskContext {
                                    host_uri,
                                    evt_tx: tx,
                                    refresh_tx: refresh,
                                },
                            )
                            .await;
                        })
                        .abort_handle();
                        running_tasks.insert(task_id, (TaskKind::Compose, handle));
                    }
                    BackendCommand::PullImage { reference, task_id } => {
                        let Some(client) = docker.clone() else {
                            let _ = evt_tx.send(BackendEvent::TaskUpdated(BackgroundTask {
                                id: task_id,
                                kind: TaskKind::ImagePull,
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
                        running_tasks.insert(task_id, (TaskKind::ImagePull, handle));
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
                    BackendCommand::Prune {
                        images,
                        containers,
                        networks,
                    } => {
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
                            run_prune_selected(&client, images, containers, networks, &tx).await;
                            let _ = refresh.try_send(());
                        });
                    }
                    BackendCommand::CancelTask { task_id } => {
                        if let Some((kind, handle)) = running_tasks.remove(&task_id) {
                            handle.abort();
                            let _ = evt_tx.send(BackendEvent::TaskUpdated(BackgroundTask {
                                id: task_id,
                                kind,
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
        }
    }

    // Clean shutdown: abort all background tasks, event monitors, telemetry streams, and PTYs.
    connection_task.abort();
    for handle in active_telemetry {
        handle.abort();
    }
    for (_, (_, handle)) in running_tasks {
        handle.abort();
    }
    for (_, pty) in active_ptys {
        pty.abort();
    }
}

async fn supervise_docker_connection(
    host_uri: String,
    mut refresh_rx: mpsc::Receiver<()>,
    docker_tx: watch::Sender<Option<Docker>>,
    evt_tx: mpsc::Sender<BackendEvent>,
    reconnect_delay: Duration,
) {
    loop {
        let result = watch_docker_connection(&host_uri, &mut refresh_rx, &docker_tx, &evt_tx).await;
        let Err(message) = result else {
            return;
        };
        if docker_tx.send(None).is_err() {
            return;
        }
        if evt_tx
            .send(BackendEvent::DaemonError {
                host: display_docker_host(&host_uri),
                message: sanitize_untrusted_text(&format!("{message}; retrying Docker connection")),
            })
            .await
            .is_err()
        {
            return;
        }

        tokio::select! {
            _ = tokio::time::sleep(reconnect_delay) => {}
            refresh = refresh_rx.recv() => {
                if refresh.is_none() {
                    return;
                }
            }
            _ = evt_tx.closed() => return,
            _ = docker_tx.closed() => return,
        }
    }
}

fn docker_connection_error(error: bollard::errors::Error) -> String {
    let mut reason: &dyn std::error::Error = &error;
    while let Some(source) = reason.source() {
        reason = source;
    }
    format!("Docker ping failed: {reason}")
}

async fn watch_docker_connection(
    host_uri: &str,
    refresh_rx: &mut mpsc::Receiver<()>,
    docker_tx: &watch::Sender<Option<Docker>>,
    evt_tx: &mpsc::Sender<BackendEvent>,
) -> Result<(), String> {
    let client = connect_docker_endpoint(host_uri)?;
    let version = tokio::time::timeout(DOCKER_CONNECT_TIMEOUT, client.version())
        .await
        .map_err(|_| "Docker connection timed out".to_string())?
        .map_err(docker_connection_error)?
        .version
        .unwrap_or_else(|| "unknown".to_string());

    // Publish the client before the UI can request its selected container again.
    if docker_tx.send(Some(client.clone())).is_err()
        || evt_tx
            .send(BackendEvent::DaemonConnected {
                host: display_docker_host(host_uri),
                version: sanitize_untrusted_text(&version),
            })
            .await
            .is_err()
    {
        return Ok(());
    }

    let mut events = client.events(Some(EventsOptions::<String>::default()));
    let mut refresh_at = tokio::time::Instant::now();
    let mut refresh_pending = true;
    loop {
        tokio::select! {
            _ = evt_tx.closed() => return Ok(()),
            _ = docker_tx.closed() => return Ok(()),
            refresh = refresh_rx.recv() => {
                if refresh.is_none() {
                    return Ok(());
                }
                refresh_at = tokio::time::Instant::now();
                refresh_pending = true;
            }
            item = events.next() => {
                match item {
                    Some(Ok(event)) if is_inventory_event(&event) => {
                        if let Some(container_id) = telemetry_target_from_event(&event)
                            && evt_tx.send(BackendEvent::ContainerStateChanged {
                                container_id: container_id.to_string(),
                            }).await.is_err()
                        {
                            return Ok(());
                        }
                        // Preserve the trailing event inside the refresh window.
                        if !refresh_pending {
                            refresh_at = refresh_at.max(tokio::time::Instant::now());
                            refresh_pending = true;
                        }
                    }
                    Some(Ok(_)) => {}
                    Some(Err(err)) => return Err(format!("Docker event stream failed: {err}")),
                    None => return Err("Docker event stream closed".to_string()),
                }
            }
            _ = tokio::time::sleep_until(refresh_at), if refresh_pending => {
                // Requests already queued are covered by this snapshot, not replayed individually.
                while refresh_rx.try_recv().is_ok() {}
                refresh_snapshot(&client, evt_tx).await?;
                refresh_pending = false;
                refresh_at = tokio::time::Instant::now() + INVENTORY_REFRESH_INTERVAL;
            }
        }
    }
}

fn telemetry_target_from_event(event: &EventMessage) -> Option<&str> {
    let actor = event.actor.as_ref()?;
    match event.typ {
        Some(EventMessageTypeEnum::CONTAINER)
            if matches!(
                event.action.as_deref(),
                Some(
                    "start" | "stop" | "die" | "kill" | "pause" | "unpause" | "restart" | "destroy"
                )
            ) =>
        {
            actor.id.as_deref()
        }
        Some(EventMessageTypeEnum::NETWORK)
            if matches!(event.action.as_deref(), Some("connect" | "disconnect")) =>
        {
            actor
                .attributes
                .as_ref()?
                .get("container")
                .map(String::as_str)
        }
        _ => None,
    }
}

fn is_inventory_event(ev: &EventMessage) -> bool {
    matches!(
        ev.action.as_deref(),
        Some(
            "create"
                | "start"
                | "restart"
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
                | "connect"
                | "disconnect"
                | "mount"
                | "unmount"
                | "update"
                | "health_status"
        )
    )
}

async fn refresh_snapshot(
    client: &Docker,
    evt_tx: &mpsc::Sender<BackendEvent>,
) -> Result<(), String> {
    let (usage, mut resources) = tokio::try_join!(
        async {
            tokio::time::timeout(
                DOCKER_SNAPSHOT_TIMEOUT,
                refresh_core_snapshot(client, evt_tx),
            )
            .await
            .map_err(|_| "Docker inventory refresh timed out".to_string())?
        },
        async { Ok::<_, String>(inventory::fetch(client).await) },
    )?;
    usage.apply(&mut resources);
    let _ = evt_tx
        .send(BackendEvent::ResourceInventoryUpdated(resources))
        .await;
    Ok(())
}

async fn refresh_core_snapshot(
    client: &Docker,
    evt_tx: &mpsc::Sender<BackendEvent>,
) -> Result<inventory::ResourceUsage, String> {
    let raw_containers = client
        .list_containers(Some(ListContainersOptions::<String> {
            all: true,
            ..Default::default()
        }))
        .await
        .map_err(|e| format!("Failed to list containers: {e}"))?;
    let usage = inventory::ResourceUsage::collect(&raw_containers);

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

    let (reclaimable_bytes, disk_usage) =
        match tokio::time::timeout(Duration::from_secs(3), client.df()).await {
            Ok(Ok(df_resp)) => (
                estimate_reclaimable_bytes(&df_resp),
                Some(disk_usage_from(&df_resp)),
            ),
            _ => (
                images
                    .iter()
                    .filter(|i| !i.in_use || i.dangling)
                    .map(|i| i.size_bytes)
                    .sum(),
                None,
            ),
        };

    let _ = evt_tx
        .send(BackendEvent::SnapshotUpdated {
            containers,
            images,
            reclaimable_bytes,
            disk_usage,
        })
        .await;

    Ok(usage)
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

fn disk_usage_from(df_resp: &bollard::models::SystemDataUsageResponse) -> DiskUsage {
    let bytes = |value: Option<i64>| value.unwrap_or(0).max(0) as u64;
    let images = bytes(df_resp.layers_size);
    let containers = df_resp
        .containers
        .as_ref()
        .map(|list| {
            list.iter()
                .map(|c| bytes(c.size_rw))
                .fold(0u64, u64::saturating_add)
        })
        .unwrap_or(0);
    let volumes = df_resp
        .volumes
        .as_ref()
        .map(|list| {
            list.iter()
                .filter_map(|v| v.usage_data.as_ref())
                .map(|usage| bytes(Some(usage.size)))
                .fold(0u64, u64::saturating_add)
        })
        .unwrap_or(0);
    let build_cache = df_resp
        .build_cache
        .as_ref()
        .map(|list| {
            list.iter()
                .map(|cache| bytes(cache.size))
                .fold(0u64, u64::saturating_add)
        })
        .unwrap_or(0);
    DiskUsage {
        images,
        containers,
        volumes,
        build_cache,
    }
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
                    driver: String::new(),
                    ipv4: sanitize_untrusted_text(ep.ip_address.as_deref().unwrap_or("")),
                    ipv6: sanitize_untrusted_text(ep.global_ipv6_address.as_deref().unwrap_or("")),
                    gateway: sanitize_untrusted_text(ep.gateway.as_deref().unwrap_or("")),
                    mac: sanitize_untrusted_text(ep.mac_address.as_deref().unwrap_or("")),
                    dns_names: ep
                        .dns_names
                        .as_ref()
                        .or(ep.aliases.as_ref())
                        .map(|names| {
                            names
                                .iter()
                                .map(|name| sanitize_untrusted_text(name))
                                .collect()
                        })
                        .unwrap_or_default(),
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
                        .map(|t| sanitize_untrusted_text(t.as_ref()))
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
        .map(|n| sanitize_untrusted_text(n.as_ref()))
        .unwrap_or_else(|| "no".to_string());

    let config = resp.config.as_ref();
    let working_dir =
        sanitize_untrusted_text(config.and_then(|c| c.working_dir.as_deref()).unwrap_or(""));
    let user = sanitize_untrusted_text(config.and_then(|c| c.user.as_deref()).unwrap_or(""));
    let privileged = resp
        .host_config
        .as_ref()
        .and_then(|hc| hc.privileged)
        .unwrap_or(false);
    let added_capabilities = resp
        .host_config
        .as_ref()
        .and_then(|hc| hc.cap_add.as_ref())
        .map(|caps| {
            caps.iter()
                .map(|cap| sanitize_untrusted_text(cap))
                .collect()
        })
        .unwrap_or_default();
    let healthcheck = config
        .and_then(|c| c.healthcheck.as_ref())
        .and_then(|hc| hc.test.as_ref())
        .map(|test| {
            test.iter()
                .map(|part| sanitize_untrusted_text(part))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .filter(|text| !text.is_empty() && text != "NONE")
        .unwrap_or_else(|| "none".to_string());

    let health_status =
        resp.state
            .as_ref()
            .and_then(|state| state.health.as_ref())
            .and_then(|health| health.status)
            .map(|status| match status {
                bollard::models::HealthStatusEnum::HEALTHY => "healthy",
                bollard::models::HealthStatusEnum::STARTING => "starting",
                bollard::models::HealthStatusEnum::UNHEALTHY => "unhealthy",
                bollard::models::HealthStatusEnum::NONE
                | bollard::models::HealthStatusEnum::EMPTY => "none",
            })
            .unwrap_or("none")
            .to_string();

    ContainerInspectDetail {
        container_id: container_id.to_string(),
        env_vars,
        networks,
        mounts,
        ports: ports_list,
        command,
        image_id,
        working_dir,
        user,
        privileged,
        added_capabilities,
        healthcheck,
        health_status,
        restart_policy,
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
    // Fail closed: open a stats stream only when inspect confirms the container
    // is running. An inspect error must not leak a stream for a stopped target.
    let running = client
        .inspect_container(&container_id, None)
        .await
        .ok()
        .and_then(|inspect| inspect.state)
        .and_then(|state| state.running);
    if !stats_stream_permitted(running) {
        return;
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

/// Retains a bounded raw prefix while draining the rest of each Compose output record.
/// Partial records live here so selecting the other pipe cannot discard already consumed bytes.
struct ComposeOutput<R> {
    reader: BufReader<R>,
    buffer: Vec<u8>,
    overflow: bool,
}

impl<R: AsyncRead + Unpin> ComposeOutput<R> {
    fn new(reader: R) -> Self {
        Self {
            reader: BufReader::new(reader),
            buffer: Vec::new(),
            overflow: false,
        }
    }

    async fn next_line(&mut self) -> io::Result<Option<String>> {
        loop {
            let available = self.reader.fill_buf().await?;
            if available.is_empty() {
                return if self.buffer.is_empty() && !self.overflow {
                    Ok(None)
                } else {
                    Ok(Some(self.finish_line()))
                };
            }

            let newline = available.iter().position(|&byte| byte == b'\n');
            let bytes = &available[..newline.unwrap_or(available.len())];
            // One extra byte distinguishes an exact-limit CRLF record from an overlong line.
            let retained = bytes
                .len()
                .min(MAX_SINGLE_LINE_BYTES + 1 - self.buffer.len());
            if retained > 0 {
                let needed = self.buffer.len() + retained;
                if needed > self.buffer.capacity() {
                    let capacity = needed.next_power_of_two().min(MAX_SINGLE_LINE_BYTES + 1);
                    self.buffer.reserve_exact(capacity - self.buffer.len());
                }
                self.buffer.extend_from_slice(&bytes[..retained]);
            }
            self.overflow |= retained < bytes.len();
            let consumed = newline.map_or(available.len(), |index| index + 1);
            self.reader.consume(consumed);
            if newline.is_some() {
                return Ok(Some(self.finish_line()));
            }
        }
    }

    fn finish_line(&mut self) -> String {
        if !self.overflow && self.buffer.last() == Some(&b'\r') {
            self.buffer.pop();
        }
        let truncated = self.overflow || self.buffer.len() > MAX_SINGLE_LINE_BYTES;
        let mut end = self.buffer.len().min(MAX_SINGLE_LINE_BYTES);
        if truncated
            && let Err(error) = std::str::from_utf8(&self.buffer[..end])
            && error.error_len().is_none()
        {
            end = error.valid_up_to();
        }
        let mut clean =
            sanitize_untrusted_text(String::from_utf8_lossy(&self.buffer[..end]).as_ref());
        if truncated && !clean.ends_with(TRUNCATED_SUFFIX) {
            clean.push_str(TRUNCATED_SUFFIX);
        }
        self.buffer.clear();
        self.overflow = false;
        clean
    }
}

struct ComposeTaskContext {
    host_uri: String,
    evt_tx: mpsc::Sender<BackendEvent>,
    refresh_tx: mpsc::Sender<()>,
}

async fn run_compose_task(
    task_id: u64,
    project: String,
    working_dir: Option<String>,
    config_files: Option<String>,
    action: ComposeAction,
    context: ComposeTaskContext,
) {
    let ComposeTaskContext {
        host_uri,
        evt_tx,
        refresh_tx,
    } = context;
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
                    kind: TaskKind::Compose,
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
                kind: TaskKind::Compose,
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
                        kind: TaskKind::Compose,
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
        kind: TaskKind::Compose,
        title,
        status: TaskStatus::Running,
        progress_percent: None,
        layers: Vec::new(),
        last_output: "Starting docker compose...".to_string(),
    };
    if evt_tx
        .send(BackendEvent::TaskUpdated(task.clone()))
        .await
        .is_err()
    {
        return;
    }

    // Never invoke sh -c: execute binary directly with explicit argv vector and null stdin.
    let mut cmd = Command::new("docker");
    if let Err(message) = configure_docker_command(cmd.as_std_mut(), &host_uri) {
        task.status = TaskStatus::Failed;
        task.last_output = sanitize_untrusted_text(&message);
        let _ = evt_tx.send(BackendEvent::TaskUpdated(task.clone())).await;
        let _ = evt_tx
            .send(BackendEvent::StatusNotice {
                message: task.last_output,
                is_error: true,
            })
            .await;
        return;
    }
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

    let child = match cmd.spawn() {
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

    monitor_compose_child(child, task, evt_tx, refresh_tx).await;
}

async fn monitor_compose_child(
    mut child: Child,
    mut task: BackgroundTask,
    evt_tx: mpsc::Sender<BackendEvent>,
    refresh_tx: mpsc::Sender<()>,
) {
    let mut stdout = ComposeOutput::new(child.stdout.take().expect("Compose stdout must be piped"));
    let mut stderr = ComposeOutput::new(child.stderr.take().expect("Compose stderr must be piped"));
    let mut stdout_open = true;
    let mut stderr_open = true;
    while stdout_open || stderr_open {
        let line = tokio::select! {
            result = stdout.next_line(), if stdout_open => {
                if !matches!(&result, Ok(Some(_))) {
                    stdout_open = false;
                }
                result
            }
            result = stderr.next_line(), if stderr_open => {
                if !matches!(&result, Ok(Some(_))) {
                    stderr_open = false;
                }
                result
            }
        };
        match line {
            Ok(Some(clean)) if !clean.is_empty() => {
                task.last_output = clean;
                if evt_tx
                    .send(BackendEvent::TaskUpdated(task.clone()))
                    .await
                    .is_err()
                {
                    return;
                }
            }
            Ok(_) => {}
            Err(err) => {
                let _ = child.kill().await;
                task.status = TaskStatus::Failed;
                task.last_output =
                    sanitize_untrusted_text(&format!("Failed to read Compose output: {err}"));
                let _ = evt_tx.send(BackendEvent::TaskUpdated(task.clone())).await;
                let _ = evt_tx
                    .send(BackendEvent::StatusNotice {
                        message: format!("Failed {}: {}", task.title, task.last_output),
                        is_error: true,
                    })
                    .await;
                return;
            }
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
        kind: TaskKind::ImagePull,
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
    let mut speed_sample = Instant::now();
    let mut speed_bytes: u64 = 0;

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

                task.last_output = status_str.clone();
                if last_emit.elapsed() >= Duration::from_millis(80) {
                    last_emit = Instant::now();
                    let now = Instant::now();
                    let elapsed = now.duration_since(speed_sample).as_secs_f64();
                    let pulled: u64 = task.layers.iter().map(|layer| layer.current).sum();
                    if elapsed >= 0.2 {
                        if pulled >= speed_bytes {
                            let rate = (pulled - speed_bytes) as f64 / elapsed;
                            if rate > 0.0 {
                                task.last_output =
                                    format!("{status_str} · {}/s", crate::stats::format_rate(rate));
                            }
                        }
                        speed_sample = now;
                        speed_bytes = pulled;
                    }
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

/// Whether a confirmed-running container may keep a stats stream open.
fn stats_stream_permitted(running: Option<bool>) -> bool {
    running == Some(true)
}

/// Drops task handles that have already finished so the registry tracks live work only.
fn reap_finished_tasks(tasks: &mut HashMap<u64, (TaskKind, AbortHandle)>) {
    tasks.retain(|_, (_, handle)| !handle.is_finished());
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

async fn run_prune_selected(
    client: &Docker,
    images: bool,
    containers: bool,
    networks: bool,
    evt_tx: &mpsc::Sender<BackendEvent>,
) {
    let mut reclaimed: u64 = 0;
    let mut errors: Vec<String> = Vec::new();
    let mut scopes: Vec<&str> = Vec::new();

    if containers {
        scopes.push("containers");
        match client.prune_containers::<String>(None).await {
            Ok(res) => {
                reclaimed =
                    reclaimed.saturating_add(res.space_reclaimed.unwrap_or(0).max(0) as u64);
            }
            Err(err) => errors.push(format!("containers: {err}")),
        }
    }
    if images {
        scopes.push("images");
        match client.prune_images::<String>(None).await {
            Ok(res) => {
                reclaimed =
                    reclaimed.saturating_add(res.space_reclaimed.unwrap_or(0).max(0) as u64);
            }
            Err(err) => errors.push(format!("images: {err}")),
        }
    }
    if networks {
        scopes.push("networks");
        if let Err(err) = client.prune_networks::<String>(None).await {
            errors.push(format!("networks: {err}"));
        }
    }

    let scope = scopes.join(", ");
    if errors.is_empty() {
        let _ = evt_tx
            .send(BackendEvent::StatusNotice {
                message: sanitize_untrusted_text(&format!(
                    "Pruned {scope} (reclaimed {})",
                    format_bytes(reclaimed)
                )),
                is_error: false,
            })
            .await;
    } else {
        let _ = evt_tx
            .send(BackendEvent::StatusNotice {
                message: sanitize_untrusted_text(&format!(
                    "Prune {scope} completed with errors (reclaimed {}): {}",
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
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    };
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::{UnixListener, UnixStream};
    use tokio::task::{JoinHandle, JoinSet};

    struct TestSocket(std::path::PathBuf);

    impl TestSocket {
        fn new() -> Self {
            static NEXT_ID: AtomicU64 = AtomicU64::new(0);
            let dir = std::env::temp_dir().join(format!(
                "dockenk-connection-{}-{}",
                std::process::id(),
                NEXT_ID.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&dir).unwrap();
            Self(dir)
        }

        fn path(&self) -> std::path::PathBuf {
            self.0.join("docker.sock")
        }
    }

    impl Drop for TestSocket {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[derive(Clone, Copy)]
    enum EventAction {
        Inventory,
        End,
        Break,
    }

    struct TestDaemon {
        path: std::path::PathBuf,
        name: Arc<Mutex<String>>,
        control: watch::Sender<EventAction>,
        requests: mpsc::Receiver<String>,
        events: mpsc::Receiver<()>,
        task: JoinHandle<()>,
    }

    impl TestDaemon {
        fn start(path: &Path, name: &str, stall_version: bool) -> Self {
            let listener = UnixListener::bind(path).unwrap();
            let name = Arc::new(Mutex::new(name.to_string()));
            let server_name = name.clone();
            let (control, _) = watch::channel(EventAction::Inventory);
            let server_control = control.clone();
            let (requests_tx, requests) = mpsc::channel(64);
            let (events_tx, events) = mpsc::channel(8);
            let task = tokio::spawn(async move {
                let mut handlers = JoinSet::new();
                loop {
                    tokio::select! {
                        accepted = listener.accept() => {
                            let (stream, _) = accepted.unwrap();
                            handlers.spawn(serve_test_request(
                                stream,
                                server_name.clone(),
                                server_control.subscribe(),
                                requests_tx.clone(),
                                events_tx.clone(),
                                stall_version,
                            ));
                        }
                        Some(_) = handlers.join_next() => {}
                    }
                }
            });
            Self {
                path: path.to_path_buf(),
                name,
                control,
                requests,
                events,
                task,
            }
        }

        async fn wait_for_events(&mut self) {
            tokio::time::timeout(Duration::from_secs(2), self.events.recv())
                .await
                .expect("Docker events should attach")
                .expect("test daemon should stay open");
        }

        fn change_inventory(&self, name: &str) {
            *self.name.lock().unwrap() = name.to_string();
            self.control.send(EventAction::Inventory).unwrap();
        }
    }

    impl Drop for TestDaemon {
        fn drop(&mut self) {
            self.task.abort();
            let _ = std::fs::remove_file(&self.path);
        }
    }

    async fn serve_test_request(
        stream: UnixStream,
        name: Arc<Mutex<String>>,
        mut control: watch::Receiver<EventAction>,
        requests: mpsc::Sender<String>,
        events: mpsc::Sender<()>,
        stall_version: bool,
    ) {
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        if reader.read_line(&mut line).await.unwrap() == 0 {
            return;
        }
        let route = line
            .split_whitespace()
            .nth(1)
            .unwrap()
            .split('?')
            .next()
            .unwrap()
            .to_string();
        loop {
            line.clear();
            if reader.read_line(&mut line).await.unwrap() == 0 || line == "\r\n" {
                break;
            }
        }
        let _ = requests.try_send(route.clone());
        let mut stream = reader.into_inner();
        if route.ends_with("/version") && stall_version {
            std::future::pending::<()>().await;
        }
        if route.ends_with("/events") {
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n")
                .await
                .unwrap();
            let _ = events.send(()).await;
            while control.changed().await.is_ok() {
                let action = *control.borrow_and_update();
                let chunk = match action {
                    EventAction::Inventory => {
                        let event = "{\"Type\":\"container\",\"Action\":\"start\"}\n";
                        format!("{:x}\r\n{event}\r\n", event.len())
                    }
                    EventAction::End => "0\r\n\r\n".to_string(),
                    EventAction::Break => "10\r\n{".to_string(),
                };
                if stream.write_all(chunk.as_bytes()).await.is_err() {
                    return;
                }
                if !matches!(action, EventAction::Inventory) {
                    return;
                }
            }
            return;
        }
        let body = if route.ends_with("/version") {
            "{\"Version\":\"27.0.0\"}".to_string()
        } else if route.ends_with("/containers/json") {
            serde_json::json!([{
                "Id": "fixture-container",
                "Names": [format!("/{}", name.lock().unwrap())],
                "Image": "alpine:latest",
                "State": "running",
                "Status": "Up 1 second"
            }])
            .to_string()
        } else if route.ends_with("/images/json") || route.ends_with("/networks") {
            "[]".to_string()
        } else if route.ends_with("/volumes") {
            "{\"Volumes\":[],\"Warnings\":[]}".to_string()
        } else if route.ends_with("/system/df") {
            "{}".to_string()
        } else {
            panic!("unexpected Docker request: {route}");
        };
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(response.as_bytes()).await;
    }

    fn start_test_worker(
        path: &Path,
    ) -> (
        mpsc::Sender<BackendCommand>,
        mpsc::Receiver<BackendEvent>,
        JoinHandle<()>,
    ) {
        let (cmd_tx, cmd_rx) = mpsc::channel(16);
        let (evt_tx, evt_rx) = mpsc::channel(64);
        let worker = tokio::spawn(run_docker_worker(
            Some(format!("unix://{}", path.display())),
            cmd_rx,
            evt_tx,
            Duration::from_millis(20),
        ));
        (cmd_tx, evt_rx, worker)
    }

    async fn next_event(
        events: &mut mpsc::Receiver<BackendEvent>,
        matches: impl Fn(&BackendEvent) -> bool,
    ) -> BackendEvent {
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let event = events.recv().await.expect("worker should stay open");
                if matches(&event) {
                    return event;
                }
            }
        })
        .await
        .expect("expected Docker event should arrive")
    }

    async fn stop_test_worker(commands: mpsc::Sender<BackendCommand>, worker: JoinHandle<()>) {
        commands.send(BackendCommand::Shutdown).await.unwrap();
        tokio::time::timeout(Duration::from_secs(1), worker)
            .await
            .expect("shutdown must not wait for Docker I/O or retry timers")
            .unwrap();
    }

    fn has_container(event: &BackendEvent, name: &str) -> bool {
        matches!(event, BackendEvent::SnapshotUpdated { containers, .. }
            if containers.iter().any(|container| container.name == name))
    }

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
    fn stats_stream_is_denied_unless_inspect_confirms_running() {
        assert!(stats_stream_permitted(Some(true)));
        assert!(!stats_stream_permitted(Some(false)));
        assert!(!stats_stream_permitted(None));
    }

    #[tokio::test]
    async fn reaping_finished_tasks_keeps_only_live_work() {
        let finished = tokio::spawn(async {});
        let live = tokio::spawn(std::future::pending::<()>());
        let mut tasks = HashMap::new();
        tasks.insert(1, (TaskKind::ImagePull, finished.abort_handle()));
        tasks.insert(2, (TaskKind::Compose, live.abort_handle()));
        finished.await.unwrap();

        reap_finished_tasks(&mut tasks);
        assert_eq!(tasks.len(), 1);
        assert!(tasks.contains_key(&2));
        live.abort();
        let _ = live.await;
    }

    #[test]
    fn disk_usage_breakdown_sums_categories() {
        use bollard::models::{
            BuildCache, ContainerSummary, SystemDataUsageResponse, Volume, VolumeUsageData,
        };

        let resp = SystemDataUsageResponse {
            layers_size: Some(1000),
            containers: Some(vec![
                ContainerSummary {
                    size_rw: Some(200),
                    ..Default::default()
                },
                ContainerSummary {
                    size_rw: Some(50),
                    ..Default::default()
                },
            ]),
            volumes: Some(vec![Volume {
                usage_data: Some(VolumeUsageData {
                    size: 300,
                    ref_count: 1,
                }),
                ..Default::default()
            }]),
            build_cache: Some(vec![BuildCache {
                size: Some(400),
                ..Default::default()
            }]),
            ..Default::default()
        };

        assert_eq!(
            disk_usage_from(&resp),
            DiskUsage {
                images: 1000,
                containers: 250,
                volumes: 300,
                build_cache: 400,
            }
        );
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

    #[tokio::test]
    async fn worker_recovers_when_daemon_starts_late_and_restarts() {
        let socket = TestSocket::new();
        let path = socket.path();
        let (commands, mut events, worker) = start_test_worker(&path);
        next_event(&mut events, |event| {
            matches!(event, BackendEvent::DaemonError { .. })
        })
        .await;

        let mut daemon = TestDaemon::start(&path, "first", false);
        next_event(&mut events, |event| {
            matches!(event, BackendEvent::DaemonConnected { .. })
        })
        .await;
        next_event(&mut events, |event| has_container(event, "first")).await;
        daemon.wait_for_events().await;
        drop(daemon);
        next_event(&mut events, |event| {
            matches!(event, BackendEvent::DaemonError { .. })
        })
        .await;

        let _restored = TestDaemon::start(&path, "restored", false);
        next_event(&mut events, |event| {
            matches!(event, BackendEvent::DaemonConnected { .. })
        })
        .await;
        next_event(&mut events, |event| has_container(event, "restored")).await;
        stop_test_worker(commands, worker).await;
    }

    #[tokio::test]
    async fn worker_reconnects_after_event_stream_eof_and_error() {
        let socket = TestSocket::new();
        let mut daemon = TestDaemon::start(&socket.path(), "live", false);
        let (commands, mut events, worker) = start_test_worker(&socket.path());
        next_event(&mut events, |event| has_container(event, "live")).await;

        for action in [EventAction::End, EventAction::Break] {
            daemon.wait_for_events().await;
            daemon.control.send(action).unwrap();
            next_event(&mut events, |event| {
                matches!(event, BackendEvent::DaemonError { .. })
            })
            .await;
            next_event(&mut events, |event| {
                matches!(event, BackendEvent::DaemonConnected { .. })
            })
            .await;
            next_event(&mut events, |event| has_container(event, "live")).await;
        }
        stop_test_worker(commands, worker).await;
    }

    #[tokio::test]
    async fn inventory_refresh_preserves_trailing_event_inside_throttle_window() {
        let socket = TestSocket::new();
        let mut daemon = TestDaemon::start(&socket.path(), "first", false);
        let (commands, mut events, worker) = start_test_worker(&socket.path());
        next_event(&mut events, |event| has_container(event, "first")).await;
        daemon.wait_for_events().await;

        daemon.change_inventory("second");
        next_event(&mut events, |event| has_container(event, "second")).await;
        daemon.change_inventory("third");
        next_event(&mut events, |event| has_container(event, "third")).await;
        stop_test_worker(commands, worker).await;
    }

    #[tokio::test]
    async fn shutdown_does_not_wait_for_unresponsive_daemon() {
        let socket = TestSocket::new();
        let mut daemon = TestDaemon::start(&socket.path(), "stalled", true);
        let (commands, _events, worker) = start_test_worker(&socket.path());
        let request = tokio::time::timeout(Duration::from_secs(2), daemon.requests.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(request.ends_with("/version"));
        stop_test_worker(commands, worker).await;
    }

    #[tokio::test]
    async fn compose_output_respects_limit_crlf_and_unterminated_eof() {
        for ending in ["\n", "\r\n", ""] {
            for length in [
                MAX_SINGLE_LINE_BYTES - 1,
                MAX_SINGLE_LINE_BYTES,
                MAX_SINGLE_LINE_BYTES + 1,
            ] {
                let mut input = vec![b'x'; length];
                input.extend_from_slice(ending.as_bytes());
                let mut output = ComposeOutput::new(input.as_slice());
                let mut expected = "x".repeat(length.min(MAX_SINGLE_LINE_BYTES));
                if length > MAX_SINGLE_LINE_BYTES {
                    expected.push_str(TRUNCATED_SUFFIX);
                }
                assert_eq!(output.next_line().await.unwrap(), Some(expected));
                assert!(output.next_line().await.unwrap().is_none());
                assert!(output.buffer.capacity() <= MAX_SINGLE_LINE_BYTES + 1);
            }
        }
    }

    #[tokio::test]
    async fn compose_output_preserves_fragmented_utf8_and_sanitizes_controls() {
        let (mut writer, stream) = tokio::io::duplex(2);
        let producer = tokio::spawn(async move {
            for byte in "€\r\n\n尾\n\x1b]52;c;bad\x07safe\0\n".bytes() {
                writer.write_all(&[byte]).await.unwrap();
            }
        });
        let mut output = ComposeOutput::new(stream);
        for expected in ["€", "", "尾", "safe"] {
            assert_eq!(output.next_line().await.unwrap().as_deref(), Some(expected));
        }
        assert!(output.next_line().await.unwrap().is_none());
        producer.await.unwrap();

        let prefix = "a".repeat(MAX_SINGLE_LINE_BYTES - 1);
        let input = format!("{prefix}€tail\n");
        let mut output = ComposeOutput::new(input.as_bytes());
        assert_eq!(
            output.next_line().await.unwrap(),
            Some(format!("{prefix}{TRUNCATED_SUFFIX}"))
        );

        let mut output = ComposeOutput::new(&b"\xffA\nnext\n"[..]);
        assert_eq!(output.next_line().await.unwrap().as_deref(), Some("�A"));
        assert_eq!(output.next_line().await.unwrap().as_deref(), Some("next"));
    }

    #[tokio::test]
    async fn compose_output_preserves_partial_line_when_read_is_cancelled() {
        let (mut writer, stream) = tokio::io::duplex(32);
        writer.write_all(b"prefix:\xe2").await.unwrap();
        let mut output = ComposeOutput::new(stream);
        {
            let read = output.next_line();
            tokio::pin!(read);
            assert!(futures_util::poll!(read.as_mut()).is_pending());
        }
        writer.write_all(b"\x82\xac-tail\n").await.unwrap();
        writer.shutdown().await.unwrap();
        assert_eq!(
            output.next_line().await.unwrap().as_deref(),
            Some("prefix:€-tail")
        );
        assert!(output.next_line().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn compose_output_drains_oversized_record_and_reads_the_following_line() {
        let mut input = vec![b'x'; 1024 * 1024];
        input.extend_from_slice(b"\nafter\n");
        let mut output = ComposeOutput::new(input.as_slice());
        assert_eq!(
            output.next_line().await.unwrap(),
            Some(format!(
                "{}{TRUNCATED_SUFFIX}",
                "x".repeat(MAX_SINGLE_LINE_BYTES)
            ))
        );
        assert!(output.buffer.capacity() <= MAX_SINGLE_LINE_BYTES + 1);
        assert_eq!(output.next_line().await.unwrap().as_deref(), Some("after"));
        assert!(output.next_line().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn compose_child_drains_both_pipes_and_preserves_exit_status() {
        for exit_code in [0, 7] {
            // Isolated output producer; the production Compose runner never invokes a shell.
            let child = Command::new("/bin/sh")
                .arg("-c")
                .arg(
                    "i=0; while [ \"$i\" -lt 256 ]; do \
                     printf '%4096s' x; printf '%4096s' y >&2; i=$((i+1)); done; \
                     printf '\\nstdout-after\\n'; printf '\\nstderr-after\\n' >&2; exit \"$1\"",
                )
                .arg("compose-output-fixture")
                .arg(exit_code.to_string())
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            let task = BackgroundTask {
                id: 1,
                kind: TaskKind::Compose,
                title: "compose up (fixture)".to_string(),
                status: TaskStatus::Running,
                progress_percent: None,
                layers: Vec::new(),
                last_output: String::new(),
            };
            let (evt_tx, mut events) = mpsc::channel(8);
            let (refresh_tx, mut refreshes) = mpsc::channel(1);
            let worker = tokio::spawn(monitor_compose_child(child, task, evt_tx, refresh_tx));
            let mut truncated = 0;
            let mut stdout_after = false;
            let mut stderr_after = false;
            let mut final_status = None;
            tokio::time::timeout(Duration::from_secs(2), async {
                while let Some(event) = events.recv().await {
                    if let BackendEvent::TaskUpdated(task) = event {
                        if task.status == TaskStatus::Running {
                            assert!(
                                task.last_output.len()
                                    <= MAX_SINGLE_LINE_BYTES + TRUNCATED_SUFFIX.len()
                            );
                            truncated += usize::from(task.last_output.ends_with(TRUNCATED_SUFFIX));
                            stdout_after |= task.last_output == "stdout-after";
                            stderr_after |= task.last_output == "stderr-after";
                        } else {
                            final_status = Some(task.status);
                            if exit_code == 0 {
                                assert_eq!(task.progress_percent, Some(100));
                            } else {
                                assert!(task.last_output.ends_with("(exit 7)"));
                            }
                        }
                    }
                }
                worker.await.unwrap();
            })
            .await
            .expect("both pipes must drain without deadlock");
            assert_eq!(truncated, 2);
            assert!(stdout_after && stderr_after);
            if exit_code == 0 {
                assert_eq!(final_status, Some(TaskStatus::Completed));
                assert_eq!(refreshes.try_recv(), Ok(()));
            } else {
                assert_eq!(final_status, Some(TaskStatus::Failed));
                assert!(refreshes.try_recv().is_err());
            }
        }
    }
}

#[cfg(test)]
mod compose_tests;
