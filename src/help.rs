//! Static runtime shortcut catalog and CLI help text for Dockenk (`donk`).

/// Single shortcut binding entry displayed in the `F1` help overlay.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct HelpItem {
    pub key: &'static str,
    pub description: &'static str,
}

/// Logical group of shortcuts matching `docs/DESIGN.md` Section 7.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct HelpSection {
    pub title: &'static str,
    pub items: &'static [HelpItem],
}

const GLOBAL_ITEMS: &[HelpItem] = &[
    HelpItem {
        key: "F1 / ?",
        description: "Open full help modal (Esc or F1 returns to previous context/modal)",
    },
    HelpItem {
        key: "q / Ctrl+Q",
        description: "Quit dashboard (Cancel-focused confirmation for live PTY/Compose work)",
    },
    HelpItem {
        key: "F10 / Tab",
        description: "Focus next Bento card (1 -> 2 -> 3 -> 4 -> 5 -> 6 -> 1)",
    },
    HelpItem {
        key: "Shift+F10 / Shift+Tab",
        description: "Focus previous Bento card",
    },
    HelpItem {
        key: "1 .. 6",
        description: "Jump directly to Explorer, Stats, Logs, Images, Networks, or Tasks",
    },
    HelpItem {
        key: "z",
        description: "Toggle single-card Zoom (100% body area <-> 6-card Bento grid)",
    },
    HelpItem {
        key: "Alt+Shift+Left/Right",
        description: "Move vertical divider by 2 columns",
    },
    HelpItem {
        key: "Alt+Shift+Up/Down",
        description: "Resize bottom Bento row height by 1 row",
    },
    HelpItem {
        key: "Alt+P",
        description: "Open Appearance dialog (Theme, Color Mode, Icon Profile)",
    },
    HelpItem {
        key: "F5",
        description: "Force immediate Docker snapshot refresh",
    },
    HelpItem {
        key: "Esc",
        description: "Close modal/dialog, clear filter input, or exit Zoom mode",
    },
];

const EXPLORER_ITEMS: &[HelpItem] = &[
    HelpItem {
        key: "Up/Down or j/k",
        description: "Navigate Compose project headers and container rows",
    },
    HelpItem {
        key: "Right/Left or Space",
        description: "Expand or collapse Compose project or standalone group",
    },
    HelpItem {
        key: "Enter",
        description: "Toggle Compose group or inspect selected container",
    },
    HelpItem {
        key: "/",
        description: "Filter Explorer containers (name/image/state); Enter jumps to the first match, Esc clears",
    },
    HelpItem {
        key: "s",
        description: "Start selected container or Compose stack (refused when already running)",
    },
    HelpItem {
        key: "x / S",
        description: "Stop selected container or Compose stack",
    },
    HelpItem {
        key: "r",
        description: "Restart selected container or Compose stack",
    },
    HelpItem {
        key: "u",
        description: "Pause or unpause selected container",
    },
    HelpItem {
        key: "K",
        description: "Kill (SIGKILL) selected container (confirmation dialog, default Cancel)",
    },
    HelpItem {
        key: "d / Delete",
        description: "Remove selected container (confirmation dialog, default Cancel)",
    },
    HelpItem {
        key: "c",
        description: "Open Docker Compose quick actions (up -d, down, restart, pull, build)",
    },
    HelpItem {
        key: "b",
        description: "Open or resume Floating PTY Bash Terminal (exec -it) on running container",
    },
];

