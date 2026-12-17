//! Tabbed Settings TUI overlay (`Cmd+,`), writing directly to `~/.config/thermic/config.toml`.

use super::canvas::{str_width, Canvas};
use super::layout::Rect;
use super::*;
use crate::config::{Align, Config, OptionAsAlt};
use crate::config_edit::write_config_updates;
use crate::protocol::{CursorShape, F_BOLD, Key, KeyCode, Named};
use crate::theme::Theme;

const TABS: [&str; 4] = ["Appearance", "Font", "Status Bar", "Behavior"];

#[derive(Debug, Clone)]
enum SettingKind {
    Bool(bool),
    Int { val: i64, min: i64, max: i64, step: i64 },
    Float { val: f64, min: f64, max: f64, step: f64, prec: usize },
    Choice { idx: usize, options: Vec<String> },
    Text(String),
}

#[derive(Debug, Clone)]
struct SettingItem {
    section: &'static str,
    key: &'static str,
    label: &'static str,
    kind: SettingKind,
    dirty: bool,
}

impl SettingItem {
    fn display_val(&self) -> String {
        match &self.kind {
            SettingKind::Bool(b) => if *b { "on" } else { "off" }.into(),
            SettingKind::Int { val, .. } => val.to_string(),
            SettingKind::Float { val, prec, .. } => format!("{val:.prec$}"),
            SettingKind::Choice { idx, options } => options.get(*idx).cloned().unwrap_or_default(),
            SettingKind::Text(s) => if s.is_empty() { "(auto)".into() } else { s.clone() },
        }
    }

    fn raw_edit_val(&self) -> String {
        match &self.kind {
            SettingKind::Text(s) => s.clone(),
            _ => self.display_val(),
        }
    }

    fn toml_val(&self) -> String {
        match &self.kind {
            SettingKind::Bool(b) => b.to_string(),
            SettingKind::Int { val, .. } => val.to_string(),
            SettingKind::Float { val, prec, .. } => {
                let s = format!("{val:.prec$}");
                if s.contains('.') { s } else { format!("{s}.0") }
            }
            SettingKind::Choice { idx, options } => {
                let v = options.get(*idx).map(String::as_str).unwrap_or("");
                if self.section == "" && self.key == "option_as_alt" && (v == "true" || v == "false") {
                    v.to_string()
                } else {
                    toml_quote(v)
                }
            }
            SettingKind::Text(s) => toml_quote(s),
        }
    }

    fn step(&mut self, dir: i32) {
        match &mut self.kind {
            SettingKind::Bool(b) => {
                *b = !*b;
                self.dirty = true;
            }
            SettingKind::Int { val, min, max, step } => {
                let next = (*val + (*step * dir as i64)).clamp(*min, *max);
                if next != *val {
                    *val = next;
                    self.dirty = true;
                }
            }
            SettingKind::Float { val, min, max, step, prec } => {
                let raw = (*val + (*step * dir as f64)).clamp(*min, *max);
                let factor = 10f64.powi(*prec as i32);
                let next = (raw * factor).round() / factor;
                if (next - *val).abs() > 1e-6 {
                    *val = next;
                    self.dirty = true;
                }
            }
            SettingKind::Choice { idx, options } if !options.is_empty() => {
                let len = options.len() as isize;
                *idx = ((*idx as isize + dir as isize).rem_euclid(len)) as usize;
                self.dirty = true;
            }
            SettingKind::Choice { .. } | SettingKind::Text(_) => {}
        }
    }

    fn apply_text(&mut self, s: String) -> bool {
        match &mut self.kind {
            SettingKind::Text(cur) => {
                if *cur != s {
                    *cur = s;
                    self.dirty = true;
                }
                true
            }
            SettingKind::Int { val, min, max, .. } => {
                if let Ok(n) = s.trim().parse::<i64>() {
                    let clamped = n.clamp(*min, *max);
                    if clamped != *val {
                        *val = clamped;
                        self.dirty = true;
                    }
                    true
                } else {
                    false
                }
            }
            SettingKind::Float { val, min, max, prec, .. } => {
                if let Ok(n) = s.trim().parse::<f64>() {
                    let factor = 10f64.powi(*prec as i32);
                    let clamped = (n.clamp(*min, *max) * factor).round() / factor;
                    if (clamped - *val).abs() > 1e-6 {
                        *val = clamped;
                        self.dirty = true;
                    }
                    true
                } else {
                    false
                }
            }
            SettingKind::Choice { idx, options } => {
                let q = s.trim().to_ascii_lowercase();
                if let Some(pos) = options.iter().position(|o| o.eq_ignore_ascii_case(&q))
                    .or_else(|| options.iter().position(|o| o.to_ascii_lowercase().contains(&q)))
                {
                    if pos != *idx {
                        *idx = pos;
                        self.dirty = true;
                    }
                    true
                } else {
                    false
                }
            }
            SettingKind::Bool(_) => false,
        }
    }
}

