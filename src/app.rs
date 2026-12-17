//! Core application state, Bento 6-card focus/zoom management, modal routing,
//! keyboard/mouse event handling, and async backend event reconciliation.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
};

use crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::Rect;
use tokio::sync::mpsc::Sender;

use crate::{
    chrome::{
        BentoGeometry, BentoSplitRatios, InspectorTab, LayoutMode, MAX_BOTTOM_ROW_HEIGHT,
        MAX_LEFT_COL_WIDTH, MIN_BOTTOM_ROW_HEIGHT, MIN_LEFT_COL_WIDTH, PaneId,
        appearance_control_rects, appearance_modal_rect, compose_menu_geometry,
        compute_bento_geometry, confirm_button_rects, confirm_modal_rect, floating_pty_modal_rect,
        inner, pull_image_geometry,
    },
    compose::{ComposeAction, ContainerSummary, ExplorerItem, group_containers},
    config::{self, UserConfig},
    docker::{
        BackendCommand, BackendEvent, BackgroundTask, ContainerInspectDetail, DiskUsage,
        EnvVarEntry, ImageSummary, LayerProgress, LifecycleAction, MountPointInfo,
        NetworkAttachment, TaskKind, TaskStatus,
    },
    field::Field,
    logs::{LogBufferModel, sanitize_untrusted_text},
    pty::{PtySessionState, encode_key_event},
    scrollbar::{self, ScrollbarHit},
    stats::{ContainerStatsModel, ContainerStatsSnapshot, format_bytes},
    theme::{Options, Theme},
};

use crate::resources::{ResourceInventory, ResourceTab, ResourceTarget};

mod resource_controls;

const STATS_HISTORY_LIMIT: usize = 60;
const MAX_PTY_SESSIONS: usize = 4;
const DEFAULT_TERMINAL_AREA: Rect = Rect::new(0, 0, 120, 36);

/// What a targeted prune is allowed to remove. Volumes are never included.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PruneScope {
    pub images: bool,
    pub containers: bool,
    pub networks: bool,
}

/// Rows of the targeted prune menu opened with `P`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PruneAction {
    Images,
    Containers,
    Networks,
    System,
}

impl PruneAction {
    pub const MENU: [(Self, &'static str, &'static str); 4] = [
        (Self::Images, "Images", "remove dangling and unused images"),
        (Self::Containers, "Containers", "remove stopped containers"),
        (Self::Networks, "Networks", "remove unused networks"),
        (
            Self::System,
            "System",
            "images + stopped containers + unused networks",
        ),
    ];

    pub const fn scope(self) -> PruneScope {
        match self {
            Self::Images => PruneScope {
                images: true,
                containers: false,
                networks: false,
            },
            Self::Containers => PruneScope {
                images: false,
                containers: true,
                networks: false,
            },
            Self::Networks => PruneScope {
                images: false,
                containers: false,
                networks: true,
            },
            Self::System => PruneScope {
                images: true,
                containers: true,
                networks: true,
            },
        }
    }

    pub const fn title(self) -> &'static str {
        match self {
            Self::Images => "Prune Images",
            Self::Containers => "Prune Stopped Containers",
            Self::Networks => "Prune Unused Networks",
            Self::System => "System Prune",
        }
    }

    /// Body text for the destructive confirmation dialog.
    pub fn confirm_message(self) -> String {
        match self {
            Self::Images => "Remove dangling and unused images?".to_string(),
            Self::Containers => "Remove stopped containers?".to_string(),
            Self::Networks => "Remove unused networks?".to_string(),
            Self::System => {
                "Remove unused images, stopped containers, and unused networks?".to_string()
            }
        }
    }
}

/// Stable target identifier captured when a destructive confirmation dialog opens.
/// Never relies on transient list indices.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TargetId {
    Container {
        id: String,
        name: String,
    },
    Image {
        id: String,
        repo_tag: String,
    },
    ComposeProject {
        project: String,
        working_dir: Option<String>,
        config_files: Option<String>,
    },
    Application,
    PruneScope(PruneScope),
    TaskCancel {
        task_id: u64,
        title: String,
    },
}

/// Kind of destructive action gated by [`ConfirmDialog`].
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum DestructiveKind {
    RemoveContainer { remove_volumes: bool },
    KillContainer,
    RemoveImage,
    ComposeDown { remove_volumes: bool },
    PruneUnused,
    CancelTask,
    Quit,
}

/// Confirmation modal state for high-risk Docker / Compose operations or application exit.
///
/// Invariant: newly constructed dialogs ALWAYS start with `focus_confirm = false`
/// (i.e. initial focus on `[ Cancel ]`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConfirmDialog {
    pub title: String,
    pub message: String,
    pub target: TargetId,
    pub kind: DestructiveKind,
    pub focus_confirm: bool,
}

impl ConfirmDialog {
    pub const CANCEL_LABEL: &'static str = "[ Cancel ]";

    pub fn new(
        title: impl Into<String>,
        message: impl Into<String>,
        target: TargetId,
        kind: DestructiveKind,
    ) -> Self {
        Self {
            title: title.into(),
            message: message.into(),
            target,
            kind,
            focus_confirm: false,
        }
    }

    pub fn confirm_label(&self) -> &'static str {
        match self.kind {
            DestructiveKind::RemoveContainer { .. } | DestructiveKind::RemoveImage => "[ Remove ]",
            DestructiveKind::KillContainer => "[ Kill ]",
            DestructiveKind::ComposeDown { .. } => "[ Down ]",
            DestructiveKind::PruneUnused => "[ Prune ]",
            DestructiveKind::CancelTask => "[ Stop Task ]",
            DestructiveKind::Quit => "[ Quit ]",
        }
    }
}

/// Draft state for the `Alt+P` Appearance dialog.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AppearanceDraft {
    pub options: Options,
    pub selected_row: usize,
    pub focus_apply: bool,
    pub error: Option<String>,
}

impl AppearanceDraft {
    pub fn from_options(options: Options) -> Self {
        Self {
            options,
            selected_row: 0,
            focus_apply: true,
            error: None,
        }
    }
}

/// Active modal overlay above the Bento 6-card dashboard.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Modal {
    None,
    PtyBash {
        container_id: String,
    },
    ConfirmDestructive(ConfirmDialog),
    PullImage,
    ComposeMenu {
        project: String,
        working_dir: Option<String>,
        config_files: Option<String>,
        selected: usize,
    },
    Appearance(AppearanceDraft),
    PruneMenu {
        selected: usize,
    },
    Help,
    ResourceDetail {
        target: ResourceTarget,
        scroll: usize,
        horizontal: usize,
    },
}

/// A scrollable list whose rail was rendered in the last frame.
#[derive(Clone, Copy, Debug)]
pub struct ScrollRail {
    pub target: ScrollTarget,
    pub rail: Rect,
    pub total: usize,
    pub view: usize,
    pub offset: usize,
}

/// Identifies which list owns a rendered scrollbar rail.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScrollTarget {
    Explorer,
    Logs,
    Env,
    Inspect,
    Images,
    Tasks,
    ContextList,
}

/// Mouse hit regions recorded by the renderer for the last drawn frame.
///
/// Keeping the rectangles next to the drawing code makes mouse targeting match
/// exactly what the user sees instead of recomputing label widths elsewhere.
#[derive(Clone, Debug, Default)]
pub struct RenderHits {
    pub helper: Vec<(Rect, KeyEvent)>,
    pub tabs: Vec<(Rect, InspectorTab)>,
    pub filter: Option<Rect>,
    pub explorer_filter: Option<Rect>,
    pub rails: Vec<ScrollRail>,
}

struct QuitReturn {
    modal: Modal,
    help_return: Option<Box<Modal>>,
    help_scroll: usize,
}

/// Primary state owner for the Dockenk TUI cockpit.
pub struct App {
    pub options: Options,
    pub theme: Theme,
    pub config_path: Option<PathBuf>,
    pub no_config: bool,
    pub host_display: String,
    pub daemon_version: Option<String>,
    pub daemon_connected: bool,

    // 6-card Bento layout state
    pub focused_pane: PaneId,
    pub zoomed_pane: Option<PaneId>,
    pub ratios: BentoSplitRatios,

    // Card 1: Explorer
    pub containers: Vec<ContainerSummary>,
    pub expanded_projects: HashSet<String>,
    pub standalone_expanded: bool,
    pub explorer_items: Vec<ExplorerItem>,
    pub explorer_selected: usize,
    pub explorer_scroll: usize,
    pub explorer_filter: Field,
    pub explorer_filter_editing: bool,

    pub selected_container_id: Option<String>,
    pub selection_gen: u64,

    // Card 2 & Card 3: Live Stats + Live Logs & Inspector
    pub stats: ContainerStatsModel,
    pub logs: LogBufferModel,
    pub inspect: ContainerInspectDetail,
    pub inspector_tab: InspectorTab,
    pub log_selected: Option<u64>,
    pub env_masked: bool,
    pub env_scroll: usize,
    pub env_selected: usize,
    pub inspect_scroll: usize,
    clipboard_request: Option<String>,

    // Card 4: Images
    pub images: Vec<ImageSummary>,
    pub image_selected: usize,
    pub image_scroll: usize,

    // Card 5: Networks & Mounts
    pub networks_scroll: usize,
    pub resources: ResourceInventory,

    // Card 6: Tasks & Pulling
    pub tasks: Vec<BackgroundTask>,
    pub task_selected: usize,
    pub task_scroll: usize,
    pub reclaimable_bytes: u64,
    pub disk_usage: Option<DiskUsage>,
    pub next_task_id: u64,

    // Floating PTY Bash Terminal sessions
    pub pty_sessions: HashMap<String, PtySessionState>,
    pub active_pty_container: Option<String>,

    // Status dock & escape hint
    pub status_message: String,
    pub status_is_error: bool,
    pub pending_escape_hint: bool,

    // Modals & help stack
    pub modal: Modal,
    pub help_return: Option<Box<Modal>>,
    pub help_scroll: usize,

    // Single-line input fields
    pub filter_field: Field,
    pub pull_field: Field,
    pub filter_editing: bool,

    // Deterministic geometry & mouse interaction tracking
    pub geometry: Option<BentoGeometry>,
    pub geometry_valid: bool,
    pub dragging_divider: bool,
    pub hits: RenderHits,
    rail_drag: Option<(ScrollTarget, u16)>,

    pub should_quit: bool,

    // Internal plumbing
    cmd_tx: Option<Sender<BackendCommand>>,
    terminal_size: Rect,
    dragging_horizontal_divider: bool,
    quit_return: Option<QuitReturn>,
    resource_scroll_drag: Option<u16>,
}

impl App {
    pub fn new(
        options: Options,
        config_path: Option<PathBuf>,
        no_config: bool,
        host: Option<String>,
        cmd_tx: Option<Sender<BackendCommand>>,
    ) -> Self {
        let theme = Theme::new(options.theme, options.colors);
        let host_display = host
            .as_deref()
            .map(sanitize_untrusted_text)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "unix:///var/run/docker.sock".to_string());