const LOGS_INSPECTOR_ITEMS: &[HelpItem] = &[
    HelpItem {
        key: "[ / ] or Alt+Left/Right",
        description: "Switch internal tabs: Logs <-> Env <-> Inspect/Mounts",
    },
    HelpItem {
        key: "Up/Down/PgUp/PgDn/Home/End",
        description: "Scroll logs or JSON inspector (g top, G bottom)",
    },
    HelpItem {
        key: "Left / Right",
        description: "Scroll horizontally across long log or JSON lines",
    },
    HelpItem {
        key: "f",
        description: "Toggle Follow / Tail mode (ON/OFF)",
    },
    HelpItem {
        key: "j",
        description: "Toggle JSON pretty-print for JSON log lines",
    },
    HelpItem {
        key: "w",
        description: "Toggle word wrap in log viewport",
    },
    HelpItem {
        key: "t",
        description: "Toggle Docker log timestamps",
    },
    HelpItem {
        key: "/ or Ctrl+F",
        description: "Open literal filter/search (Enter/F3 next, Shift+F3 previous)",
    },
    HelpItem {
        key: "m",
        description: "Toggle sensitive value masking (PASSWORD/SECRET/TOKEN/KEY) in Env tab",
    },
    HelpItem {
        key: "y",
        description: "Copy the selected Logs line or Env row (KEY=VALUE) via OSC 52",
    },
    HelpItem {
        key: "Ctrl+L",
        description: "Insert visual cleared marker in local log viewport",
    },
];

const RESOURCES_TASKS_ITEMS: &[HelpItem] = &[
    HelpItem {
        key: "p",
        description: "Open Pull Image dialog (repository:tag with per-layer progress)",
    },
    HelpItem {
        key: "d / Delete (Images)",
        description: "Remove selected image (confirmation dialog, default Cancel)",
    },
    HelpItem {
        key: "P",
        description: "Targeted prune menu (Images / stopped Containers / Networks / System), confirmation defaults to Cancel",
    },
    HelpItem {
        key: "[ / ] or Alt+Left/Right (Networks & Mounts)",
        description: "Switch Context / global Networks / global Volumes (read-only inventory)",
    },
    HelpItem {
        key: "Up/Down/PgUp/PgDn/Home/End, Enter (Networks/Volumes)",
        description: "Select a resource and open stable-target details; click a row for details",
    },
    HelpItem {
        key: "F5 / click [F5]",
        description: "Refresh Docker inventory, retaining cached resources on endpoint errors",
    },
    HelpItem {
        key: "Esc / click [Esc] Close (resource details)",
        description: "Close details; Left/Right scroll long values; F1 opens Help without losing position",
    },
    HelpItem {
        key: "Enter (Context)",
        description: "Show selected container's first network or host mount in Status",
    },
    HelpItem {
        key: "x (Tasks & Pulling)",
        description: "Cancel active background task (with confirmation)",
    },
];

const FLOATING_PTY_ITEMS: &[HelpItem] = &[
    HelpItem {
        key: "Standard keys & Ctrl+*",
        description: "Forwarded transparently to container PTY (/bin/bash or /bin/sh)",
    },
    HelpItem {
        key: "Ctrl+G",
        description: "Hide / minimize Floating Terminal to background (shell stays alive)",
    },
    HelpItem {
        key: "F1",
        description: "Open help overlay above Floating Terminal",
    },
    HelpItem {
        key: "Shift+PgUp / Shift+PgDn",
        description: "Scroll virtual vt100 scrollback buffer (2,000 lines)",
    },
    HelpItem {
        key: "exit or Ctrl+D",
        description: "Terminate container shell and close Floating Terminal",
    },
];

const HELP_SECTIONS: &[HelpSection] = &[
    HelpSection {
        title: "Global & Bento Layout",
        items: GLOBAL_ITEMS,
    },
    HelpSection {
        title: "Explorer (Card 1) — Containers & Compose",
        items: EXPLORER_ITEMS,
    },
    HelpSection {
        title: "Live Logs & Inspector (Card 3)",
        items: LOGS_INSPECTOR_ITEMS,
    },
    HelpSection {
        title: "Images, Networks & Tasks (Cards 4, 5, 6)",
        items: RESOURCES_TASKS_ITEMS,
    },
    HelpSection {
        title: "Floating PTY Bash Terminal [b]",
        items: FLOATING_PTY_ITEMS,
    },
];