fn toml_quote(s: &str) -> String {
    let escaped = s.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

fn choice(options: &[&str], current: &str) -> SettingKind {
    let opts: Vec<String> = options.iter().map(|s| (*s).to_string()).collect();
    let idx = opts.iter().position(|o| o.eq_ignore_ascii_case(current)).unwrap_or(0);
    SettingKind::Choice { idx, options: opts }
}

pub(super) struct ThemePicker {
    pub filter: String,
    pub sel: usize,
    options: Vec<String>,
}

impl ThemePicker {
    fn filtered(&self) -> Vec<(usize, &str)> {
        let q = self.filter.to_ascii_lowercase();
        self.options
            .iter()
            .enumerate()
            .filter(|(_, o)| q.is_empty() || o.to_ascii_lowercase().contains(&q))
            .map(|(i, o)| (i, o.as_str()))
            .collect()
    }
}

pub(super) struct SettingsUi {
    pub tab: usize,
    pub sel: [usize; 4],
    tabs: [Vec<SettingItem>; 4],
    pub editing: Option<String>,
    pub picker: Option<ThemePicker>,
    pub status: Option<(String, bool)>,
}

impl SettingsUi {
    pub fn from_config(cfg: &Config) -> Self {
        let mut themes = Theme::all_names_with_config(cfg);
        if !themes.iter().any(|t| t == &cfg.theme) {
            themes.insert(0, cfg.theme.clone());
        }
        let theme_idx = themes.iter().position(|t| t == &cfg.theme).unwrap_or(0);

        let opt_alt = match &cfg.option_as_alt {
            OptionAsAlt::Bool(true) => "true",
            OptionAsAlt::Bool(false) => "false",
            OptionAsAlt::Side(s) => s.as_str(),
        };
        let win_list = match cfg.status.window_list {
            Align::Left => "left",
            Align::Center => "center",
            Align::Right => "right",
        };

        let item = |section, key, label, kind| SettingItem { section, key, label, kind, dirty: false };

        let appearance = vec![
            item("", "theme", "Theme", SettingKind::Choice { idx: theme_idx, options: themes }),
            item(
                "window",
                "background_opacity",
                "Background opacity",
                SettingKind::Float { val: cfg.window.background_opacity as f64, min: 0.2, max: 1.0, step: 0.05, prec: 2 },
            ),
            item(
                "window",
                "background_blur",
                "Background blur",
                SettingKind::Int { val: cfg.window.background_blur as i64, min: 0, max: 100, step: 5 },
            ),
            item(
                "window",
                "padding",
                "Window padding",
                SettingKind::Float { val: cfg.window.padding as f64, min: 0.0, max: 32.0, step: 1.0, prec: 0 },
            ),
            item("window", "titlebar", "Titlebar", choice(&["native", "transparent", "hidden"], &cfg.window.titlebar)),
            item("window", "decorations", "Decorations", choice(&["full", "none"], &cfg.window.decorations)),
        ];

        let font = vec![
            item("font", "size", "Font size", SettingKind::Float { val: cfg.font.size as f64, min: 6.0, max: 72.0, step: 1.0, prec: 1 }),
            item(
                "font",
                "line_height",
                "Line height",
                SettingKind::Float { val: cfg.font.line_height as f64, min: 0.8, max: 2.0, step: 0.05, prec: 2 },
            ),
            item("font", "path", "Regular font path", SettingKind::Text(cfg.font.path.clone().unwrap_or_default())),
            item("font", "bold_path", "Bold font path", SettingKind::Text(cfg.font.bold_path.clone().unwrap_or_default())),
            item("font", "italic_path", "Italic font path", SettingKind::Text(cfg.font.italic_path.clone().unwrap_or_default())),
        ];

        let status_bar = vec![
            item("status", "position", "Bar position", choice(&["top", "bottom"], &cfg.status.position)),
            item("status", "window_list", "Window list align", choice(&["left", "center", "right"], win_list)),
            item("status", "show_session", "Show session badge", SettingKind::Bool(cfg.status.show_session)),
            item("status", "show_prefix", "Show prefix badge", SettingKind::Bool(cfg.status.show_prefix)),
            item("status", "show_font_size", "Show font size", SettingKind::Bool(cfg.status.show_font_size)),
            item("status", "window_current_bold", "Bold active window", SettingKind::Bool(cfg.status.window_current_bold)),
            item("status", "window_name", "Window title source", choice(&["process", "title"], &cfg.status.window_name)),
            item("status", "separator", "Plugin separator", SettingKind::Text(cfg.status.separator.clone())),
        ];

        let behavior = vec![
            item("", "scrollback", "Scrollback lines", SettingKind::Int { val: cfg.scrollback as i64, min: 500, max: 100_000, step: 500 }),
            item("", "scroll_lines", "Wheel scroll lines", SettingKind::Int { val: cfg.scroll_lines as i64, min: 1, max: 20, step: 1 }),
            item("", "base_index", "Base window index", SettingKind::Int { val: cfg.base_index as i64, min: 0, max: 9, step: 1 }),
            item("", "option_as_alt", "Option as Alt", choice(&["true", "false", "left", "right"], opt_alt)),
            item("agents", "sounds", "Agent sounds", SettingKind::Bool(cfg.agents.sounds)),
            item("persistence", "enabled", "Session persistence", SettingKind::Bool(cfg.persistence.enabled)),
            item(
                "persistence",
                "interval",
                "Autosave interval (s)",
                SettingKind::Int { val: cfg.persistence.interval as i64, min: 5, max: 300, step: 5 },
            ),
        ];

        Self {
            tab: 0,
            sel: [0; 4],
            tabs: [appearance, font, status_bar, behavior],
            editing: None,
            picker: None,
            status: None,
        }
    }

    pub fn has_dirty(&self) -> bool {
        self.tabs.iter().flatten().any(|i| i.dirty)
    }

    fn updates(&self) -> Vec<(&'static str, &'static str, String)> {
        self.tabs
            .iter()
            .flatten()
            .filter(|i| i.dirty)
            .map(|i| (i.section, i.key, i.toml_val()))
            .collect()
    }

    fn clear_dirty(&mut self) {
        for item in self.tabs.iter_mut().flatten() {
            item.dirty = false;
        }
    }
}

impl Server {
    pub(super) fn open_settings(&mut self, cid: u64) {
        let Some(c) = self.clients.get_mut(&cid) else { return };
        if c.settings.is_some() {
            c.settings = None;
        } else {
            c.overlay = None;
            c.prompt = None;
            c.settings = Some(SettingsUi::from_config(&self.cfg));
        }
        c.dirty = true;
    }

    pub(super) fn draw_settings(&self, cv: &mut Canvas, ui: &SettingsUi, area: Rect) -> Option<(u16, u16, CursorShape)> {
        if let Some(p) = &ui.picker {
            return self.draw_theme_picker(cv, p, area);
        }
        let th = &self.theme;
        let w = area.w.saturating_sub(4).min(84).max(40.min(area.w));
        let items = &ui.tabs[ui.tab];
        let max_rows = area.h.saturating_sub(6).max(4);
        let rows = (items.len() as u16).min(max_rows);
        let h = (rows + 5).min(area.h);
        let r = Rect::new(area.x + (area.w - w) / 2, area.y + (area.h - h) / 2, w, h);
        let bg = th.background;
        cv.fill(r, th.foreground, bg);
        let title = if ui.has_dirty() { "settings *" } else { "settings" };
        cv.frame_titled(r, th.ui_popup_border(), bg, title, th.ui_accent(), F_BOLD);

        // ---- tab bar
        let mut tx = r.x + 2;
        let ty = r.y + 1;
        for (i, name) in TABS.iter().enumerate() {
            let active = i == ui.tab;
            let (fg, tbg, fl) = if active {
                (th.background, th.ui_accent(), F_BOLD)
            } else {
                (th.ui_muted(), bg, 0)
            };
            tx = cv.text(tx, ty, &format!(" {} {} ", i + 1, name), fg, tbg, fl, r.right() - 1);
            tx = cv.text(tx, ty, " ", th.foreground, bg, 0, r.right() - 1);
        }
        // divider line below tabs
        let div_y = r.y + 2;
        for x in (r.x + 1)..(r.right() - 1) {
            cv.text(x, div_y, "─", th.ui_border(), bg, 0, r.right() - 1);
        }

        // ---- items
        let sel = ui.sel[ui.tab].min(items.len().saturating_sub(1));
        let visible = rows as usize;
        let start = sel.saturating_sub(visible.saturating_sub(1));
        let mut cursor = None;

        for (row, (idx, it)) in items.iter().enumerate().skip(start).take(visible).enumerate() {
            let y = r.y + 3 + row as u16;
            let selected = idx == sel;
            let rbg = if selected { th.selection_bg } else { bg };
            let rfg = if selected { th.selection_fg.unwrap_or(th.foreground) } else { th.foreground };
            cv.fill(Rect::new(r.x + 1, y, r.w - 2, 1), rfg, rbg);
            if selected {
                let arrow_fg = th.selection_fg.unwrap_or_else(|| th.ui_accent());
                cv.text(r.x + 1, y, "›", arrow_fg, rbg, F_BOLD, r.right() - 1);
            }
            let label = if it.dirty { format!("{} *", it.label) } else { it.label.to_string() };
            cv.text(r.x + 3, y, &label, rfg, rbg, if selected { F_BOLD } else { 0 }, r.right() - 20);

            let val_col = r.x + (r.w / 2).max(26);
            if selected {
                if let Some(buf) = &ui.editing {
                    let x = cv.text(val_col, y, buf, rfg, rbg, F_BOLD, r.right() - 2);
                    cursor = Some((x.min(r.right() - 2), y, CursorShape::Beam));
                    continue;
                }
            }
            let val = it.display_val();
            let val_fg = if selected {
                rfg
            } else if matches!(it.kind, SettingKind::Bool(true)) {
                th.ui_done()
            } else if matches!(it.kind, SettingKind::Bool(false)) {
                th.ui_muted()
            } else {
                th.ui_accent()
            };
            let display = match &it.kind {
                SettingKind::Choice { .. } | SettingKind::Int { .. } | SettingKind::Float { .. } if selected => {
                    format!("‹ {val} ›")
                }
                _ => val,
            };
            cv.text(val_col, y, &display, val_fg, rbg, 0, r.right() - 2);
        }

        // ---- status / footer hints
        if let Some((msg, is_err)) = &ui.status {
            let mfg = if *is_err { th.ui_ask() } else { th.ui_done() };
            let mw = str_width(msg) + 2;
            let mx = r.right().saturating_sub(mw + 1);
            cv.text(mx, ty, &format!(" {msg} "), mfg, bg, F_BOLD, r.right() - 1);
        }

        let hint = if ui.editing.is_some() {
            "enter apply · esc cancel"
        } else {
            "tab/1-4 tab · j/k move · h/l adjust · enter edit · s save · r revert · q close"
        };
        let mut x = r.x + 2;
        x = cv.text(x, r.bottom() - 1, " ", th.foreground, bg, 0, r.right() - 1);
        for (i, part) in hint.split(" · ").enumerate() {
            if i > 0 {
                x = cv.text(x, r.bottom() - 1, " · ", th.ui_border(), bg, 0, r.right() - 1);
            }
            let (k, desc) = part.split_once(' ').unwrap_or((part, ""));
            x = cv.text(x, r.bottom() - 1, k, th.foreground, bg, F_BOLD, r.right() - 1);
            if !desc.is_empty() {
                x = cv.text(x, r.bottom() - 1, &format!(" {desc}"), th.ui_muted(), bg, 0, r.right() - 1);
            }
        }
        cv.text(x, r.bottom() - 1, " ", th.foreground, bg, 0, r.right() - 1);
        cursor
    }

    fn draw_theme_picker(&self, cv: &mut Canvas, p: &ThemePicker, area: Rect) -> Option<(u16, u16, CursorShape)> {
        let th = &self.theme;
        let vis = p.filtered();
        let w = area.w.saturating_sub(4).min(64).max(30.min(area.w));
        let max_rows = area.h.saturating_sub(5).max(1);
        let h = ((vis.len().max(1) as u16).min(max_rows) + 3).min(area.h);
        let r = Rect::new(area.x + (area.w - w) / 2, area.y + (area.h - h) / 2, w, h);
        let bg = th.background;
        cv.fill(r, th.foreground, bg);
        cv.frame_titled(r, th.ui_popup_border(), bg, "select theme", th.ui_accent(), F_BOLD);

        let fy = r.y + 1;
        let x = cv.text(r.x + 2, fy, "/", th.ui_accent(), bg, F_BOLD, r.right() - 1);
        let end = cv.text(x, fy, &p.filter, th.foreground, bg, 0, r.right() - 1);
        let cursor = Some((end.min(r.right() - 2), fy, CursorShape::Beam));

        let visible = (h.saturating_sub(3)) as usize;
        let sel = p.sel.min(vis.len().saturating_sub(1));
        let start = sel.saturating_sub(visible.saturating_sub(1));
        for (row, (vi, (_, name))) in vis.iter().enumerate().skip(start).take(visible).enumerate() {
            let y = r.y + 2 + row as u16;
            let selected = vi == sel;
            let rbg = if selected { th.selection_bg } else { bg };
            let rfg = if selected { th.selection_fg.unwrap_or(th.foreground) } else { th.foreground };
            cv.fill(Rect::new(r.x + 1, y, r.w - 2, 1), rfg, rbg);
            if selected {
                let arrow_fg = th.selection_fg.unwrap_or_else(|| th.ui_accent());
                cv.text(r.x + 1, y, "›", arrow_fg, rbg, F_BOLD, r.right() - 1);
            }
            cv.text(r.x + 3, y, name, rfg, rbg, if selected { F_BOLD } else { 0 }, r.right() - 2);
        }
        if vis.is_empty() {
            cv.text(r.x + 3, r.y + 2, "no matches", th.ui_muted(), bg, 0, r.right() - 1);
        }

        let hint = "↑/↓ C-n/p move · enter select · esc cancel";
        let mut x = cv.text(r.x + 2, r.bottom() - 1, " ", th.foreground, bg, 0, r.right() - 1);
        for (i, part) in hint.split(" · ").enumerate() {
            if i > 0 {
                x = cv.text(x, r.bottom() - 1, " · ", th.ui_border(), bg, 0, r.right() - 1);
            }
            let (k, desc) = part.split_once(' ').unwrap_or((part, ""));
            x = cv.text(x, r.bottom() - 1, k, th.foreground, bg, F_BOLD, r.right() - 1);
            if !desc.is_empty() {
                x = cv.text(x, r.bottom() - 1, &format!(" {desc}"), th.ui_muted(), bg, 0, r.right() - 1);
            }
        }
        cv.text(x, r.bottom() - 1, " ", th.foreground, bg, 0, r.right() - 1);
        cursor
    }

    pub(super) fn settings_key(&mut self, cid: u64, key: Key) {
        let Some(c) = self.clients.get_mut(&cid) else { return };
        let Some(ui) = c.settings.as_mut() else { return };
        c.dirty = true;

        if let Some(mut p) = ui.picker.take() {
            let vis_len = p.filtered().len();
            match key.code {
                KeyCode::Named(Named::Escape) => return,
                KeyCode::Named(Named::Enter) => {
                    let vis = p.filtered();
                    if let Some(&(orig_idx, _)) = vis.get(p.sel.min(vis.len().saturating_sub(1))) {
                        let sel = ui.sel[ui.tab];
                        let item = &mut ui.tabs[ui.tab][sel];
                        if let SettingKind::Choice { idx, .. } = &mut item.kind {
                            if *idx != orig_idx {
                                *idx = orig_idx;
                                item.dirty = true;
                            }
                        }
                    }
                    return;
                }
                KeyCode::Named(Named::Down) => {
                    if vis_len > 0 {
                        p.sel = (p.sel + 1) % vis_len;
                    }
                }
                KeyCode::Named(Named::Up) => {
                    if vis_len > 0 {
                        p.sel = (p.sel + vis_len - 1) % vis_len;
                    }
                }
                KeyCode::Char('n') if key.mods.ctrl => {
                    if vis_len > 0 {
                        p.sel = (p.sel + 1) % vis_len;
                    }
                }
                KeyCode::Char('p') if key.mods.ctrl => {
                    if vis_len > 0 {
                        p.sel = (p.sel + vis_len - 1) % vis_len;
                    }
                }
                KeyCode::Named(Named::Backspace) => {
                    p.filter.pop();
                    p.sel = 0;
                }
                KeyCode::Char(ch) if !key.mods.ctrl && !key.mods.alt && !key.mods.sup => {
                    p.filter.push(ch);
                    p.sel = 0;
                }
                _ => {}
            }
            ui.picker = Some(p);
            return;
        }

        if let Some(mut buf) = ui.editing.take() {
            match key.code {
                KeyCode::Named(Named::Escape) => {}
                KeyCode::Named(Named::Enter) => {
                    let sel = ui.sel[ui.tab];
                    let ok = ui.tabs[ui.tab][sel].apply_text(buf);
                    ui.status = if ok { None } else { Some(("invalid value".into(), true)) };
                }
                KeyCode::Named(Named::Backspace) => {
                    buf.pop();
                    ui.editing = Some(buf);
                }
                KeyCode::Char(ch) if !key.mods.ctrl && !key.mods.alt && !key.mods.sup => {
                    buf.push(ch);
                    ui.editing = Some(buf);
                }
                _ => ui.editing = Some(buf),
            }
            return;
        }

        ui.status = None;
        let ctrl = key.mods.ctrl;
        match key.code {
            KeyCode::Named(Named::Escape) | KeyCode::Char('q') if !ctrl => {
                c.settings = None;
            }
            KeyCode::Named(Named::Tab) => {
                if key.mods.shift {
                    ui.tab = (ui.tab + TABS.len() - 1) % TABS.len();
                } else {
                    ui.tab = (ui.tab + 1) % TABS.len();
                }
            }
            KeyCode::Char(ch @ '1'..='4') if !ctrl => {
                ui.tab = (ch as u8 - b'1') as usize;
            }
            KeyCode::Char('H') if !ctrl => {
                ui.tab = (ui.tab + TABS.len() - 1) % TABS.len();
            }
            KeyCode::Char('L') if !ctrl => {
                ui.tab = (ui.tab + 1) % TABS.len();
            }
            KeyCode::Named(Named::Down) | KeyCode::Char('j') if !ctrl => {
                let len = ui.tabs[ui.tab].len();
                if len > 0 {
                    ui.sel[ui.tab] = (ui.sel[ui.tab] + 1) % len;
                }
            }
            KeyCode::Named(Named::Up) | KeyCode::Char('k') if !ctrl => {
                let len = ui.tabs[ui.tab].len();
                if len > 0 {
                    ui.sel[ui.tab] = (ui.sel[ui.tab] + len - 1) % len;
                }
            }
            KeyCode::Char('n') if ctrl => {
                let len = ui.tabs[ui.tab].len();
                if len > 0 {
                    ui.sel[ui.tab] = (ui.sel[ui.tab] + 1) % len;
                }
            }
            KeyCode::Char('p') if ctrl => {
                let len = ui.tabs[ui.tab].len();
                if len > 0 {
                    ui.sel[ui.tab] = (ui.sel[ui.tab] + len - 1) % len;
                }
            }
            KeyCode::Named(Named::Left) | KeyCode::Char('h') if !ctrl => {
                let sel = ui.sel[ui.tab];
                ui.tabs[ui.tab][sel].step(-1);
            }
            KeyCode::Named(Named::Right) | KeyCode::Char('l') | KeyCode::Char(' ') if !ctrl => {
                let sel = ui.sel[ui.tab];
                ui.tabs[ui.tab][sel].step(1);
            }
            KeyCode::Named(Named::Enter) => {
                let sel = ui.sel[ui.tab];
                let item = &mut ui.tabs[ui.tab][sel];
                match &item.kind {
                    SettingKind::Bool(_) => item.step(1),
                    SettingKind::Choice { idx, options } if options.len() > 6 => {
                        ui.picker = Some(ThemePicker {
                            filter: String::new(),
                            sel: *idx,
                            options: options.clone(),
                        });
                    }
                    _ => ui.editing = Some(item.raw_edit_val()),
                }
            }
            KeyCode::Char('r') if !ctrl => {
                let tab = ui.tab;
                let sel = ui.sel;
                let mut fresh = SettingsUi::from_config(&self.cfg);
                fresh.tab = tab;
                fresh.sel = sel;
                fresh.status = Some(("reverted".into(), false));
                c.settings = Some(fresh);
            }
            KeyCode::Char('s') => {
                let updates = ui.updates();
                if updates.is_empty() {
                    ui.status = Some(("no changes".into(), false));
                    return;
                }
                let path = config_dir().join("config.toml");
                match write_config_updates(&path, &updates) {
                    Ok(()) => {
                        ui.clear_dirty();
                        ui.status = Some(("saved & applied".into(), false));
                        self.reload_config(cid, false);
                    }
                    Err(e) => {
                        ui.status = Some((format!("save failed: {e}"), true));
                    }
                }
            }
            _ => {}
        }
    }
}
