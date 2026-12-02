//! Text seatwise appends to a Claude Code session's system prompt, next to whatever the session's own arguments append.

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};

/// What a preset with `test_hardening = true` appends. Advice: nothing checks that the session follows it.
pub const TEST_HARDENING: &str = "Before you finish a task that changed code, do one more pass over its tests: \
add edge-case and failure tests (errors, odd input, missing or broken files), run them, and fix what they \
find. Say what you covered and what you left untested.";

const INLINE: &str = "--append-system-prompt";
const FILE: &str = "--append-system-prompt-file";

/// `args` with `text` appended to the system prompt. A prompt the arguments already append is extended, so there is
/// still one flag: older Claude Code versions don't take the inline and the file form together, and what a repeated
/// flag does isn't documented. A prompt file stays as it is; the session reads a combined copy from the data folder.
pub fn append(args: &[String], text: &str) -> Result<Vec<String>> {
    let mut out = args.to_vec();
    let end = out.iter().position(|a| a == "--").unwrap_or(out.len());
    for flag in [INLINE, FILE] {
        for i in 0..end {
            let joined = out[i]
                .strip_prefix(flag)
                .and_then(|rest| rest.strip_prefix('='))
                .map(str::to_string);
            let (at, value) = match joined {
                Some(v) => (i, v),
                None if out[i] == flag && i + 1 < end => (i + 1, out[i + 1].clone()),
                None => continue,
            };
            let value = if flag == INLINE {
                format!("{value}\n\n{text}")
            } else {
                // A file that can't be read is Claude Code's to report.
                match std::fs::read(&value) {
                    // The file's own bytes, text or not: seatwise's part is added after them.
                    Ok(own) => {
                        let mut all = own.trim_ascii_end().to_vec();
                        all.extend_from_slice(format!("\n\n{text}\n").as_bytes());
                        combined_file(&all)?
                    }
                    Err(_) => return Ok(out),
                }
            };
            out[at] = if at == i {
                format!("{flag}={value}")
            } else {
                value
            };
            return Ok(out);
        }
    }
    out.splice(0..0, [INLINE.to_string(), text.to_string()]);
    Ok(out)
}

/// Named after its content, so sessions never change each other's.
fn combined_file(content: &[u8]) -> Result<String> {
    let name: String = Sha256::digest(content)
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect();
    let dir = crate::paths::data_dir().join("prompts");
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let file = dir.join(format!("{name}.md"));
    std::fs::write(&file, content).with_context(|| format!("writing {}", file.display()))?;
    Ok(file.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_appended_text_joins_a_flag_in_either_spelling_and_leaves_prompts_alone() {
        assert_eq!(
            append(&args(&["fix it"]), "more").unwrap(),
            args(&["--append-system-prompt", "more", "fix it"])
        );
        assert_eq!(
            append(&args(&["--append-system-prompt=own", "go"]), "more").unwrap(),
            args(&["--append-system-prompt=own\n\nmore", "go"])
        );
        // After `--` it is part of the prompt, not a flag.
        let after = args(&["--", "--append-system-prompt", "text"]);
        assert_eq!(append(&after, "more").unwrap()[2..], after[..]);
        // A prompt file that isn't there is left for Claude Code to report.
        let missing = args(&["--append-system-prompt-file", "/no/such/file"]);
        assert_eq!(append(&missing, "more").unwrap(), missing);
    }
}
