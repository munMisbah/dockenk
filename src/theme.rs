//! Semantic color themes, capability degradation, icon profiles, and image classification.
//!
//! Dockenk inherits Notefart's `Color::Reset` canvas transparency and contrast-checked
//! palettes (`Dark`, `Light`, `Terminal`), while setting `IconMode::Nerd` as the runtime
//! default for instant recognition of Docker objects and container runtimes.

use std::{env, ffi::OsStr, str::FromStr};

use ratatui::style::{Color, Modifier, Style};

/// Visual theme family selected explicitly by user options.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum ThemeKind {
    #[default]
    Dark,
    Light,
    Terminal,
}

impl FromStr for ThemeKind {
    type Err = &'static str;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s.eq_ignore_ascii_case("dark") {
            Ok(Self::Dark)
        } else if s.eq_ignore_ascii_case("light") {
            Ok(Self::Light)
        } else if s.eq_ignore_ascii_case("terminal") {
            Ok(Self::Terminal)
        } else {
            Err("invalid theme (expected dark, light, or terminal)")
        }
    }
}

impl ThemeKind {
    /// Canonical preference name accepted by [`FromStr`].
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
            Self::Terminal => "terminal",
        }
    }

    /// Advances to the next theme in cycle order.
    pub const fn next(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Terminal,
            Self::Terminal => Self::Dark,
        }
    }

    /// Moves to the previous theme in cycle order.
    pub const fn prev(self) -> Self {
        match self {
            Self::Dark => Self::Terminal,
            Self::Light => Self::Dark,
            Self::Terminal => Self::Light,
        }
    }
}

/// Terminal color capability mode.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum ColorMode {
    #[default]
    Auto,
    Truecolor,
    Ansi256,
    Ansi16,
    None,
}

impl FromStr for ColorMode {
    type Err = &'static str;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s.eq_ignore_ascii_case("auto") {
            Ok(Self::Auto)
        } else if s.eq_ignore_ascii_case("truecolor")
            || s.eq_ignore_ascii_case("24bit")
            || s.eq_ignore_ascii_case("rgb")
        {
            Ok(Self::Truecolor)
        } else if s.eq_ignore_ascii_case("256") || s.eq_ignore_ascii_case("ansi256") {
            Ok(Self::Ansi256)
        } else if s.eq_ignore_ascii_case("16") || s.eq_ignore_ascii_case("ansi16") {
            Ok(Self::Ansi16)
        } else if s.eq_ignore_ascii_case("none") {
            Ok(Self::None)
        } else {
            Err("invalid color mode (expected auto, truecolor, 256, 16, or none)")
        }
    }
}

impl ColorMode {
    /// Canonical preference name accepted by [`FromStr`].
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Truecolor => "truecolor",
            Self::Ansi256 => "256",
            Self::Ansi16 => "16",
            Self::None => "none",
        }
    }

    /// Advances to the next color capability mode in cycle order.
    pub const fn next(self) -> Self {
        match self {
            Self::Auto => Self::Truecolor,
            Self::Truecolor => Self::Ansi256,
            Self::Ansi256 => Self::Ansi16,
            Self::Ansi16 => Self::None,
            Self::None => Self::Auto,
        }
    }

    /// Moves to the previous color capability mode in cycle order.
    pub const fn prev(self) -> Self {
        match self {
            Self::Auto => Self::None,
            Self::Truecolor => Self::Auto,
            Self::Ansi256 => Self::Truecolor,
            Self::Ansi16 => Self::Ansi256,
            Self::None => Self::Ansi16,
        }
    }
}

/// Icon rendering profile. Dockenk defaults to Nerd Fonts v3.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum IconMode {
    #[default]
    Nerd,
    Unicode,
    Ascii,
}

impl FromStr for IconMode {
    type Err = &'static str;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s.eq_ignore_ascii_case("nerd") {
            Ok(Self::Nerd)
        } else if s.eq_ignore_ascii_case("unicode") {
            Ok(Self::Unicode)
        } else if s.eq_ignore_ascii_case("ascii") {
            Ok(Self::Ascii)
        } else {
            Err("invalid icon profile (expected nerd, unicode, or ascii)")
        }
    }
}

impl IconMode {
    /// Canonical preference name accepted by [`FromStr`].
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Nerd => "nerd",
            Self::Unicode => "unicode",
            Self::Ascii => "ascii",
        }
    }

    /// Advances to the next icon profile in cycle order.
    pub const fn next(self) -> Self {
        match self {
            Self::Nerd => Self::Unicode,
            Self::Unicode => Self::Ascii,
            Self::Ascii => Self::Nerd,
        }
    }

    /// Moves to the previous icon profile in cycle order.
    pub const fn prev(self) -> Self {
        match self {
            Self::Nerd => Self::Ascii,
            Self::Unicode => Self::Nerd,
            Self::Ascii => Self::Unicode,
        }
    }
}

/// Theme, color, and icon options resolved from defaults, user configuration, and CLI flags.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub struct Options {
    pub theme: ThemeKind,
    pub colors: ColorMode,
    pub icons: IconMode,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            theme: ThemeKind::Dark,
            colors: ColorMode::Auto,
            icons: IconMode::Nerd,
        }
    }
}

/// Semantic syntax token categories for logs, JSON inspector, and network/mount metadata.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum SyntaxToken {
    Plain,
    Comment,
    Keyword,
    String,
    Number,
    Function,
    Type,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
