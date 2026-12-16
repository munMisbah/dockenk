//! Centralized terminal RAII lifecycle, TTY validation, panic hook, and OS signal flags.

use std::{
    io::{self, IsTerminal, Stdout},
    sync::{
        Arc, Once,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
};

use crossterm::{
    cursor::{Hide, Show},
    event::{DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{Frame, Terminal, backend::CrosstermBackend, layout::Rect};
use signal_hook::SigId;

const MODE_RAW: u8 = 1 << 0;
const MODE_ALT_SCREEN: u8 = 1 << 1;
const MODE_CURSOR_HIDDEN: u8 = 1 << 2;
const MODE_MOUSE_CAPTURE: u8 = 1 << 3;
const MODE_BRACKETED_PASTE: u8 = 1 << 4;

static ACTIVE_MODES: AtomicU8 = AtomicU8::new(0);
static PANIC_HOOK_ONCE: Once = Once::new();

/// Termination signal received by the process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminationSignal {
    SigTerm,
    #[cfg(unix)]
    SigHup,
    SigInt,
}

impl TerminationSignal {
    /// Returns the canonical POSIX signal name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::SigTerm => "SIGTERM",
            #[cfg(unix)]
            Self::SigHup => "SIGHUP",
            Self::SigInt => "SIGINT",
        }
    }
}

/// Signal flag handler for termination (`SIGINT`, `SIGTERM`, `SIGHUP`) and resize (`SIGWINCH`).
pub struct SignalGuard {
    ids: Vec<SigId>,
    sigterm: Arc<AtomicBool>,
    #[cfg(unix)]
    sighup: Arc<AtomicBool>,
    sigint: Arc<AtomicBool>,
    #[cfg(unix)]
    sigwinch: Arc<AtomicBool>,
}

impl SignalGuard {
    /// Installs signal flags for termination and window resize events.
    pub fn install() -> io::Result<Self> {
        let sigterm = Arc::new(AtomicBool::new(false));
        #[cfg(unix)]
        let sighup = Arc::new(AtomicBool::new(false));
        let sigint = Arc::new(AtomicBool::new(false));
        #[cfg(unix)]
        let sigwinch = Arc::new(AtomicBool::new(false));

        let mut guard = Self {
            ids: Vec::with_capacity(4),
            sigterm: Arc::clone(&sigterm),
            #[cfg(unix)]
            sighup: Arc::clone(&sighup),
            sigint: Arc::clone(&sigint),
            #[cfg(unix)]
            sigwinch: Arc::clone(&sigwinch),
        };

        guard.ids.push(signal_hook::flag::register(
            signal_hook::consts::SIGTERM,
            sigterm,
        )?);
        #[cfg(unix)]
        guard.ids.push(signal_hook::flag::register(
            signal_hook::consts::SIGHUP,
            sighup,
        )?);
        guard.ids.push(signal_hook::flag::register(
            signal_hook::consts::SIGINT,
            sigint,
        )?);
        #[cfg(unix)]
        guard.ids.push(signal_hook::flag::register(
            signal_hook::consts::SIGWINCH,
            sigwinch,
        )?);

        Ok(guard)
    }

    /// Returns a pending termination signal if one has been delivered.
    pub fn pending(&self) -> Option<TerminationSignal> {
        if self.sigterm.load(Ordering::Acquire) {
            return Some(TerminationSignal::SigTerm);
        }
        #[cfg(unix)]
        if self.sighup.load(Ordering::Acquire) {
            return Some(TerminationSignal::SigHup);
        }
        if self.sigint.load(Ordering::Acquire) {
            return Some(TerminationSignal::SigInt);
        }
        None
    }

    /// Returns `true` and clears the `SIGWINCH` flag if a terminal resize occurred.
    pub fn take_resize(&self) -> bool {
        #[cfg(unix)]
        {
            self.sigwinch.swap(false, Ordering::AcqRel)
        }
        #[cfg(not(unix))]
        {
            false
        }
    }