        Self {
            options,
            theme,
            config_path,
            no_config,
            host_display,
            daemon_version: None,
            daemon_connected: false,

            focused_pane: PaneId::Explorer,
            zoomed_pane: None,
            ratios: BentoSplitRatios::default(),

            containers: Vec::new(),
            expanded_projects: HashSet::new(),
            standalone_expanded: true,
            explorer_items: Vec::new(),
            explorer_selected: 0,
            explorer_scroll: 0,
            explorer_filter: Field::default(),
            explorer_filter_editing: false,

            selected_container_id: None,
            selection_gen: 0,

            stats: ContainerStatsModel {
                current: ContainerStatsSnapshot::default(),
                cpu_history: VecDeque::new(),
                mem_history: VecDeque::new(),
            },
            logs: LogBufferModel::default(),
            inspect: ContainerInspectDetail::default(),
            inspector_tab: InspectorTab::Logs,
            log_selected: None,
            env_masked: true,
            env_scroll: 0,
            env_selected: 0,
            inspect_scroll: 0,
            clipboard_request: None,

            images: Vec::new(),
            image_selected: 0,
            image_scroll: 0,

            networks_scroll: 0,
            resources: ResourceInventory::default(),

            tasks: Vec::new(),
            task_selected: 0,
            task_scroll: 0,
            reclaimable_bytes: 0,
            disk_usage: None,
            next_task_id: 1,

            pty_sessions: HashMap::new(),
            active_pty_container: None,

            status_message: "Connecting to Docker daemon...".to_string(),
            status_is_error: false,
            pending_escape_hint: false,

            modal: Modal::None,
            help_return: None,
            help_scroll: 0,
            quit_return: None,

            filter_field: Field::default(),
            pull_field: Field::default(),
            filter_editing: false,

            geometry: None,
            geometry_valid: false,
            dragging_divider: false,
            hits: RenderHits::default(),
            rail_drag: None,

            should_quit: false,

            cmd_tx,
            terminal_size: DEFAULT_TERMINAL_AREA,
            dragging_horizontal_divider: false,
            resource_scroll_drag: None,
        }
    }

    /// Populates a realistic multi-stack snapshot so all 6 Bento cards can be
    /// inspected and exercised even when no live Docker daemon snapshot has arrived yet.
    pub fn with_demo_data(mut self) -> Self {
        let containers = vec![
            ContainerSummary {
                id: "c8f92a1b4e1099a1".to_string(),
                short_id: "c8f92a1b".to_string(),
                name: "api-gateway".to_string(),
                image: "nginx:1.27-alpine".to_string(),
                state: "running".to_string(),
                status: "Up 4 hours (healthy)".to_string(),
                healthy_or_zero_exit: true,
                ports_summary: ":8080->80/tcp".to_string(),
                compose_project: Some("dockenk-prod".to_string()),
                compose_service: Some("api-gateway".to_string()),
                compose_working_dir: Some("/srv/dockenk-prod".to_string()),
                compose_config_files: Some("/srv/dockenk-prod/compose.yaml".to_string()),
            },
            ContainerSummary {
                id: "a1b2c3d4e5f60002".to_string(),
                short_id: "a1b2c3d4".to_string(),
                name: "postgres-main".to_string(),
                image: "postgres:16-alpine".to_string(),
                state: "running".to_string(),
                status: "Up 4 hours (healthy)".to_string(),
                healthy_or_zero_exit: true,
                ports_summary: ":5432->5432/tcp".to_string(),
                compose_project: Some("dockenk-prod".to_string()),
                compose_service: Some("postgres-main".to_string()),
                compose_working_dir: Some("/srv/dockenk-prod".to_string()),
                compose_config_files: Some("/srv/dockenk-prod/compose.yaml".to_string()),
            },
            ContainerSummary {
                id: "f0e1d2c3b4a50003".to_string(),
                short_id: "f0e1d2c3".to_string(),
                name: "redis-cache".to_string(),
                image: "redis:7.4-alpine".to_string(),
                state: "running".to_string(),
                status: "Up 4 hours (healthy)".to_string(),
                healthy_or_zero_exit: true,
                ports_summary: ":6379->6379/tcp".to_string(),
                compose_project: Some("dockenk-prod".to_string()),
                compose_service: Some("redis-cache".to_string()),
                compose_working_dir: Some("/srv/dockenk-prod".to_string()),
                compose_config_files: Some("/srv/dockenk-prod/compose.yaml".to_string()),
            },
            ContainerSummary {
                id: "9988776655440004".to_string(),
                short_id: "99887766".to_string(),
                name: "worker-ocr".to_string(),
                image: "python:3.12-slim".to_string(),
                state: "paused".to_string(),
                status: "Up 2 hours (Paused)".to_string(),
                healthy_or_zero_exit: false,
                ports_summary: String::new(),
                compose_project: None,
                compose_service: None,
                compose_working_dir: None,
                compose_config_files: None,
            },
            ContainerSummary {
                id: "1122334455660005".to_string(),
                short_id: "11223344".to_string(),
                name: "alpine-debug".to_string(),
                image: "alpine:3.20".to_string(),
                state: "exited".to_string(),
                status: "Exited (0) 15 minutes ago".to_string(),
                healthy_or_zero_exit: true,
                ports_summary: String::new(),
                compose_project: None,
                compose_service: None,
                compose_working_dir: None,
                compose_config_files: None,
            },
        ];

        self.expanded_projects.insert("dockenk-prod".to_string());
        self.standalone_expanded = true;
        self.containers = containers;
        self.rebuild_explorer_items();

        // Select the first container (`api-gateway`) by default.
        if let Some(pos) = self
            .explorer_items
            .iter()
            .position(|item| matches!(item, ExplorerItem::Container(_)))
        {
            self.explorer_selected = pos;
            if let ExplorerItem::Container(index) = &self.explorer_items[pos] {
                self.selected_container_id = Some(self.containers[*index].id.clone());
            }
        }

        let sample = ContainerStatsSnapshot {
            cpu_percent: 34.8,
            cpu_cores: 4,
            mem_used_bytes: 512 * 1024 * 1024,
            mem_limit_bytes: 1024 * 1024 * 1024,
            mem_percent: 50.0,
            net_rx_bytes: 128 * 1024 * 1024,
            net_tx_bytes: 32 * 1024 * 1024,
            net_rx_rate: 12.4 * 1024.0 * 1024.0,
            net_tx_rate: 3.1 * 1024.0 * 1024.0,
            blk_read_bytes: 48 * 1024 * 1024,
            blk_write_bytes: 19 * 1024 * 1024,
            pids: 28,
        };
        self.record_stats_sample(sample);

        self.logs.clear();
        self.logs.push_raw_line(
            Some("23:41:02.110".to_string()),
            "INFO [http] GET /v1/health 200 1.2ms",
            false,
        );
        self.logs.push_raw_line(
            Some("23:41:04.892".to_string()),
            "WARN [rate] burst threshold 82% ip=10.0.4.12",
            false,
        );
        self.logs.push_raw_line(
            Some("23:41:05.004".to_string()),
            r#"{"level":"error","svc":"auth","msg":"upstream timeout","ms":5000}"#,
            true,
        );
        self.logs.push_raw_line(
            Some("23:41:08.310".to_string()),
            "INFO [http] POST /v1/session 201 8.4ms",
            false,
        );

        self.inspect = ContainerInspectDetail {
            container_id: "c8f92a1b4e1099a1".to_string(),
            env_vars: vec![
                EnvVarEntry {
                    key: "NGINX_HOST".to_string(),
                    value: "api.dockenk.local".to_string(),
                    is_sensitive: false,
                },
                EnvVarEntry {
                    key: "DATABASE_URL".to_string(),
                    value: "postgres://postgres:supersecret@postgres-main:5432/app".to_string(),
                    is_sensitive: false,
                },
                EnvVarEntry {
                    key: "JWT_SECRET_KEY".to_string(),
                    value: "tok_live_991823019283".to_string(),
                    is_sensitive: true,
                },
                EnvVarEntry {
                    key: "POSTGRES_PASSWORD".to_string(),
                    value: "s3cr3t-pass!".to_string(),
                    is_sensitive: true,
                },
            ],
            networks: vec![NetworkAttachment {
                network_name: "dockenk_net".to_string(),
                driver: "bridge".to_string(),
                ipv4: "172.22.0.4/16".to_string(),
                ipv6: String::new(),
                gateway: "172.22.0.1".to_string(),
                mac: "02:42:ac:16:00:04".to_string(),
                dns_names: vec!["api-gateway".to_string()],
            }],
            mounts: vec![
                MountPointInfo {
                    kind: "bind".to_string(),
                    source: "/srv/dockenk-prod/nginx.conf".to_string(),
                    destination: "/etc/nginx/conf.d".to_string(),
                    rw: false,
                },
                MountPointInfo {
                    kind: "volume".to_string(),
                    source: "dockenk_certs".to_string(),
                    destination: "/certs".to_string(),
                    rw: true,
                },
            ],
            ports: vec!["0.0.0.0:8080->80/tcp".to_string()],
            command: "nginx -g daemon off;".to_string(),
            image_id: "sha256:6b7df2a1c901".to_string(),
            working_dir: "/etc/nginx".to_string(),
            user: "nginx".to_string(),
            privileged: false,
            added_capabilities: vec!["NET_BIND_SERVICE".to_string()],
            healthcheck: "CMD-SHELL curl -f http://localhost/ || exit 1".to_string(),
            health_status: "healthy".to_string(),
            restart_policy: "unless-stopped".to_string(),
        };

        self.images = vec![
            ImageSummary {
                id: "sha256:6b7df2a1c901".to_string(),
                short_id: "6b7df2a1c901".to_string(),
                repo_tag: "nginx:1.27-alpine".to_string(),
                size_bytes: 45_300_000,
                in_use: true,
                dangling: false,
            },
            ImageSummary {
                id: "sha256:88f12aa39c02".to_string(),
                short_id: "88f12aa39c02".to_string(),
                repo_tag: "postgres:16-alpine".to_string(),
                size_bytes: 252_700_000,
                in_use: true,
                dangling: false,
            },
            ImageSummary {
                id: "sha256:31aa9988cc03".to_string(),
                short_id: "31aa9988cc03".to_string(),
                repo_tag: "redis:7.4-alpine".to_string(),
                size_bytes: 33_300_000,
                in_use: true,
                dangling: false,
            },
            ImageSummary {
                id: "sha256:44bb7766dd04".to_string(),
                short_id: "44bb7766dd04".to_string(),
                repo_tag: "python:3.12-slim".to_string(),
                size_bytes: 158_400_000,
                in_use: true,
                dangling: false,
            },
        ];

        self.tasks = vec![BackgroundTask {
            id: self.alloc_task_id(),
            kind: TaskKind::ImagePull,
            title: "Pull postgres:17-alpine".to_string(),
            status: TaskStatus::Completed,
            progress_percent: Some(100),
            layers: vec![LayerProgress {
                layer_id: "a3ed95caeb02".to_string(),
                status: "Pull complete".to_string(),
                current: 64_000_000,
                total: 64_000_000,
            }],
            last_output: "Status: Image is up to date for postgres:17-alpine".to_string(),
        }];

        self.reclaimable_bytes = 1_450_000_000;
        self.status_message = "READY (demo snapshot — waiting for Docker daemon)".to_string();
        self.status_is_error = false;
        self
    }

    /// Returns the currently active PTY session (either open in `Modal::PtyBash`
    /// or tracked as `active_pty_container`).
    pub fn active_pty(&self) -> Option<&PtySessionState> {
        let id = match &self.modal {
            Modal::PtyBash { container_id } => Some(container_id.as_str()),
            _ => self.active_pty_container.as_deref(),
        }?;
        self.pty_sessions.get(id)
    }

    /// Mutable accessor for the active PTY session.
    pub fn active_pty_mut(&mut self) -> Option<&mut PtySessionState> {
        let id = match &self.modal {
            Modal::PtyBash { container_id } => Some(container_id.clone()),
            _ => self.active_pty_container.clone(),
        }?;
        self.pty_sessions.get_mut(&id)
    }

    /// Number of live (non-exited) PTY sessions.
    pub fn active_pty_count(&self) -> usize {
        self.pty_sessions
            .values()
            .filter(|s| s.exited.is_none())
            .count()
    }

    pub(crate) fn running_compose_count(&self) -> usize {
        self.tasks
            .iter()
            .filter(|task| task.kind == TaskKind::Compose && task.status == TaskStatus::Running)
            .count()
    }

    /// Returns whether `container_id` has an active background/foreground PTY session.
    pub fn has_pty_for(&self, container_id: &str) -> bool {
        self.pty_sessions
            .get(container_id)
            .is_some_and(|s| s.exited.is_none())
    }

    /// Returns the currently selected container summary, if any.
    pub fn selected_container(&self) -> Option<&ContainerSummary> {
        let id = self.selected_container_id.as_deref()?;
        self.containers.iter().find(|c| c.id == id)
    }

    /// Returns the currently selected image summary in Card 4.
    pub fn selected_image(&self) -> Option<&ImageSummary> {
        self.images.get(self.image_selected)
    }

    /// Returns the currently selected background task in Card 6.
    pub fn selected_task(&self) -> Option<&BackgroundTask> {
        self.tasks.get(self.task_selected)
    }

    /// Returns the most up-to-date terminal area for layout & minimum-size guards.
    pub fn current_terminal_area(&self) -> Rect {
        if self.geometry_valid {
            self.geometry
                .map(|g| g.terminal_area)
                .unwrap_or(self.terminal_size)
        } else {
            self.terminal_size
        }
    }

    /// Returns true if the terminal is below the absolute minimum main screen guard (`40x10`).
    pub fn is_screen_too_small(&self) -> bool {
        if self.geometry_valid
            && let Some(g) = self.geometry
        {
            return g.mode == LayoutMode::TooSmall;
        }
        let area = self.current_terminal_area();
        area.width < 40 || area.height < 10
    }

    /// Updates pending escape sequence hint from the streaming input decoder.
    pub fn set_pending_escape(&mut self, pending: bool) {
        self.pending_escape_hint = pending;
        if pending {
            self.status_message =
                "Incomplete escape sequence detected — press Ctrl+G to recover".to_string();
            self.status_is_error = false;
        }
    }

    /// Reconciles an asynchronous event arriving from the Docker/Compose/PTY backend worker.
    ///
    /// Enforces `generation == self.selection_gen` for per-container telemetry
    /// (`ContainerInspectLoaded`, `ContainerStatsSample`, `ContainerLogLine`) so stale
    /// in-flight stream data from a previously selected container is discarded in O(1).
    pub fn apply_backend_event(&mut self, evt: BackendEvent) {
        match evt {
            BackendEvent::DaemonConnected { host, version } => {
                let reconnecting = !self.daemon_connected;
                self.host_display = sanitize_untrusted_text(&host);
                self.daemon_version = Some(sanitize_untrusted_text(&version));
                self.daemon_connected = true;
                self.status_message = format!(
                    "Connected to Docker {} ({})",
                    self.daemon_version.as_deref().unwrap_or("engine"),
                    self.host_display
                );
                self.status_is_error = false;
                if reconnecting && self.selected_container_id.is_some() {
                    self.select_container(self.selected_container_id.clone());
                }
            }
            BackendEvent::DaemonError { host, message } => {
                if !host.is_empty() {
                    self.host_display = sanitize_untrusted_text(&host);
                }
                if self.daemon_connected {
                    // Invalidate queued telemetry while retaining the user's selected target.
                    self.select_container(self.selected_container_id.clone());
                }
                self.daemon_connected = false;
                self.resources.refreshing = false;
                self.status_message = sanitize_untrusted_text(&message);
                self.status_is_error = true;
            }
            BackendEvent::ContainerStateChanged { container_id } => {
                if self.daemon_connected
                    && self.selected_container_id.as_deref() == Some(container_id.as_str())
                {
                    self.select_container(Some(container_id));
                }
            }
            BackendEvent::SnapshotUpdated {
                containers,
                images,
                reclaimable_bytes,
                disk_usage,
            } => {
                // Auto-expand any newly seen compose projects on first snapshot.
                let was_empty = self.containers.is_empty();
                for c in &containers {
                    if was_empty && let Some(project) = &c.compose_project {
                        self.expanded_projects.insert(project.clone());
                    }
                }
                self.containers = containers;
                self.images = images;
                self.reclaimable_bytes = reclaimable_bytes;
                self.disk_usage = disk_usage;

                if self.image_selected >= self.images.len() {
                    self.image_selected = self.images.len().saturating_sub(1);
                }
                self.ensure_image_selection_visible();

                self.rebuild_explorer_items();
                self.reconcile_selected_container_after_snapshot();
                self.geometry_valid = false;
            }
            BackendEvent::ResourceInventoryUpdated(snapshot) => {
                self.resources.update(snapshot);
                let height = self.resource_viewport_rows();
                self.resources.ensure_visible(height);
                self.reconcile_resource_detail();
                self.resource_scroll_drag = None;
                self.geometry_valid = false;
            }
            BackendEvent::ContainerInspectLoaded { generation, detail } => {
                if generation != self.selection_gen {
                    return;
                }
                self.inspect = *detail;
                self.env_scroll = 0;
                self.env_selected = 0;
                self.inspect_scroll = 0;
                self.networks_scroll = 0;
            }
            BackendEvent::ContainerStatsSample { generation, sample } => {
                if generation != self.selection_gen {
                    return;
                }
                self.record_stats_sample(sample);
            }
            BackendEvent::ContainerLogLine {
                generation,
                timestamp,
                line,
                is_stderr,
            } => {
                if generation != self.selection_gen {
                    return;
                }
                self.logs.push_raw_line(timestamp, &line, is_stderr);
            }
            BackendEvent::TaskUpdated(task) => {
                if let Some(existing) = self.tasks.iter_mut().find(|t| t.id == task.id) {
                    // A late progress update must not revive a finished task.
                    if existing.status == TaskStatus::Running || task.status != TaskStatus::Running
                    {
                        *existing = task;
                    }
                } else {
                    self.tasks.insert(0, task);
                    self.task_selected = 0;
                    self.task_scroll = 0;
                }
                if self.task_selected >= self.tasks.len() {
                    self.task_selected = self.tasks.len().saturating_sub(1);
                }
            }
            BackendEvent::StatusNotice { message, is_error } => {
                self.status_message = sanitize_untrusted_text(&message);
                self.status_is_error = is_error;
            }
            BackendEvent::PtyOpened {
                container_id,
                container_name,
                shell,
                rows,
                cols,
            } => {
                let safe_name = sanitize_untrusted_text(&container_name);
                let safe_shell = sanitize_untrusted_text(&shell);
                if let Some(existing) = self.pty_sessions.get_mut(&container_id) {
                    if existing.exited.is_some() {
                        return;
                    }
                    existing.container_name = safe_name.clone();
                    existing.shell = safe_shell.clone();
                    existing.resize(rows, cols);
                } else {
                    self.pty_sessions.insert(
                        container_id.clone(),
                        PtySessionState::new(
                            container_id.clone(),
                            safe_name.clone(),
                            safe_shell.clone(),
                            rows,
                            cols,
                        ),
                    );
                }
                self.status_message = format!("PTY connected: {safe_name} ({safe_shell})");
                self.status_is_error = false;
                self.geometry_valid = false;
            }
            BackendEvent::PtyOutput {
                container_id,
                bytes,
            } => {
                if let Some(session) = self.pty_sessions.get_mut(&container_id) {
                    session.process_bytes(&bytes);
                }
            }
            BackendEvent::PtyExited {
                container_id,
                reason,
            } => {
                let safe_reason = sanitize_untrusted_text(&reason);
                let name = self
                    .pty_sessions
                    .get(&container_id)
                    .map(|s| s.container_name.clone())
                    .unwrap_or_else(|| container_id.clone());
                if let Some(session) = self.pty_sessions.get_mut(&container_id) {
                    session.exited = Some(safe_reason.clone());
                    session.minimized = false;
                }
                if matches!(&self.modal, Modal::PtyBash { container_id: active } if active == &container_id)
                {
                    self.modal = Modal::None;
                    self.geometry_valid = false;
                }
                if self.active_pty_container.as_deref() == Some(container_id.as_str()) {
                    self.active_pty_container = self
                        .pty_sessions
                        .iter()
                        .find(|(_, s)| s.exited.is_none())
                        .map(|(k, _)| k.clone());
                }
                self.status_message = format!("PTY session closed ({name}: {safe_reason})");
                self.status_is_error = false;
            }
        }
    }

    /// Handles a keyboard event according to active modal / filter / Bento pane state.
    pub fn handle_key(&mut self, key: KeyEvent) {
        if key.kind == KeyEventKind::Release {
            return;
        }

        // Dispatch by active modal first so modal input isolation is airtight.
        match self.modal.clone() {
            Modal::Help => {
                self.handle_help_key(key);
                return;
            }
            Modal::PtyBash { container_id } => {
                self.handle_pty_key(&container_id, key);
                return;
            }
            Modal::ConfirmDestructive(_) => {
                self.handle_confirm_key(key);
                return;
            }
            Modal::Appearance(_) => {
                self.handle_appearance_key(key);
                return;
            }
            Modal::PullImage => {
                self.handle_pull_modal_key(key);
                return;
            }
            Modal::PruneMenu { .. } => {
                self.handle_prune_menu_key(key);
                return;
            }
            Modal::ComposeMenu { .. } => {
                self.handle_compose_menu_key(key);
                return;
            }
            Modal::ResourceDetail { .. } => {
                self.handle_resource_detail_key(key);
                return;
            }
            Modal::None => {}
        }

        // Modal entry points do not depend on the dashboard viewport.
        if !self.filter_editing && !self.explorer_filter_editing {
            if key.code == KeyCode::F(1)
                || (key.code == KeyCode::Char('?')
                    && !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT))
            {
                self.open_help(None);
                return;
            }
            if key.modifiers.contains(KeyModifiers::ALT)
                && matches!(key.code, KeyCode::Char('p') | KeyCode::Char('P'))
            {
                self.modal = Modal::Appearance(AppearanceDraft::from_options(self.options));
                self.geometry_valid = false;
                return;
            }
            if key.code == KeyCode::Char('p')
                && !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT)
            {
                self.modal = Modal::PullImage;
                self.geometry_valid = false;
                return;
            }
        }

        // Guard extreme small screens: only allow quit or Esc.
        if self.is_screen_too_small() {
            if is_ctrl_char(key, 'q') {
                self.request_quit();
            } else if key.code == KeyCode::Esc {
                self.filter_editing = false;
                self.zoomed_pane = None;
            }
            return;
        }

        // Inline Explorer quick-filter editing mode.
        if self.explorer_filter_editing {
            self.handle_explorer_filter_key(key);
            return;
        }

        // Inline log filter editing mode.
        if self.filter_editing {
            self.handle_filter_key(key);
            return;
        }

        // Global shortcuts (DESIGN.md Section 7.1)
        if is_ctrl_char(key, 'q') || (key.code == KeyCode::Char('q') && key.modifiers.is_empty()) {
            self.request_quit();
            return;
        }
        if key.code == KeyCode::F(5) {
            self.request_refresh();
            return;
        }

        // Resize Bento split dividers via Alt+Shift+Arrows.
        if key.modifiers.contains(KeyModifiers::ALT) && key.modifiers.contains(KeyModifiers::SHIFT)
        {
            match key.code {
                KeyCode::Left => {
                    self.ratios.left_col_width = self
                        .ratios
                        .left_col_width
                        .saturating_sub(2)
                        .max(MIN_LEFT_COL_WIDTH);
                    self.geometry_valid = false;
                    return;
                }
                KeyCode::Right => {
                    self.ratios.left_col_width = self
                        .ratios
                        .left_col_width
                        .saturating_add(2)
                        .min(MAX_LEFT_COL_WIDTH);
                    self.geometry_valid = false;
                    return;
                }
                KeyCode::Up => {
                    self.ratios.bottom_row_height = self
                        .ratios
                        .bottom_row_height
                        .saturating_add(1)
                        .min(MAX_BOTTOM_ROW_HEIGHT);
                    self.geometry_valid = false;
                    return;
                }
                KeyCode::Down => {
                    self.ratios.bottom_row_height = self
                        .ratios
                        .bottom_row_height
                        .saturating_sub(1)
                        .max(MIN_BOTTOM_ROW_HEIGHT);
                    self.geometry_valid = false;
                    return;
                }
                _ => {}
            }
        }

        // Pane cycling: F10 / Tab and Shift+F10 / Shift+Tab (BackTab)
        if (key.code == KeyCode::F(10) && key.modifiers.contains(KeyModifiers::SHIFT))
            || key.code == KeyCode::BackTab
        {
            self.focused_pane = self.focused_pane.prev();
            if self.zoomed_pane.is_some() {
                self.zoomed_pane = Some(self.focused_pane);
            }
            self.geometry_valid = false;
            return;
        }
        if key.code == KeyCode::F(10) || key.code == KeyCode::Tab {
            self.focused_pane = self.focused_pane.next();
            if self.zoomed_pane.is_some() {
                self.zoomed_pane = Some(self.focused_pane);
            }
            self.geometry_valid = false;
            return;
        }

        // Esc restores zoom or clears active log filter.
        if key.code == KeyCode::Esc {
            if self.zoomed_pane.is_some() {
                self.zoomed_pane = None;
                self.geometry_valid = false;
                self.status_message = "Restored Bento 6-card layout".to_string();
                self.status_is_error = false;
            } else if !self.logs.filter_query.is_empty() {
                self.filter_field.clear();
                self.logs.set_filter("");
                self.status_message = "Log filter cleared".to_string();
                self.status_is_error = false;
            }
            return;
        }

        // Ctrl+F jumps to Logs & Inspector filter field.
        if is_ctrl_char(key, 'f') {
            self.begin_log_filter();
            return;
        }

        // Plain (non-Ctrl, non-Alt) dashboard shortcuts: 1..6, z, P, b.
        if !key.modifiers.contains(KeyModifiers::CONTROL)
            && !key.modifiers.contains(KeyModifiers::ALT)
        {
            match key.code {
                KeyCode::Char(c @ '1'..='6') => {
                    let n = (c as u8) - b'0';
                    if let Some(pane) = PaneId::from_number(n) {
                        self.focused_pane = pane;
                        if self.zoomed_pane.is_some() {
                            self.zoomed_pane = Some(pane);
                        }
                        self.geometry_valid = false;
                    }
                    return;
                }
                KeyCode::Char('z') => {
                    if self.zoomed_pane.is_some() {
                        self.zoomed_pane = None;
                        self.status_message = "Restored Bento 6-card layout".to_string();
                    } else {
                        self.zoomed_pane = Some(self.focused_pane);
                        self.status_message = format!(
                            "Zoomed {} (press z or Esc to restore)",
                            self.focused_pane.title()
                        );
                    }
                    self.status_is_error = false;
                    self.geometry_valid = false;
                    return;
                }
                KeyCode::Char('P') => {
                    self.open_prune_menu();
                    return;
                }
                KeyCode::Char('b') => {
                    self.open_or_resume_pty();
                    return;
                }
                _ => {}
            }
        }

        // Pane-specific shortcuts.
        match self.focused_pane {
            PaneId::Explorer => self.handle_explorer_key(key),
            PaneId::LiveStats => {}
            PaneId::LogsInspector => self.handle_logs_inspector_key(key),
            PaneId::Images => self.handle_images_key(key),
            PaneId::NetworksMounts => self.handle_networks_key(key),
            PaneId::TasksPulling => self.handle_tasks_key(key),
        }
    }

    /// Handles bracketed paste text cleanly according to active modal/input state.
    pub fn handle_paste(&mut self, text: &str) {
        match &self.modal {
            Modal::PtyBash { container_id } => {
                if let Some(session) = self.pty_sessions.get_mut(container_id) {
                    session.reset_scrollback();
                }
                self.send_cmd(BackendCommand::PtyInput {
                    container_id: container_id.clone(),
                    data: text.as_bytes().to_vec(),
                });
            }
            Modal::PullImage => {
                let cleaned = text.replace(['\r', '\n'], "");
                self.pull_field.insert_str(&cleaned);
            }
            Modal::None if self.filter_editing => {
                let cleaned = text.replace(['\r', '\n'], "");
                self.filter_field.insert_str(&cleaned);
                self.logs.set_filter(self.filter_field.text());
            }
            _ => {}
        }
    }

    /// Handles mouse clicks, scroll wheel (without stealing focus), and divider drag.
    pub fn handle_mouse(&mut self, mouse: MouseEvent) {
        let col = mouse.column;
        let row = mouse.row;

        // Scroll wheel inside active modals.
        match &self.modal {
            Modal::Help => {
                match mouse.kind {
                    MouseEventKind::ScrollUp => {
                        self.help_scroll = self.help_scroll.saturating_sub(3);
                    }
                    MouseEventKind::ScrollDown => {
                        self.help_scroll = self.help_scroll.saturating_add(3);
                    }
                    _ => {}
                }
                return;
            }
            Modal::PtyBash { container_id } => {
                let cid = container_id.clone();
                match mouse.kind {
                    MouseEventKind::ScrollUp => {
                        if let Some(session) = self.pty_sessions.get_mut(&cid) {
                            session.scroll_up(3);
                        }
                    }
                    MouseEventKind::ScrollDown => {
                        if let Some(session) = self.pty_sessions.get_mut(&cid) {
                            session.scroll_down(3);
                        }
                    }
                    _ => {}
                }
                return;
            }
            Modal::ConfirmDestructive(dialog) => {
                if !self.geometry_valid
                    || !matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left))
                {
                    return;
                }
                let Some((cancel, confirm)) = confirm_button_rects(
                    self.current_terminal_area(),
                    ConfirmDialog::CANCEL_LABEL.len() as u16,
                    dialog.confirm_label().len() as u16,
                ) else {
                    return;
                };
                if cancel.contains((col, row).into()) {
                    self.cancel_confirmation();
                } else if confirm.contains((col, row).into())
                    && let Modal::ConfirmDestructive(dialog) =
                        std::mem::replace(&mut self.modal, Modal::None)
                {
                    self.geometry_valid = false;
                    self.execute_confirmed_action(dialog);
                }
                return;
            }
            Modal::PullImage => {
                self.handle_pull_modal_mouse(mouse);
                return;
            }
            Modal::ComposeMenu { .. } => {
                self.handle_compose_menu_mouse(mouse);
                return;
            }
            Modal::Appearance(_) => {
                self.handle_appearance_mouse(mouse);
                return;
            }
            Modal::PruneMenu { .. } => {
                self.handle_prune_menu_mouse(mouse);
                return;
            }
            Modal::ResourceDetail { .. } => {
                self.handle_resource_detail_mouse(mouse);
                return;
            }
            Modal::None => {}
        }

        // Release active divider drag even if geometry invalidated mid-drag.
        if matches!(mouse.kind, MouseEventKind::Up(MouseButton::Left)) {
            self.dragging_divider = false;
            self.dragging_horizontal_divider = false;
            self.resource_scroll_drag = None;
            self.rail_drag = None;
            return;
        }

        // Handle ongoing divider drag smoothly.
        if matches!(mouse.kind, MouseEventKind::Drag(MouseButton::Left)) {
            if self.dragging_divider {
                let new_w = col.clamp(MIN_LEFT_COL_WIDTH, MAX_LEFT_COL_WIDTH);
                if new_w != self.ratios.left_col_width {
                    self.ratios.left_col_width = new_w;
                    self.geometry_valid = false;
                }
                return;
            }
            if self.dragging_horizontal_divider {
                let body_bottom = self
                    .geometry
                    .map(|g| g.body.y.saturating_add(g.body.height))
                    .unwrap_or(self.terminal_size.height.saturating_sub(4));
                let desired = body_bottom
                    .saturating_sub(row)
                    .clamp(MIN_BOTTOM_ROW_HEIGHT, MAX_BOTTOM_ROW_HEIGHT);
                if desired != self.ratios.bottom_row_height {
                    self.ratios.bottom_row_height = desired;
                    self.geometry_valid = false;
                }
                return;
            }
        }

        // Reject hit-testing against stale geometry (ARCHITECTURE.md Section 7).
        if !self.geometry_valid {
            return;
        }
        let Some(geom) = self.geometry else {
            return;
        };
        if self.handle_helper_click(mouse) {
            return;
        }
        if self.handle_resource_scrollbar_mouse(mouse, geom) {
            return;
        }
        if self.handle_scroll_rail_mouse(mouse) {
            return;
        }

        // Scroll wheel scrolls the pane UNDER the cursor without stealing keyboard focus!
        match mouse.kind {
            MouseEventKind::ScrollUp => {
                if let Some(pane) = geom.pane_at(col, row) {
                    self.scroll_pane(pane, -3);
                }
                return;
            }
            MouseEventKind::ScrollDown => {
                if let Some(pane) = geom.pane_at(col, row) {
                    self.scroll_pane(pane, 3);
                }
                return;
            }
            MouseEventKind::ScrollLeft => {
                if geom.pane_at(col, row) == Some(PaneId::LogsInspector) {
                    self.logs.horizontal_scroll = self.logs.horizontal_scroll.saturating_sub(4);
                }
                return;
            }
            MouseEventKind::ScrollRight => {
                if geom.pane_at(col, row) == Some(PaneId::LogsInspector) {
                    self.logs.horizontal_scroll = self.logs.horizontal_scroll.saturating_add(4);
                }
                return;
            }
            _ => {}
        }

        if !matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
            return;
        }

        // Check vertical divider `⋮` drag start.
        if let Some(div) = geom.vertical_divider
            && col >= div.x
            && col < div.x.saturating_add(div.width)
            && row >= div.y
            && row < div.y.saturating_add(div.height)
        {
            self.dragging_divider = true;
            return;
        }

        // Check horizontal bottom row border drag start.
        if let Some(hy) = geom.horizontal_bottom_border_y
            && row == hy
            && col >= geom.body.x
            && col < geom.body.x.saturating_add(geom.body.width)
        {
            self.dragging_horizontal_divider = true;
            return;
        }

        // Click on a Bento pane: focus it and handle inner row / tab hits.
        let Some(pane) = geom.pane_at(col, row) else {
            return;
        };
        let Some(pane_rect) = geom.pane_rect(pane) else {
            return;
        };
        if row == pane_rect.y
            && pane == PaneId::Explorer
            && self
                .hits
                .explorer_filter
                .is_some_and(|rect| rect.contains((col, row).into()))
        {
            self.begin_explorer_filter();
            return;
        }
        // The card header (top border row) is the zoom affordance: clicking it
        // focuses the card and toggles zoom, mirroring the `z` shortcut.
        if row == pane_rect.y {
            self.focused_pane = pane;
            self.handle_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE));
            return;
        }
        self.focused_pane = pane;
        self.filter_editing = false;
        self.explorer_filter_editing = false;

        let content_rect = inner(pane_rect);
        if col < content_rect.x
            || col >= content_rect.x.saturating_add(content_rect.width)
            || row < content_rect.y
            || row >= content_rect.y.saturating_add(content_rect.height)
        {
            return;
        }
        let rel_row = (row - content_rect.y) as usize;

        match pane {
            PaneId::Explorer => {
                let idx = self.explorer_scroll.saturating_add(rel_row);
                if idx < self.explorer_items.len() {
                    self.explorer_selected = idx;
                    match self.explorer_items[idx].clone() {
                        ExplorerItem::ComposeHeader { project, .. } => {
                            if !self.expanded_projects.remove(&project) {
                                self.expanded_projects.insert(project);
                            }
                            self.rebuild_explorer_items();
                            self.geometry_valid = false;
                        }
                        ExplorerItem::StandaloneHeader { .. } => {
                            self.standalone_expanded = !self.standalone_expanded;
                            self.rebuild_explorer_items();
                            self.geometry_valid = false;
                        }
                        ExplorerItem::Container(index) => {
                            self.select_container(Some(self.containers[index].id.clone()));
                        }
                    }
                }
            }
            PaneId::LogsInspector => {
                let pos = (col, row).into();
                if self.hits.filter.is_some_and(|rect| rect.contains(pos)) {
                    self.begin_log_filter();
                    return;
                }
                // Tab bar targets are recorded by the renderer, so icons and
                // counters cannot shift the clickable regions out of alignment.
                if let Some(tab) = self
                    .hits
                    .tabs
                    .iter()
                    .rev()
                    .find(|(rect, _)| rect.contains(pos))
                    .map(|(_, tab)| *tab)
                {
                    self.inspector_tab = tab;
                    self.geometry_valid = false;
                    return;
                }
                if self.inspector_tab == InspectorTab::Logs {
                    self.select_log_row(row);
                }
                if self.inspector_tab == InspectorTab::Env {
                    let body_y = content_rect.y
                        + 1
                        + u16::from(self.filter_editing && content_rect.height >= 3);
                    if row >= body_y {
                        let total = self.filtered_env_entries().len();
                        let idx = self.env_scroll.saturating_add(usize::from(row - body_y));
                        if idx < total {
                            self.env_selected = idx;
                        }
                    }
                }
            }
            PaneId::Images => {
                let idx = self.image_scroll.saturating_add(rel_row);
                if idx < self.images.len() {
                    self.image_selected = idx;
                }
            }
            PaneId::TasksPulling => {
                let idx = self.task_scroll.saturating_add(rel_row);
                if idx < self.tasks.len() {
                    self.task_selected = idx;
                }
            }
            PaneId::NetworksMounts => self.handle_resource_card_click(mouse, pane_rect),
            PaneId::LiveStats => {}
        }
    }

    fn logs_window(&self) -> (usize, usize, usize) {
        if let Some(info) = self
            .hits
            .rails
            .iter()
            .find(|info| info.target == ScrollTarget::Logs)
        {
            (info.offset, info.view, info.total)
        } else {
            let view = self.pane_viewport_rows(PaneId::LogsInspector).max(1);
            (self.logs.scroll_top, view, self.logs.visible_lines().len())
        }
    }

    fn move_log_selection(&mut self, delta: isize) {
        let lines = self.logs.visible_lines();
        if lines.is_empty() {
            self.log_selected = None;
            return;
        }
        let (start, view, _) = self.logs_window();
        let current = self
            .log_selected
            .and_then(|seq| lines.iter().position(|line| line.seq == seq));
        let next = match current {
            Some(position) => {
                (position as isize + delta).clamp(0, lines.len() as isize - 1) as usize
            }
            None if delta > 0 => start.min(lines.len() - 1),
            None => start
                .saturating_add(view)
                .saturating_sub(1)
                .min(lines.len() - 1),
        };
        self.log_selected = Some(lines[next].seq);
        self.logs.follow_tail = false;
        if next < start {
            self.logs.scroll_top = next;
        } else if next >= start.saturating_add(view) {
            self.logs.scroll_top = next + 1 - view;
        } else {
            // Keep the viewport where it was when leaving follow mode.
            self.logs.scroll_top = start;
        }
    }

    fn select_log_row(&mut self, row: u16) {
        let Some(info) = self
            .hits
            .rails
            .iter()
            .find(|info| info.target == ScrollTarget::Logs)
            .copied()
        else {
            return;
        };
        if row < info.rail.y {
            return;
        }
        let index = info.offset.saturating_add(usize::from(row - info.rail.y));
        if let Some(line) = self.logs.visible_lines().get(index) {
            self.log_selected = Some(line.seq);
        }
    }

    fn copy_selected_log(&mut self) {
        let Some(seq) = self.log_selected else {
            self.status_message = "Select a log line first (click or Shift+Up/Down)".to_string();
            self.status_is_error = false;
            return;
        };
        let Some(line) = self.logs.line_by_seq(seq) else {
            self.log_selected = None;
            self.status_message = "Selected log line is no longer buffered".to_string();
            self.status_is_error = true;
            return;
        };
        let text = line.raw_sanitized.clone();
        self.clipboard_request = Some(text);
        self.status_message = format!("Copied log line #{seq} to clipboard (OSC 52)");
        self.status_is_error = false;
    }

    fn begin_explorer_filter(&mut self) {
        self.focused_pane = PaneId::Explorer;
        self.explorer_filter_editing = true;
        self.geometry_valid = false;
    }

    fn jump_to_first_explorer_match(&mut self) {
        if self.explorer_filter.text().trim().is_empty() {
            return;
        }
        if let Some(index) = self
            .explorer_items
            .iter()
            .position(|item| matches!(item, ExplorerItem::Container(_)))
        {
            self.explorer_selected = index;
            self.geometry_valid = false;
            self.ensure_explorer_selection_visible();
            self.sync_selection_from_explorer();
        }
    }

    fn handle_explorer_filter_key(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Esc {
            self.explorer_filter_editing = false;
            self.explorer_filter.clear();
            self.rebuild_explorer_items();
            self.geometry_valid = false;
            return;
        }
        if key.code == KeyCode::Enter {
            self.explorer_filter_editing = false;
            self.jump_to_first_explorer_match();
            return;
        }
        if key.code == KeyCode::F(1) {
            self.open_help(None);
            return;
        }
        if handle_field_key(&mut self.explorer_filter, key) {
            self.rebuild_explorer_items();
            self.jump_to_first_explorer_match();
        }
    }

    /// Opens the live log filter editor. Ctrl+F, `/`, the helper chip, and the
    /// rendered `Filter` affordance all share this path.
    fn begin_log_filter(&mut self) {
        self.focused_pane = PaneId::LogsInspector;
        self.filter_editing = true;
        self.geometry_valid = false;
    }

    /// Executes the shortcut whose chip was clicked in the helper bar.
    fn handle_helper_click(&mut self, mouse: MouseEvent) -> bool {
        if !matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
            return false;
        }
        let pos = (mouse.column, mouse.row).into();
        let Some(action) = self
            .hits
            .helper
            .iter()
            .rev()
            .find(|(rect, _)| rect.contains(pos))
            .map(|(_, action)| *action)
        else {
            return false;
        };
        self.handle_key(action);
        true
    }

    /// Drags or pages the scrollbar rail recorded by the renderer for a card list.
    fn handle_scroll_rail_mouse(&mut self, mouse: MouseEvent) -> bool {
        match mouse.kind {
            MouseEventKind::Drag(MouseButton::Left) => {
                let Some((target, grab_offset)) = self.rail_drag else {
                    return false;
                };
                let Some(info) = self
                    .hits
                    .rails
                    .iter()
                    .find(|info| info.target == target)
                    .copied()
                else {
                    self.rail_drag = None;
                    return true;
                };
                let Some(metrics) = scrollbar::compute_metrics(
                    info.rail.height,
                    info.total,
                    info.view,
                    info.offset,
                ) else {
                    return true;
                };
                let pointer = i32::from(mouse.row) - i32::from(info.rail.y);
                let offset = scrollbar::offset_from_drag(metrics, pointer, grab_offset);
                self.set_scroll_offset(target, offset);
                true
            }
            MouseEventKind::Down(MouseButton::Left) => {
                let pos = (mouse.column, mouse.row).into();
                let Some(info) = self
                    .hits
                    .rails
                    .iter()
                    .rev()
                    .find(|info| info.rail.contains(pos))
                    .copied()
                else {
                    return false;
                };
                let Some(metrics) = scrollbar::compute_metrics(
                    info.rail.height,
                    info.total,
                    info.view,
                    info.offset,
                ) else {
                    return true;
                };
                match scrollbar::hit_test(metrics, mouse.row.saturating_sub(info.rail.y)) {
                    ScrollbarHit::OnThumb { grab_offset } => {
                        self.rail_drag = Some((info.target, grab_offset));
                    }
                    ScrollbarHit::BeforeThumb => {
                        self.set_scroll_offset(info.target, info.offset.saturating_sub(info.view))
                    }
                    ScrollbarHit::AfterThumb => self.set_scroll_offset(
                        info.target,
                        info.offset
                            .saturating_add(info.view)
                            .min(metrics.max_offset),
                    ),
                }
                true
            }
            _ => false,
        }
    }

    fn set_scroll_offset(&mut self, target: ScrollTarget, offset: usize) {
        match target {
            ScrollTarget::Explorer => self.explorer_scroll = offset,
            ScrollTarget::Logs => {
                self.logs.follow_tail = false;
                self.logs.scroll_top = offset;
            }
            ScrollTarget::Env => self.env_scroll = offset,
            ScrollTarget::Inspect => self.inspect_scroll = offset,
            ScrollTarget::Images => self.image_scroll = offset,
            ScrollTarget::Tasks => self.task_scroll = offset,
            ScrollTarget::ContextList => self.networks_scroll = offset,
        }
    }

    /// Returns the Env rows matching the shared log filter, in display order.
    ///
    /// Rendering, click targeting, and clipboard copy share this selection so the
    /// highlighted row is exactly the one `y` copies.
    pub fn filtered_env_entries(&self) -> Vec<&EnvVarEntry> {
        let query = self.logs.filter_query.to_ascii_lowercase();
        self.inspect
            .env_vars
            .iter()
            .filter(|entry| {
                query.is_empty()
                    || entry.key.to_ascii_lowercase().contains(&query)
                    || (!entry.is_sensitive || !self.env_masked)
                        && entry.value.to_ascii_lowercase().contains(&query)
            })
            .collect()
    }

    /// Structured Inspect/Mounts lines (already sanitized) for the active container.
    ///
    /// The renderer, scroll math, and End/Home navigation all read this list so the
    /// displayed rows and the scroll bounds cannot drift apart.
    pub fn inspect_lines(&self) -> Vec<String> {
        let detail = &self.inspect;
        if detail.container_id.is_empty() {
            return Vec::new();
        }
        let mut lines = vec![
            format!("Container  : {}", detail.container_id),
            format!("Image      : {}", detail.image_id),
            format!("Command    : {}", detail.command),
            format!("WorkingDir : {}", detail.working_dir),
            format!("User       : {}", detail.user),
            format!("Restart    : {}", detail.restart_policy),
            format!(
                "Privileged : {}",
                if detail.privileged { "yes" } else { "no" }
            ),
            format!(
                "CapAdd     : {}",
                if detail.added_capabilities.is_empty() {
                    "none".to_string()
                } else {
                    detail.added_capabilities.join(",")
                }
            ),
            format!("HealthCmd  : {}", detail.healthcheck),
            format!("Health     : {}", detail.health_status),
        ];
        if !detail.ports.is_empty() {
            lines.push("Ports:".to_string());
            for port in &detail.ports {
                lines.push(format!("  {port}"));
            }
        }
        if !detail.networks.is_empty() {
            lines.push("Networks:".to_string());
            for net in &detail.networks {
                let mut text = net.network_name.clone();
                if !net.ipv4.is_empty() {
                    text.push_str(&format!(" ipv4={}", net.ipv4));
                }
                if !net.ipv6.is_empty() {
                    text.push_str(&format!(" ipv6={}", net.ipv6));
                }
                if !net.dns_names.is_empty() {
                    text.push_str(&format!(" dns={}", net.dns_names.join(",")));
                }
                lines.push(format!("  {text}"));
            }
        }
        if !detail.mounts.is_empty() {
            lines.push("Mounts:".to_string());
            for mount in &detail.mounts {
                lines.push(format!(
                    "  [{}] {} -> {} ({})",
                    mount.kind,
                    mount.source,
                    mount.destination,
                    if mount.rw { "rw" } else { "ro" }
                ));
            }
        }
        let query = self.logs.filter_query.to_ascii_lowercase();
        if !query.is_empty() {
            lines.retain(|line| line.to_ascii_lowercase().contains(&query));
        }
        lines
            .into_iter()
            .map(|line| sanitize_untrusted_text(&line))
            .collect()
    }

    /// Queues the clipboard payload; the TUI loop emits it as OSC 52 after the frame.
    pub fn take_clipboard_request(&mut self) -> Option<String> {
        self.clipboard_request.take()
    }

    fn copy_selected_env(&mut self) {
        let copied = {
            let entries = self.filtered_env_entries();
            let index = self.env_selected.min(entries.len().saturating_sub(1));
            entries.get(index).map(|entry| {
                (
                    sanitize_untrusted_text(&entry.key),
                    format!("{}={}", entry.key, entry.value),
                )
            })
        };
        match copied {
            Some((key, text)) => {
                self.clipboard_request = Some(text);
                self.status_message = format!("Copied Env {key} to clipboard (OSC 52)");
                self.status_is_error = false;
            }
            None => {
                self.status_message = "No Env entry selected to copy".to_string();
                self.status_is_error = true;
            }
        }
    }

    fn move_env_selection(&mut self, delta: isize) {
        let total = self.filtered_env_entries().len();
        if total == 0 {
            self.env_selected = 0;
            return;
        }
        let last = total - 1;
        let next = (self.env_selected.min(last) as isize + delta).clamp(0, last as isize) as usize;
        self.env_selected = next;
        let view = self.pane_viewport_rows(PaneId::LogsInspector).max(1);
        if next < self.env_scroll {
            self.env_scroll = next;
        } else if next >= self.env_scroll + view {
            self.env_scroll = next + 1 - view;
        }
    }

    fn step_inspector(&mut self, delta: isize) {
        match self.inspector_tab {
            InspectorTab::Env => self.move_env_selection(delta),
            _ => self.scroll_pane(PaneId::LogsInspector, delta),
        }
    }

    pub fn handle_resize(&mut self, width: u16, height: u16) {
        self.terminal_size = Rect::new(0, 0, width, height);
        self.geometry_valid = false;
        self.resource_scroll_drag = None;
        self.rail_drag = None;
        self.reconcile_resource_detail();

        if let Modal::PtyBash { container_id } = &self.modal {
            let cid = container_id.clone();
            if let Some(modal_rect) = floating_pty_modal_rect(self.terminal_size) {
                let vp = inner(modal_rect);
                let rows = vp.height.max(1);
                let cols = vp.width.max(1);
                if let Some(session) = self.pty_sessions.get_mut(&cid) {
                    session.resize(rows, cols);
                }
                self.send_cmd(BackendCommand::ResizePty {
                    container_id: cid,
                    rows,
                    cols,
                });
            }
        }
    }

    // -------------------------------------------------------------------------
    // Internal modal & pane handlers
    // -------------------------------------------------------------------------

    fn handle_help_key(&mut self, key: KeyEvent) {
        if is_ctrl_char(key, 'q') {
            self.request_quit();
            return;
        }
        match key.code {
            KeyCode::Esc | KeyCode::F(1) | KeyCode::Char('q') => {
                self.modal = self
                    .help_return
                    .take()
                    .map(|boxed| *boxed)
                    .unwrap_or(Modal::None);
                self.geometry_valid = false;
                self.reconcile_resource_detail();
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.help_scroll = self.help_scroll.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.help_scroll = self.help_scroll.saturating_add(1);
            }
            KeyCode::PageUp => {
                self.help_scroll = self.help_scroll.saturating_sub(10);
            }
            KeyCode::PageDown => {
                self.help_scroll = self.help_scroll.saturating_add(10);
            }
            KeyCode::Home => {
                self.help_scroll = 0;
            }
            _ => {}
        }
    }

    fn handle_pty_key(&mut self, container_id: &str, key: KeyEvent) {
        // Only Ctrl+G (Hide/Minimize), F1 (Help), and Shift+PgUp/PgDn (scrollback)
        // are intercepted by Dockenk; ALL other keys go straight to the container PTY.
        if is_ctrl_char(key, 'g') {
            if let Some(session) = self.pty_sessions.get_mut(container_id) {
                session.minimized = true;
            }
            self.active_pty_container = Some(container_id.to_string());
            self.modal = Modal::None;
            self.geometry_valid = false;
            self.status_message =
                "Floating PTY minimized to background (press [b] to resume)".to_string();
            self.status_is_error = false;
            return;
        }

        if key.code == KeyCode::F(1) {
            self.open_help(Some(Modal::PtyBash {
                container_id: container_id.to_string(),
            }));
            return;
        }

        if key.modifiers.contains(KeyModifiers::SHIFT) {
            match key.code {
                KeyCode::PageUp => {
                    if let Some(session) = self.pty_sessions.get_mut(container_id) {
                        session.scroll_up(5);
                    }
                    return;
                }
                KeyCode::PageDown => {
                    if let Some(session) = self.pty_sessions.get_mut(container_id) {
                        session.scroll_down(5);
                    }
                    return;
                }
                _ => {}
            }
        }

        if let Some(session) = self.pty_sessions.get_mut(container_id) {
            session.reset_scrollback();
        }
        let encoded = encode_key_event(key);
        if !encoded.is_empty() {
            self.send_cmd(BackendCommand::PtyInput {
                container_id: container_id.to_string(),
                data: encoded,
            });
        }
    }

    fn handle_confirm_key(&mut self, key: KeyEvent) {
        let fits = confirm_modal_rect(self.current_terminal_area()).is_some();

        if key.code == KeyCode::Esc {
            self.cancel_confirmation();
            return;
        }
        if key.code == KeyCode::F(1) {
            let current = std::mem::replace(&mut self.modal, Modal::None);
            self.open_help(Some(current));
            return;
        }

        // Security guard: block all confirmation / destructive triggers when terminal < 36x8.
        if !fits {
            self.status_message =
                "Terminal too small for confirmation (min 36x8); resize or press Esc".to_string();
            self.status_is_error = true;
            return;
        }
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return;
        }

        let Modal::ConfirmDestructive(mut dialog) = std::mem::replace(&mut self.modal, Modal::None)
        else {
            return;
        };

        match key.code {
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Left | KeyCode::Right => {
                dialog.focus_confirm = !dialog.focus_confirm;
                self.modal = Modal::ConfirmDestructive(dialog);
            }
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Char('c') | KeyCode::Char('C') => {
                self.cancel_confirmation();
            }
            KeyCode::Char('v') | KeyCode::Char('V') => {
                match &mut dialog.kind {
                    DestructiveKind::RemoveContainer { remove_volumes }
                    | DestructiveKind::ComposeDown { remove_volumes } => {
                        *remove_volumes = !*remove_volumes;
                    }
                    _ => {}
                }
                self.modal = Modal::ConfirmDestructive(dialog);
            }
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                self.geometry_valid = false;
                self.execute_confirmed_action(dialog);
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                self.geometry_valid = false;
                if dialog.focus_confirm {
                    self.execute_confirmed_action(dialog);
                } else {
                    self.cancel_confirmation();
                }
            }
            _ => {
                self.modal = Modal::ConfirmDestructive(dialog);
            }
        }
    }

    fn execute_confirmed_action(&mut self, dialog: ConfirmDialog) {
        match (dialog.target, dialog.kind) {
            (TargetId::Application, DestructiveKind::Quit) => self.perform_quit(),
            (
                TargetId::Container { id, name },
                DestructiveKind::RemoveContainer { remove_volumes },
            ) => {
                self.send_cmd(BackendCommand::ContainerLifecycle {
                    container_id: id,
                    action: LifecycleAction::Remove {
                        force: true,
                        remove_volumes,
                    },
                });
                self.status_message = if remove_volumes {
                    format!("Removing container '{name}' (+ anonymous volumes)...")
                } else {
                    format!("Removing container '{name}'...")
                };
                self.status_is_error = false;
            }
            (TargetId::Container { id, name }, DestructiveKind::KillContainer) => {
                self.send_cmd(BackendCommand::ContainerLifecycle {
                    container_id: id,
                    action: LifecycleAction::Kill,
                });
                self.status_message = format!("Sending SIGKILL to '{name}'...");
                self.status_is_error = false;
            }
            (TargetId::Image { id, repo_tag }, DestructiveKind::RemoveImage) => {
                self.send_cmd(BackendCommand::RemoveImage {
                    image_id: id,
                    force: false,
                });
                self.status_message = format!("Removing image '{repo_tag}'...");
                self.status_is_error = false;
            }
            (
                TargetId::ComposeProject {
                    project,
                    working_dir,
                    config_files,
                },
                DestructiveKind::ComposeDown { remove_volumes },
            ) => {
                self.queue_compose(
                    project,
                    working_dir,
                    config_files,
                    ComposeAction::Down { remove_volumes },
                );
            }
            (TargetId::PruneScope(scope), DestructiveKind::PruneUnused) => {
                self.send_cmd(BackendCommand::Prune {
                    images: scope.images,
                    containers: scope.containers,
                    networks: scope.networks,
                });
                self.status_message = "Pruning unused Docker resources...".to_string();
                self.status_is_error = false;
            }
            (TargetId::TaskCancel { task_id, title }, DestructiveKind::CancelTask) => {
                self.send_cmd(BackendCommand::CancelTask { task_id });
                self.status_message = format!("Cancelling task '{title}'...");
                self.status_is_error = false;
            }
            _ => {
                self.status_message = "Unsupported confirmation target".to_string();
                self.status_is_error = true;
            }
        }
    }

    fn handle_appearance_key(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Esc {
            self.modal = Modal::None;
            self.geometry_valid = false;
            return;
        }
        if key.code == KeyCode::F(1) {
            let current = std::mem::replace(&mut self.modal, Modal::None);
            self.open_help(Some(current));
            return;
        }
        if appearance_modal_rect(self.current_terminal_area()).is_none() {
            return;
        }

        let Modal::Appearance(mut draft) = std::mem::replace(&mut self.modal, Modal::None) else {
            return;
        };

        let mut apply_now = false;
        let mut cancel_now = false;

        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                draft.selected_row = if draft.selected_row == 0 {
                    3
                } else {
                    draft.selected_row - 1
                };
            }
            KeyCode::Down | KeyCode::Char('j') => {
                draft.selected_row = (draft.selected_row + 1) % 4;
            }
            KeyCode::Tab => {
                if draft.selected_row < 3 {
                    draft.selected_row += 1;
                    draft.focus_apply = true;
                } else if draft.focus_apply {
                    draft.focus_apply = false;
                } else {
                    draft.selected_row = 0;
                    draft.focus_apply = true;
                }
            }
            KeyCode::BackTab => {
                if draft.selected_row == 3 && !draft.focus_apply {
                    draft.focus_apply = true;
                } else if draft.selected_row > 0 {
                    draft.selected_row -= 1;
                } else {
                    draft.selected_row = 3;
                    draft.focus_apply = false;
                }
            }
            KeyCode::Left => match draft.selected_row {
                0 => draft.options.theme = draft.options.theme.prev(),
                1 => draft.options.colors = draft.options.colors.prev(),
                2 => draft.options.icons = draft.options.icons.prev(),
                _ => draft.focus_apply = !draft.focus_apply,
            },
            KeyCode::Right | KeyCode::Char(' ') => match draft.selected_row {
                0 => draft.options.theme = draft.options.theme.next(),
                1 => draft.options.colors = draft.options.colors.next(),
                2 => draft.options.icons = draft.options.icons.next(),
                _ => draft.focus_apply = !draft.focus_apply,
            },
            KeyCode::Char('t') | KeyCode::Char('T') => {
                draft.selected_row = 0;
                draft.options.theme = draft.options.theme.next();
            }
            KeyCode::Char('c') | KeyCode::Char('C') => {
                draft.selected_row = 1;
                draft.options.colors = draft.options.colors.next();
            }
            KeyCode::Char('i') | KeyCode::Char('I') => {
                draft.selected_row = 2;
                draft.options.icons = draft.options.icons.next();
            }
            KeyCode::Char('a') | KeyCode::Char('A') => {
                apply_now = true;
            }
            KeyCode::Enter => {
                if draft.selected_row == 3 && !draft.focus_apply {
                    cancel_now = true;
                } else {
                    apply_now = true;
                }
            }
            _ => {}
        }

        if cancel_now {
            self.geometry_valid = false;
            return;
        }

        if apply_now {
            self.apply_appearance(draft);
            return;
        }

        self.modal = Modal::Appearance(draft);
    }

    fn handle_appearance_mouse(&mut self, mouse: MouseEvent) {
        if !self.geometry_valid || mouse.kind != MouseEventKind::Down(MouseButton::Left) {
            return;
        }
        let Some(modal) = appearance_modal_rect(self.current_terminal_area()) else {
            return;
        };
        let controls = appearance_control_rects(modal);
        let position = (mouse.column, mouse.row).into();
        let Modal::Appearance(mut draft) = std::mem::replace(&mut self.modal, Modal::None) else {
            return;
        };
        if controls.apply.contains(position) {
            self.apply_appearance(draft);
            return;
        }
        if controls.cancel.contains(position) {
            self.geometry_valid = false;
            return;
        }
        if let Some(row) = controls
            .option_rows
            .iter()
            .position(|rect| rect.contains(position))
        {
            draft.selected_row = row;
            match row {
                0 => draft.options.theme = draft.options.theme.next(),
                1 => draft.options.colors = draft.options.colors.next(),
                2 => draft.options.icons = draft.options.icons.next(),
                _ => unreachable!(),
            }
            self.geometry_valid = false;
        }
        self.modal = Modal::Appearance(draft);
    }

    fn apply_appearance(&mut self, mut draft: AppearanceDraft) {
        let status_message = if self.no_config {
            format!(
                "Applied appearance (session only): theme={} colors={} icons={}",
                draft.options.theme.as_str(),
                draft.options.colors.as_str(),
                draft.options.icons.as_str()
            )
        } else {
            let default_path = self
                .config_path
                .is_none()
                .then(config::default_config_path)
                .flatten();
            if let Some(path) = self.config_path.as_deref().or(default_path.as_deref()) {
                let cfg = UserConfig {
                    options: draft.options,
                    host: if self.host_display == "unix:///var/run/docker.sock" {
                        None
                    } else {
                        Some(self.host_display.clone())
                    },
                };
                if let Err(err) = config::save_atomic(path, &cfg) {
                    let message = sanitize_untrusted_text(&err);
                    self.status_message = format!("Config save failed: {message}");
                    draft.error = Some(message);
                    self.status_is_error = true;
                    self.geometry_valid = false;
                    self.modal = Modal::Appearance(draft);
                    return;
                }
                format!(
                    "Saved appearance to {}",
                    sanitize_untrusted_text(&path.display().to_string())
                )
            } else {
                format!(
                    "Applied appearance (no config path): theme={} colors={} icons={}",
                    draft.options.theme.as_str(),
                    draft.options.colors.as_str(),
                    draft.options.icons.as_str()
                )
            }
        };
        self.options = draft.options;
        self.theme = Theme::new(self.options.theme, self.options.colors);
        self.status_message = status_message;
        self.status_is_error = false;
        self.modal = Modal::None;
        self.geometry_valid = false;
    }

    fn handle_pull_modal_key(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Esc {
            self.modal = Modal::None;
            self.geometry_valid = false;
            return;
        }
        if key.code == KeyCode::F(1) {
            self.open_help(Some(Modal::PullImage));
            return;
        }
        if pull_image_geometry(self.current_terminal_area()).is_none() {
            return;
        }

        if key.code == KeyCode::Enter {
            self.submit_pull_image();
            return;
        }

        handle_field_key(&mut self.pull_field, key);
    }

    fn handle_pull_modal_mouse(&mut self, mouse: MouseEvent) {
        if !self.geometry_valid || mouse.kind != MouseEventKind::Down(MouseButton::Left) {
            return;
        }
        let Some(geometry) = pull_image_geometry(self.current_terminal_area()) else {
            return;
        };
        let position = (mouse.column, mouse.row).into();
        if geometry.cancel.contains(position) {
            self.modal = Modal::None;
            self.geometry_valid = false;
        } else if geometry.pull.contains(position) {
            self.submit_pull_image();
        } else if geometry.field.contains(position) {
            self.pull_field.move_to_column(
                geometry.field.width,
                mouse.column - geometry.field.x,
                mouse.modifiers.contains(KeyModifiers::SHIFT),
            );
            self.geometry_valid = false;
        }
    }

    fn submit_pull_image(&mut self) {
        let reference = self.pull_field.text().trim().to_owned();
        if reference.is_empty() {
            self.status_message = "Image reference cannot be empty".to_string();
            self.status_is_error = true;
            return;
        }
        let task_id = self.alloc_task_id();
        if !self.send_cmd(BackendCommand::PullImage { reference, task_id }) {
            self.status_message =
                "Cannot queue pull: Docker command queue is full or disconnected".to_string();
            self.status_is_error = true;
            return;
        }
        let safe_ref = sanitize_untrusted_text(self.pull_field.text().trim());
        self.tasks.insert(
            0,
            BackgroundTask {
                id: task_id,
                kind: TaskKind::ImagePull,
                title: format!("Pull {safe_ref}"),
                status: TaskStatus::Running,
                progress_percent: Some(0),
                layers: Vec::new(),
                last_output: "Queued pull request...".to_string(),
            },
        );
        self.task_selected = 0;
        self.pull_field.clear();
        self.modal = Modal::None;
        self.geometry_valid = false;
        self.status_message = format!("Pulling image '{safe_ref}'...");
        self.status_is_error = false;
    }

    fn handle_compose_menu_key(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Esc {
            self.modal = Modal::None;
            self.geometry_valid = false;
            return;
        }
        if key.code == KeyCode::F(1) {
            let current = std::mem::replace(&mut self.modal, Modal::None);
            self.open_help(Some(current));
            return;
        }

        if compose_menu_geometry(self.current_terminal_area(), ComposeAction::MENU.len()).is_none()
        {
            return;
        }
        if matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')) {
            self.run_compose_menu_selection();
            return;
        }
        if let Modal::ComposeMenu { selected, .. } = &mut self.modal {
            match key.code {
                KeyCode::Up | KeyCode::Char('k') => {
                    *selected =
                        (*selected + ComposeAction::MENU.len() - 1) % ComposeAction::MENU.len();
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    *selected = (*selected + 1) % ComposeAction::MENU.len();
                }
                _ => {}
            }
        }
    }

    fn handle_compose_menu_mouse(&mut self, mouse: MouseEvent) {
        if !self.geometry_valid || mouse.kind != MouseEventKind::Down(MouseButton::Left) {
            return;
        }
        let Some(geometry) =
            compose_menu_geometry(self.current_terminal_area(), ComposeAction::MENU.len())
        else {
            return;
        };
        let position = (mouse.column, mouse.row).into();
        if geometry.close.contains(position) {
            self.modal = Modal::None;
            self.geometry_valid = false;
        } else if geometry.run.contains(position) {
            self.run_compose_menu_selection();
        } else if geometry.rows.contains(position)
            && let Modal::ComposeMenu { selected, .. } = &mut self.modal
        {
            *selected = usize::from(mouse.row - geometry.rows.y);
            self.geometry_valid = false;
        }
    }

    fn run_compose_menu_selection(&mut self) {
        let Modal::ComposeMenu {
            project,
            working_dir,
            config_files,
            selected,
        } = std::mem::replace(&mut self.modal, Modal::None)
        else {
            return;
        };
        self.geometry_valid = false;
        match ComposeAction::MENU[selected].0 {
            ComposeAction::Down { .. } => {
                let safe_proj = sanitize_untrusted_text(&project);
                self.modal = Modal::ConfirmDestructive(ConfirmDialog::new(
                    "Confirm Compose Down",
                    format!(
                        "Stop and remove containers & networks for compose project '{safe_proj}'? Press [v] to toggle volume removal (-v, off by default)."
                    ),
                    TargetId::ComposeProject {
                        project,
                        working_dir,
                        config_files,
                    },
                    DestructiveKind::ComposeDown {
                        remove_volumes: false,
                    },
                ));
            }
            action => self.queue_compose(project, working_dir, config_files, action),
        }
    }

    fn handle_filter_key(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Esc {
            self.filter_editing = false;
            return;
        }
        if key.code == KeyCode::Enter {
            self.logs.set_filter(self.filter_field.text());
            self.filter_editing = false;
            return;
        }
        if key.code == KeyCode::F(1) {
            self.open_help(None);
            return;
        }
        if handle_field_key(&mut self.filter_field, key) {
            self.logs.set_filter(self.filter_field.text());
        }
    }

    fn handle_explorer_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('/') => {
                self.begin_explorer_filter();
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if self.explorer_selected > 0 {
                    self.explorer_selected -= 1;
                    self.geometry_valid = false;
                    self.ensure_explorer_selection_visible();
                    self.sync_selection_from_explorer();
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if self.explorer_selected + 1 < self.explorer_items.len() {
                    self.explorer_selected += 1;
                    self.geometry_valid = false;
                    self.ensure_explorer_selection_visible();
                    self.sync_selection_from_explorer();
                }
            }
            KeyCode::PageUp => {
                let step = self.pane_viewport_rows(PaneId::Explorer);
                let next = self.explorer_selected.saturating_sub(step);
                if next != self.explorer_selected {
                    self.explorer_selected = next;
                    self.geometry_valid = false;
                    self.ensure_explorer_selection_visible();
                    self.sync_selection_from_explorer();
                }
            }
            KeyCode::PageDown => {
                if !self.explorer_items.is_empty() {
                    let step = self.pane_viewport_rows(PaneId::Explorer);
                    let next = self
                        .explorer_selected
                        .saturating_add(step)
                        .min(self.explorer_items.len() - 1);
                    if next != self.explorer_selected {
                        self.explorer_selected = next;
                        self.geometry_valid = false;
                        self.ensure_explorer_selection_visible();
                        self.sync_selection_from_explorer();
                    }
                }
            }
            KeyCode::Home | KeyCode::Char('g') => {
                if self.explorer_selected != 0 {
                    self.explorer_selected = 0;
                    self.geometry_valid = false;
                }
                self.ensure_explorer_selection_visible();
                self.sync_selection_from_explorer();
            }
            KeyCode::End | KeyCode::Char('G') => {
                if !self.explorer_items.is_empty() {
                    let last = self.explorer_items.len() - 1;
                    if self.explorer_selected != last {
                        self.explorer_selected = last;
                        self.geometry_valid = false;
                    }
                    self.ensure_explorer_selection_visible();
                    self.sync_selection_from_explorer();
                }
            }
            KeyCode::Right => {
                if let Some(item) = self.explorer_items.get(self.explorer_selected).cloned() {
                    match item {
                        ExplorerItem::ComposeHeader {
                            project, expanded, ..
                        } if !expanded => {
                            self.expanded_projects.insert(project);
                            self.rebuild_explorer_items();
                            self.geometry_valid = false;
                        }
                        ExplorerItem::StandaloneHeader { expanded, .. } if !expanded => {
                            self.standalone_expanded = true;
                            self.rebuild_explorer_items();
                            self.geometry_valid = false;
                        }
                        _ => {}
                    }
                }
            }
            KeyCode::Left => {
                if let Some(item) = self.explorer_items.get(self.explorer_selected).cloned() {
                    match item {
                        ExplorerItem::ComposeHeader {
                            project, expanded, ..
                        } if expanded => {
                            self.expanded_projects.remove(&project);
                            self.rebuild_explorer_items();
                            self.geometry_valid = false;
                        }
                        ExplorerItem::StandaloneHeader { expanded, .. } if expanded => {
                            self.standalone_expanded = false;
                            self.rebuild_explorer_items();
                            self.geometry_valid = false;
                        }
                        _ => {}
                    }
                }
            }
            KeyCode::Char(' ') | KeyCode::Enter => {
                if let Some(item) = self.explorer_items.get(self.explorer_selected).cloned() {
                    match item {
                        ExplorerItem::ComposeHeader { project, .. } => {
                            if !self.expanded_projects.remove(&project) {
                                self.expanded_projects.insert(project);
                            }
                            self.rebuild_explorer_items();
                            self.geometry_valid = false;
                        }
                        ExplorerItem::StandaloneHeader { .. } => {
                            self.standalone_expanded = !self.standalone_expanded;
                            self.rebuild_explorer_items();
                            self.geometry_valid = false;
                        }
                        ExplorerItem::Container(index) => {
                            self.select_container(Some(self.containers[index].id.clone()));
                            if key.code == KeyCode::Enter {
                                self.focused_pane = PaneId::LogsInspector;
                                self.geometry_valid = false;
                            }
                        }
                    }
                }
            }
            KeyCode::Char('s') => self.trigger_explorer_start(),
            KeyCode::Char('x') | KeyCode::Char('S') => self.trigger_explorer_stop(),
            KeyCode::Char('r') => self.trigger_explorer_restart(),
            KeyCode::Char('u') => self.trigger_explorer_pause_unpause(),
            KeyCode::Char('K') => {
                if let Some(c) = self.selected_explorer_container() {
                    let safe_name = sanitize_untrusted_text(&c.name);
                    let short = sanitize_untrusted_text(&c.short_id);
                    self.modal = Modal::ConfirmDestructive(ConfirmDialog::new(
                        "Confirm Kill Container (SIGKILL)",
                        format!("Immediately kill container '{safe_name}' ({short}) with SIGKILL?"),
                        TargetId::Container {
                            id: c.id,
                            name: safe_name,
                        },
                        DestructiveKind::KillContainer,
                    ));
                    self.geometry_valid = false;
                }
            }
            KeyCode::Char('d') | KeyCode::Delete => {
                if let Some(c) = self.selected_explorer_container() {
                    let safe_name = sanitize_untrusted_text(&c.name);
                    let short = sanitize_untrusted_text(&c.short_id);
                    let running_note = if c.state.eq_ignore_ascii_case("running") {
                        " Container is currently running and will be force-removed."
                    } else {
                        ""
                    };
                    self.modal = Modal::ConfirmDestructive(ConfirmDialog::new(
                        "Confirm Remove Container",
                        format!(
                            "Remove container '{safe_name}' ({short})?{running_note} Press [v] to toggle anonymous volume removal."
                        ),
                        TargetId::Container {
                            id: c.id,
                            name: safe_name,
                        },
                        DestructiveKind::RemoveContainer {
                            remove_volumes: false,
                        },
                    ));
                    self.geometry_valid = false;
                }
            }
            KeyCode::Char('c') => {
                if let Some((project, working_dir, config_files)) = self.selected_compose_context()
                {
                    self.modal = Modal::ComposeMenu {
                        project,
                        working_dir,
                        config_files,
                        selected: 0,
                    };
                    self.geometry_valid = false;
                } else {
                    self.status_message =
                        "Selected item does not belong to a Docker Compose project".to_string();
                    self.status_is_error = false;
                }
            }
            _ => {}
        }
    }

    fn handle_logs_inspector_key(&mut self, key: KeyEvent) {
        if is_ctrl_char(key, 'l') {
            self.logs.push_clear_marker("cleared");
            self.status_message = "Inserted local log clear marker".to_string();
            self.status_is_error = false;
            return;
        }
        if key.modifiers.contains(KeyModifiers::ALT) {
            match key.code {
                KeyCode::Left => {
                    self.inspector_tab = self.inspector_tab.prev();
                    self.geometry_valid = false;
                    return;
                }
                KeyCode::Right => {
                    self.inspector_tab = self.inspector_tab.next();
                    self.geometry_valid = false;
                    return;
                }
                _ => {}
            }
        }

        match key.code {
            KeyCode::Char('[') => {
                self.inspector_tab = self.inspector_tab.prev();
                self.geometry_valid = false;
            }
            KeyCode::Char(']') => {
                self.inspector_tab = self.inspector_tab.next();
                self.geometry_valid = false;
            }
            KeyCode::Char('f') => {
                self.logs.toggle_follow();
                self.status_message = format!(
                    "Log follow mode: {}",
                    if self.logs.follow_tail { "ON" } else { "OFF" }
                );
                self.status_is_error = false;
            }
            KeyCode::Char('j') => {
                self.logs.toggle_json();
                self.status_message = format!(
                    "JSON pretty-print: {}",
                    if self.logs.json_pretty { "ON" } else { "OFF" }
                );
                self.status_is_error = false;
            }
            KeyCode::Char('w') => {
                self.logs.toggle_wrap();
                self.status_message = format!(
                    "Word wrap: {}",
                    if self.logs.word_wrap { "ON" } else { "OFF" }
                );
                self.status_is_error = false;
            }
            KeyCode::Char('t') => {
                self.logs.toggle_timestamps();
                self.status_message = format!(
                    "Log timestamps: {}",
                    if self.logs.show_timestamps {
                        "ON"
                    } else {
                        "OFF"
                    }
                );
                self.status_is_error = false;
            }
            KeyCode::Char('m') => {
                self.env_masked = !self.env_masked;
                self.status_message = format!(
                    "Sensitive Env masking: {}",
                    if self.env_masked {
                        "MASKED"
                    } else {
                        "REVEALED"
                    }
                );
                self.status_is_error = false;
            }
            KeyCode::Char('/') => {
                self.filter_editing = true;
            }
            KeyCode::Char('y') | KeyCode::Char('Y') => match self.inspector_tab {
                InspectorTab::Env => self.copy_selected_env(),
                InspectorTab::Logs => self.copy_selected_log(),
                InspectorTab::InspectMounts => {
                    self.status_message =
                        "Copy is available for Logs lines and Env rows".to_string();
                    self.status_is_error = false;
                }
            },
            KeyCode::Up
                if key.modifiers.contains(KeyModifiers::SHIFT)
                    && self.inspector_tab == InspectorTab::Logs =>
            {
                self.move_log_selection(-1)
            }
            KeyCode::Down
                if key.modifiers.contains(KeyModifiers::SHIFT)
                    && self.inspector_tab == InspectorTab::Logs =>
            {
                self.move_log_selection(1)
            }
            KeyCode::Up => self.step_inspector(-1),
            KeyCode::Down => self.step_inspector(1),
            KeyCode::PageUp => self.step_inspector(-10),
            KeyCode::PageDown => self.step_inspector(10),
            KeyCode::Home | KeyCode::Char('g') => match self.inspector_tab {
                InspectorTab::Logs => {
                    self.logs.follow_tail = false;
                    self.logs.scroll_top = 0;
                }
                InspectorTab::Env => {
                    self.env_selected = 0;
                    self.env_scroll = 0;
                }
                InspectorTab::InspectMounts => self.inspect_scroll = 0,
            },
            KeyCode::End | KeyCode::Char('G') => match self.inspector_tab {
                InspectorTab::Logs => {
                    self.logs.follow_tail = true;
                    let total = self.logs.visible_lines().len();
                    self.logs.scroll_top = total.saturating_sub(1);
                }
                InspectorTab::Env => {
                    self.env_selected = self.filtered_env_entries().len().saturating_sub(1);
                    self.move_env_selection(0);
                }
                InspectorTab::InspectMounts => {
                    let lines = self.inspect_lines().len();
                    self.inspect_scroll = lines.saturating_sub(1);
                }
            },
            KeyCode::Left => {
                self.logs.horizontal_scroll = self.logs.horizontal_scroll.saturating_sub(4);
            }
            KeyCode::Right => {
                self.logs.horizontal_scroll = self.logs.horizontal_scroll.saturating_add(4);
            }
            _ => {}
        }
    }

    fn handle_images_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                if self.image_selected > 0 {
                    self.image_selected -= 1;
                    self.geometry_valid = false;
                }
                self.ensure_image_selection_visible();
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if self.image_selected + 1 < self.images.len() {
                    self.image_selected += 1;
                    self.geometry_valid = false;
                }
                self.ensure_image_selection_visible();
            }
            KeyCode::PageUp => {
                let step = self.pane_viewport_rows(PaneId::Images);
                let next = self.image_selected.saturating_sub(step);
                if next != self.image_selected {
                    self.image_selected = next;
                    self.geometry_valid = false;
                }
                self.ensure_image_selection_visible();
            }
            KeyCode::PageDown => {
                if !self.images.is_empty() {
                    let step = self.pane_viewport_rows(PaneId::Images);
                    let next = self
                        .image_selected
                        .saturating_add(step)
                        .min(self.images.len() - 1);
                    if next != self.image_selected {
                        self.image_selected = next;
                        self.geometry_valid = false;
                    }
                    self.ensure_image_selection_visible();
                }
            }
            KeyCode::Home | KeyCode::Char('g') => {
                if self.image_selected != 0 {
                    self.image_selected = 0;
                    self.geometry_valid = false;
                }
                self.ensure_image_selection_visible();
            }
            KeyCode::End | KeyCode::Char('G') => {
                if !self.images.is_empty() {
                    let last = self.images.len() - 1;
                    if self.image_selected != last {
                        self.image_selected = last;
                        self.geometry_valid = false;
                    }
                    self.ensure_image_selection_visible();
                }
            }
            KeyCode::Char('d') | KeyCode::Delete => {
                if let Some(img) = self.images.get(self.image_selected).cloned() {
                    let safe_tag = sanitize_untrusted_text(&img.repo_tag);
                    let short = sanitize_untrusted_text(&img.short_id);
                    let size = format_bytes(img.size_bytes);
                    self.modal = Modal::ConfirmDestructive(ConfirmDialog::new(
                        "Confirm Remove Image",
                        format!("Remove local image '{safe_tag}' ({short}, {size})?"),
                        TargetId::Image {
                            id: img.id,
                            repo_tag: safe_tag,
                        },
                        DestructiveKind::RemoveImage,
                    ));
                    self.geometry_valid = false;
                }
            }
            _ => {}
        }
    }

    fn handle_tasks_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                if self.task_selected > 0 {
                    self.task_selected -= 1;
                    self.geometry_valid = false;
                }
                self.ensure_task_selection_visible();
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if self.task_selected + 1 < self.tasks.len() {
                    self.task_selected += 1;
                    self.geometry_valid = false;
                }
                self.ensure_task_selection_visible();
            }
            KeyCode::PageUp => {
                let step = self.pane_viewport_rows(PaneId::TasksPulling);
                let next = self.task_selected.saturating_sub(step);
                if next != self.task_selected {
                    self.task_selected = next;
                    self.geometry_valid = false;
                }
                self.ensure_task_selection_visible();
            }
            KeyCode::PageDown => {
                if !self.tasks.is_empty() {
                    let step = self.pane_viewport_rows(PaneId::TasksPulling);
                    let next = self
                        .task_selected
                        .saturating_add(step)
                        .min(self.tasks.len() - 1);
                    if next != self.task_selected {
                        self.task_selected = next;
                        self.geometry_valid = false;
                    }
                    self.ensure_task_selection_visible();
                }
            }
            KeyCode::Home | KeyCode::Char('g') => {
                if self.task_selected != 0 {
                    self.task_selected = 0;
                    self.geometry_valid = false;
                }
                self.ensure_task_selection_visible();
            }
            KeyCode::End | KeyCode::Char('G') => {
                if !self.tasks.is_empty() {
                    let last = self.tasks.len() - 1;
                    if self.task_selected != last {
                        self.task_selected = last;
                        self.geometry_valid = false;
                    }
                    self.ensure_task_selection_visible();
                }
            }
            KeyCode::Char('x') => {
                if let Some(task) = self.tasks.get(self.task_selected).cloned()
                    && task.status == TaskStatus::Running
                {
                    let safe_title = sanitize_untrusted_text(&task.title);
                    self.modal = Modal::ConfirmDestructive(ConfirmDialog::new(
                        "Confirm Cancel Task",
                        format!("Cancel running background task '{safe_title}'?"),
                        TargetId::TaskCancel {
                            task_id: task.id,
                            title: safe_title,
                        },
                        DestructiveKind::CancelTask,
                    ));
                    self.geometry_valid = false;
                }
            }
            _ => {}
        }
    }

    // -------------------------------------------------------------------------
    // Helpers
    // -------------------------------------------------------------------------

    fn open_help(&mut self, return_to: Option<Modal>) {
        self.help_return = return_to.map(Box::new);
        self.help_scroll = 0;
        self.modal = Modal::Help;
        self.geometry_valid = false;
    }

    fn open_prune_menu(&mut self) {
        self.modal = Modal::PruneMenu { selected: 0 };
        self.geometry_valid = false;
    }

    fn run_prune_selection(&mut self) {
        let Modal::PruneMenu { selected } = self.modal else {
            return;
        };
        let Some((action, _, _)) = PruneAction::MENU.get(selected).copied() else {
            return;
        };
        self.modal = Modal::ConfirmDestructive(ConfirmDialog::new(
            action.title(),
            format!(
                "{} Estimated reclaimable space: {}.",
                action.confirm_message(),
                format_bytes(self.reclaimable_bytes)
            ),
            TargetId::PruneScope(action.scope()),
            DestructiveKind::PruneUnused,
        ));
        self.geometry_valid = false;
    }

    fn handle_prune_menu_key(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Esc {
            self.modal = Modal::None;
            self.geometry_valid = false;
            return;
        }
        if key.code == KeyCode::F(1) {
            let current = std::mem::replace(&mut self.modal, Modal::None);
            self.open_help(Some(current));
            return;
        }
        let count = PruneAction::MENU.len();
        if compose_menu_geometry(self.current_terminal_area(), count).is_none() {
            return;
        }
        if matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')) {
            self.run_prune_selection();
            return;
        }
        if let Modal::PruneMenu { selected } = &mut self.modal {
            match key.code {
                KeyCode::Up | KeyCode::Char('k') => {
                    *selected = (*selected + count - 1) % count;
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    *selected = (*selected + 1) % count;
                }
                KeyCode::Char(c @ '1'..='4') => {
                    *selected = (c as usize) - ('1' as usize);
                }
                _ => {}
            }
        }
    }

    fn handle_prune_menu_mouse(&mut self, mouse: MouseEvent) {
        if !self.geometry_valid || mouse.kind != MouseEventKind::Down(MouseButton::Left) {
            return;
        }
        let Some(geometry) =
            compose_menu_geometry(self.current_terminal_area(), PruneAction::MENU.len())
        else {
            return;
        };
        let position = (mouse.column, mouse.row).into();
        if geometry.close.contains(position) {
            self.modal = Modal::None;
            self.geometry_valid = false;
        } else if geometry.run.contains(position) {
            self.run_prune_selection();
        } else if geometry.rows.contains(position)
            && let Modal::PruneMenu { selected } = &mut self.modal
        {
            *selected = usize::from(mouse.row - geometry.rows.y);
        }
    }

    fn open_or_resume_pty(&mut self) {
        let Some(c) = self
            .selected_explorer_container()
            .or_else(|| self.selected_container().cloned())
        else {
            self.status_message = "Select a running container first to open Bash PTY".to_string();
            self.status_is_error = false;
            return;
        };

        let (rows, cols) = self.compute_pty_dimensions();

        // Resume existing live PTY session immediately.
        if let Some(existing) = self.pty_sessions.get_mut(&c.id)
            && existing.exited.is_none()
        {
            existing.minimized = false;
            existing.resize(rows, cols);
            let cid = c.id.clone();
            self.active_pty_container = Some(cid.clone());
            self.modal = Modal::PtyBash {
                container_id: cid.clone(),
            };
            self.send_cmd(BackendCommand::ResizePty {
                container_id: cid,
                rows,
                cols,
            });
            self.status_message = format!(
                "Resumed Floating Bash Terminal: {}",
                sanitize_untrusted_text(&c.name)
            );
            self.status_is_error = false;
            self.geometry_valid = false;
            return;
        }

        if !c.state.eq_ignore_ascii_case("running") {
            self.status_message = format!(
                "Container '{}' is {} — must be running to open Bash PTY",
                sanitize_untrusted_text(&c.name),
                sanitize_untrusted_text(&c.state)
            );
            self.status_is_error = true;
            return;
        }

        // Enforce maximum simultaneous PTY sessions by pruning exited entries first.
        if self.pty_sessions.len() >= MAX_PTY_SESSIONS {
            self.pty_sessions.retain(|_, s| s.exited.is_none());
        }
        if self.pty_sessions.len() >= MAX_PTY_SESSIONS {
            self.status_message = format!(
                "Maximum {MAX_PTY_SESSIONS} concurrent PTY sessions reached; close an existing shell first"
            );
            self.status_is_error = true;
            return;
        }

        let safe_name = sanitize_untrusted_text(&c.name);
        let mut session = PtySessionState::new(
            c.id.clone(),
            safe_name.clone(),
            "/bin/bash".to_string(),
            rows,
            cols,
        );
        if self.cmd_tx.is_none() {
            session.process_bytes(
                format!(
                    "root@{}# [offline preview — connect Docker daemon for live exec]\r\n",
                    sanitize_untrusted_text(&c.short_id)
                )
                .as_bytes(),
            );
        }
        self.pty_sessions.insert(c.id.clone(), session);
        self.active_pty_container = Some(c.id.clone());
        self.modal = Modal::PtyBash {
            container_id: c.id.clone(),
        };
        self.send_cmd(BackendCommand::OpenPty {
            container_id: c.id,
            container_name: safe_name.clone(),
            rows,
            cols,
        });
        self.status_message = format!("Opening Floating Bash Terminal for '{safe_name}'...");
        self.status_is_error = false;
        self.geometry_valid = false;
    }

    fn compute_pty_dimensions(&self) -> (u16, u16) {
        if let Some(modal_rect) = floating_pty_modal_rect(self.current_terminal_area()) {
            let vp = inner(modal_rect);
            (vp.height.max(1), vp.width.max(1))
        } else {
            (16, 80)
        }
    }

    fn trigger_explorer_start(&mut self) {
        if let Some(item) = self.explorer_items.get(self.explorer_selected).cloned() {
            match item {
                ExplorerItem::Container(index) => {
                    let c = &self.containers[index];
                    let safe = sanitize_untrusted_text(&c.name);
                    let state = c.state.to_ascii_lowercase();
                    if state == "running" || state == "restarting" {
                        self.status_message = format!("Container '{safe}' is already running");
                        self.status_is_error = false;
                        return;
                    }
                    if state == "paused" {
                        self.status_message =
                            format!("Container '{safe}' is paused; press [u] to unpause");
                        self.status_is_error = false;
                        return;
                    }
                    self.send_cmd(BackendCommand::ContainerLifecycle {
                        container_id: c.id.clone(),
                        action: LifecycleAction::Start,
                    });
                    self.status_message = format!("Starting container '{safe}'...");
                    self.status_is_error = false;
                }
                ExplorerItem::ComposeHeader {
                    project,
                    working_dir,
                    ..
                } => {
                    let config_files = self.find_compose_config_files(&project);
                    self.queue_compose(project, working_dir, config_files, ComposeAction::Up);
                }
                ExplorerItem::StandaloneHeader { .. } => {}
            }
        }
    }

    fn trigger_explorer_stop(&mut self) {
        if let Some(item) = self.explorer_items.get(self.explorer_selected).cloned() {
            match item {
                ExplorerItem::Container(index) => {
                    let c = &self.containers[index];
                    let safe = sanitize_untrusted_text(&c.name);
                    let state = c.state.to_ascii_lowercase();
                    if state != "running" && state != "paused" && state != "restarting" {
                        self.status_message = format!("Container '{safe}' is not running");
                        self.status_is_error = false;
                        return;
                    }
                    self.send_cmd(BackendCommand::ContainerLifecycle {
                        container_id: c.id.clone(),
                        action: LifecycleAction::Stop,
                    });
                    self.status_message = format!("Stopping container '{safe}'...");
                    self.status_is_error = false;
                }
                ExplorerItem::ComposeHeader { project, .. } => {
                    let ids: Vec<String> = self
                        .containers
                        .iter()
                        .filter(|c| c.compose_project.as_deref() == Some(project.as_str()))
                        .map(|c| c.id.clone())
                        .collect();
                    for id in ids {
                        self.send_cmd(BackendCommand::ContainerLifecycle {
                            container_id: id,
                            action: LifecycleAction::Stop,
                        });
                    }
                    self.status_message = format!(
                        "Stopping containers in compose project '{}'...",
                        sanitize_untrusted_text(&project)
                    );
                    self.status_is_error = false;
                }
                ExplorerItem::StandaloneHeader { .. } => {}
            }
        }
    }

    fn trigger_explorer_restart(&mut self) {
        if let Some(item) = self.explorer_items.get(self.explorer_selected).cloned() {
            match item {
                ExplorerItem::Container(index) => {
                    let c = &self.containers[index];
                    let safe = sanitize_untrusted_text(&c.name);
                    self.send_cmd(BackendCommand::ContainerLifecycle {
                        container_id: c.id.clone(),
                        action: LifecycleAction::Restart,
                    });
                    self.status_message = format!("Restarting container '{safe}'...");
                    self.status_is_error = false;
                }
                ExplorerItem::ComposeHeader {
                    project,
                    working_dir,
                    ..
                } => {
                    let config_files = self.find_compose_config_files(&project);
                    self.queue_compose(project, working_dir, config_files, ComposeAction::Restart);
                }
                ExplorerItem::StandaloneHeader { .. } => {}
            }
        }
    }

    fn trigger_explorer_pause_unpause(&mut self) {
        if let Some(c) = self.selected_explorer_container() {
            let is_paused = c.state.eq_ignore_ascii_case("paused");
            if !is_paused && !c.state.eq_ignore_ascii_case("running") {
                self.status_message = format!(
                    "Only running containers can be paused ('{}' is {})",
                    sanitize_untrusted_text(&c.name),
                    sanitize_untrusted_text(&c.state)
                );
                self.status_is_error = false;
                return;
            }
            let action = if is_paused {
                LifecycleAction::Unpause
            } else {
                LifecycleAction::Pause
            };
            let verb = if is_paused { "Unpausing" } else { "Pausing" };
            let safe = sanitize_untrusted_text(&c.name);
            self.send_cmd(BackendCommand::ContainerLifecycle {
                container_id: c.id,
                action,
            });
            self.status_message = format!("{verb} container '{safe}'...");
            self.status_is_error = false;
        }
    }

    fn selected_explorer_container(&self) -> Option<ContainerSummary> {
        match self.explorer_items.get(self.explorer_selected) {
            Some(ExplorerItem::Container(index)) => Some(self.containers[*index].clone()),
            _ => None,
        }
    }

    fn selected_compose_context(&self) -> Option<(String, Option<String>, Option<String>)> {
        match self.explorer_items.get(self.explorer_selected) {
            Some(ExplorerItem::ComposeHeader {
                project,
                working_dir,
                ..
            }) => Some((
                project.clone(),
                working_dir.clone(),
                self.find_compose_config_files(project),
            )),
            Some(ExplorerItem::Container(index)) => {
                let c = &self.containers[*index];
                c.compose_project.as_ref().map(|project| {
                    (
                        project.clone(),
                        c.compose_working_dir.clone(),
                        c.compose_config_files.clone(),
                    )
                })
            }
            _ => None,
        }
    }

    fn find_compose_config_files(&self, project: &str) -> Option<String> {
        self.containers
            .iter()
            .find(|c| c.compose_project.as_deref() == Some(project))
            .and_then(|c| c.compose_config_files.clone())
    }

    fn rebuild_explorer_items(&mut self) {
        let query = self.explorer_filter.text().trim().to_ascii_lowercase();
        if query.is_empty() {
            self.explorer_items = group_containers(
                &self.containers,
                &self.expanded_projects,
                self.standalone_expanded,
            );
        } else {
            self.explorer_items = self.filtered_explorer_items(&query);
        }
        if self.explorer_selected >= self.explorer_items.len() {
            self.explorer_selected = self.explorer_items.len().saturating_sub(1);
        }
        self.ensure_explorer_selection_visible();
    }

    /// Groups matching containers while keeping indices into `self.containers`
    /// valid; every group is expanded so matches remain visible while filtering.
    fn filtered_explorer_items(&self, query: &str) -> Vec<ExplorerItem> {
        let mut expanded: HashSet<String> = self.expanded_projects.clone();
        for c in &self.containers {
            if let Some(project) = &c.compose_project {
                expanded.insert(project.clone());
            }
        }
        let raw = group_containers(&self.containers, &expanded, true);
        let matches = |index: usize| {
            let c = &self.containers[index];
            [
                c.name.as_str(),
                c.image.as_str(),
                c.state.as_str(),
                c.short_id.as_str(),
                c.compose_project.as_deref().unwrap_or(""),
                c.compose_service.as_deref().unwrap_or(""),
                c.status.as_str(),
            ]
            .iter()
            .any(|value| value.to_ascii_lowercase().contains(query))
        };
        let running = |index: usize| self.containers[index].state.eq_ignore_ascii_case("running");

        let mut items = Vec::new();
        let mut cursor = 0;
        while cursor < raw.len() {
            match &raw[cursor] {
                ExplorerItem::ComposeHeader {
                    project,
                    working_dir,
                    ..
                } => {
                    let mut children = Vec::new();
                    let mut next = cursor + 1;
                    while next < raw.len() {
                        let ExplorerItem::Container(index) = raw[next] else {
                            break;
                        };
                        if matches(index) {
                            children.push(ExplorerItem::Container(index));
                        }
                        next += 1;
                    }
                    if project.to_ascii_lowercase().contains(query) || !children.is_empty() {
                        let running_count = children
                            .iter()
                            .filter(
                                |item| matches!(item, ExplorerItem::Container(i) if running(*i)),
                            )
                            .count();
                        items.push(ExplorerItem::ComposeHeader {
                            project: project.clone(),
                            working_dir: working_dir.clone(),
                            running: running_count,
                            total: children.len(),
                            expanded: true,
                        });
                        items.extend(children);
                    }
                    cursor = next;
                }
                ExplorerItem::StandaloneHeader { .. } => {
                    let mut children = Vec::new();
                    let mut next = cursor + 1;
                    while next < raw.len() {
                        let ExplorerItem::Container(index) = raw[next] else {
                            break;
                        };
                        if matches(index) {
                            children.push(ExplorerItem::Container(index));
                        }
                        next += 1;
                    }
                    if !children.is_empty() {
                        items.push(ExplorerItem::StandaloneHeader {
                            count: children.len(),
                            expanded: true,
                        });
                        items.extend(children);
                    }
                    cursor = next;
                }
                ExplorerItem::Container(index) => {
                    if matches(*index) {
                        items.push(ExplorerItem::Container(*index));
                    }
                    cursor += 1;
                }
            }
        }
        items
    }

    fn sync_selection_from_explorer(&mut self) {
        if let Some(ExplorerItem::Container(index)) =
            self.explorer_items.get(self.explorer_selected)
            && self.selected_container_id.as_deref() != Some(self.containers[*index].id.as_str())
        {
            self.select_container(Some(self.containers[*index].id.clone()));
        }
    }

    fn reconcile_selected_container_after_snapshot(&mut self) {
        let still_exists = self
            .selected_container_id
            .as_deref()
            .is_some_and(|id| self.containers.iter().any(|c| c.id == id));

        if !still_exists {
            let first_visible = self
                .explorer_items
                .iter()
                .enumerate()
                .find_map(|(idx, item)| match item {
                    ExplorerItem::Container(index) => {
                        Some((idx, self.containers[*index].id.clone()))
                    }
                    _ => None,
                });

            if let Some((idx, id)) = first_visible {
                self.explorer_selected = idx;
                self.ensure_explorer_selection_visible();
                self.select_container(Some(id));
            } else if let Some(first) = self.containers.first().map(|c| c.id.clone()) {
                self.select_container(Some(first));
            } else if self.selected_container_id.is_some() {
                self.select_container(None);
            }
        }
    }

    fn pane_viewport_rows(&self, pane: PaneId) -> usize {
        let geom = if self.geometry_valid {
            self.geometry
        } else {
            None
        }
        .unwrap_or_else(|| {
            compute_bento_geometry(
                self.current_terminal_area(),
                self.ratios,
                self.focused_pane,
                self.zoomed_pane,
            )
        });
        let Some(rect) = geom.pane_rect(pane) else {
            return 1;
        };
        let inside = inner(rect);
        let rows_height = match pane {
            PaneId::TasksPulling if inside.height >= 2 => inside.height - 1,
            PaneId::LogsInspector => inside.height.saturating_sub(1),
            PaneId::NetworksMounts => {
                inside
                    .height
                    .saturating_sub(if self.resources.tab == ResourceTab::Context {
                        1
                    } else {
                        2
                    })
            }
            _ => inside.height,
        };
        usize::from(rows_height).max(1)
    }

    fn ensure_image_selection_visible(&mut self) {
        let total = self.images.len();
        let view_h = self.pane_viewport_rows(PaneId::Images);
        let prev_scroll = self.image_scroll;
        let max_scroll = total.saturating_sub(view_h);
        self.image_scroll = self.image_scroll.min(max_scroll);
        if self.image_selected < self.image_scroll {
            self.image_scroll = self.image_selected;
        } else if self.image_selected >= self.image_scroll + view_h {
            self.image_scroll = self.image_selected + 1 - view_h;
        }
        if self.image_scroll != prev_scroll {
            self.geometry_valid = false;
        }
    }

    fn ensure_explorer_selection_visible(&mut self) {
        let total = self.explorer_items.len();
        let view_h = self.pane_viewport_rows(PaneId::Explorer);
        let prev_scroll = self.explorer_scroll;
        let max_scroll = total.saturating_sub(view_h);
        self.explorer_scroll = self.explorer_scroll.min(max_scroll);
        if self.explorer_selected < self.explorer_scroll {
            self.explorer_scroll = self.explorer_selected;
        } else if self.explorer_selected >= self.explorer_scroll + view_h {
            self.explorer_scroll = self.explorer_selected + 1 - view_h;
        }
        if self.explorer_scroll != prev_scroll {
            self.geometry_valid = false;
        }
    }

    fn ensure_task_selection_visible(&mut self) {
        let total = self.tasks.len();
        let view_h = self.pane_viewport_rows(PaneId::TasksPulling);
        let prev_scroll = self.task_scroll;
        let max_scroll = total.saturating_sub(view_h);
        self.task_scroll = self.task_scroll.min(max_scroll);
        if self.task_selected < self.task_scroll {
            self.task_scroll = self.task_selected;
        } else if self.task_selected >= self.task_scroll + view_h {
            self.task_scroll = self.task_selected + 1 - view_h;
        }
        while self.task_scroll < self.task_selected && self.task_scroll < max_scroll {
            let used_rows: usize = self.tasks[self.task_scroll..=self.task_selected]
                .iter()
                .map(|t| if t.progress_percent.is_some() { 2 } else { 1 })
                .sum();
            if used_rows <= view_h {
                break;
            }
            self.task_scroll += 1;
        }
        if self.task_scroll != prev_scroll {
            self.geometry_valid = false;
        }
    }

    fn select_container(&mut self, container_id: Option<String>) {
        self.selection_gen = self.selection_gen.wrapping_add(1);
        self.selected_container_id = container_id.clone();

        // Reset per-container telemetry models immediately for instant visual feedback.
        self.stats = ContainerStatsModel {
            current: ContainerStatsSnapshot::default(),
            cpu_history: VecDeque::new(),
            mem_history: VecDeque::new(),
        };
        self.logs.clear();
        self.log_selected = None;
        self.inspect = ContainerInspectDetail::default();
        self.env_scroll = 0;
        self.env_selected = 0;
        self.inspect_scroll = 0;
        self.networks_scroll = 0;

        self.send_cmd(BackendCommand::SelectContainer {
            container_id,
            generation: self.selection_gen,
        });
    }

    fn record_stats_sample(&mut self, sample: ContainerStatsSnapshot) {
        if self.stats.cpu_history.len() >= STATS_HISTORY_LIMIT {
            self.stats.cpu_history.pop_front();
        }
        self.stats.cpu_history.push_back(sample.cpu_percent);
        if self.stats.mem_history.len() >= STATS_HISTORY_LIMIT {
            self.stats.mem_history.pop_front();
        }
        self.stats.mem_history.push_back(sample.mem_percent);
        self.stats.current = sample;
    }

    fn scroll_pane(&mut self, pane: PaneId, delta: isize) {
        let step = delta.unsigned_abs();
        let view_h = self.pane_viewport_rows(pane);
        match pane {
            PaneId::Explorer => {
                let prev = self.explorer_scroll;
                let max_off = self.explorer_items.len().saturating_sub(view_h);
                if delta < 0 {
                    self.explorer_scroll = self.explorer_scroll.min(max_off).saturating_sub(step);
                } else {
                    self.explorer_scroll = self.explorer_scroll.saturating_add(step).min(max_off);
                }
                if self.explorer_scroll != prev {
                    self.geometry_valid = false;
                }
            }
            PaneId::LogsInspector => match self.inspector_tab {
                InspectorTab::Logs => {
                    let max_off = self.logs.visible_lines().len().saturating_sub(view_h);
                    if delta < 0 {
                        self.logs.follow_tail = false;
                        self.logs.scroll_top =
                            self.logs.scroll_top.min(max_off).saturating_sub(step);
                    } else {
                        self.logs.scroll_top =
                            self.logs.scroll_top.saturating_add(step).min(max_off);
                        if self.logs.scroll_top >= max_off {
                            self.logs.follow_tail = true;
                        }
                    }
                }
                InspectorTab::Env => {
                    let max_off = self.filtered_env_entries().len().saturating_sub(view_h);
                    if delta < 0 {
                        self.env_scroll = self.env_scroll.min(max_off).saturating_sub(step);
                    } else {
                        self.env_scroll = self.env_scroll.saturating_add(step).min(max_off);
                    }
                }
                InspectorTab::InspectMounts => {
                    let max_off = self.inspect_lines().len().saturating_sub(view_h);
                    if delta < 0 {
                        self.inspect_scroll = self.inspect_scroll.min(max_off).saturating_sub(step);
                    } else {
                        self.inspect_scroll = self.inspect_scroll.saturating_add(step).min(max_off);
                    }
                }
            },
            PaneId::Images => {
                let prev = self.image_scroll;
                let max_off = self.images.len().saturating_sub(view_h);
                if delta < 0 {
                    self.image_scroll = self.image_scroll.min(max_off).saturating_sub(step);
                } else {
                    self.image_scroll = self.image_scroll.saturating_add(step).min(max_off);
                }
                if self.image_scroll != prev {
                    self.geometry_valid = false;
                }
            }
            PaneId::NetworksMounts => {
                self.scroll_resources(delta);
            }
            PaneId::TasksPulling => {
                let prev = self.task_scroll;
                let max_off = self.tasks.len().saturating_sub(view_h);
                if delta < 0 {
                    self.task_scroll = self.task_scroll.min(max_off).saturating_sub(step);
                } else {
                    self.task_scroll = self.task_scroll.saturating_add(step).min(max_off);
                }
                if self.task_scroll != prev {
                    self.geometry_valid = false;
                }
            }
            PaneId::LiveStats => {}
        }
    }

    fn alloc_task_id(&mut self) -> u64 {
        let id = self.next_task_id;
        self.next_task_id = self.next_task_id.wrapping_add(1).max(1);
        id
    }

    fn send_cmd(&self, cmd: BackendCommand) -> bool {
        self.cmd_tx
            .as_ref()
            .is_some_and(|tx| tx.try_send(cmd).is_ok())
    }

    fn queue_compose(
        &mut self,
        project: String,
        working_dir: Option<String>,
        config_files: Option<String>,
        action: ComposeAction,
    ) {
        let task_id = self.alloc_task_id();
        let title = format!(
            "compose {} ({})",
            action.label(),
            sanitize_untrusted_text(&project)
        );
        let queued = self.send_cmd(BackendCommand::RunCompose {
            task_id,
            project,
            working_dir,
            config_files,
            action,
        });
        let output = if queued {
            "Queued Compose task..."
        } else {
            "Cannot queue Compose task: Docker command queue is full or disconnected"
        };
        self.tasks.insert(
            0,
            BackgroundTask {
                id: task_id,
                kind: TaskKind::Compose,
                title,
                status: if queued {
                    TaskStatus::Running
                } else {
                    TaskStatus::Failed
                },
                progress_percent: None,
                layers: Vec::new(),
                last_output: output.to_string(),
            },
        );
        self.task_selected = 0;
        self.task_scroll = 0;
        self.status_message = output.to_string();
        self.status_is_error = !queued;
    }

    fn cancel_confirmation(&mut self) {
        if let Some(origin) = self.quit_return.take() {
            self.modal = origin.modal;
            self.help_return = origin.help_return;
            self.help_scroll = origin.help_scroll;
        } else {
            self.modal = Modal::None;
        }
        self.geometry_valid = false;
        self.reconcile_resource_detail();
        self.status_message = "Action cancelled".to_string();
        self.status_is_error = false;
    }

    fn request_quit(&mut self) {
        // Ctrl+Q from help over an existing quit prompt returns to that same prompt.
        if self.quit_return.is_some() {
            self.modal = *self
                .help_return
                .take()
                .expect("help over quit confirmation");
            if let Modal::ConfirmDestructive(dialog) = &mut self.modal {
                dialog.focus_confirm = false;
            }
            self.geometry_valid = false;
            return;
        }
        if self.active_pty_count() == 0 && self.running_compose_count() == 0 {
            self.perform_quit();
            return;
        }
        self.quit_return = Some(QuitReturn {
            modal: std::mem::replace(&mut self.modal, Modal::None),
            help_return: self.help_return.take(),
            help_scroll: self.help_scroll,
        });
        self.modal = Modal::ConfirmDestructive(ConfirmDialog::new(
            "Confirm Quit",
            "Close PTYs and stop Compose? Work may be incomplete.",
            TargetId::Application,
            DestructiveKind::Quit,
        ));
        self.geometry_valid = false;
    }

    fn perform_quit(&mut self) {
        self.quit_return = None;
        self.help_return = None;
        self.modal = Modal::None;
        for id in self.pty_sessions.keys() {
            self.send_cmd(BackendCommand::ClosePty {
                container_id: id.clone(),
            });
        }
        self.send_cmd(BackendCommand::Shutdown);
        self.should_quit = true;
    }
}