struct SyntaxPalette {
    plain: Color,
    comment: Color,
    keyword: Color,
    string: Color,
    number: Color,
    function: Color,
    ty: Color,
}

/// Precomputed UI and syntax color palette ready for per-frame rendering.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct Theme {
    pub canvas: Color,
    pub fg: Color,
    pub muted: Color,
    pub border: Color,
    pub accent: Color,
    pub selection: Color,
    pub success: Color,
    pub warning: Color,
    pub error: Color,
    syntax: SyntaxPalette,
    pub uses_reverse_cues: bool,
}

impl Theme {
    /// Builds a precomputed theme palette for `kind` and `mode`.
    ///
    /// When `mode` is [`ColorMode::Auto`], environment variables (`NO_COLOR`,
    /// `TERM`, `COLORTERM`) are inspected when the palette is built, not per frame.
    /// Explicit non-`Auto` modes always override the environment.
    pub fn new(kind: ThemeKind, mode: ColorMode) -> Self {
        let resolved = if mode == ColorMode::Auto {
            let no_color = env::var_os("NO_COLOR");
            let term = env::var_os("TERM");
            let colorterm = env::var_os("COLORTERM");
            resolve_color_mode(
                mode,
                no_color.as_deref(),
                term.as_deref().and_then(OsStr::to_str),
                colorterm.as_deref().and_then(OsStr::to_str),
            )
        } else {
            mode
        };
        Self::from_resolved(kind, resolved)
    }

    /// Builds a palette from an already-resolved [`ColorMode`].
    pub const fn from_resolved(kind: ThemeKind, resolved: ColorMode) -> Self {
        match (kind, resolved) {
            (_, ColorMode::None) => PALETTE_NONE,
            (ThemeKind::Terminal, _) => PALETTE_TERMINAL,
            (ThemeKind::Dark, ColorMode::Truecolor) => PALETTE_DARK_TRUECOLOR,
            (ThemeKind::Light, ColorMode::Truecolor) => PALETTE_LIGHT_TRUECOLOR,
            (ThemeKind::Dark, ColorMode::Ansi256) => PALETTE_DARK_256,
            (ThemeKind::Light, ColorMode::Ansi256) => PALETTE_LIGHT_256,
            (ThemeKind::Dark, ColorMode::Ansi16 | ColorMode::Auto) => PALETTE_DARK_16,
            (ThemeKind::Light, ColorMode::Ansi16 | ColorMode::Auto) => PALETTE_LIGHT_16,
        }
    }

    /// Returns the precomputed foreground color for a semantic syntax token.
    pub const fn syntax(&self, token: SyntaxToken) -> Color {
        match token {
            SyntaxToken::Plain => self.syntax.plain,
            SyntaxToken::Comment => self.syntax.comment,
            SyntaxToken::Keyword => self.syntax.keyword,
            SyntaxToken::String => self.syntax.string,
            SyntaxToken::Number => self.syntax.number,
            SyntaxToken::Function => self.syntax.function,
            SyntaxToken::Type => self.syntax.ty,
        }
    }

    /// Style for selected rows and active tabs.
    ///
    /// Uses `Modifier::REVERSED` in monochrome, ANSI 16, and `Terminal` modes
    /// where explicit background contrast cannot be relied on.
    pub fn selection_style(&self) -> Style {
        let style = Style::default().fg(self.fg).bg(self.selection);
        if self.uses_reverse_cues {
            style.add_modifier(Modifier::REVERSED)
        } else {
            style
        }
    }

    /// Style for focused controls, adding bold weight over [`Self::selection_style`].
    pub fn focus_style(&self) -> Style {
        self.selection_style().add_modifier(Modifier::BOLD)
    }
}

fn resolve_color_mode(
    mode: ColorMode,
    no_color: Option<&OsStr>,
    term: Option<&str>,
    colorterm: Option<&str>,
) -> ColorMode {
    if mode != ColorMode::Auto {
        return mode;
    }
    if no_color.is_some_and(|value| !value.is_empty()) {
        return ColorMode::None;
    }
    if term.is_some_and(|value| value.trim().eq_ignore_ascii_case("dumb")) {
        return ColorMode::None;
    }
    if colorterm.is_some_and(|value| {
        let trimmed = value.trim();
        trimmed.eq_ignore_ascii_case("truecolor") || trimmed.eq_ignore_ascii_case("24bit")
    }) {
        return ColorMode::Truecolor;
    }
    if term.is_some_and(|value| {
        value
            .as_bytes()
            .windows(8)
            .any(|window| window.eq_ignore_ascii_case(b"256color"))
    }) {
        return ColorMode::Ansi256;
    }
    ColorMode::Ansi16
}

// Notefart Dark foregrounds and selection over the terminal's default canvas.
const PALETTE_DARK_TRUECOLOR: Theme = Theme {
    canvas: Color::Reset,
    fg: Color::from_u32(0xDC_E3_EE),
    muted: Color::from_u32(0xA4_AF_C0),
    border: Color::from_u32(0x74_82_9A),
    accent: Color::from_u32(0x8B_C5_FF),
    selection: Color::from_u32(0x34_48_66),
    success: Color::from_u32(0x91_D5_A5),
    warning: Color::from_u32(0xF2_CC_8F),
    error: Color::from_u32(0xFF_9E_AE),
    syntax: SyntaxPalette {
        plain: Color::from_u32(0xDC_E3_EE),
        comment: Color::from_u32(0xA4_AF_C0),
        keyword: Color::from_u32(0xC9_A7_F5),
        string: Color::from_u32(0x91_D5_A5),
        number: Color::from_u32(0xF2_CC_8F),
        function: Color::from_u32(0x8B_C5_FF),
        ty: Color::from_u32(0x8B_D5_CA),
    },
    uses_reverse_cues: false,
};

