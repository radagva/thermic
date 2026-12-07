//! Key spec parsing ("C-a"), default bindings, dead-key composition, and encoding keys to PTY bytes.

use crate::config::KeyConfig;
use crate::protocol::{Key, KeyCode, Mods, Named};
use std::collections::HashMap;

/// Normalize so that bindings match regardless of how the client reported shift.
pub fn normalize(mut k: Key) -> Key {
    if let KeyCode::Char(c) = k.code {
        // Shift is already folded into the character ('A', '%', ...).
        if !c.is_alphabetic() || c.is_uppercase() || !k.mods.ctrl {
            k.mods.shift = false;
        }
        if k.mods.ctrl && c.is_ascii_uppercase() {
            k.code = KeyCode::Char(c.to_ascii_lowercase());
            k.mods.shift = true;
        }
    }
    k
}

pub fn parse_key(spec: &str) -> Option<Key> {
    let mut mods = Mods::default();
    let mut rest = spec;
    loop {
        if rest.len() > 2 && rest.as_bytes()[1] == b'-' {
            match &rest[..1] {
                "C" => mods.ctrl = true,
                "M" | "A" => mods.alt = true,
                "S" => mods.shift = true,
                "D" => mods.sup = true, // Cmd (macOS), as in nvim's <D-…>
                _ => break,
            }
            rest = &rest[2..];
        } else {
            break;
        }
    }
    let code = match rest.to_ascii_lowercase().as_str() {
        "enter" | "return" | "cr" => KeyCode::Named(Named::Enter),
        "tab" => KeyCode::Named(Named::Tab),
        "bspace" | "backspace" => KeyCode::Named(Named::Backspace),
        "escape" | "esc" => KeyCode::Named(Named::Escape),
        "space" => KeyCode::Char(' '),
        "up" => KeyCode::Named(Named::Up),
        "down" => KeyCode::Named(Named::Down),
        "left" => KeyCode::Named(Named::Left),
        "right" => KeyCode::Named(Named::Right),
        "home" => KeyCode::Named(Named::Home),
        "end" => KeyCode::Named(Named::End),
        "pageup" | "ppage" => KeyCode::Named(Named::PageUp),
        "pagedown" | "npage" => KeyCode::Named(Named::PageDown),
        "delete" | "dc" => KeyCode::Named(Named::Delete),
        s if s.len() > 1 && s.starts_with('f') && s[1..].parse::<u8>().is_ok() => {
            KeyCode::Named(Named::F(s[1..].parse().unwrap()))
        }
        _ => {
            let mut it = rest.chars();
            let c = it.next()?;
            if it.next().is_some() {
                return None;
            }
            KeyCode::Char(c)
        }
    };
    Some(normalize(Key { code, mods }))
}

pub const DEFAULT_BINDINGS: &[(&str, &str)] = &[
    ("c", "new-window"),
    ("n", "next-window"),
    ("p", "prev-window"),
    ("Tab", "last-window"),
    (",", "rename-window"),
    ("&", "kill-window"),
    ("x", "kill-pane"),
    ("%", "split-right"),
    ("\"", "split-down"),
    ("|", "split-right"),
    ("-", "split-down"),
    ("h", "focus-left"),
    ("j", "focus-down"),
    ("k", "focus-up"),
    ("l", "focus-right"),
    ("Left", "focus-left"),
    ("Down", "focus-down"),
    ("Up", "focus-up"),
    ("Right", "focus-right"),
    ("o", "focus-next"),
    ("z", "zoom"),
    ("=", "equalize"),
    ("H", "resize-left"),
    ("J", "resize-down"),
    ("K", "resize-up"),
    ("L", "resize-right"),
    ("S", "new-session"),
    ("$", "rename-session"),
    ("(", "prev-session"),
    (")", "next-session"),
    ("s", "choose-session"),
    ("w", "choose-tree"),
    ("a", "agents"),
    ("b", "notifications"),
    ("q", "popup:usage"),
    ("f", "toggle-floating"),
    ("[", "copy-mode"),
    ("]", "paste"),
    ("d", "detach"),
    ("r", "reload-config"),
    ("?", "list-keys"),
    ("0", "select-window-0"),
    ("1", "select-window-1"),
    ("2", "select-window-2"),
    ("3", "select-window-3"),
    ("4", "select-window-4"),
    ("5", "select-window-5"),
    ("6", "select-window-6"),
    ("7", "select-window-7"),
    ("8", "select-window-8"),
    ("9", "select-window-9"),
];

