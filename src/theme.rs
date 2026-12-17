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

const NORD_16: [&str; 16] = [
    "#3b4252", "#bf616a", "#a3be8c", "#ebcb8b", "#81a1c1", "#b48ead", "#88c0d0", "#e5e9f0",
    "#596377", "#bf616a", "#a3be8c", "#ebcb8b", "#81a1c1", "#b48ead", "#8fbcbb", "#eceff4",
];

const NORD_LIGHT_16: [&str; 16] = [
    "#3b4252", "#bf616a", "#96b17f", "#c5a565", "#81a1c1", "#b48ead", "#7bb3c3", "#a5abb6",
    "#4c566a", "#bf616a", "#96b17f", "#c5a565", "#81a1c1", "#b48ead", "#82afae", "#eceff4",
];

const MOCHALATE_16: [&str; 16] = [
    "#2c261e", "#d06850", "#a8b878", "#d8a050", "#88a0c0", "#e0a060", "#78a890", "#e8d5c4",
    "#7a6850", "#d88078", "#b0c888", "#e8b870", "#a0b8d0", "#c8a0d0", "#90c0a8", "#f5ead8",
];

const CATPPUCCIN_MOCHA_16: [&str; 16] = [
    "#45475a", "#f38ba8", "#a6e3a1", "#f9e2af", "#89b4fa", "#f5c2e7", "#94e2d5", "#bac2de",
    "#585b70", "#f7aec2", "#c2ecbf", "#fcd682", "#aeccfc", "#f398da", "#b1eae1", "#a6adc8",
];

const CATPPUCCIN_LATTE_16: [&str; 16] = [
    "#bcc0cc", "#d20f39", "#40a02b", "#df8e1d", "#1e66f5", "#ea76cb", "#179299", "#5c5f77",
    "#acb0be", "#e7103f", "#46b02f", "#e49931", "#3878f6", "#ef95d7", "#19a1a8", "#6c6f85",
];

const KANAGAWA_WAVE_16: [&str; 16] = [
    "#090618", "#c34043", "#76946a", "#c0a36e", "#7e9cd8", "#957fb8", "#6a9589", "#c8c093",
    "#727169", "#e82424", "#98bb6c", "#e6c384", "#7fb4ca", "#938aa9", "#7aa89f", "#dcd7ba",
];

const KANAGAWA_LOTUS_16: [&str; 16] = [
    "#1f1f28", "#c84053", "#6f894e", "#77713f", "#4d699b", "#b35b79", "#597b75", "#545464",
    "#8a8980", "#d7474b", "#6e915f", "#836f4a", "#6693bf", "#624c83", "#5e857a", "#43436c",
];

const KANAGAWA_DRAGON_16: [&str; 16] = [
    "#0d0c0c", "#c4746e", "#8a9a7b", "#c4b28a", "#8ba4b0", "#a292a3", "#8ea4a2", "#c8c093",
    "#a6a69c", "#e46876", "#87a987", "#e6c384", "#7fb4ca", "#938aa9", "#7aa89f", "#c5c9c5",
];

const GRUVBOX_DARK_16: [&str; 16] = [
    "#282828", "#cc241d", "#98971a", "#d79921", "#458588", "#b16286", "#689d6a", "#a89984",
    "#928374", "#fb4934", "#b8bb26", "#fabd2f", "#83a598", "#d3869b", "#8ec07c", "#ebdbb2",
];

const GRUVBOX_LIGHT_16: [&str; 16] = [
    "#fbf1c7", "#cc241d", "#98971a", "#d79921", "#458588", "#b16286", "#689d6a", "#7c6f64",
    "#928374", "#9d0006", "#79740e", "#b57614", "#076678", "#8f3f71", "#427b58", "#3c3836",
];

const ROSE_PINE_16: [&str; 16] = [
    "#26233a", "#eb6f92", "#31748f", "#f6c177", "#9ccfd8", "#c4a7e7", "#ebbcba", "#e0def4",
    "#6e6a86", "#eb6f92", "#31748f", "#f6c177", "#9ccfd8", "#c4a7e7", "#ebbcba", "#e0def4",
];

const ROSE_PINE_MOON_16: [&str; 16] = [
    "#393552", "#eb6f92", "#3e8fb0", "#f6c177", "#9ccfd8", "#c4a7e7", "#ea9a97", "#e0def4",
    "#6e6a86", "#eb6f92", "#3e8fb0", "#f6c177", "#9ccfd8", "#c4a7e7", "#ea9a97", "#e0def4",
];

