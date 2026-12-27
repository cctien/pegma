//! How output fits a terminal: its width and whether to color it. Output to a
//! pipe or file is never shortened or colored, so scripts read every line whole.
use std::io::IsTerminal;

pub const DIM: &str = "\x1b[2m";
pub const PATH: &str = "\x1b[35m";
pub const LINE: &str = "\x1b[32m";
pub const MATCH: &str = "\x1b[1;31m";
pub const RESET: &str = "\x1b[0m";

/// Where lines are printed: `width` is set only for a terminal, and `color`
/// only for a terminal where `NO_COLOR` is unset or empty.
#[derive(Clone, Copy, Default)]
pub struct Layout {
    pub width: Option<usize>,
    pub color: bool,
}
impl Layout {
    pub fn stdout() -> Self {
        if !std::io::stdout().is_terminal() {
            return Self::default();
        }
        Self {
            width: terminal_size::terminal_size().map(|(w, _)| usize::from(w.0)),
            color: std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty()),
        }
    }
    /// `text` wrapped in `style`, when coloring.
    pub fn paint(&self, style: &str, text: &str) -> String {
        if self.color {
            format!("{style}{text}{RESET}")
        } else {
            text.to_owned()
        }
    }
}

/// Prefer visible URLs when output is redirected or the terminal may drop OSC 8.
pub(crate) fn hyperlinks() -> bool {
    use std::env;
    let term = env::var("TERM").unwrap_or_default();
    if !Layout::stdout().color
        || term == "dumb"
        || term.starts_with("screen")
        || term.starts_with("tmux")
    {
        return false;
    }
    matches!(
        env::var("TERM_PROGRAM").as_deref(),
        Ok("iTerm.app" | "WezTerm" | "vscode" | "ghostty")
    ) || matches!(
        term.as_str(),
        "xterm-kitty" | "xterm-ghostty" | "foot" | "foot-extra"
    ) || env::var_os("WT_SESSION").is_some()
        || env::var_os("KONSOLE_VERSION").is_some()
        || env::var("VTE_VERSION")
            .ok()
            .and_then(|v| v.parse::<u32>().ok())
            .is_some_and(|v| v >= 5000)
}

/// `text` cut to `width` characters, ending with "…" when cut.
pub fn fit(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(width.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// The part of `text` around byte offset `at` that fits in `width` characters,
/// with "…" where it was cut; the window starts a third of the way before `at`.
pub fn window(text: &str, at: usize, width: usize) -> (usize, usize) {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    if chars.len() <= width {
        return (0, text.len());
    }
    let center = chars.iter().take_while(|(i, _)| *i < at).count();
    let first = center
        .saturating_sub(width / 3)
        .min(chars.len().saturating_sub(width));
    let last = (first + width).min(chars.len());
    let byte = |n: usize| chars.get(n).map_or(text.len(), |(i, _)| *i);
    (byte(first), byte(last))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fitting_and_windows() {
        assert_eq!(fit("short", 10), "short");
        assert_eq!(fit("a longer line", 6), "a lon…");
        let text = "0123456789abcdefghij";
        assert_eq!(window(text, 0, 30), (0, 20));
        assert_eq!(window(text, 15, 9), (11, 20));
        assert_eq!(window(text, 9, 9), (6, 15));
        assert_eq!(window("é1234", 2, 3), (0, 4));
    }
}