/// Global (no-prefix) defaults: macOS text-editing shortcuts, as in Ghostty.
/// Override or remove them in `[keys.global]` (`"M-Left" = "none"`).
pub const DEFAULT_GLOBAL: &[(&str, &str)] = &[
    ("D-Left", "send-keys:\\x01"),  // Cmd-Left: start of line (C-a)
    ("D-Right", "send-keys:\\x05"), // Cmd-Right: end of line (C-e)
    ("M-Left", "send-keys:\\eb"),   // Option-Left: word back
    ("M-Right", "send-keys:\\ef"),  // Option-Right: word forward
];

pub struct Bindings {
    pub prefix: Key,
    pub prefix_spec: String,
    pub prefixed: HashMap<Key, String>,
    pub global: HashMap<Key, String>,
    pub repeat: std::collections::HashSet<Key>,
    pub repeat_time: std::time::Duration,
}

impl Bindings {
    pub fn from_config(cfg: &KeyConfig) -> Bindings {
        let prefix = parse_key(&cfg.prefix).unwrap_or_else(|| parse_key("C-a").unwrap());
        let mut prefixed = HashMap::new();
        if !cfg.no_defaults {
            for (k, a) in DEFAULT_BINDINGS {
                prefixed.insert(parse_key(k).unwrap(), a.to_string());
            }
        }
        // Pressing the prefix twice sends it through.
        prefixed.insert(prefix, "send-prefix".into());
        for (k, a) in &cfg.bindings {
            match parse_key(k) {
                Some(key) if a == "none" => {
                    prefixed.remove(&key);
                }
                Some(key) => {
                    prefixed.insert(key, a.clone());
                }
                None => log::warn!("bad key in [keys.bindings]: {k}"),
            }
        }
        let mut global: HashMap<Key, String> =
            DEFAULT_GLOBAL.iter().map(|(k, a)| (parse_key(k).unwrap(), a.to_string())).collect();
        for (k, a) in &cfg.global {
            match parse_key(k) {
                Some(key) if a == "none" => {
                    global.remove(&key);
                }
                Some(key) => {
                    global.insert(key, a.clone());
                }
                None => log::warn!("bad key in [keys.global]: {k}"),
            }
        }
        let repeat = cfg.repeat.iter().filter_map(|k| parse_key(k)).collect();
        Bindings {
            prefix,
            prefix_spec: cfg.prefix.clone(),
            prefixed,
            global,
            repeat,
            repeat_time: std::time::Duration::from_millis(cfg.repeat_time),
        }
    }
}

/// Active macOS Option dead-key state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeadAccent {
    /// Option + n -> tilde (~): n -> ñ, a -> ã, o -> õ
    Tilde,
    /// Option + e -> acute (´): a -> á, e -> é, i -> í, o -> ó, u -> ú
    Acute,
}
/// Stateful composer for macOS Option + dead-key sequences (`M-n` then `n` -> `ñ`, `M-e` then vowel).
#[derive(Debug, Default, Clone, Copy)]
pub struct DeadKeyComposer {
    pending: Option<DeadAccent>,
}

impl DeadKeyComposer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub fn clear(&mut self) {
        self.pending = None;
    }

    fn compose_char(accent: DeadAccent, c: char) -> Option<char> {
        match accent {
            DeadAccent::Tilde => match c {
                'n' => Some('ñ'),
                'N' => Some('Ñ'),
                'a' => Some('ã'),
                'A' => Some('Ã'),
                'o' => Some('õ'),
                'O' => Some('Õ'),
                _ => None,
            },
            DeadAccent::Acute => match c {
                'a' => Some('á'),
                'A' => Some('Á'),
                'e' => Some('é'),
                'E' => Some('É'),
                'i' => Some('í'),
                'I' => Some('Í'),
                'o' => Some('ó'),
                'O' => Some('Ó'),
                'u' => Some('ú'),
                'U' => Some('Ú'),
                _ => None,
            },
        }
    }

    fn fallback_dead_key(accent: DeadAccent) -> Key {
        let c = match accent {
            DeadAccent::Tilde => 'n',
            DeadAccent::Acute => 'e',
        };
        Key {
            code: KeyCode::Char(c),
            mods: Mods { alt: true, ..Default::default() },
        }
    }

    /// Feed a key event. Returns `Some(Vec<Key>)` to process/encode now, or `None` if waiting
    /// for the next character after arming a dead key.
    pub fn step(&mut self, key: Key) -> Option<Vec<Key>> {
        let norm = normalize(key);

        // Arm dead key on Option+n or Option+e (without Ctrl or Super).
        if !norm.mods.ctrl
            && !norm.mods.sup
            && norm.mods.alt
            && matches!(norm.code, KeyCode::Char('n' | 'e'))
        {
            let next_accent = match norm.code {
                KeyCode::Char('n') => DeadAccent::Tilde,
                KeyCode::Char('e') => DeadAccent::Acute,
                _ => unreachable!(),
            };

            let mut emitted = Vec::new();
            if let Some(prev) = self.pending.take() {
                // Pressing a dead key twice in a row flushes the previous one first.
                emitted.push(Self::fallback_dead_key(prev));
            }
            self.pending = Some(next_accent);
            return if emitted.is_empty() { None } else { Some(emitted) };
        }

        let Some(accent) = self.pending.take() else {
            return Some(vec![norm]);
        };

        // If a dead key is active and the next key is an unmodified (or Shift-only) character,
        // attempt composition.
        if !norm.mods.ctrl && !norm.mods.alt && !norm.mods.sup {
            if let KeyCode::Char(c) = norm.code {
                if let Some(composed) = Self::compose_char(accent, c) {
                    return Some(vec![Key {
                        code: KeyCode::Char(composed),
                        mods: Mods::default(),
                    }]);
                }
            }
        }

        // Non-composing follow-up: emit the original Option+key first, then this key.
        Some(vec![Self::fallback_dead_key(accent), norm])
    }
}