    /// Returns `true` if a `SIGWINCH` resize flag is currently set without clearing it.
    pub fn has_resize(&self) -> bool {
        #[cfg(unix)]
        {
            self.sigwinch.load(Ordering::Acquire)
        }
        #[cfg(not(unix))]
        {
            false
        }
    }

    fn unregister(&mut self) {
        for id in self.ids.drain(..) {
            signal_hook::low_level::unregister(id);
        }
    }
}

impl Drop for SignalGuard {
    fn drop(&mut self) {
        self.unregister();
    }
}

struct TerminalGuard;

impl TerminalGuard {
    fn enter() -> io::Result<Self> {
        install_panic_hook();

        enable_raw_mode()?;
        ACTIVE_MODES.fetch_or(MODE_RAW, Ordering::SeqCst);
        let guard = Self;

        {
            let mut stdout = io::stdout().lock();
            ACTIVE_MODES.fetch_or(MODE_ALT_SCREEN, Ordering::SeqCst);
            execute!(stdout, EnterAlternateScreen)?;

            ACTIVE_MODES.fetch_or(
                MODE_CURSOR_HIDDEN | MODE_MOUSE_CAPTURE | MODE_BRACKETED_PASTE,
                Ordering::SeqCst,
            );
            execute!(stdout, Hide, EnableMouseCapture, EnableBracketedPaste)?;
        }

        Ok(guard)
    }

    fn restore(&mut self) -> io::Result<()> {
        restore_active_modes()
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        // Best-effort cleanup on unwind or early exit; explicit callers use `restore()`.
        let _ = restore_active_modes();
    }
}

/// RAII wrapper managing the interactive ratatui terminal session and signal handlers.
pub struct TerminalSession {
    // Drop `Terminal` before `TerminalGuard` and `SignalGuard`.
    terminal: Terminal<CrosstermBackend<Stdout>>,
    guard: TerminalGuard,
    signals: SignalGuard,
}

impl TerminalSession {
    /// Validates interactive TTYs, installs signal handlers, enables terminal modes,
    /// and initializes the `ratatui` backend.
    pub fn enter() -> io::Result<Self> {
        ensure_interactive_tty()?;
        let signals = SignalGuard::install()?;
        let guard = TerminalGuard::enter()?;
        let terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;

        Ok(Self {
            terminal,
            guard,
            signals,
        })
    }

    /// Returns the current terminal dimensions as a `Rect` anchored at `(0, 0)`.
    pub fn size(&self) -> io::Result<Rect> {
        let size = self.terminal.size()?;
        Ok(Rect::new(0, 0, size.width, size.height))
    }

    /// Renders a single frame via `ratatui::Terminal::draw`.
    pub fn draw<F>(&mut self, f: F) -> io::Result<()>
    where
        F: FnOnce(&mut Frame),
    {
        self.terminal.draw(f)?;
        Ok(())
    }

    /// Returns a pending termination signal (`SIGINT`, `SIGTERM`, `SIGHUP`), if any.
    pub fn pending_signal(&self) -> Option<TerminationSignal> {
        self.signals.pending()
    }

    /// Copies `text` to the user's clipboard through an OSC 52 sequence.
    ///
    /// Best-effort: terminals without OSC 52 support silently ignore it, and the
    /// application never reads the clipboard or stores the payload after sending.
    pub fn copy_to_clipboard(&mut self, text: &str) -> io::Result<()> {
        use std::io::Write;
        let encoded = base64_encode(text.as_bytes());
        let backend = self.terminal.backend_mut();
        backend.write_all(b"\x1b]52;c;")?;
        backend.write_all(encoded.as_bytes())?;
        backend.write_all(b"\x07")?;
        backend.flush()
    }

    /// Atomically checks and clears whether `SIGWINCH` was received.
    pub fn take_resize(&self) -> bool {
        self.signals.take_resize()
    }