// Notefart Light foregrounds and selection over the terminal's default canvas.
const PALETTE_LIGHT_TRUECOLOR: Theme = Theme {
    canvas: Color::Reset,
    fg: Color::from_u32(0x20_2A_3A),
    muted: Color::from_u32(0x53_61_76),
    border: Color::from_u32(0x69_77_8B),
    accent: Color::from_u32(0x19_5C_A8),
    selection: Color::from_u32(0xC7_DC_F6),
    success: Color::from_u32(0x22_62_3C),
    warning: Color::from_u32(0x80_53_00),
    error: Color::from_u32(0xA5_28_40),
    syntax: SyntaxPalette {
        plain: Color::from_u32(0x20_2A_3A),
        comment: Color::from_u32(0x53_61_76),
        keyword: Color::from_u32(0x6D_3B_A3),
        string: Color::from_u32(0x22_62_3C),
        number: Color::from_u32(0x8B_4B_12),
        function: Color::from_u32(0x19_5C_A8),
        ty: Color::from_u32(0x0A_65_6B),
    },
    uses_reverse_cues: false,
};

// Precomputed xterm-256 foregrounds and selection for Notefart Dark.
// Selection uses 24 (#005F87) for >=4.5:1 contrast with fg 254.
const PALETTE_DARK_256: Theme = Theme {
    canvas: Color::Reset,
    fg: Color::Indexed(254),
    muted: Color::Indexed(249),
    border: Color::Indexed(103),
    accent: Color::Indexed(117),
    selection: Color::Indexed(24),
    success: Color::Indexed(115),
    warning: Color::Indexed(222),
    error: Color::Indexed(217),
    syntax: SyntaxPalette {
        plain: Color::Indexed(254),
        comment: Color::Indexed(249),
        keyword: Color::Indexed(183),
        string: Color::Indexed(115),
        number: Color::Indexed(222),
        function: Color::Indexed(117),
        ty: Color::Indexed(116),
    },
    uses_reverse_cues: false,
};

// Precomputed xterm-256 foregrounds and selection for Notefart Light.
const PALETTE_LIGHT_256: Theme = Theme {
    canvas: Color::Reset,
    fg: Color::Indexed(236),
    muted: Color::Indexed(60),
    border: Color::Indexed(66),
    accent: Color::Indexed(25),
    selection: Color::Indexed(153),
    success: Color::Indexed(22),
    warning: Color::Indexed(94),
    error: Color::Indexed(125),
    syntax: SyntaxPalette {
        plain: Color::Indexed(236),
        comment: Color::Indexed(60),
        keyword: Color::Indexed(91),
        string: Color::Indexed(22),
        number: Color::Indexed(94),
        function: Color::Indexed(25),
        ty: Color::Indexed(23),
    },
    uses_reverse_cues: false,
};

const PALETTE_DARK_16: Theme = Theme {
    canvas: Color::Reset,
    fg: Color::Reset,
    muted: Color::DarkGray,
    border: Color::DarkGray,
    accent: Color::LightBlue,
    selection: Color::Reset,
    success: Color::LightGreen,
    warning: Color::LightYellow,
    error: Color::LightRed,
    syntax: SyntaxPalette {
        plain: Color::Reset,
        comment: Color::DarkGray,
        keyword: Color::LightMagenta,
        string: Color::LightGreen,
        number: Color::LightYellow,
        function: Color::LightBlue,
        ty: Color::LightCyan,
    },
    uses_reverse_cues: true,
};

const PALETTE_LIGHT_16: Theme = Theme {
    canvas: Color::Reset,
    fg: Color::Reset,
    muted: Color::DarkGray,
    border: Color::DarkGray,
    accent: Color::Blue,
    selection: Color::Reset,
    success: Color::Green,
    warning: Color::Yellow,
    error: Color::Red,
    syntax: SyntaxPalette {
        plain: Color::Reset,
        comment: Color::DarkGray,
        keyword: Color::Magenta,
        string: Color::Green,
        number: Color::Yellow,
        function: Color::Blue,
        ty: Color::Cyan,
    },
    uses_reverse_cues: true,
};

const PALETTE_TERMINAL: Theme = Theme {
    canvas: Color::Reset,
    fg: Color::Reset,
    muted: Color::DarkGray,
    border: Color::DarkGray,
    accent: Color::Cyan,
    selection: Color::Reset,
    success: Color::Green,
    warning: Color::Yellow,
    error: Color::Red,
    syntax: SyntaxPalette {
        plain: Color::Reset,
        comment: Color::DarkGray,
        keyword: Color::Magenta,
        string: Color::Green,
        number: Color::Yellow,
        function: Color::Cyan,
        ty: Color::Blue,
    },
    uses_reverse_cues: true,
};

const PALETTE_NONE: Theme = Theme {
    canvas: Color::Reset,
    fg: Color::Reset,
    muted: Color::Reset,
    border: Color::Reset,
    accent: Color::Reset,
    selection: Color::Reset,
    success: Color::Reset,
    warning: Color::Reset,
    error: Color::Reset,
    syntax: SyntaxPalette {
        plain: Color::Reset,
        comment: Color::Reset,
        keyword: Color::Reset,
        string: Color::Reset,
        number: Color::Reset,
        function: Color::Reset,
        ty: Color::Reset,
    },
    uses_reverse_cues: true,
};