/// Returns the static catalog of runtime shortcuts grouped by area.
pub fn help_sections() -> &'static [HelpSection] {
    HELP_SECTIONS
}

const CLI_HELP_TEXT: &str = "\
Dockenk (donk) — Docker & Docker Compose Terminal Cockpit

USAGE:
    donk [OPTIONS]
    donk update [--check]

OPTIONS:
    -h, --help                          Print this help message and exit
    -V, --version                       Print version information and exit
        --host <URI>                    Docker daemon URI (unix://, http://, https://, tcp://)
        --theme <dark|light|terminal>   Select color theme (default: dark)
        --colors <auto|truecolor|256|16|none>
                                        Select terminal color mode (alias: --color)
        --icons <nerd|unicode|ascii>    Select icon profile (default: nerd)
        --config <PATH>                 Load preferences from an explicit TOML file
        --save-config                   Save effective preferences to config.toml and exit
        --no-config                     Ignore saved user configuration on startup

UPDATE:
    donk update            Check the latest GitHub Release and replace this binary
                           when a newer version exists (SHA-256 verified, atomically)
    donk update --check    Print installed vs latest version only
    GITHUB_TOKEN / GH_TOKEN is used for private repositories.

CONFIG FILE:
    $XDG_CONFIG_HOME/dockenk/config.toml (or ~/.config/dockenk/config.toml)

DOCKER CONNECTION:
    Host priority: --host > DOCKER_HOST > config.toml host > local socket.
    HTTPS always verifies TLS. TCP uses verified TLS when DOCKER_TLS_VERIFY
    or DOCKER_TLS is nonempty; explicit HTTP remains unencrypted.
    TLS files: ca.pem, cert.pem, key.pem in DOCKER_CERT_PATH, DOCKER_CONFIG,
    or ~/.docker (in that order). SSH endpoints are not supported.

KEY RUNTIME SHORTCUTS:
    F1 / ?              Open full interactive help overlay
    q / Ctrl+Q          Quit dashboard; confirm if PTY/Compose work is active
    Tab / F10 / 1..6    Switch focus across the 6 Bento cards
    z                   Toggle single-card Zoom
    Alt+P               Open Appearance dialog (Theme, Colors, Icons)
    s / x / r / u       Start / Stop / Restart / Pause container or stack
    K / d               Kill / Remove container or image (confirmation)
    c                   Docker Compose menu (up -d, down, restart, pull, build)
    b                   Open / resume Floating PTY Bash Terminal (Ctrl+G to hide)
    [ / ]               Switch Logs / Env / Inspect/Mounts tabs
    [ / ] (card 5)      Switch Context / global Networks / global Volumes (read-only)
    Enter / F5          Resource details / refresh Docker inventory
    / / Ctrl+F          Filter logs or inspector entries
    p / P               Pull image / Prune unused resources
";

/// Returns static CLI `--help` output for `donk`.
pub fn cli_help_text() -> &'static str {
    CLI_HELP_TEXT
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_catalog_and_cli_text_are_non_empty_and_cover_core_bindings() {
        let sections = help_sections();
        assert_eq!(sections.len(), 5);
        for section in sections {
            assert!(!section.title.is_empty());
            assert!(!section.items.is_empty());
            for item in section.items {
                assert!(!item.key.is_empty());
                assert!(!item.description.is_empty());
            }
        }

        let cli = cli_help_text();
        assert!(cli.contains("donk"));
        assert!(!cli.contains("dkn"));
        assert!(cli.contains("--host"));
        assert!(cli.contains("--theme"));
        assert!(cli.contains("--colors"));
        assert!(cli.contains("--icons"));
        assert!(cli.contains("--save-config"));
        assert!(cli.contains("--no-config"));
        assert!(cli.contains("Ctrl+G"));
    }
}