const ROSE_PINE_DAWN_16: [&str; 16] = [
    "#f2e9e1", "#b4637a", "#286983", "#ea9d34", "#56949f", "#907aa9", "#d7827e", "#575279",
    "#9893a5", "#b4637a", "#286983", "#ea9d34", "#56949f", "#907aa9", "#d7827e", "#575279",
];

const TOKYONIGHT_STORM_16: [&str; 16] = [
    "#1d202f", "#f7768e", "#9ece6a", "#e0af68", "#7aa2f7", "#bb9af7", "#7dcfff", "#a9b1d6",
    "#4e5575", "#f7768e", "#9ece6a", "#e0af68", "#7aa2f7", "#bb9af7", "#7dcfff", "#c0caf5",
];

pub const BUILTIN_THEMES: &[&str] = &[
    "thermic-dark",
    "thermic-light",
    "nord",
    "nord-light",
    "mochalate",
    "catppuccin-mocha",
    "catppuccin-latte",
    "kanagawa-wave",
    "kanagawa-dragon",
    "kanagawa-lotus",
    "gruvbox-dark",
    "gruvbox-light",
    "rose-pine",
    "rose-pine-moon",
    "rose-pine-dawn",
    "tokyonight",
    "tokyonight-storm",
    "tokyonight-day",
];