fn is_ctrl_char(key: KeyEvent, expected: char) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL)
        && !key.modifiers.contains(KeyModifiers::ALT)
        && match key.code {
            KeyCode::Char(c) => c.eq_ignore_ascii_case(&expected),
            _ => false,
        }
}

fn handle_field_key(field: &mut Field, key: KeyEvent) -> bool {
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);

    if ctrl && !alt {
        match key.code {
            KeyCode::Char('a') | KeyCode::Char('A') => {
                field.select_all();
                return false;
            }
            KeyCode::Char('u') | KeyCode::Char('U') => {
                let changed = !field.text().is_empty();
                field.clear();
                return changed;
            }
            KeyCode::Char('z') | KeyCode::Char('Z') => return field.undo(),
            KeyCode::Char('y') | KeyCode::Char('Y') => return field.redo(),
            _ => return false,
        }
    }

    match key.code {
        KeyCode::Left => {
            field.move_left(shift);
            false
        }
        KeyCode::Right => {
            field.move_right(shift);
            false
        }
        KeyCode::Home => {
            field.move_home(shift);
            false
        }
        KeyCode::End => {
            field.move_end(shift);
            false
        }
        KeyCode::Backspace => field.backspace(),
        KeyCode::Delete => field.delete(),
        KeyCode::Char(ch) if !alt => field.insert_char(ch),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use tokio::sync::mpsc;
    mod dialog_mouse;
    mod mouse_parity;
    mod quit;
    mod resources;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    #[test]
    fn q_quits_each_dashboard_pane_with_or_without_zoom() {
        for pane in '1'..='6' {
            for zoomed in [false, true] {
                let mut app = App::new(Options::default(), None, true, None, None);
                app.handle_resize(120, 36);
                app.handle_key(key(KeyCode::Char(pane)));
                if zoomed {
                    app.handle_key(key(KeyCode::Char('z')));
                }
                app.handle_key(key(KeyCode::Char('q')));
                assert!(app.should_quit, "pane {pane}, zoomed={zoomed}");
            }
        }
    }

    #[test]
    fn q_requires_an_unmodified_dashboard_key_press() {
        let mut app = App::new(Options::default(), None, true, None, None);
        app.handle_resize(120, 36);
        for event in [
            KeyEvent::new(KeyCode::Char('q'), KeyModifiers::ALT),
            KeyEvent::new(KeyCode::Char('q'), KeyModifiers::SHIFT),
            KeyEvent::new(
                KeyCode::Char('q'),
                KeyModifiers::CONTROL | KeyModifiers::ALT,
            ),
            KeyEvent::new(KeyCode::Char('Q'), KeyModifiers::SHIFT),
            KeyEvent::new_with_kind(
                KeyCode::Char('q'),
                KeyModifiers::NONE,
                KeyEventKind::Release,
            ),
        ] {
            app.handle_key(event);
            assert!(!app.should_quit, "{event:?}");
        }
        app.handle_resize(30, 7);
        app.handle_key(key(KeyCode::Char('q')));
        assert!(!app.should_quit, "small-screen guard still requires Ctrl+Q");
        app.handle_key(ctrl('q'));
        assert!(app.should_quit);
    }

    #[test]
    fn q_stays_text_in_filter_and_pull_input_and_returns_from_help() {
        let mut app = App::new(Options::default(), None, true, None, None);
        app.handle_resize(120, 36);
        app.handle_key(key(KeyCode::Char('p')));
        app.handle_key(key(KeyCode::Char('q')));
        assert_eq!(app.modal, Modal::PullImage);
        assert_eq!(app.pull_field.text(), "q");
        assert!(!app.should_quit);

        app.handle_key(key(KeyCode::F(1)));
        assert_eq!(app.modal, Modal::Help);
        app.handle_key(key(KeyCode::Char('q')));
        assert_eq!(app.modal, Modal::PullImage);
        assert_eq!(app.pull_field.text(), "q");
        assert!(!app.should_quit);
        app.handle_key(key(KeyCode::Esc));

        app.handle_key(ctrl('f'));
        app.handle_key(key(KeyCode::Char('q')));
        assert!(app.filter_editing);
        assert_eq!(app.filter_field.text(), "q");
        assert_eq!(app.logs.filter_query, "q");
        assert!(!app.should_quit);
        app.handle_key(key(KeyCode::F(1)));
        assert_eq!(app.modal, Modal::Help);
        app.handle_key(key(KeyCode::Char('q')));
        assert_eq!(app.modal, Modal::None);
        assert!(app.filter_editing);
        app.handle_key(key(KeyCode::Char('q')));
        assert_eq!(app.filter_field.text(), "qq");
        assert_eq!(app.logs.filter_query, "qq");
        assert!(!app.should_quit);

        app.handle_key(key(KeyCode::Esc));
        app.handle_key(key(KeyCode::Char('q')));
        assert!(
            app.should_quit,
            "an applied filter is not a text-editing context"
        );
    }

    #[test]
    fn dashboard_quit_confirms_before_closing_minimized_pty() {
        for quit_key in [key(KeyCode::Char('q')), ctrl('q')] {
            let (tx, mut rx) = mpsc::channel(16);
            let mut app = App::new(Options::default(), None, true, None, Some(tx)).with_demo_data();
            app.handle_resize(120, 36);
            app.handle_key(key(KeyCode::Char('b')));
            let id = match &app.modal {
                Modal::PtyBash { container_id } => container_id.clone(),
                other => panic!("expected PTY modal, got {other:?}"),
            };
            assert!(matches!(rx.try_recv(), Ok(BackendCommand::OpenPty { .. })));
            app.handle_key(ctrl('g'));
            assert_eq!(app.modal, Modal::None);
            assert!(app.pty_sessions[&id].minimized);
            app.handle_key(quit_key);
            assert!(!app.should_quit);
            assert!(matches!(&app.modal, Modal::ConfirmDestructive(dialog)
                if dialog.kind == DestructiveKind::Quit && !dialog.focus_confirm));
            assert!(rx.try_recv().is_err());
            app.handle_key(key(KeyCode::Enter));
            assert!(!app.should_quit);
            assert_eq!(app.modal, Modal::None);
            assert!(app.pty_sessions[&id].minimized);
            assert!(rx.try_recv().is_err());
            app.handle_key(quit_key);
            app.handle_key(key(KeyCode::Tab));
            app.handle_key(key(KeyCode::Enter));
            assert!(app.should_quit);
            assert!(matches!(
                rx.try_recv(),
                Ok(BackendCommand::ClosePty { container_id }) if container_id == id
            ));
            assert!(matches!(rx.try_recv(), Ok(BackendCommand::Shutdown)));
            assert!(rx.try_recv().is_err());
        }
    }

    #[test]
    fn bento_navigation_numbers_tab_and_zoom() {
        let mut app = App::new(Options::default(), None, true, None, None).with_demo_data();
        assert_eq!(app.focused_pane, PaneId::Explorer);

        app.handle_key(key(KeyCode::Char('3')));
        assert_eq!(app.focused_pane, PaneId::LogsInspector);

        app.handle_key(key(KeyCode::Tab));
        assert_eq!(app.focused_pane, PaneId::Images);

        app.handle_key(key(KeyCode::BackTab));
        assert_eq!(app.focused_pane, PaneId::LogsInspector);

        app.handle_key(key(KeyCode::Char('6')));
        assert_eq!(app.focused_pane, PaneId::TasksPulling);

        // Toggle Zoom with 'z' and restore with Esc.
        app.handle_key(key(KeyCode::Char('z')));
        assert_eq!(app.zoomed_pane, Some(PaneId::TasksPulling));

        app.handle_key(key(KeyCode::Esc));
        assert_eq!(app.zoomed_pane, None);
    }

    #[test]
    fn destructive_confirm_defaults_to_cancel_and_honors_36x8_guard() {
        let (tx, mut rx) = mpsc::channel(16);
        let mut app = App::new(Options::default(), None, true, None, Some(tx)).with_demo_data();
        app.handle_resize(120, 36);

        // Trigger Remove Container ('d') in Explorer.
        app.handle_key(key(KeyCode::Char('d')));
        match &app.modal {
            Modal::ConfirmDestructive(dlg) => {
                assert!(
                    !dlg.focus_confirm,
                    "destructive confirmation dialog MUST start with Cancel focused"
                );
                assert!(matches!(dlg.target, TargetId::Container { .. }));
            }
            other => panic!("expected ConfirmDestructive modal, got {other:?}"),
        }

        // Pressing Enter immediately with default focus MUST cancel without sending Remove!
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.modal, Modal::None);
        assert!(rx.try_recv().is_err());

        // Re-open dialog, shrink terminal below 36x8, and verify confirmation is blocked!
        app.handle_key(key(KeyCode::Char('d')));
        app.handle_resize(30, 7);
        app.handle_key(key(KeyCode::Tab));
        app.handle_key(key(KeyCode::Enter));
        app.handle_key(key(KeyCode::Char('y')));
        // Still open and NO destructive command sent!
        assert!(matches!(app.modal, Modal::ConfirmDestructive(_)));
        assert!(rx.try_recv().is_err());

        // Esc still cancels even on tiny screen.
        app.handle_key(key(KeyCode::Esc));
        assert_eq!(app.modal, Modal::None);

        // Restore size to 120x36, open dialog, move focus to Confirm, press Enter -> executes!
        app.handle_resize(120, 36);
        app.handle_key(key(KeyCode::Char('d')));
        app.handle_key(key(KeyCode::Tab));
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.modal, Modal::None);
        let cmd = rx.try_recv().expect("expected remove lifecycle command");
        assert!(matches!(
            cmd,
            BackendCommand::ContainerLifecycle {
                action: LifecycleAction::Remove {
                    remove_volumes: false,
                    ..
                },
                ..
            }
        ));
    }

    #[test]
    fn floating_pty_ctrl_g_hides_and_b_resumes_and_forwards_keys() {
        let (tx, mut rx) = mpsc::channel(16);
        let mut app = App::new(Options::default(), None, true, None, Some(tx)).with_demo_data();
        app.handle_resize(120, 36);

        // Press 'b' on running container `api-gateway` -> opens Modal::PtyBash.
        app.handle_key(key(KeyCode::Char('b')));
        let opened_id = match &app.modal {
            Modal::PtyBash { container_id } => container_id.clone(),
            other => panic!("expected Modal::PtyBash, got {other:?}"),
        };
        assert!(matches!(rx.try_recv(), Ok(BackendCommand::OpenPty { .. })));

        // Typing 'q' inside PTY must NOT quit TUI; it forwards bytes via PtyInput.
        app.handle_key(key(KeyCode::Char('q')));
        assert!(!app.should_quit);
        assert!(matches!(
            rx.try_recv(),
            Ok(BackendCommand::PtyInput { data, .. }) if data == b"q"
        ));

        app.handle_key(ctrl('q'));
        assert!(!app.should_quit);
        assert!(matches!(
            rx.try_recv(),
            Ok(BackendCommand::PtyInput { data, .. }) if data == b"\x11"
        ));

        // Pressing Ctrl+G hides/minimizes PTY without closing session.
        app.handle_key(ctrl('g'));
        assert_eq!(app.modal, Modal::None);
        assert!(app.pty_sessions.get(&opened_id).unwrap().minimized);
        assert_eq!(app.active_pty_count(), 1);

        // Pressing 'b' again resumes the exact same session cleanly.
        app.handle_key(key(KeyCode::Char('b')));
        assert_eq!(
            app.modal,
            Modal::PtyBash {
                container_id: opened_id.clone()
            }
        );
        assert!(!app.pty_sessions.get(&opened_id).unwrap().minimized);
    }

    #[test]
    fn stale_generation_backend_events_are_discarded() {
        let mut app = App::new(Options::default(), None, true, None, None).with_demo_data();
        app.selection_gen = 5;
        let before_cpu = app.stats.current.cpu_percent;
        let before_logs = app.logs.visible_lines().len();

        // Stale stats (gen 4 != 5) must be ignored.
        app.apply_backend_event(BackendEvent::ContainerStatsSample {
            generation: 4,
            sample: ContainerStatsSnapshot {
                cpu_percent: 99.9,
                ..ContainerStatsSnapshot::default()
            },
        });
        assert!((app.stats.current.cpu_percent - before_cpu).abs() < f64::EPSILON);

        // Stale log line (gen 4 != 5) must be ignored.
        app.apply_backend_event(BackendEvent::ContainerLogLine {
            generation: 4,
            timestamp: None,
            line: "stale container log".to_string(),
            is_stderr: false,
        });
        assert_eq!(app.logs.visible_lines().len(), before_logs);

        // Matching generation (gen 5 == 5) is applied.
        app.apply_backend_event(BackendEvent::ContainerStatsSample {
            generation: 5,
            sample: ContainerStatsSnapshot {
                cpu_percent: 42.5,
                ..ContainerStatsSnapshot::default()
            },
        });
        assert!((app.stats.current.cpu_percent - 42.5).abs() < f64::EPSILON);

        app.apply_backend_event(BackendEvent::ContainerLogLine {
            generation: 5,
            timestamp: None,
            line: "fresh container log".to_string(),
            is_stderr: false,
        });
        assert_eq!(app.logs.visible_lines().len(), before_logs + 1);
    }

    #[test]
    fn reconnect_restores_selected_telemetry_and_rejects_pre_disconnect_events() {
        let (tx, mut rx) = mpsc::channel(16);
        let mut app = App::new(Options::default(), None, true, None, Some(tx)).with_demo_data();
        app.daemon_connected = true;
        let selected = app.selected_container_id.clone();
        let old_generation = app.selection_gen;
        assert!(selected.is_some());
        app.apply_backend_event(BackendEvent::DaemonError {
            host: "unix:///test.sock".to_string(),
            message: "Docker event stream closed".to_string(),
        });
        assert!(!app.daemon_connected);
        assert_eq!(app.selected_container_id, selected);
        assert!(app.logs.visible_lines().is_empty());
        assert_eq!(app.stats.current.cpu_percent, 0.0);
        assert!(matches!(
            rx.try_recv(),
            Ok(BackendCommand::SelectContainer { generation, .. })
                if generation != old_generation
        ));

        app.apply_backend_event(BackendEvent::DaemonConnected {
            host: "unix:///test.sock".to_string(),
            version: "27.0.0".to_string(),
        });
        assert!(app.daemon_connected);
        assert_eq!(app.selected_container_id, selected);
        assert!(matches!(
            rx.try_recv(),
            Ok(BackendCommand::SelectContainer { container_id, generation })
                if container_id == selected && generation == app.selection_gen
        ));
        app.apply_backend_event(BackendEvent::ContainerLogLine {
            generation: old_generation,
            timestamp: None,
            line: "old connection".to_string(),
            is_stderr: false,
        });
        assert!(app.logs.visible_lines().is_empty());
        app.apply_backend_event(BackendEvent::ContainerLogLine {
            generation: app.selection_gen,
            timestamp: None,
            line: "reconnected".to_string(),
            is_stderr: false,
        });
        assert_eq!(app.logs.visible_lines()[0].raw_sanitized, "reconnected");
        assert!(
            rx.try_recv().is_err(),
            "mutating commands must not be replayed"
        );
    }

    #[test]
    fn clean_startup_auto_expands_and_selects_first_live_container() {
        let (tx, mut rx) = mpsc::channel(16);
        let mut app = App::new(Options::default(), None, true, None, Some(tx));
        assert!(app.containers.is_empty());
        assert!(app.images.is_empty());
        assert!(app.tasks.is_empty());
        assert_eq!(app.selected_container_id, None);

        app.apply_backend_event(BackendEvent::SnapshotUpdated {
            disk_usage: None,
            containers: vec![ContainerSummary {
                id: "live-cid-001".to_string(),
                short_id: "live-cid".to_string(),
                name: "web-live".to_string(),
                image: "nginx:latest".to_string(),
                state: "running".to_string(),
                status: "Up 1 minute".to_string(),
                healthy_or_zero_exit: true,
                ports_summary: ":80->80/tcp".to_string(),
                compose_project: Some("prod-stack".to_string()),
                compose_service: Some("web".to_string()),
                compose_working_dir: Some("/srv/prod".to_string()),
                compose_config_files: Some("/srv/prod/compose.yaml".to_string()),
            }],
            images: Vec::new(),
            reclaimable_bytes: 0,
        });

        assert!(app.expanded_projects.contains("prod-stack"));
        assert_eq!(app.selected_container_id.as_deref(), Some("live-cid-001"));
        assert!(matches!(
            app.explorer_items.get(app.explorer_selected),
            Some(ExplorerItem::Container(index)) if app.containers[*index].id == "live-cid-001"
        ));
        assert!(matches!(
            rx.try_recv(),
            Ok(BackendCommand::SelectContainer {
                container_id: Some(ref id),
                generation: 1,
            }) if id == "live-cid-001"
        ));
    }

    #[test]
    fn images_arrow_keys_auto_scroll_viewport_up_and_down() {
        let mut app = App::new(Options::default(), None, true, None, None);
        app.handle_resize(120, 36);
        app.images = (0..15)
            .map(|i| ImageSummary {
                id: format!("sha256:{i:012}"),
                short_id: format!("{i:012}"),
                repo_tag: format!("repo/image-{i:02}:latest"),
                size_bytes: 10_000_000 * (i as u64 + 1),
                in_use: false,
                dangling: false,
            })
            .collect();
        app.focused_pane = PaneId::Images;

        let view_h = app.pane_viewport_rows(PaneId::Images);
        assert_eq!(
            view_h, 5,
            "default bottom_row_height=7 minus 2 borders = 5 rows"
        );

        // Move down through the entire list: selection must always remain within [scroll, scroll + view_h).
        for expected in 1..15 {
            app.handle_key(key(KeyCode::Down));
            assert_eq!(app.image_selected, expected);
            assert!(
                app.image_selected >= app.image_scroll
                    && app.image_selected < app.image_scroll + view_h,
                "Down step {expected}: selected={} outside [{}..{})",
                app.image_selected,
                app.image_scroll,
                app.image_scroll + view_h
            );
        }
        assert_eq!(app.image_scroll, 15 - view_h);

        // Move back up to top: scroll follows upward as soon as selection crosses top of viewport.
        for expected in (0..14).rev() {
            app.handle_key(key(KeyCode::Up));
            assert_eq!(app.image_selected, expected);
            assert!(
                app.image_selected >= app.image_scroll
                    && app.image_selected < app.image_scroll + view_h,
                "Up step {expected}: selected={} outside [{}..{})",
                app.image_selected,
                app.image_scroll,
                app.image_scroll + view_h
            );
        }
        assert_eq!(app.image_scroll, 0);

        // PageDown, End, PageUp, Home also keep selection in viewport.
        app.handle_key(key(KeyCode::PageDown));
        assert_eq!(app.image_selected, view_h);
        assert_eq!(app.image_scroll, 1);

        app.handle_key(key(KeyCode::End));
        assert_eq!(app.image_selected, 14);
        assert_eq!(app.image_scroll, 15 - view_h);

        app.handle_key(key(KeyCode::PageUp));
        assert_eq!(app.image_selected, 14 - view_h);
        assert!(app.image_selected >= app.image_scroll);

        app.handle_key(key(KeyCode::Home));
        assert_eq!(app.image_selected, 0);
        assert_eq!(app.image_scroll, 0);
    }

    #[test]
    fn lifecycle_events_refresh_only_selected_telemetry_and_invalidate_old_samples() {
        let (tx, mut rx) = mpsc::channel(16);
        let mut app = App::new(Options::default(), None, true, None, Some(tx)).with_demo_data();
        app.daemon_connected = true;
        let selected = app.selected_container_id.clone().unwrap();
        let generation = app.selection_gen;
        app.logs
            .push_raw_line(None, "retained before lifecycle event", false);
        app.apply_backend_event(BackendEvent::ContainerStateChanged {
            container_id: "unselected-container".to_string(),
        });
        assert_eq!(app.selection_gen, generation);
        assert!(!app.logs.visible_lines().is_empty());
        assert!(rx.try_recv().is_err());

        app.apply_backend_event(BackendEvent::ContainerStateChanged {
            container_id: selected.clone(),
        });
        assert!(app.logs.visible_lines().is_empty());
        assert_ne!(app.selection_gen, generation);
        assert!(matches!(
            rx.try_recv(),
            Ok(BackendCommand::SelectContainer { container_id: Some(id), generation: next })
                if id == selected && next == app.selection_gen
        ));
        app.apply_backend_event(BackendEvent::ContainerStatsSample {
            generation,
            sample: ContainerStatsSnapshot {
                cpu_percent: 99.0,
                ..Default::default()
            },
        });
        assert_eq!(app.stats.current.cpu_percent, 0.0);

        app.daemon_connected = false;
        let generation = app.selection_gen;
        app.apply_backend_event(BackendEvent::ContainerStateChanged {
            container_id: selected,
        });
        assert_eq!(app.selection_gen, generation);
        assert!(rx.try_recv().is_err());
    }
}
