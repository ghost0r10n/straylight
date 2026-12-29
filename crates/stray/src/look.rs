//! Colours and marks, only for who reads on a terminal: programs get the bare text.
use std::fmt::Display;
use std::io::IsTerminal;
use std::sync::OnceLock;

fn wanted(terminal: bool) -> bool {
    let set = |v: &str| std::env::var_os(v).is_some_and(|x| !x.is_empty());
    terminal && !set("NO_COLOR") && std::env::var_os("TERM").is_none_or(|t| t != "dumb")
}
/// Is somebody looking?
pub fn fancy() -> bool {
    static F: OnceLock<bool> = OnceLock::new();
    *F.get_or_init(|| wanted(std::io::stdout().is_terminal()))
}
fn paint(on: bool, code: &str, s: impl Display) -> String {
    if on {
        format!("\x1b[{code}m{s}\x1b[0m")
    } else {
        s.to_string()
    }
}
/// The yellow of the logo.
const YELLOW: &str = "38;5;214";

pub fn strong(s: impl Display) -> String {
    paint(fancy(), "1", s)
}
pub fn faint(s: impl Display) -> String {
    paint(fancy(), "2", s)
}
pub fn warn(s: impl Display) -> String {
    paint(fancy(), "33", s)
}
/// A command to copy, or a secret to write down.
pub fn key(s: impl Display) -> String {
    paint(fancy(), &format!("1;{YELLOW}"), s)
}
/// A command inside a sentence.
pub fn command(s: impl Display) -> String {
    if fancy() { key(s) } else { format!("`{s}`") }
}
fn mark(code: &str, sign: &str) -> String {
    if fancy() {
        format!("{} ", paint(true, code, sign))
    } else {
        String::new()
    }
}
pub fn done() -> String {
    mark("32", "✓")
}
pub fn waiting() -> String {
    mark("2", "…")
}
pub fn careful() -> String {
    mark("33", "!")
}
/// A light: on, or off.
pub fn light(on: bool) -> String {
    if on {
        mark("32", "●")
    } else {
        mark("2", "○")
    }
}
/// The number two people read to each other.
pub fn number(n: &str) -> String {
    if !fancy() {
        return format!("  Check number: {n}");
    }
    let line = "─".repeat(n.chars().count() + 6);
    format!(
        "  {}\n  {}   {}   {}  Check number\n  {}",
        faint(format!("╭{line}╮")),
        faint("│"),
        key(n),
        faint("│"),
        faint(format!("╰{line}╯"))
    )
}
/// Black on white, whatever the colours of the terminal: readers fail on an inverted QR code.
pub fn on_paper(s: &str) -> String {
    let lines = s.lines().map(|l| paint(true, "38;5;16;48;5;231", l));
    lines.collect::<Vec<_>>().join("\n")
}
pub fn error(e: &str) -> String {
    let on = wanted(std::io::stderr().is_terminal());
    format!("{} {e}", paint(on, "1;31", "Error:"))
}
pub fn help() -> clap::builder::Styles {
    use clap::builder::styling::{Ansi256Color, Style};
    let title = Style::new().bold();
    let name = Style::new().fg_color(Some(Ansi256Color(214).into()));
    clap::builder::Styles::styled()
        .header(title)
        .usage(title)
        .literal(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn programs_get_the_bare_text() {
        assert_eq!(paint(false, "1", "x"), "x");
        assert_eq!(paint(true, "1", "x"), "\x1b[1mx\x1b[0m");
        assert!(!wanted(false));
    }
}
