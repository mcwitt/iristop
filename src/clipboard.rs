//! Send only the selected value, and only on an explicit copy request.
use serde::{Deserialize, Serialize};
use std::{
    env,
    io::{self, Write},
    process::{Command, Stdio},
};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Clipboard {
    #[default]
    Auto,
    System,
    Osc52,
}

impl Clipboard {
    pub fn copy(self, value: &str) -> &'static str {
        let ssh = ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"]
            .iter()
            .any(|k| present(k));
        self.send(ssh, || desktop(value), || osc52(io::stdout().lock(), value))
    }

    fn send(
        self,
        ssh: bool,
        desktop: impl FnOnce() -> bool,
        terminal: impl FnOnce() -> io::Result<()>,
    ) -> &'static str {
        // Never silently write to a remote desktop over SSH.
        if matches!(self, Self::System) || (matches!(self, Self::Auto) && !ssh) {
            if desktop() {
                return "Copied";
            }
            if matches!(self, Self::System) {
                return "Copy failed";
            }
        }
        // A successful write doesn't tell us whether the terminal accepted it.
        match terminal() {
            Ok(()) => "Sent to terminal",
            Err(_) => "Copy failed",
        }
    }
}

fn present(key: &str) -> bool {
    env::var_os(key).is_some_and(|v| !v.is_empty())
}

fn desktop(value: &str) -> bool {
    let copy = |program: &str, args: &[&str]| {
        pipe(Command::new(program).args(args), value).unwrap_or(false)
    };
    if cfg!(target_os = "macos") {
        return copy("pbcopy", &[]);
    }
    (present("WAYLAND_DISPLAY") && copy("wl-copy", &["--type", "text/plain;charset=utf-8"]))
        || (present("DISPLAY")
            && (copy("xclip", &["-selection", "clipboard", "-in"])
                || copy("xsel", &["--clipboard", "--input"])))
}

fn pipe(command: &mut Command, value: &str) -> io::Result<bool> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let written = child.stdin.take().unwrap().write_all(value.as_bytes());
    let status = child.wait()?;
    Ok(written.is_ok() && status.success())
}

fn osc52(mut output: impl Write, value: &str) -> io::Result<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    write!(output, "\x1b]52;c;{}\x07", STANDARD.encode(value))?;
    output.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_selection_never_writes_twice() {
        let never = || panic!("unexpected desktop copy");
        let no_terminal = || panic!("unexpected terminal copy");
        let terminal = || Ok(());
        assert_eq!(Clipboard::Auto.send(false, || true, no_terminal), "Copied");
        assert_eq!(
            Clipboard::Auto.send(true, never, terminal),
            "Sent to terminal"
        );
        assert_eq!(
            Clipboard::Auto.send(false, || false, terminal),
            "Sent to terminal"
        );
        assert_eq!(Clipboard::System.send(true, || true, no_terminal), "Copied");
        assert_eq!(
            Clipboard::System.send(false, || false, no_terminal),
            "Copy failed"
        );
        assert_eq!(
            Clipboard::Osc52.send(false, never, terminal),
            "Sent to terminal"
        );
        assert_eq!(
            Clipboard::Osc52.send(false, never, || Err(io::ErrorKind::BrokenPipe.into())),
            "Copy failed"
        );
    }

    #[test]
    fn terminal_write_is_one_base64_clipboard_sequence() {
        let mut output = vec![];
        osc52(&mut output, "abc").unwrap();
        assert_eq!(output, b"\x1b]52;c;YWJj\x07");
    }
}
