//! Configuration loaded from `~/.config/thermic/config.toml`.

use serde::Deserialize;
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Config {
    pub font: FontConfig,
    pub theme: String,
    pub shell: Option<String>,
    pub scrollback: usize,
    /// macOS Option as Alt: true / false / "left" / "right" (like Ghostty).
    pub option_as_alt: OptionAsAlt,
    /// Number shown for the first window (tmux `base-index`).
    pub base_index: usize,
    /// Lines per mouse-wheel notch (trackpads scroll smoothly by pixels).
    pub scroll_lines: u32,
    pub keys: KeyConfig,
    pub status: StatusConfig,
    pub colors: UiColors,
    /// Per-theme overrides and custom themes: `[themes.<name>]` / `[themes.<name>.colors]`.
    pub themes: HashMap<String, ThemeConfig>,
    pub agents: AgentConfig,
    pub floating: FloatingConfig,
    pub persistence: PersistenceConfig,
    pub window: WindowConfig,
    /// Named popups: `[popups.NAME]`, opened with the action `popup:NAME`.
    pub popups: HashMap<String, PopupConfig>,
    /// Named commands: `[commands.NAME]`, run with the action `command:NAME`.
    pub commands: HashMap<String, CommandConfig>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            font: FontConfig::default(),
            theme: "thermic-dark".into(),
            shell: None,
            scrollback: 10_000,
            option_as_alt: OptionAsAlt::Bool(true),
            base_index: 1,
            scroll_lines: 3,
            keys: KeyConfig::default(),
            status: StatusConfig::default(),
            colors: UiColors::default(),
            themes: HashMap::new(),
            agents: AgentConfig::default(),
            floating: FloatingConfig::default(),
            persistence: PersistenceConfig::default(),
            window: WindowConfig::default(),
            popups: HashMap::new(),
            commands: HashMap::new(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum OptionAsAlt {
    Bool(bool),
    Side(String),
}

impl OptionAsAlt {
    /// (left option is alt, right option is alt)
    pub fn sides(&self) -> (bool, bool) {
        match self {
            OptionAsAlt::Bool(b) => (*b, *b),
            OptionAsAlt::Side(s) => match s.as_str() {
                "left" => (true, false),
                "right" => (false, true),
                "none" | "false" => (false, false),
                _ => (true, true),
            },
        }
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
pub struct FontConfig {
    /// Path to a .ttf/.otf/.ttc file (append `#N` for a collection index).
    /// Empty = auto-detect a system monospace font.
    pub path: Option<String>,
    pub bold_path: Option<String>,
    pub italic_path: Option<String>,
    pub fallback: Vec<String>,
    pub size: f32,
    pub line_height: f32,
}

impl Default for FontConfig {
    fn default() -> Self {
        Self { path: None, bold_path: None, italic_path: None, fallback: vec![], size: 14.0, line_height: 1.2 }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct WindowConfig {
    pub padding: f32,
    pub width: u32,
    pub height: u32,
    /// "full" | "none" (no frame at all)
    pub decorations: String,
    /// macOS title bar: "native" | "transparent" (background + blur continue under
    /// it, content starts below the traffic lights) | "hidden" (no title bar/buttons).
    pub titlebar: String,
    /// Points reserved at the top for the transparent title bar (default 28).
    pub titlebar_inset: Option<f32>,
    /// 0.0–1.0; applies to the default background only (like Ghostty).
    pub background_opacity: f32,
    /// Blur radius behind a translucent window (Ghostty `background-blur`); 0 = off.
    pub background_blur: u32,
    /// OS window title. Placeholders: {session} {window} {index}
    pub title: String,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            padding: 6.0,
            width: 1200,
            height: 760,
            decorations: "full".into(),
            titlebar: "native".into(),
            titlebar_inset: None,
            background_opacity: 1.0,
            background_blur: 0,
            title: "{session} · {window}".into(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct KeyConfig {
    /// e.g. "C-a", "C-b", "C-space", "M-a"
    pub prefix: String,
    /// key (after prefix) -> action, e.g. `"|" = "split-right"`. Merged over defaults;
    /// `"none"` unbinds a default.
    pub bindings: HashMap<String, String>,
    /// keys that work WITHOUT the prefix, e.g. `"C-h" = "navigate-left"`.
    pub global: HashMap<String, String>,
    /// Drop all default prefix bindings (only `bindings` apply).
    pub no_defaults: bool,
    /// Prefix keys that can be repeated without pressing the prefix again (tmux `bind -r`).
    pub repeat: Vec<String>,
    /// Milliseconds a repeatable key stays active (tmux `repeat-time`).
    pub repeat_time: u64,
}

impl Default for KeyConfig {
    fn default() -> Self {
        Self {
            prefix: "C-a".into(),
            bindings: HashMap::new(),
            global: HashMap::new(),
            no_defaults: false,
            repeat: vec![],
            repeat_time: 500,
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct StatusConfig {
    pub position: String, // "bottom" | "top"
    pub window_list: Align,
    pub left: Vec<PluginConfig>,
    pub right: Vec<PluginConfig>,
    pub show_session: bool,
    /// Show the prefix key (e.g. `C-a`) as a badge while the prefix is active.
    pub show_prefix: bool,
    /// Show the current terminal font size left of the bell.
    pub show_font_size: bool,
    /// Window label formats. Placeholders: {index} {name}
    pub window_format: String,
    pub window_current_format: String,
    pub window_current_bold: bool,
    /// Text drawn between plugins on the same side.
    pub separator: String,
    /// Window name source: "process" (foreground command, like tmux) or "title" (OSC title).
    pub window_name: String,
}

impl Default for StatusConfig {
    fn default() -> Self {
        Self {
            position: "bottom".into(),
            window_list: Align::Center,
            left: vec![],
            right: vec![PluginConfig {
                command: "date '+%H:%M'".into(),
                interval: 15,
                format: None,
                fg: None,
                bold: false,
            }],
            show_session: true,
            show_prefix: true,
            show_font_size: true,
            window_format: "{index}:{name}".into(),
            window_current_format: "{index}:{name}".into(),
            window_current_bold: true,
            separator: String::new(),
            window_name: "process".into(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct PluginConfig {
    /// Shell command; its first output line is shown in the bar.
    pub command: String,
    /// Refresh interval in seconds.
    #[serde(default = "default_interval")]
    pub interval: u64,
    /// Optional format with `{}` replaced by the output.
    pub format: Option<String>,
    /// Text color ("#rrggbb"); defaults to the muted UI color.
    pub fg: Option<String>,
    #[serde(default)]
    pub bold: bool,
}

fn default_interval() -> u64 {
    5
}

/// UI color tokens. Each is "#rrggbb", "default" (terminal background) or unset
/// (derived from the theme).
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct UiColors {
    pub accent: Option<String>,
    pub bar_bg: Option<String>,
    pub bar_fg: Option<String>,
    pub muted: Option<String>,
    pub border: Option<String>,
    pub border_active: Option<String>,
    pub popup_border: Option<String>,
    pub menu_bg: Option<String>,
    pub window_fg: Option<String>,
    pub window_bg: Option<String>,
    pub window_current_fg: Option<String>,
    pub window_current_bg: Option<String>,
    /// Session badge colors; `session_prefix_*` apply while the prefix is active.
    pub session_fg: Option<String>,
    pub session_bg: Option<String>,
    pub session_prefix_fg: Option<String>,
    pub session_prefix_bg: Option<String>,
    pub ask: Option<String>,
    pub done: Option<String>,
    pub busy: Option<String>,
}

impl UiColors {
    pub fn merge(&self, over: &UiColors) -> UiColors {
        let pick = |a: &Option<String>, b: &Option<String>| b.clone().or_else(|| a.clone());
        UiColors {
            accent: pick(&self.accent, &over.accent),
            bar_bg: pick(&self.bar_bg, &over.bar_bg),
            bar_fg: pick(&self.bar_fg, &over.bar_fg),
            muted: pick(&self.muted, &over.muted),
            border: pick(&self.border, &over.border),
            border_active: pick(&self.border_active, &over.border_active),
            popup_border: pick(&self.popup_border, &over.popup_border),
            menu_bg: pick(&self.menu_bg, &over.menu_bg),
            window_fg: pick(&self.window_fg, &over.window_fg),
            window_bg: pick(&self.window_bg, &over.window_bg),
            window_current_fg: pick(&self.window_current_fg, &over.window_current_fg),
            window_current_bg: pick(&self.window_current_bg, &over.window_current_bg),
            session_fg: pick(&self.session_fg, &over.session_fg),
            session_bg: pick(&self.session_bg, &over.session_bg),
            session_prefix_fg: pick(&self.session_prefix_fg, &over.session_prefix_fg),
            session_prefix_bg: pick(&self.session_prefix_bg, &over.session_prefix_bg),
            ask: pick(&self.ask, &over.ask),
            done: pick(&self.done, &over.done),
            busy: pick(&self.busy, &over.busy),
        }
    }
}

/// Terminal palette overrides in `[themes.<name>]`: either a list `["#...", ...]`
/// (starting at index 0) or a map `{ "0" = "#...", "4" = "#..." }`.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum PaletteSpec {
    List(Vec<String>),
    Map(HashMap<String, String>),
}

/// Per-theme customization or custom theme definition under `[themes.<name>]`.
/// UI colors can be set under `[themes.<name>.colors]` or directly under `[themes.<name>]`.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct ThemeConfig {
    /// Optional base theme name to inherit palette and UI colors from.
    pub base: Option<String>,
    pub background: Option<String>,
    pub foreground: Option<String>,
    #[serde(alias = "cursor_color", alias = "cursor-color")]
    pub cursor: Option<String>,
    #[serde(alias = "selection_background", alias = "selection-background")]
    pub selection_bg: Option<String>,
    #[serde(alias = "selection_foreground", alias = "selection-foreground")]
    pub selection_fg: Option<String>,
    pub palette: Option<PaletteSpec>,
    /// Nested UI colors (`[themes.<name>.colors]`).
    pub colors: Option<UiColors>,
    /// Flat UI color keys placed directly under `[themes.<name>]`.
    #[serde(flatten)]
    pub ui: UiColors,
}

impl Config {
    pub fn theme_config(&self, name: &str) -> Option<&ThemeConfig> {
        self.themes
            .get(name)
            .or_else(|| self.themes.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v))
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct AgentConfig {
    pub sounds: bool,
    /// Bell at the right of the status bar; counts unseen agent asks / finishes.
    pub icon_bell: String,
    pub sound_ask: String,
    pub sound_done: String,
    pub icon_ask: String,
    pub icon_done: String,
    pub icon_busy: String,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            sounds: true,
            sound_ask: "/System/Library/Sounds/Glass.aiff".into(),
            sound_done: "/System/Library/Sounds/Hero.aiff".into(),
            icon_ask: "?".into(),
            icon_done: "✓".into(),
            icon_busy: "●".into(),
            icon_bell: "\u{f0f3}".into(), // Nerd Font bell
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct FloatingConfig {
    /// Percent of the screen.
    pub width: u16,
    pub height: u16,
}

impl Default for FloatingConfig {
    fn default() -> Self {
        Self { width: 80, height: 80 }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct PopupConfig {
    /// Command to run; empty = your shell. The popup closes when it exits.
    pub command: String,
    /// "pane" = the focused pane's directory, or a path (`~` allowed).
    pub cwd: String,
    /// Percent of the screen.
    pub width: u16,
    pub height: u16,
    pub title: Option<String>,
}

impl Default for PopupConfig {
    fn default() -> Self {
        Self { command: String::new(), cwd: "pane".into(), width: 80, height: 80, title: None }
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct CommandConfig {
    /// Asked in order; answers become {1}, {2}, ... (shell-quoted).
    pub prompts: Vec<String>,
    /// Shell command run in the focused pane's directory. Placeholders:
    /// {1}..{9}, {pane_cwd}, {session}, {window} — all shell-quoted.
    pub run: String,
    /// Shown in the key list.
    pub description: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct PersistenceConfig {
    /// Save layouts to disk and restore them when the server starts fresh.
    pub enabled: bool,
    /// Seconds between autosaves.
    pub interval: u64,
    /// Save visible pane text and replay it on restore (tmux-resurrect
    /// `@resurrect-capture-pane-contents`).
    pub capture_contents: bool,
    /// Lines of history saved per pane when capturing contents.
    pub capture_lines: usize,
    /// Foreground programs re-launched on restore (tmux-resurrect defaults).
    pub restore_programs: Vec<String>,
}

impl Default for PersistenceConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            interval: 30,
            capture_contents: true,
            capture_lines: 300,
            restore_programs: ["vi", "vim", "nvim", "emacs", "man", "less", "more", "tail", "top", "htop"]
                .iter()
                .map(|s| s.to_string())
                .collect(),
        }
    }
}

/// `<base>/thermic`, or the pre-rename `<base>/rgvaterm` while only that one exists.
fn app_dir(base: PathBuf) -> PathBuf {
    let dir = base.join("thermic");
    let legacy = base.join("rgvaterm");
    if !dir.exists() && legacy.is_dir() { legacy } else { dir }
}

pub fn config_dir() -> PathBuf {
    if let Ok(x) = std::env::var("XDG_CONFIG_HOME") {
        return app_dir(PathBuf::from(x));
    }
    app_dir(dirs::home_dir().unwrap_or_default().join(".config"))
}

pub fn state_dir() -> PathBuf {
    if let Ok(x) = std::env::var("XDG_STATE_HOME") {
        return app_dir(PathBuf::from(x));
    }
    app_dir(dirs::home_dir().unwrap_or_default().join(".local").join("state"))
}

pub fn expand_tilde(p: &str) -> PathBuf {
    match p.strip_prefix("~") {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
            dirs::home_dir().unwrap_or_default().join(rest.trim_start_matches('/'))
        }
        _ => PathBuf::from(p),
    }
}

impl WindowConfig {
    pub fn titlebar_style(&self) -> &str {
        // Older configs used decorations = "transparent".
        if self.decorations == "transparent" { "transparent" } else { self.titlebar.as_str() }
    }
    pub fn opacity(&self) -> f32 {
        self.background_opacity.clamp(0.0, 1.0)
    }
}

impl Config {
    pub fn load() -> Config {
        Self::try_load().unwrap_or_else(|e| {
            log::error!("{e}");
            let mut c = Config::default();
            c.add_builtin_popups();
            c
        })
    }

    pub fn try_load() -> Result<Config, String> {
        let path = config_dir().join("config.toml");
        let mut c: Config = match std::fs::read_to_string(&path) {
            Ok(s) => toml::from_str(&s).map_err(|e| format!("config error in {}: {e}", path.display()))?,
            Err(_) => Config::default(),
        };
        c.add_builtin_popups();
        Ok(c)
    }

    /// Popups thermic ships with; a `[popups.NAME]` of the same name replaces them.
    fn add_builtin_popups(&mut self) {
        self.popups.entry("usage".into()).or_insert_with(|| PopupConfig {
            command: "\"$THERMIC_BIN\" usage --watch".into(),
            cwd: "~".into(),
            width: 70,
            height: 60,
            title: Some("agent usage".into()),
        });
    }

    pub fn shell(&self) -> String {
        self.shell
            .clone()
            .or_else(|| std::env::var("SHELL").ok())
            .unwrap_or_else(|| "/bin/zsh".into())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn example_config_parses() {
        let c: super::Config = toml::from_str(include_str!("../config.example.toml")).unwrap();
        assert_eq!(c.keys.prefix, "C-a");
        assert_eq!(c.status.window_list, super::Align::Center);
    }
}
