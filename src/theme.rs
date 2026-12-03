//! Ghostty-compatible theme files.
//!
//! Format (one per line):
//! ```text
//! palette = 0=#1d1f21
//! background = #1d1f21
//! foreground = #c5c8c6
//! cursor-color = #c5c8c6
//! selection-background = #373b41
//! selection-foreground = #c5c8c6
//! ```
//! Lookup order for `theme = "name"`: `~/.config/thermic/themes/name`,
//! Ghostty's bundled themes, then built-ins.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub fn parse(s: &str) -> Option<Rgb> {
        let s = s.trim().trim_start_matches('#');
        if s.len() != 6 {
            return None;
        }
        let v = u32::from_str_radix(s, 16).ok()?;
        Some(Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
    }
    pub fn mix(self, o: Rgb, t: f32) -> Rgb {
        let m = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
        Rgb(m(self.0, o.0), m(self.1, o.1), m(self.2, o.2))
    }
}

#[derive(Debug, Clone)]
pub struct Theme {
    pub palette: [Rgb; 256],
    pub background: Rgb,
    pub foreground: Rgb,
    pub cursor: Rgb,
    pub selection_bg: Rgb,
    pub selection_fg: Option<Rgb>,
    /// UI token overrides from `[colors]`.
    pub ui: Ui,
}

#[derive(Debug, Clone, Default)]
pub struct Ui {
    pub accent: Option<Rgb>,
    pub bar_bg: Option<Rgb>,
    pub bar_fg: Option<Rgb>,
    pub muted: Option<Rgb>,
    pub border: Option<Rgb>,
    pub border_active: Option<Rgb>,
    pub popup_border: Option<Rgb>,
    pub menu_bg: Option<Rgb>,
    pub window_fg: Option<Rgb>,
    pub window_bg: Option<Rgb>,
    pub window_current_fg: Option<Rgb>,
    pub window_current_bg: Option<Rgb>,
    pub session_fg: Option<Rgb>,
    pub session_bg: Option<Rgb>,
    pub session_prefix_fg: Option<Rgb>,
    pub session_prefix_bg: Option<Rgb>,
    pub ask: Option<Rgb>,
    pub done: Option<Rgb>,
    pub busy: Option<Rgb>,
}

const DARK_16: [&str; 16] = [
    "#15161e", "#f7768e", "#9ece6a", "#e0af68", "#7aa2f7", "#bb9af7", "#7dcfff", "#a9b1d6",
    "#414868", "#ff899d", "#9fe044", "#faba4a", "#8db0ff", "#c7a9ff", "#a4daff", "#c0caf5",
];

const LIGHT_16: [&str; 16] = [
    "#e9e9ed", "#f52a65", "#587539", "#8c6c3e", "#2e7de9", "#9854f1", "#007197", "#6172b0",
    "#a1a6c5", "#f52a65", "#587539", "#8c6c3e", "#2e7de9", "#9854f1", "#007197", "#3760bf",
];

fn xterm_256(base16: &[&str; 16]) -> [Rgb; 256] {
    let mut p = [Rgb::default(); 256];
    for (i, c) in base16.iter().enumerate() {
        p[i] = Rgb::parse(c).unwrap();
    }
    let steps = [0u8, 95, 135, 175, 215, 255];
    for i in 0..216 {
        p[16 + i] = Rgb(steps[i / 36], steps[(i / 6) % 6], steps[i % 6]);
    }
    for i in 0..24 {
        let v = 8 + 10 * i as u8;
        p[232 + i] = Rgb(v, v, v);
    }
    p
}

impl Theme {
    pub fn builtin(name: &str) -> Option<Theme> {
        match name {
            "thermic-dark" => Some(Theme {
                palette: xterm_256(&DARK_16),
                background: Rgb::parse("#1a1b26").unwrap(),
                foreground: Rgb::parse("#c0caf5").unwrap(),
                cursor: Rgb::parse("#c0caf5").unwrap(),
                selection_bg: Rgb::parse("#33467c").unwrap(),
                selection_fg: None,
                ui: Ui::default(),
            }),
            "thermic-light" => Some(Theme {
                palette: xterm_256(&LIGHT_16),
                background: Rgb::parse("#e1e2e7").unwrap(),
                foreground: Rgb::parse("#3760bf").unwrap(),
                cursor: Rgb::parse("#3760bf").unwrap(),
                selection_bg: Rgb::parse("#b6bfe2").unwrap(),
                selection_fg: None,
                ui: Ui::default(),
            }),
            _ => None,
        }
    }

    pub fn dirs() -> Vec<PathBuf> {
        let mut v = vec![crate::config::config_dir().join("themes")];
        v.push(PathBuf::from("/Applications/Ghostty.app/Contents/Resources/ghostty/themes"));
        if let Some(h) = dirs::home_dir() {
            v.push(h.join(".config/ghostty/themes"));
        }
        v.push(PathBuf::from("/usr/share/ghostty/themes"));
        v
    }