/// Human description of an action for the key list.
pub fn describe(action: &str) -> String {
    let fixed = match action {
        "new-window" => "new window",
        "next-window" => "next window",
        "prev-window" => "previous window",
        "last-window" => "last window",
        "rename-window" => "rename window",
        "kill-window" => "kill window",
        "kill-pane" => "kill pane",
        "kill-session" => "kill session",
        "split-right" => "split right (side by side)",
        "split-down" => "split down (stacked)",
        "focus-left" => "focus pane left",
        "focus-right" => "focus pane right",
        "focus-up" => "focus pane up",
        "focus-down" => "focus pane down",
        "focus-next" => "focus next pane",
        "last-pane" => "focus last pane",
        "navigate-left" => "focus left (or pass to vim)",
        "navigate-right" => "focus right (or pass to vim)",
        "navigate-up" => "focus up (or pass to vim)",
        "navigate-down" => "focus down (or pass to vim)",
        "navigate-last" => "focus last pane (or pass to vim)",
        "move-pane-left" => "move pane to the far left",
        "move-pane-right" => "move pane to the far right",
        "move-pane-up" => "move pane to the top",
        "move-pane-down" => "move pane to the bottom",
        "zoom" => "zoom pane",
        "equalize" => "equalize splits",
        "resize-left" => "resize pane left",
        "resize-right" => "resize pane right",
        "resize-up" => "resize pane up",
        "resize-down" => "resize pane down",
        "new-session" => "new session",
        "rename-session" => "rename session",
        "next-session" => "next session",
        "prev-session" => "previous session",
        "last-session" => "last session",
        "choose-session" => "choose session",
        "choose-tree" => "sessions / windows / agents tree",
        "agents" => "list AI agents",
        "notifications" => "agent notifications (bell)",
        "list-keys" | "help" => "show all shortcuts",
        "toggle-floating" => "toggle floating pane",
        "copy-mode" => "copy / history mode (vim)",
        "paste" => "paste clipboard",
        "detach" => "detach (close window)",
        "reload-config" => "reload config",
        "settings" => "open settings",
        "send-prefix" => "send the prefix key",
        _ => "",
    };
    if !fixed.is_empty() {
        return fixed.to_string();
    }
    if let Some(n) = action.strip_prefix("select-window-") {
        return format!("select window {n}");
    }
    if let Some(n) = action.strip_prefix("popup:") {
        return format!("toggle popup '{n}'");
    }
    if let Some(n) = action.strip_prefix("command:") {
        return format!("run command '{n}'");
    }
    if let Some(n) = action.strip_prefix("run:") {
        return format!("run: {n}");
    }
    if let Some(n) = action.strip_prefix("send-keys:") {
        return format!("send keys {n}");
    }
    action.to_string()
}