    /// Explicitly restores all terminal modes and unregisters signal handlers,
    /// returning the first I/O error encountered, if any.
    pub fn restore(mut self) -> io::Result<()> {
        let mut first_error: Option<io::Error> = None;

        if let Err(err) = self.terminal.show_cursor() {
            first_error = Some(err);
        } else {
            ACTIVE_MODES.fetch_and(!MODE_CURSOR_HIDDEN, Ordering::SeqCst);
        }

        if let Err(err) = self.guard.restore() {
            first_error.get_or_insert(err);
        }
        self.signals.unregister();

        match first_error {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }
}

/// Ensures `crossterm` respects the application's resolved color policy rather than
/// independently applying `NO_COLOR`.
pub fn use_theme_color_policy() {
    crossterm::style::force_color_output(true);
}

/// Standard base64 (RFC 4648, padded) used for the OSC 52 payload.
fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = chunk.get(1).map_or(0, |b| u32::from(*b));
        let b2 = chunk.get(2).map_or(0, |b| u32::from(*b));
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[(triple >> 18) as usize & 0x3f] as char);
        out.push(ALPHABET[(triple >> 12) as usize & 0x3f] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(triple >> 6) as usize & 0x3f] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[triple as usize & 0x3f] as char
        } else {
            '='
        });
    }
    out
}

/// Verifies that both `stdin` and `stdout` are attached to interactive TTY devices.
pub fn ensure_interactive_tty() -> io::Result<()> {
    if !io::stdin().is_terminal() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "stdin is not a TTY; dkn requires an interactive terminal",
        ));
    }
    if !io::stdout().is_terminal() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "stdout is not a TTY; dkn requires an interactive terminal",
        ));
    }
    Ok(())
}

/// Installs an idempotent panic hook that restores terminal modes before printing
/// the panic payload to `stderr`.
pub fn install_panic_hook() {
    PANIC_HOOK_ONCE.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            // Restore terminal state before printing the panic message to stderr.
            let _ = restore_active_modes();
            previous(info);
        }));
    });
}

fn restore_active_modes() -> io::Result<()> {
    let mut first_error: Option<io::Error> = None;

    macro_rules! restore_mode {
        ($mode:expr, $operation:expr) => {
            if ACTIVE_MODES.load(Ordering::SeqCst) & $mode != 0 {
                let result = loop {
                    match $operation {
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                        result => break result,
                    }
                };
                match result {
                    Ok(()) => {
                        ACTIVE_MODES.fetch_and(!$mode, Ordering::SeqCst);
                    }
                    Err(error) => {
                        first_error.get_or_insert(error);
                    }
                }
            }
        };
    }

    // Disable reporting protocols before leaving alternate screen and raw mode.
    let mut stdout = io::stdout().lock();
    restore_mode!(
        MODE_BRACKETED_PASTE,
        execute!(stdout, DisableBracketedPaste)
    );
    restore_mode!(MODE_MOUSE_CAPTURE, execute!(stdout, DisableMouseCapture));
    restore_mode!(MODE_CURSOR_HIDDEN, execute!(stdout, Show));
    restore_mode!(MODE_ALT_SCREEN, execute!(stdout, LeaveAlternateScreen));
    drop(stdout);
    restore_mode!(MODE_RAW, disable_raw_mode());

    first_error.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn termination_signal_names_match_posix() {
        assert_eq!(TerminationSignal::SigTerm.name(), "SIGTERM");
        assert_eq!(TerminationSignal::SigInt.name(), "SIGINT");
        #[cfg(unix)]
        assert_eq!(TerminationSignal::SigHup.name(), "SIGHUP");
    }

    #[test]
    fn osc52_payload_is_padded_standard_base64() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"ALPHA=one"), "QUxQSEE9b25l");
        assert_eq!(base64_encode("café".as_bytes()), "Y2Fmw6k=");
    }

    #[test]
    fn signal_guard_resize_flag_toggles_atomically() {
        let guard = SignalGuard::install().expect("install signal handlers");
        assert_eq!(guard.pending(), None);
        assert!(!guard.has_resize());
        assert!(!guard.take_resize());

        #[cfg(unix)]
        {
            guard.sigwinch.store(true, Ordering::Release);
            assert!(guard.has_resize());
            assert!(guard.take_resize());
            assert!(!guard.has_resize());
            assert!(!guard.take_resize());
        }
    }

    #[test]
    fn install_panic_hook_is_idempotent() {
        install_panic_hook();
        install_panic_hook();
    }
}