/// Frame, tab, modal, or dock role for integrated chrome icons.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum ChromeIcon {
    Dockenk,
    Explorer,
    LiveStats,
    LiveLogs,
    Images,
    NetworksMounts,
    TasksPulling,
    FloatingTerminal,
    Status,
    InspectMounts,
    Search,
    Help,
    Close,
}

// Verified Nerd Fonts v3.5.1 glyphs sourced from upstream glyphnames.json.
const NERD_DOCKER: &str = "\u{F0868}"; // md-docker
const NERD_FILE_TREE: &str = "\u{F0645}"; // md-file_tree
const NERD_CHART_BAR: &str = "\u{F0128}"; // md-chart_bar
const NERD_TEXT_BOX: &str = "\u{F0331}"; // md-text_box_outline
const NERD_HARDDISK: &str = "\u{F02CA}"; // md-harddisk
const NERD_LAN: &str = "\u{F06F3}"; // md-lan
const NERD_LIGHTNING: &str = "\u{F140B}"; // md-lightning_bolt
const NERD_CONSOLE: &str = "\u{F018D}"; // md-console
const NERD_INFORMATION: &str = "\u{F02FC}"; // md-information
const NERD_FOLDER_OPEN: &str = "\u{F024B}"; // md-folder_open
const NERD_MAGNIFY: &str = "\u{F0349}"; // md-magnify
const NERD_HELP_CIRCLE: &str = "\u{F02D7}"; // md-help_circle
const NERD_CLOSE: &str = "\u{F0156}"; // md-close

const NERD_CHEVRON_RIGHT: &str = "\u{EAB6}"; // cod-chevron_right
const NERD_CHEVRON_DOWN: &str = "\u{EAB4}"; // cod-chevron_down
const NERD_PACKAGE_CLOSED: &str = "\u{F03D7}"; // md-package_variant_closed
const NERD_PACKAGE_OPEN: &str = "\u{F03D6}"; // md-package_variant
const NERD_CHECK: &str = "\u{F012C}"; // md-check
const NERD_ALERT: &str = "\u{F0026}"; // md-alert
const NERD_CLOSE_CIRCLE: &str = "\u{F0159}"; // md-close_circle

const NERD_DATABASE: &str = "\u{F01BC}"; // md-database
const NERD_MEMORY: &str = "\u{F035B}"; // md-memory
const NERD_WEB: &str = "\u{F059F}"; // md-web
const NERD_NODEJS: &str = "\u{F0399}"; // md-nodejs
const NERD_RUST: &str = "\u{E7A8}"; // dev-rust
const NERD_PYTHON: &str = "\u{F0320}"; // md-language_python
const NERD_GO: &str = "\u{F07D3}"; // md-language_go
const NERD_LINUX: &str = "\u{F033D}"; // md-linux

/// Integrated icon for frame titles, tabs, modals, and status/search/help chrome.
pub fn chrome_icon(role: ChromeIcon, mode: IconMode) -> &'static str {
    match (role, mode) {
        (ChromeIcon::Dockenk, IconMode::Nerd) => NERD_DOCKER,
        (ChromeIcon::Dockenk, IconMode::Unicode) => "◈",
        (ChromeIcon::Dockenk, IconMode::Ascii) => "[D]",

        (ChromeIcon::Explorer, IconMode::Nerd) => NERD_FILE_TREE,
        (ChromeIcon::Explorer, IconMode::Unicode) => "▤",
        (ChromeIcon::Explorer, IconMode::Ascii) => "[E]",

        (ChromeIcon::LiveStats, IconMode::Nerd) => NERD_CHART_BAR,
        (ChromeIcon::LiveStats, IconMode::Unicode) => "▥",
        (ChromeIcon::LiveStats, IconMode::Ascii) => "[M]",

        (ChromeIcon::LiveLogs, IconMode::Nerd) => NERD_TEXT_BOX,
        (ChromeIcon::LiveLogs, IconMode::Unicode) => "≡",
        (ChromeIcon::LiveLogs, IconMode::Ascii) => "[L]",

        (ChromeIcon::Images, IconMode::Nerd) => NERD_HARDDISK,
        (ChromeIcon::Images, IconMode::Unicode) => "▣",
        (ChromeIcon::Images, IconMode::Ascii) => "[I]",

        (ChromeIcon::NetworksMounts, IconMode::Nerd) => NERD_LAN,
        (ChromeIcon::NetworksMounts, IconMode::Unicode) => "⇄",
        (ChromeIcon::NetworksMounts, IconMode::Ascii) => "[N]",

        (ChromeIcon::TasksPulling, IconMode::Nerd) => NERD_LIGHTNING,
        (ChromeIcon::TasksPulling, IconMode::Unicode) => "⚡",
        (ChromeIcon::TasksPulling, IconMode::Ascii) => "[T]",

        (ChromeIcon::FloatingTerminal, IconMode::Nerd) => NERD_CONSOLE,
        (ChromeIcon::FloatingTerminal, IconMode::Unicode) => ">_",
        (ChromeIcon::FloatingTerminal, IconMode::Ascii) => "[$]",

        (ChromeIcon::Status, IconMode::Nerd) => NERD_INFORMATION,
        (ChromeIcon::Status, IconMode::Unicode) => "◎",
        (ChromeIcon::Status, IconMode::Ascii) => "[S]",

        (ChromeIcon::InspectMounts, IconMode::Nerd) => NERD_FOLDER_OPEN,
        (ChromeIcon::InspectMounts, IconMode::Unicode) => "⌘",
        (ChromeIcon::InspectMounts, IconMode::Ascii) => "[V]",

        (ChromeIcon::Search, IconMode::Nerd) => NERD_MAGNIFY,
        (ChromeIcon::Search, IconMode::Unicode) => "⌕",
        (ChromeIcon::Search, IconMode::Ascii) => "[/]",

        (ChromeIcon::Help, IconMode::Nerd) => NERD_HELP_CIRCLE,
        (ChromeIcon::Help, IconMode::Unicode) => "?",
        (ChromeIcon::Help, IconMode::Ascii) => "[?]",

        (ChromeIcon::Close, IconMode::Nerd) => NERD_CLOSE,
        (ChromeIcon::Close, IconMode::Unicode) => "×",
        (ChromeIcon::Close, IconMode::Ascii) => "x",
    }
}

