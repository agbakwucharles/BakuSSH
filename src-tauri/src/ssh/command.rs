//! The only way to build remote command lines. Program names and scripts are `&'static str`;
//! every runtime value goes through `quote`, which is safe in POSIX shells, fish and csh.

use crate::error::{AppError, Result};

#[derive(Debug, Clone)]
pub struct Cmd {
    line: String,
}

/// Quote one argument. Backslashes are placed outside the single quotes because fish treats
/// them as escapes inside.
pub fn quote(arg: &str) -> String {
    if !arg.is_empty() && arg.bytes().all(|b| b.is_ascii_alphanumeric() || b"/._-:@%+,".contains(&b)) {
        return arg.to_string();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('\'');
    for c in arg.chars() {
        match c {
            '\'' => out.push_str("'\\''"),
            '\\' => out.push_str("'\\\\'"),
            // csh expands history even inside single quotes.
            '!' => out.push_str("'\\!'"),
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

impl Cmd {
    pub fn new(program: &'static str) -> Self {
        Self { line: program.to_string() }
    }
    /// A literal, compile-time argument or flag.
    pub fn lit(mut self, s: &'static str) -> Self {
        self.line.push(' ');
        self.line.push_str(&quote(s));
        self
    }
    /// A runtime value. Control characters are rejected: no supported argument needs them.
    pub fn arg(mut self, s: &str) -> Result<Self> {
        if s.chars().any(|c| c.is_control()) {
            return Err(AppError::validation("Names containing control characters are not supported here"));
        }
        self.line.push(' ');
        self.line.push_str(&quote(s));
        Ok(self)
    }
    /// Run a fixed one-line POSIX script; later `arg`s become `$1`, `$2`...
    pub fn script(script: &'static str) -> Self {
        Self::new("sh").lit("-c").lit(script).lit("sh")
    }
    pub fn sudo(self, with_password: bool) -> Self {
        let prefix = if with_password { "sudo -S -p '' -- " } else { "sudo -n -- " };
        Self { line: format!("{prefix}{}", self.line) }
    }
    pub fn as_str(&self) -> &str {
        &self.line
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NASTY: &[&str] = &[
        "plain",
        "",
        "a b",
        "$(touch x)",
        "`id`",
        "; rm -rf /",
        "it's",
        "\\",
        "a\\",
        "\\'; id #",
        "-rf",
        "*",
        "~",
        "|&><",
        "\"",
        "é ü",
        "!!",
        "${HOME}",
    ];

    #[test]
    fn quoting_round_trips_through_real_shells() {
        for shell in ["/bin/sh", "/bin/bash", "/bin/zsh", "/bin/csh"] {
            if !std::path::Path::new(shell).exists() {
                continue;
            }
            for value in NASTY {
                let line = format!("printf %s {}", quote(value));
                let out = std::process::Command::new(shell)
                    .args(["-c", &line])
                    .stdin(std::process::Stdio::null())
                    .output()
                    .unwrap();
                assert_eq!(String::from_utf8_lossy(&out.stdout), *value, "shell {shell}, line {line}");
            }
        }
    }

    #[test]
    fn rejects_control_characters() {
        assert!(Cmd::new("ls").arg("a\nb").is_err());
        assert!(Cmd::new("ls").arg("a\0b").is_err());
    }

    /// Runs the local shell, which Windows does not have. The commands themselves only ever run on servers.
    #[cfg(unix)]
    #[test]
    fn script_arguments_are_positional() {
        let c = Cmd::script("printf '%s|%s' \"$1\" \"$2\"").arg("x; id").unwrap().arg("it's").unwrap();
        let out = std::process::Command::new("/bin/sh").args(["-c", c.as_str()]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "x; id|it's");
    }
}