fn make_theme(
    base16: &[&str; 16],
    bg: &str,
    fg: &str,
    cursor: &str,
    selection_bg: &str,
    selection_fg: Option<&str>,
) -> Theme {
    Theme {
        palette: xterm_256(base16),
        background: Rgb::parse(bg).unwrap(),
        foreground: Rgb::parse(fg).unwrap(),
        cursor: Rgb::parse(cursor).unwrap(),
        selection_bg: Rgb::parse(selection_bg).unwrap(),
        selection_fg: selection_fg.map(|s| Rgb::parse(s).unwrap()),
        ui: Ui::default(),
    }
}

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
        let (p16, bg, fg, cur, sbg, sfg): (&[&str; 16], &str, &str, &str, &str, Option<&str>) = match name {
            "thermic-dark" => (&DARK_16, "#1a1b26", "#c0caf5", "#c0caf5", "#33467c", None),
            "thermic-light" => (&LIGHT_16, "#e1e2e7", "#3760bf", "#3760bf", "#b6bfe2", None),
            "nord" => (&NORD_16, "#2e3440", "#d8dee9", "#eceff4", "#434c5e", Some("#eceff4")),
            "nord-light" => (&NORD_LIGHT_16, "#e5e9f0", "#414858", "#7bb3c3", "#d8dee9", Some("#4c566a")),
            "mochalate" => (&MOCHALATE_16, "#1c1815", "#e8d5c4", "#e8d5c4", "#5c4030", Some("#f5ead8")),
            "catppuccin-mocha" => (&CATPPUCCIN_MOCHA_16, "#1e1e2e", "#cdd6f4", "#f5e0dc", "#f5e0dc", Some("#1e1e2e")),
            "catppuccin-latte" => (&CATPPUCCIN_LATTE_16, "#eff1f5", "#4c4f69", "#dc8a78", "#dc8a78", Some("#eff1f5")),
            "kanagawa-wave" => (&KANAGAWA_WAVE_16, "#1f1f28", "#dcd7ba", "#dcd7ba", "#dcd7ba", Some("#1f1f28")),
            "kanagawa-dragon" => (&KANAGAWA_DRAGON_16, "#181616", "#c5c9c5", "#c8c093", "#c5c9c5", Some("#181616")),
            "kanagawa-lotus" => (&KANAGAWA_LOTUS_16, "#f2ecbc", "#545464", "#43436c", "#545464", Some("#f2ecbc")),
            "gruvbox-dark" => (&GRUVBOX_DARK_16, "#282828", "#ebdbb2", "#ebdbb2", "#665c54", Some("#ebdbb2")),
            "gruvbox-light" => (&GRUVBOX_LIGHT_16, "#fbf1c7", "#3c3836", "#3c3836", "#3c3836", Some("#fbf1c7")),
            "rose-pine" => (&ROSE_PINE_16, "#191724", "#e0def4", "#e0def4", "#403d52", Some("#e0def4")),
            "rose-pine-moon" => (&ROSE_PINE_MOON_16, "#232136", "#e0def4", "#e0def4", "#44415a", Some("#e0def4")),
            "rose-pine-dawn" => (&ROSE_PINE_DAWN_16, "#faf4ed", "#575279", "#575279", "#dfdad9", Some("#575279")),
            "tokyonight" => (&DARK_16, "#1a1b26", "#c0caf5", "#c0caf5", "#283457", Some("#c0caf5")),
            "tokyonight-storm" => (&TOKYONIGHT_STORM_16, "#24283b", "#c0caf5", "#c0caf5", "#364a82", Some("#c0caf5")),
            "tokyonight-day" => (&LIGHT_16, "#e1e2e7", "#3760bf", "#3760bf", "#99a7df", Some("#3760bf")),
            _ => return None,
        };
        Some(make_theme(p16, bg, fg, cur, sbg, sfg))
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

    pub fn all_names() -> Vec<String> {
        let mut names: Vec<String> = BUILTIN_THEMES.iter().map(|s| (*s).to_string()).collect();
        for dir in Self::dirs() {
            if let Ok(rd) = std::fs::read_dir(&dir) {
                names.extend(rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()));
            }
        }
        names.sort_by(|a, b| a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase()).then_with(|| a.cmp(b)));
        names.dedup();
        names
    }

    pub fn all_names_with_config(cfg: &crate::config::Config) -> Vec<String> {
        let mut names = Self::all_names();
        names.extend(cfg.themes.keys().cloned());
        names.sort_by(|a, b| a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase()).then_with(|| a.cmp(b)));
        names.dedup();
        names
    }

    pub fn try_load(name: &str) -> Option<Theme> {
        for p in Self::search_paths(name) {
            if let Ok(s) = std::fs::read_to_string(&p) {
                return Some(Self::parse_ghostty(&s));
            }
        }
        Self::builtin(name)
    }

    fn apply_config(&mut self, tc: &crate::config::ThemeConfig) {
        let parse = |field: &str, v: &Option<String>| -> Option<Rgb> {
            let s = v.as_deref()?.trim();
            Rgb::parse(s).or_else(|| {
                log::warn!("bad color for theme {field}: {s}");
                None
            })
        };
        if let Some(c) = parse("background", &tc.background) {
            self.background = c;
        }
        if let Some(c) = parse("foreground", &tc.foreground) {
            self.foreground = c;
        }
        if let Some(c) = parse("cursor", &tc.cursor) {
            self.cursor = c;
        }
        if let Some(c) = parse("selection_bg", &tc.selection_bg) {
            self.selection_bg = c;
        }
        if let Some(c) = parse("selection_fg", &tc.selection_fg) {
            self.selection_fg = Some(c);
        }
        if let Some(pal) = &tc.palette {
            match pal {
                crate::config::PaletteSpec::List(list) => {
                    for (i, s) in list.iter().enumerate().take(256) {
                        if let Some(c) = Rgb::parse(s) {
                            self.palette[i] = c;
                        } else {
                            log::warn!("bad color in theme palette[{i}]: {s}");
                        }
                    }
                }
                crate::config::PaletteSpec::Map(map) => {
                    for (k, s) in map {
                        if let Ok(i) = k.trim().parse::<usize>()
                            && i < 256
                        {
                            if let Some(c) = Rgb::parse(s) {
                                self.palette[i] = c;
                            } else {
                                log::warn!("bad color in theme palette[{i}]: {s}");
                            }
                        } else {
                            log::warn!("bad palette index in [themes]: {k}");
                        }
                    }
                }
            }
        }
    }

    fn resolve_inner(name: &str, cfg: &crate::config::Config, depth: u8) -> (Theme, crate::config::UiColors) {
        let tc = cfg.theme_config(name);
        let (mut theme, mut ui) = if let Some(base) = tc.and_then(|t| t.base.as_deref())
            && depth < 4
        {
            Self::resolve_inner(base, cfg, depth + 1)
        } else if let Some(t) = Self::try_load(name) {
            (t, crate::config::UiColors::default())
        } else if tc.is_some() {
            (Self::builtin("thermic-dark").unwrap(), crate::config::UiColors::default())
        } else {
            log::warn!("theme '{name}' not found, using thermic-dark");
            (Self::builtin("thermic-dark").unwrap(), crate::config::UiColors::default())
        };
        if let Some(tc) = tc {
            theme.apply_config(tc);
            ui = ui.merge(&tc.ui);
            if let Some(c) = &tc.colors {
                ui = ui.merge(c);
            }
        }
        (theme, ui)
    }

    /// Resolve the active theme from `cfg`, combining base/built-in/Ghostty palettes,
    /// `[themes.<name>]` custom theme overrides, global `[colors]`, and per-theme `[themes.<name>.colors]`.
    pub fn from_config(cfg: &crate::config::Config) -> Theme {
        let (theme, theme_ui) = Self::resolve_inner(&cfg.theme, cfg, 0);
        let merged = cfg.colors.merge(&theme_ui);
        theme.with_ui(&merged)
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

    #[test]
    fn builtin_themes_load() {
        for name in BUILTIN_THEMES {
            assert!(Theme::builtin(name).is_some(), "missing builtin {name}");
        }
        let nord = Theme::builtin("nord").unwrap();
        assert_eq!(nord.background, Rgb(0x2e, 0x34, 0x40));
        let mochalate = Theme::builtin("mochalate").unwrap();
        assert_eq!(mochalate.background, Rgb(0x1c, 0x18, 0x15));
    }

    #[test]
    fn per_theme_colors_do_not_bleed_across_themes() {
        let mut cfg: crate::config::Config = toml::from_str(
            r##"
theme = "nord"

[colors]
bar_bg = "default"

[themes.nord.colors]
accent = "#88c0d0"
muted = "#616e88"

[themes.gruvbox-dark.colors]
accent = "#fabd2f"
"##,
        )
        .unwrap();

        let nord = Theme::from_config(&cfg);
        assert_eq!(nord.ui_accent(), Rgb(0x88, 0xc0, 0xd0));
        assert_eq!(nord.ui_muted(), Rgb(0x61, 0x6e, 0x88));
        assert_eq!(nord.ui_bar_bg(), nord.background);

        cfg.theme = "gruvbox-dark".into();
        let gruv = Theme::from_config(&cfg);
        assert_eq!(gruv.ui_accent(), Rgb(0xfa, 0xbd, 0x2f));
        assert_ne!(gruv.ui_muted(), Rgb(0x61, 0x6e, 0x88));
        assert_eq!(gruv.ui_bar_bg(), gruv.background);
    }

    #[test]
    fn custom_theme_from_config_group() {
        let cfg: crate::config::Config = toml::from_str(
            r##"
theme = "my-ocean"

[themes.my-ocean]
background = "#0b1220"
foreground = "#dbeafe"
cursor = "#38bdf8"
selection_bg = "#1e3a5f"
selection_fg = "#ffffff"
palette = ["#0b1220", "#f87171", "#4ade80", "#fbbf24", "#38bdf8"]
border = "#1e293b"

[themes.my-ocean.colors]
accent = "#38bdf8"
bar_bg = "default"
"##,
        )
        .unwrap();

        let t = Theme::from_config(&cfg);
        assert_eq!(t.background, Rgb(0x0b, 0x12, 0x20));
        assert_eq!(t.foreground, Rgb(0xdb, 0xea, 0xfe));
        assert_eq!(t.cursor, Rgb(0x38, 0xbd, 0xf8));
        assert_eq!(t.selection_bg, Rgb(0x1e, 0x3a, 0x5f));
        assert_eq!(t.selection_fg, Some(Rgb(0xff, 0xff, 0xff)));
        assert_eq!(t.palette[1], Rgb(0xf8, 0x71, 0x71));
        assert_eq!(t.palette[4], Rgb(0x38, 0xbd, 0xf8));
        assert_eq!(t.ui_border(), Rgb(0x1e, 0x29, 0x3b));
        assert_eq!(t.ui_accent(), Rgb(0x38, 0xbd, 0xf8));
        assert_eq!(t.ui_bar_bg(), t.background);
        assert!(Theme::all_names_with_config(&cfg).contains(&"my-ocean".to_string()));
    }

    #[test]
    fn custom_theme_inherits_base_and_supports_palette_map() {
        let cfg: crate::config::Config = toml::from_str(
            r##"
theme = "nord-custom"

[themes.nord.colors]
muted = "#616e88"

[themes.nord-custom]
base = "nord"
palette = { "4" = "#5e81ac" }

[themes.nord-custom.colors]
accent = "#8fbcbb"
"##,
        )
        .unwrap();

        let t = Theme::from_config(&cfg);
        assert_eq!(t.background, Rgb(0x2e, 0x34, 0x40));
        assert_eq!(t.palette[4], Rgb(0x5e, 0x81, 0xac));
        assert_eq!(t.ui_muted(), Rgb(0x61, 0x6e, 0x88));
        assert_eq!(t.ui_accent(), Rgb(0x8f, 0xbc, 0xbb));
    }
}