/// Decode `\e`, `\x1b`, `\r`, `\n`, `\t`, `\\` escapes for `send-keys:`.
pub fn unescape(s: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 1 < b.len() {
            match b[i + 1] {
                b'e' | b'E' => out.push(0x1b),
                b'r' => out.push(b'\r'),
                b'n' => out.push(b'\n'),
                b't' => out.push(b'\t'),
                b'\\' => out.push(b'\\'),
                b'x' => {
                    if let Some(v) = s.get(i + 2..i + 4).and_then(|h| u8::from_str_radix(h, 16).ok()) {
                        out.push(v);
                        i += 4;
                        continue;
                    }
                    out.push(b'x');
                }
                c => {
                    out.push(b'\\');
                    out.push(c);
                }
            }
            i += 2;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    out
}

fn mod_param(m: Mods) -> u8 {
    1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.ctrl as u8
}

/// Encode a key for the PTY (xterm-style).
pub fn encode(k: Key, app_cursor: bool) -> Vec<u8> {
    let m = k.mods;
    let any_mod = m.shift || m.alt || m.ctrl;
    let mut out = Vec::new();
    match k.code {
        KeyCode::Char(c) => {
            if m.alt {
                out.push(0x1b);
            }
            if m.ctrl {
                let b = match c {
                    'a'..='z' => Some(c as u8 - b'a' + 1),
                    'A'..='Z' => Some(c as u8 - b'A' + 1),
                    '@' | ' ' | '2' => Some(0),
                    '[' | '3' => Some(0x1b),
                    '\\' | '4' => Some(0x1c),
                    ']' | '5' => Some(0x1d),
                    '^' | '6' => Some(0x1e),
                    '_' | '/' | '-' | '7' => Some(0x1f),
                    '?' | '8' => Some(0x7f),
                    _ => None,
                };
                if let Some(b) = b {
                    out.push(b);
                    return out;
                }
            }
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
        }
        KeyCode::Named(n) => {
            let csi = |out: &mut Vec<u8>, final_: char| {
                if any_mod {
                    out.extend_from_slice(format!("\x1b[1;{}{}", mod_param(m), final_).as_bytes());
                } else if app_cursor {
                    out.extend_from_slice(format!("\x1bO{final_}").as_bytes());
                } else {
                    out.extend_from_slice(format!("\x1b[{final_}").as_bytes());
                }
            };
            let tilde = |out: &mut Vec<u8>, num: u8| {
                if any_mod {
                    out.extend_from_slice(format!("\x1b[{num};{}~", mod_param(m)).as_bytes());
                } else {
                    out.extend_from_slice(format!("\x1b[{num}~").as_bytes());
                }
            };
            match n {
                Named::Enter => {
                    if m.alt {
                        out.push(0x1b);
                    }
                    out.push(b'\r');
                }
                Named::Tab if m.shift => out.extend_from_slice(b"\x1b[Z"),
                Named::Tab => out.push(b'\t'),
                Named::Backspace => {
                    if m.alt {
                        out.push(0x1b);
                    }
                    out.push(if m.ctrl { 0x08 } else { 0x7f });
                }
                Named::Escape => out.push(0x1b),
                Named::Up => csi(&mut out, 'A'),
                Named::Down => csi(&mut out, 'B'),
                Named::Right => csi(&mut out, 'C'),
                Named::Left => csi(&mut out, 'D'),
                Named::Home => csi(&mut out, 'H'),
                Named::End => csi(&mut out, 'F'),
                Named::Insert => tilde(&mut out, 2),
                Named::Delete => tilde(&mut out, 3),
                Named::PageUp => tilde(&mut out, 5),
                Named::PageDown => tilde(&mut out, 6),
                Named::F(f @ 1..=4) => {
                    let c = (b'P' + f - 1) as char;
                    if any_mod {
                        out.extend_from_slice(format!("\x1b[1;{}{c}", mod_param(m)).as_bytes());
                    } else {
                        out.extend_from_slice(format!("\x1bO{c}").as_bytes());
                    }
                }
                Named::F(f) => {
                    let num = match f {
                        5 => 15,
                        6 => 17,
                        7 => 18,
                        8 => 19,
                        9 => 20,
                        10 => 21,
                        11 => 23,
                        12 => 24,
                        _ => return out,
                    };
                    tilde(&mut out, num);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_specs() {
        let k = parse_key("C-a").unwrap();
        assert_eq!(k.code, KeyCode::Char('a'));
        assert!(k.mods.ctrl);
        assert_eq!(parse_key("%").unwrap().code, KeyCode::Char('%'));
        assert_eq!(parse_key("C-space").unwrap().code, KeyCode::Char(' '));
        assert_eq!(parse_key("F5").unwrap().code, KeyCode::Named(Named::F(5)));
    }

    #[test]
    fn encodes() {
        assert_eq!(encode(parse_key("C-c").unwrap(), false), vec![3]);
        assert_eq!(encode(parse_key("M-x").unwrap(), false), b"\x1bx".to_vec());
        assert_eq!(encode(parse_key("Up").unwrap(), true), b"\x1bOA".to_vec());
        assert_eq!(encode(parse_key("C-Left").unwrap(), false), b"\x1b[1;5D".to_vec());
    }

    #[test]
    fn default_globals() {
        let b = Bindings::from_config(&KeyConfig::default());
        let cmd_left = Key { code: KeyCode::Named(Named::Left), mods: Mods { sup: true, ..Default::default() } };
        assert_eq!(b.global.get(&normalize(cmd_left)).map(|a| unescape(&a["send-keys:".len()..])), Some(vec![1]));
        let alt_right = parse_key("M-Right").unwrap();
        assert_eq!(b.global.get(&alt_right).map(|a| unescape(&a["send-keys:".len()..])), Some(b"\x1bf".to_vec()));
        let mut cfg = KeyConfig::default();
        cfg.global.insert("M-Left".into(), "none".into());
        assert!(!Bindings::from_config(&cfg).global.contains_key(&parse_key("M-Left").unwrap()));
    }

    #[test]
    fn unescapes() {
        assert_eq!(unescape("\\e[13;2u"), b"\x1b[13;2u".to_vec());
        assert_eq!(unescape("\\x1b[A"), b"\x1b[A".to_vec());
        assert_eq!(unescape("a\\nb"), b"a\nb".to_vec());
    }

    #[test]
    fn shifted_chars_match() {
        let sent = Key { code: KeyCode::Char('%'), mods: Mods { shift: true, ..Default::default() } };
        assert_eq!(normalize(sent), parse_key("%").unwrap());
    }

    #[test]
    fn composes_option_n_to_enie_and_vowels() {
        let mut composer = DeadKeyComposer::new();
        assert!(!composer.is_pending());
        assert_eq!(composer.step(parse_key("M-n").unwrap()), None);
        assert!(composer.is_pending());
        let out = composer.step(parse_key("n").unwrap()).unwrap();
        assert!(!composer.is_pending());
        assert_eq!(out, vec![Key { code: KeyCode::Char('ñ'), mods: Mods::default() }]);
        assert_eq!(encode(out[0], false), "ñ".as_bytes().to_vec());

        assert_eq!(composer.step(parse_key("M-n").unwrap()), None);
        let out_upper = composer.step(Key { code: KeyCode::Char('N'), mods: Mods { shift: true, ..Default::default() } }).unwrap();
        assert_eq!(out_upper, vec![Key { code: KeyCode::Char('Ñ'), mods: Mods::default() }]);

        assert_eq!(composer.step(parse_key("M-n").unwrap()), None);
        let out_a = composer.step(parse_key("a").unwrap()).unwrap();
        assert_eq!(out_a, vec![Key { code: KeyCode::Char('ã'), mods: Mods::default() }]);
    }

    #[test]
    fn composes_option_e_vowels_and_falls_back_on_non_vowel() {
        let mut composer = DeadKeyComposer::new();
        for (v, expected) in [
            ('a', 'á'), ('e', 'é'), ('i', 'í'), ('o', 'ó'), ('u', 'ú'),
            ('A', 'Á'), ('E', 'É'), ('I', 'Í'), ('O', 'Ó'), ('U', 'Ú'),
        ] {
            assert_eq!(composer.step(parse_key("M-e").unwrap()), None);
            let out = composer.step(Key { code: KeyCode::Char(v), mods: Mods::default() }).unwrap();
            assert_eq!(out, vec![Key { code: KeyCode::Char(expected), mods: Mods::default() }]);
            assert_eq!(encode(out[0], false), expected.to_string().as_bytes().to_vec());
        }

        // Consecutive dead key flushes the first M-e and arms the second.
        assert_eq!(composer.step(parse_key("M-e").unwrap()), None);
        let flushed = composer.step(parse_key("M-n").unwrap()).unwrap();
        assert_eq!(flushed, vec![parse_key("M-e").unwrap()]);
        let out_n = composer.step(parse_key("n").unwrap()).unwrap();
        assert_eq!(out_n, vec![Key { code: KeyCode::Char('ñ'), mods: Mods::default() }]);

        // Non-composing follow-up flushes M-e (`\x1be`) followed by `x`.
        assert_eq!(composer.step(parse_key("M-e").unwrap()), None);
        let fallback = composer.step(parse_key("x").unwrap()).unwrap();
        let bytes: Vec<u8> = fallback.into_iter().flat_map(|k| encode(k, false)).collect();
        assert_eq!(bytes, b"\x1bex".to_vec());

        // Clear drops pending dead key state.
        assert_eq!(composer.step(parse_key("M-e").unwrap()), None);
        assert!(composer.is_pending());
        composer.clear();
        assert!(!composer.is_pending());
    }
}