    pub fn search_paths(name: &str) -> Vec<PathBuf> {
        Self::dirs().into_iter().map(|d| d.join(name)).collect()
    }

    pub fn load(name: &str) -> Theme {
        for p in Self::search_paths(name) {
            if let Ok(s) = std::fs::read_to_string(&p) {
                return Self::parse_ghostty(&s);
            }
        }
        Self::builtin(name).unwrap_or_else(|| {
            log::warn!("theme '{name}' not found, using thermic-dark");
            Self::builtin("thermic-dark").unwrap()
        })
    }

    pub fn parse_ghostty(src: &str) -> Theme {
        let mut t = Self::builtin("thermic-dark").unwrap();
        for line in src.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (k.trim(), v.trim());
            match k {
                "palette" => {
                    if let Some((i, c)) = v.split_once('=') {
                        if let (Ok(i), Some(c)) = (i.trim().parse::<usize>(), Rgb::parse(c)) {
                            if i < 256 {
                                t.palette[i] = c;
                            }
                        }
                    }
                }
                "background" => t.background = Rgb::parse(v).unwrap_or(t.background),
                "foreground" => t.foreground = Rgb::parse(v).unwrap_or(t.foreground),
                "cursor-color" => t.cursor = Rgb::parse(v).unwrap_or(t.cursor),
                "selection-background" => t.selection_bg = Rgb::parse(v).unwrap_or(t.selection_bg),
                "selection-foreground" => t.selection_fg = Rgb::parse(v),
                _ => {}
            }
        }
        t
    }

    /// Apply `[colors]` overrides. "default" means the terminal background.
    pub fn with_ui(mut self, c: &crate::config::UiColors) -> Theme {
        let bg = self.background;
        let p = |v: &Option<String>| -> Option<Rgb> {
            let v = v.as_deref()?.trim();
            if v.eq_ignore_ascii_case("default") {
                Some(bg)
            } else {
                Rgb::parse(v).or_else(|| {
                    log::warn!("bad color in [colors]: {v}");
                    None
                })
            }
        };
        self.ui = Ui {
            accent: p(&c.accent),
            bar_bg: p(&c.bar_bg),
            bar_fg: p(&c.bar_fg),
            muted: p(&c.muted),
            border: p(&c.border),
            border_active: p(&c.border_active),
            popup_border: p(&c.popup_border),
            menu_bg: p(&c.menu_bg),
            window_fg: p(&c.window_fg),
            window_bg: p(&c.window_bg),
            window_current_fg: p(&c.window_current_fg),
            window_current_bg: p(&c.window_current_bg),
            session_fg: p(&c.session_fg),
            session_bg: p(&c.session_bg),
            session_prefix_fg: p(&c.session_prefix_fg),
            session_prefix_bg: p(&c.session_prefix_bg),
            ask: p(&c.ask),
            done: p(&c.done),
            busy: p(&c.busy),
        };
        self
    }

    // UI colors: overrides first, otherwise derived from the palette.
    pub fn ui_muted(&self) -> Rgb {
        self.ui.muted.unwrap_or_else(|| self.foreground.mix(self.background, 0.55))
    }
    pub fn ui_bar_bg(&self) -> Rgb {
        self.ui.bar_bg.unwrap_or_else(|| self.background.mix(self.foreground, 0.06))
    }
    pub fn ui_bar_fg(&self) -> Rgb {
        self.ui.bar_fg.unwrap_or(self.foreground)
    }
    pub fn ui_menu_bg(&self) -> Rgb {
        self.ui.menu_bg.unwrap_or_else(|| self.background.mix(self.foreground, 0.10))
    }
    pub fn ui_accent(&self) -> Rgb {
        self.ui.accent.unwrap_or(self.palette[4])
    }
    pub fn ui_ask(&self) -> Rgb {
        self.ui.ask.unwrap_or(self.palette[3])
    }
    pub fn ui_done(&self) -> Rgb {
        self.ui.done.unwrap_or(self.palette[2])
    }
    pub fn ui_busy(&self) -> Rgb {
        self.ui.busy.unwrap_or(self.palette[5])
    }
    pub fn ui_border(&self) -> Rgb {
        self.ui.border.unwrap_or_else(|| self.foreground.mix(self.background, 0.75))
    }
    pub fn ui_border_active(&self) -> Rgb {
        self.ui.border_active.unwrap_or_else(|| self.ui_accent())
    }
    pub fn ui_popup_border(&self) -> Rgb {
        self.ui.popup_border.unwrap_or_else(|| self.ui_accent())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_ghostty() {
        let t = Theme::parse_ghostty("palette = 1=#ff0000\nbackground = #000000\n# c\nforeground=#ffffff");
        assert_eq!(t.palette[1], Rgb(255, 0, 0));
        assert_eq!(t.background, Rgb(0, 0, 0));
        assert_eq!(t.foreground, Rgb(255, 255, 255));
    }
}