/// Fixed horizontal slot width (in terminal columns) reserved for entry icons,
/// excluding the trailing 1-column separator drawn by the UI.
pub const fn icon_slot(mode: IconMode) -> u16 {
    match mode {
        IconMode::Nerd | IconMode::Unicode => 2,
        IconMode::Ascii => 3,
    }
}

/// Tree disclosure chevron for `mode`.
pub const fn chevron(expanded: bool, mode: IconMode) -> &'static str {
    match mode {
        IconMode::Nerd => {
            if expanded {
                NERD_CHEVRON_DOWN
            } else {
                NERD_CHEVRON_RIGHT
            }
        }
        IconMode::Unicode => {
            if expanded {
                "▾"
            } else {
                "▸"
            }
        }
        IconMode::Ascii => {
            if expanded {
                "v"
            } else {
                ">"
            }
        }
    }
}

/// Compose stack group icon for `mode`.
pub const fn compose_icon(expanded: bool, mode: IconMode) -> &'static str {
    match mode {
        IconMode::Nerd => {
            if expanded {
                NERD_PACKAGE_OPEN
            } else {
                NERD_PACKAGE_CLOSED
            }
        }
        IconMode::Unicode => {
            if expanded {
                "□"
            } else {
                "■"
            }
        }
        IconMode::Ascii => "[C]",
    }
}

/// Active card focus marker rendered next to the pane title.
pub const fn focus_marker(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Nerd | IconMode::Unicode => "●",
        IconMode::Ascii => "*",
    }
}

/// Vertical split divider grip character.
pub const fn divider_grip(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Nerd | IconMode::Unicode => "⋮",
        IconMode::Ascii => "|",
    }
}

/// Close button icon for modals and tabs.
pub const fn close_icon(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Nerd => NERD_CLOSE,
        IconMode::Unicode => "×",
        IconMode::Ascii => "x",
    }
}

/// Status indicator icon for a container state and health/exit flag.
pub fn container_status_icon(
    state: &str,
    healthy_or_zero_exit: bool,
    mode: IconMode,
) -> &'static str {
    if state.eq_ignore_ascii_case("running") {
        if healthy_or_zero_exit {
            match mode {
                IconMode::Nerd => NERD_CHECK,
                IconMode::Unicode => "●",
                IconMode::Ascii => "[+]",
            }
        } else {
            match mode {
                IconMode::Nerd => NERD_ALERT,
                IconMode::Unicode => "◐",
                IconMode::Ascii => "[!]",
            }
        }
    } else if state.eq_ignore_ascii_case("starting")
        || state.eq_ignore_ascii_case("restarting")
        || state.eq_ignore_ascii_case("paused")
        || state.eq_ignore_ascii_case("removing")
    {
        match mode {
            IconMode::Nerd => NERD_ALERT,
            IconMode::Unicode => "◐",
            IconMode::Ascii => "[!]",
        }
    } else if state.eq_ignore_ascii_case("dead") || !healthy_or_zero_exit {
        match mode {
            IconMode::Nerd => NERD_CLOSE_CIRCLE,
            IconMode::Unicode => "×",
            IconMode::Ascii => "[X]",
        }
    } else {
        match mode {
            IconMode::Nerd => NERD_CLOSE_CIRCLE,
            IconMode::Unicode => "○",
            IconMode::Ascii => "[-]",
        }
    }
}

/// Classification of a container image repository into a visual icon category.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum ImageCategory {
    Database,
    CacheQueue,
    WebProxy,
    NodeJs,
    Rust,
    Python,
    Go,
    LinuxBase,
    GenericContainer,
}

fn contains_ignore_ascii_case(haystack: &str, needle: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() {
        return true;
    }
    h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

fn starts_with_ignore_ascii_case(haystack: &str, prefix: &str) -> bool {
    haystack
        .as_bytes()
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix.as_bytes()))
}

fn strip_registry_and_tag(image_name: &str) -> &str {
    let without_digest = image_name.split('@').next().unwrap_or(image_name);
    let repo_segment = without_digest.rsplit('/').next().unwrap_or(without_digest);
    repo_segment.split(':').next().unwrap_or(repo_segment)
}

