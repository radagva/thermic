//! Comment-preserving updates to `~/.config/thermic/config.toml`.

use std::collections::HashSet;
use std::path::Path;

/// Split a line's trailing `# comment` outside of quoted strings.
fn split_comment(line: &str) -> (&str, &str) {
    let mut in_dq = false;
    let mut in_sq = false;
    let mut esc = false;
    for (i, ch) in line.char_indices() {
        if esc {
            esc = false;
            continue;
        }
        match ch {
            '\\' if in_dq => esc = true,
            '"' if !in_sq => in_dq = !in_dq,
            '\'' if !in_dq => in_sq = !in_sq,
            '#' if !in_dq && !in_sq => {
                let code = line[..i].trim_end();
                let ws = &line[code.len()..i];
                let comment = &line[i..];
                return (code, &line[code.len()..code.len() + ws.len() + comment.len()]);
            }
            _ => {}
        }
    }
    (line.trim_end(), "")
}

/// Update `(section, key, toml_value)` pairs in `src`, preserving comments and unrelated sections.
/// `section == ""` targets top-level keys before the first `[section]`.
pub fn update_toml_str(src: &str, updates: &[(&str, &str, String)]) -> String {
    if updates.is_empty() {
        return src.to_string();
    }
    let mut lines: Vec<String> = src.lines().map(ToString::to_string).collect();
    let had_trailing_nl = src.ends_with('\n');
    let mut applied: HashSet<usize> = HashSet::new();
    let mut section = String::new();

    for line in &mut lines {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with("[[") {
            section = "__array__".into();
            continue;
        }
        if trimmed.starts_with('[') {
            if let Some(end) = trimmed.find(']') {
                section = trimmed[1..end].trim().to_string();
                continue;
            }
        }
        let (code, trailing) = split_comment(line);
        let Some((lhs, _)) = code.split_once('=') else { continue };
        let key = lhs.trim();
        let mut new_line = None;
        for (idx, (sec, k, val)) in updates.iter().enumerate() {
            if *sec == section && *k == key && !applied.contains(&idx) {
                let indent_len = line.len() - line.trim_start().len();
                let indent = &line[..indent_len];
                new_line = Some(format!("{indent}{key} = {val}{trailing}"));
                applied.insert(idx);
                break;
            }
        }
        if let Some(nl) = new_line {
            *line = nl;
        }
    }

    // Insert any keys that did not already exist in the file.
    for (idx, (sec, key, val)) in updates.iter().enumerate() {
        if applied.contains(&idx) {
            continue;
        }
        let new_line = format!("{key} = {val}");
        if sec.is_empty() {
            let pos = lines
                .iter()
                .position(|l| l.trim_start().starts_with('['))
                .unwrap_or(lines.len());
            let mut ins = pos;
            while ins > 0 && lines[ins - 1].trim().is_empty() {
                ins -= 1;
            }
            lines.insert(ins, new_line);
        } else {
            let mut cur = String::new();
            let mut sec_start = None;
            let mut last_content = None;
            for (i, l) in lines.iter().enumerate() {
                let t = l.trim();
                if t.is_empty() || t.starts_with('#') {
                    continue;
                }
                if t.starts_with("[[") {
                    cur = "__array__".into();
                    continue;
                }
                if t.starts_with('[') {
                    if let Some(end) = t.find(']') {
                        cur = t[1..end].trim().to_string();
                        if cur == *sec && sec_start.is_none() {
                            sec_start = Some(i);
                            last_content = Some(i);
                        }
                        continue;
                    }
                }
                if cur == *sec {
                    last_content = Some(i);
                }
            }
            if let Some(pos) = last_content {
                lines.insert(pos + 1, new_line);
            } else {
                if !lines.is_empty() && !lines.last().unwrap().trim().is_empty() {
                    lines.push(String::new());
                }
                lines.push(format!("[{sec}]"));
                lines.push(new_line);
            }
        }
    }

    let mut out = lines.join("\n");
    if had_trailing_nl || !out.is_empty() {
        out.push('\n');
    }
    out
}

pub fn write_config_updates(path: &Path, updates: &[(&str, &str, String)]) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let existing = std::fs::read_to_string(path).unwrap_or_default();
    let updated = update_toml_str(&existing, updates);
    std::fs::write(path, updated)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_comments_and_inserts_missing() {
        let src = "\
# top comment
theme = \"nord\" # keep this comment
scrollback = 10000

[window]
padding = 2
background_opacity = 0.93

[colors]
accent = \"#88c0d0\"
";
        let out = update_toml_str(
            src,
            &[
                ("", "theme", "\"kanagawa-dragon\"".into()),
                ("", "scroll_lines", "5".into()),
                ("window", "background_opacity", "1.0".into()),
                ("status", "show_font_size", "false".into()),
            ],
        );
        assert!(out.contains("theme = \"kanagawa-dragon\" # keep this comment"));
        assert!(out.contains("scroll_lines = 5\n\n[window]"));
        assert!(out.contains("background_opacity = 1.0"));
        assert!(out.contains("accent = \"#88c0d0\""));
        assert!(out.contains("[status]\nshow_font_size = false\n"));
    }
}
