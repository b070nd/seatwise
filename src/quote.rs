//! Quoting for the places seatwise writes a path into text that another program reads as a command. One helper per
//! target syntax, so every place protects the same characters.

/// One word for a POSIX shell (sh, bash, zsh): inside single quotes everything stays as it is.
pub fn sh(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// One word for fish, which reads backslashes inside single quotes.
pub fn fish(s: &str) -> String {
    format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"))
}

/// One word for PowerShell, which also takes the typographic single quotes as quotes.
pub fn powershell(s: &str) -> String {
    let mut out = String::from("'");
    for c in s.chars() {
        if matches!(c, '\'' | '‘' | '’' | '‚' | '‛') {
            out.push(c);
        }
        out.push(c);
    }
    out + "'"
}

/// One word on a `cmd` command line.
pub fn cmd(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

/// [`cmd`] for a line of a `.cmd` file, where `%` starts a variable even inside quotes.
pub fn cmd_script(s: &str) -> String {
    cmd(s).replace('%', "%%")
}

/// One word in a systemd unit, where `%` starts a specifier.
pub fn systemd(s: &str) -> String {
    let s = s
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    format!("\"{s}\"")
}

/// [`systemd`] for the words of `ExecStart=`, where `$` starts a variable too.
pub fn systemd_exec(s: &str) -> String {
    systemd(s).replace('$', "$$")
}

/// The seat binary as the first word of a command Claude Code runs (hooks, status line, headers helper). Double
/// quotes wherever they are enough: that is what earlier versions wrote, and on Windows it runs in `cmd` and Git
/// Bash alike. A path a shell would still read something into gets single quotes.
pub fn program(path: &str) -> String {
    if cfg!(windows) {
        if path.contains(['$', '`']) {
            return sh(&path.replace('\\', "/"));
        }
    } else if path.contains(['"', '$', '`', '\\']) {
        return sh(path);
    }
    format!("\"{path}\"")
}

/// A command that starts with a quoted program, taken apart: the program and what follows `sep`.
pub fn split_program<'a>(command: &'a str, sep: &str) -> Option<(String, &'a str)> {
    if let Some(rest) = command.strip_prefix('"') {
        let (exe, rest) = rest.split_once(&format!("\"{sep}"))?;
        return Some((exe.into(), rest));
    }
    let mut rest = command.strip_prefix('\'')?;
    let mut exe = String::new();
    loop {
        let (part, after) = rest.split_once('\'')?;
        exe.push_str(part);
        // `'\''` is a quote within the word; anything else ends it.
        match after.strip_prefix(r"\''") {
            Some(more) => {
                exe.push('\'');
                rest = more;
            }
            None => return Some((exe, after.strip_prefix(sep)?)),
        }
    }
}

/// A path inside a command printed for a person to type: bare when that is safe, and `~/` left for the shell.
pub fn typed(path: &str) -> String {
    let plain =
        |c: char| c.is_alphanumeric() || "/._-:~@".contains(c) || (cfg!(windows) && c == '\\');
    if path.chars().all(plain) {
        path.into()
    } else if cfg!(windows) {
        cmd(path)
    } else {
        match path.strip_prefix("~/") {
            Some(rest) => format!("~/{}", sh(rest)),
            None => sh(path),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quoted_program_comes_apart_again() {
        for path in ["/opt/seat", "/o p/it's/seat", "/a \"b\" $c `d`/it's/seat"] {
            let command = format!("{} hook tool w", program(path));
            let (exe, rest) = split_program(&command, " hook ").unwrap();
            assert_eq!((exe.as_str(), rest), (path, "tool w"), "{command}");
        }
        // What earlier versions wrote: double quotes around anything.
        let (exe, _) = split_program("\"/a $b/seat\" hook tool w", " hook ").unwrap();
        assert_eq!(exe, "/a $b/seat");
        assert_eq!(split_program("echo hook tool w", " hook "), None);
        assert_eq!(split_program("'/unfinished hook tool w", " hook "), None);
    }

    #[test]
    fn each_syntax_protects_what_it_reads() {
        assert_eq!(powershell("it's ’x’"), "'it''s ’’x’’'");
        assert_eq!(fish(r"a\b's"), r"'a\\b\'s'");
        assert_eq!(cmd_script("50% \"x\""), r#""50%% ""x""""#);
        assert_eq!(systemd(r#"/a "b" 5% $c\"#), r#""/a \"b\" 5%% $c\\""#);
        assert_eq!(systemd_exec("/a $c"), r#""/a $$c""#);
    }

    #[test]
    fn a_typed_path_is_bare_only_when_safe() {
        assert_eq!(typed("~/.claude-work"), "~/.claude-work");
        assert_eq!(typed("plan-fit@work"), "plan-fit@work");
        if !cfg!(windows) {
            assert_eq!(typed("~/My Work"), "~/'My Work'");
            assert_eq!(typed("/it's $x"), r"'/it'\''s $x'");
        }
    }
}