/// Classifies a Docker image name into an [`ImageCategory`] without heap allocation.
pub fn classify_image(image_name: &str) -> ImageCategory {
    let repo = strip_registry_and_tag(image_name.trim());
    if repo.is_empty() {
        return ImageCategory::GenericContainer;
    }

    const DB_KEYWORDS: &[&str] = &[
        "postgres",
        "postgresql",
        "postgis",
        "mysql",
        "mariadb",
        "mongo",
        "mongodb",
        "cockroach",
        "clickhouse",
        "timescale",
        "supabase",
        "neo4j",
        "meilisearch",
        "qdrant",
    ];
    if DB_KEYWORDS
        .iter()
        .any(|kw| contains_ignore_ascii_case(repo, kw))
    {
        return ImageCategory::Database;
    }

    const CACHE_KEYWORDS: &[&str] = &[
        "redis",
        "valkey",
        "dragonfly",
        "memcached",
        "rabbitmq",
        "kafka",
        "redpanda",
        "nats",
    ];
    if CACHE_KEYWORDS
        .iter()
        .any(|kw| contains_ignore_ascii_case(repo, kw))
    {
        return ImageCategory::CacheQueue;
    }

    const WEB_KEYWORDS: &[&str] = &[
        "nginx", "traefik", "caddy", "envoy", "haproxy", "httpd", "apache", "kong", "apisix",
    ];
    if WEB_KEYWORDS
        .iter()
        .any(|kw| contains_ignore_ascii_case(repo, kw))
    {
        return ImageCategory::WebProxy;
    }

    const NODE_KEYWORDS: &[&str] = &["node", "bun", "deno", "nextjs", "nuxt"];
    if NODE_KEYWORDS
        .iter()
        .any(|kw| contains_ignore_ascii_case(repo, kw))
    {
        return ImageCategory::NodeJs;
    }

    const RUST_KEYWORDS: &[&str] = &["rust", "cargo", "dockenk"];
    if RUST_KEYWORDS
        .iter()
        .any(|kw| contains_ignore_ascii_case(repo, kw))
    {
        return ImageCategory::Rust;
    }

    const PYTHON_KEYWORDS: &[&str] = &[
        "python",
        "pypy",
        "fastapi",
        "django",
        "celery",
        "pytorch",
        "tensorflow",
    ];
    if PYTHON_KEYWORDS
        .iter()
        .any(|kw| contains_ignore_ascii_case(repo, kw))
    {
        return ImageCategory::Python;
    }

    if contains_ignore_ascii_case(repo, "golang")
        || repo.eq_ignore_ascii_case("go")
        || starts_with_ignore_ascii_case(repo, "go-")
    {
        return ImageCategory::Go;
    }

    const LINUX_KEYWORDS: &[&str] = &[
        "alpine",
        "ubuntu",
        "debian",
        "busybox",
        "fedora",
        "rockylinux",
        "almalinux",
        "archlinux",
        "distroless",
    ];
    if LINUX_KEYWORDS
        .iter()
        .any(|kw| contains_ignore_ascii_case(repo, kw))
    {
        return ImageCategory::LinuxBase;
    }

    ImageCategory::GenericContainer
}

/// Returns the icon glyph or marker for an [`ImageCategory`].
pub fn image_category_icon(cat: ImageCategory, mode: IconMode) -> &'static str {
    match (cat, mode) {
        (ImageCategory::Database, IconMode::Nerd) => NERD_DATABASE,
        (ImageCategory::Database, IconMode::Unicode) => "⛁",
        (ImageCategory::Database, IconMode::Ascii) => "[DB]",

        (ImageCategory::CacheQueue, IconMode::Nerd) => NERD_MEMORY,
        (ImageCategory::CacheQueue, IconMode::Unicode) => "◈",
        (ImageCategory::CacheQueue, IconMode::Ascii) => "[MQ]",

        (ImageCategory::WebProxy, IconMode::Nerd) => NERD_WEB,
        (ImageCategory::WebProxy, IconMode::Unicode) => "⊕",
        (ImageCategory::WebProxy, IconMode::Ascii) => "[WB]",

        (ImageCategory::NodeJs, IconMode::Nerd) => NERD_NODEJS,
        (ImageCategory::NodeJs, IconMode::Unicode) => "λ",
        (ImageCategory::NodeJs, IconMode::Ascii) => "[JS]",

        (ImageCategory::Rust, IconMode::Nerd) => NERD_RUST,
        (ImageCategory::Rust, IconMode::Unicode) => "⚙",
        (ImageCategory::Rust, IconMode::Ascii) => "[RS]",

        (ImageCategory::Python, IconMode::Nerd) => NERD_PYTHON,
        (ImageCategory::Python, IconMode::Unicode) => "λ",
        (ImageCategory::Python, IconMode::Ascii) => "[PY]",

        (ImageCategory::Go, IconMode::Nerd) => NERD_GO,
        (ImageCategory::Go, IconMode::Unicode) => "λ",
        (ImageCategory::Go, IconMode::Ascii) => "[GO]",

        (ImageCategory::LinuxBase, IconMode::Nerd) => NERD_LINUX,
        (ImageCategory::LinuxBase, IconMode::Unicode) => "⌘",
        (ImageCategory::LinuxBase, IconMode::Ascii) => "[OS]",

        (ImageCategory::GenericContainer, IconMode::Nerd) => NERD_DOCKER,
        (ImageCategory::GenericContainer, IconMode::Unicode) => "▣",
        (ImageCategory::GenericContainer, IconMode::Ascii) => "[IM]",
    }
}

/// Convenience helper returning the icon for a Docker image name.
pub fn image_icon(image_name: &str, mode: IconMode) -> &'static str {
    image_category_icon(classify_image(image_name), mode)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn xterm256_to_rgb(idx: u8) -> (u8, u8, u8) {
        const CUBE: [u8; 6] = [0, 95, 135, 175, 215, 255];
        assert!(idx >= 16, "xterm-256 palette entries must avoid ANSI 0..15");
        if idx < 232 {
            let n = idx - 16;
            (
                CUBE[(n / 36) as usize],
                CUBE[((n / 6) % 6) as usize],
                CUBE[(n % 6) as usize],
            )
        } else {
            let v = 8 + (idx - 232) * 10;
            (v, v, v)
        }
    }

    fn color_rgb(color: Color) -> (u8, u8, u8) {
        match color {
            Color::Rgb(r, g, b) => (r, g, b),
            Color::Indexed(idx) => xterm256_to_rgb(idx),
            other => panic!("expected RGB or xterm-256 color, got {other:?}"),
        }
    }

    fn channel_lum(c: u8) -> f64 {
        let s = f64::from(c) / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    }

    fn contrast_ratio(a: Color, b: Color) -> f64 {
        let (ar, ag, ab) = color_rgb(a);
        let (br, bg, bb) = color_rgb(b);
        let la = 0.2126 * channel_lum(ar) + 0.7152 * channel_lum(ag) + 0.0722 * channel_lum(ab);
        let lb = 0.2126 * channel_lum(br) + 0.7152 * channel_lum(bg) + 0.0722 * channel_lum(bb);
        let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

    fn assert_theme_contrasts(theme: &Theme, label: &str) {
        assert_eq!(
            theme.canvas,
            Color::Reset,
            "{label}: preserve terminal background"
        );
        for (role, style) in [
            ("selection", theme.selection_style()),
            ("focus", theme.focus_style()),
        ] {
            let ratio = contrast_ratio(style.fg.unwrap(), style.bg.unwrap());
            assert!(ratio >= 4.5, "{label}: {role} contrast {ratio:.2} < 4.5");
        }
    }

    #[test]
    fn options_default_uses_dark_auto_nerd() {
        let opts = Options::default();
        assert_eq!(opts.theme, ThemeKind::Dark);
        assert_eq!(opts.colors, ColorMode::Auto);
        assert_eq!(opts.icons, IconMode::Nerd);
    }

    #[test]
    fn truecolor_contrast_targets_pass() {
        assert_theme_contrasts(
            &Theme::from_resolved(ThemeKind::Dark, ColorMode::Truecolor),
            "Dark/Truecolor",
        );
        assert_theme_contrasts(
            &Theme::from_resolved(ThemeKind::Light, ColorMode::Truecolor),
            "Light/Truecolor",
        );
    }

    #[test]
    fn ansi256_contrast_targets_and_semantic_distinction_pass() {
        let dark = Theme::from_resolved(ThemeKind::Dark, ColorMode::Ansi256);
        let light = Theme::from_resolved(ThemeKind::Light, ColorMode::Ansi256);
        assert_theme_contrasts(&dark, "Dark/256");
        assert_theme_contrasts(&light, "Light/256");

        for (name, theme) in [("Dark/256", dark), ("Light/256", light)] {
            assert_ne!(
                theme.syntax(SyntaxToken::String),
                theme.syntax(SyntaxToken::Type),
                "{name}: string and type collapsed"
            );
            assert_ne!(
                theme.syntax(SyntaxToken::Keyword),
                theme.syntax(SyntaxToken::Comment),
                "{name}: keyword and comment collapsed"
            );
            assert_ne!(theme.success, theme.error, "{name}: success == error");
        }
    }

    #[test]
    fn monochrome_and_terminal_preserve_non_color_cues() {
        let all_tokens = [
            SyntaxToken::Plain,
            SyntaxToken::Comment,
            SyntaxToken::Keyword,
            SyntaxToken::String,
            SyntaxToken::Number,
            SyntaxToken::Function,
            SyntaxToken::Type,
        ];

        for kind in [ThemeKind::Dark, ThemeKind::Light, ThemeKind::Terminal] {
            let theme = Theme::from_resolved(kind, ColorMode::None);
            for field in [
                theme.canvas,
                theme.fg,
                theme.muted,
                theme.border,
                theme.accent,
                theme.selection,
                theme.success,
                theme.warning,
                theme.error,
            ] {
                assert_eq!(field, Color::Reset, "{kind:?}/None must emit Color::Reset");
            }
            for token in all_tokens {
                assert_eq!(theme.syntax(token), Color::Reset);
            }
            assert!(
                theme
                    .selection_style()
                    .add_modifier
                    .contains(Modifier::REVERSED)
            );
            assert!(
                theme
                    .focus_style()
                    .add_modifier
                    .contains(Modifier::REVERSED | Modifier::BOLD)
            );
        }

        for mode in [ColorMode::Truecolor, ColorMode::Ansi256, ColorMode::Ansi16] {
            let terminal = Theme::from_resolved(ThemeKind::Terminal, mode);
            assert_eq!(terminal.canvas, Color::Reset);
            assert_eq!(terminal.fg, Color::Reset);
            assert!(terminal.uses_reverse_cues);
            assert!(
                terminal
                    .selection_style()
                    .add_modifier
                    .contains(Modifier::REVERSED)
            );
            assert!(
                terminal
                    .focus_style()
                    .add_modifier
                    .contains(Modifier::REVERSED | Modifier::BOLD)
            );
        }
    }

    #[test]
    fn auto_color_mode_resolution_and_override_precedence() {
        let yes = Some(OsStr::new("1"));
        let empty = Some(OsStr::new(""));

        assert_eq!(
            resolve_color_mode(ColorMode::Truecolor, yes, Some("dumb"), None),
            ColorMode::Truecolor
        );
        assert_eq!(
            resolve_color_mode(
                ColorMode::Auto,
                yes,
                Some("xterm-256color"),
                Some("truecolor")
            ),
            ColorMode::None
        );
        assert_eq!(
            resolve_color_mode(
                ColorMode::Auto,
                empty,
                Some("xterm-256color"),
                Some("24bit")
            ),
            ColorMode::Truecolor
        );
        assert_eq!(
            resolve_color_mode(ColorMode::Auto, None, Some("dumb"), Some("truecolor")),
            ColorMode::None
        );
        assert_eq!(
            resolve_color_mode(ColorMode::Auto, None, Some("tmux-256color"), None),
            ColorMode::Ansi256
        );
        assert_eq!(
            resolve_color_mode(ColorMode::Auto, None, Some("xterm"), None),
            ColorMode::Ansi16
        );
    }

    #[test]
    fn enum_round_trips_and_cycling() {
        for t in [ThemeKind::Dark, ThemeKind::Light, ThemeKind::Terminal] {
            assert_eq!(t.as_str().parse::<ThemeKind>(), Ok(t));
            assert_eq!(t.next().prev(), t);
            assert_eq!(t.prev().next(), t);
        }
        for c in [
            ColorMode::Auto,
            ColorMode::Truecolor,
            ColorMode::Ansi256,
            ColorMode::Ansi16,
            ColorMode::None,
        ] {
            assert_eq!(c.as_str().parse::<ColorMode>(), Ok(c));
            assert_eq!(c.next().prev(), c);
            assert_eq!(c.prev().next(), c);
        }
        for i in [IconMode::Nerd, IconMode::Unicode, IconMode::Ascii] {
            assert_eq!(i.as_str().parse::<IconMode>(), Ok(i));
            assert_eq!(i.next().prev(), i);
            assert_eq!(i.prev().next(), i);
        }
    }

    #[test]
    fn classify_image_handles_registries_tags_digests_and_categories() {
        assert_eq!(
            classify_image("docker.io/library/postgres:16-alpine"),
            ImageCategory::Database
        );
        assert_eq!(
            classify_image("ghcr.io/myorg/Supabase-Studio:latest@sha256:deadbeef"),
            ImageCategory::Database
        );
        assert_eq!(
            classify_image("redis:7.4-alpine"),
            ImageCategory::CacheQueue
        );
        assert_eq!(
            classify_image("localhost:5000/valkey:8"),
            ImageCategory::CacheQueue
        );
        assert_eq!(classify_image("nginx:1.27-alpine"), ImageCategory::WebProxy);
        assert_eq!(classify_image("traefik:v3.1"), ImageCategory::WebProxy);
        assert_eq!(classify_image("node:22-alpine"), ImageCategory::NodeJs);
        assert_eq!(classify_image("oven/bun:1.1"), ImageCategory::NodeJs);
        assert_eq!(classify_image("rust:1.85-slim"), ImageCategory::Rust);
        assert_eq!(
            classify_image("ghcr.io/user/dockenk:dev"),
            ImageCategory::Rust
        );
        assert_eq!(classify_image("python:3.12-alpine"), ImageCategory::Python);
        assert_eq!(classify_image("golang:1.24"), ImageCategory::Go);
        assert_eq!(classify_image("ghcr.io/org/go:1.24"), ImageCategory::Go);
        assert_eq!(classify_image("go-worker:latest"), ImageCategory::Go);
        assert_eq!(classify_image("alpine:3.20"), ImageCategory::LinuxBase);
        assert_eq!(
            classify_image("gcr.io/distroless/static-debian12"),
            ImageCategory::LinuxBase
        );
        assert_eq!(
            classify_image("ghcr.io/acme/custom-api:v2"),
            ImageCategory::GenericContainer
        );
        // Ensure substring "go" inside another unrelated word does not match Go.
        assert_eq!(
            classify_image("ghcr.io/acme/hugo-site:latest"),
            ImageCategory::GenericContainer
        );
    }

    #[test]
    fn helpers_return_expected_slots_and_markers() {
        assert_eq!(icon_slot(IconMode::Nerd), 2);
        assert_eq!(icon_slot(IconMode::Unicode), 2);
        assert_eq!(icon_slot(IconMode::Ascii), 3);

        assert_eq!(focus_marker(IconMode::Nerd), "●");
        assert_eq!(focus_marker(IconMode::Unicode), "●");
        assert_eq!(focus_marker(IconMode::Ascii), "*");

        assert_eq!(divider_grip(IconMode::Nerd), "⋮");
        assert_eq!(divider_grip(IconMode::Ascii), "|");

        assert_eq!(
            container_status_icon("running", true, IconMode::Ascii),
            "[+]"
        );
        assert_eq!(
            container_status_icon("running", false, IconMode::Ascii),
            "[!]"
        );
        assert_eq!(
            container_status_icon("exited", true, IconMode::Ascii),
            "[-]"
        );
        assert_eq!(
            container_status_icon("exited", false, IconMode::Ascii),
            "[X]"
        );
        assert_eq!(container_status_icon("dead", true, IconMode::Ascii), "[X]");
    }
}
