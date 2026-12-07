//! Screen composition: panes, dividers, floating pane / popups, status bar, overlays.

use super::canvas::{junction, str_width, Canvas};
use super::layout::Rect;
use super::*;
use crate::config::Align;
use crate::protocol::{CursorShape, F_BOLD};

struct Seg {
    text: String,
    fg: Rgb,
    bg: Rgb,
    flags: u8,
}

fn seg(text: impl Into<String>, fg: Rgb, bg: Rgb, flags: u8) -> Seg {
    Seg { text: text.into(), fg, bg, flags }
}

fn segs_width(s: &[Seg]) -> u16 {
    s.iter().map(|s| str_width(&s.text)).sum()
}

fn draw_segs(cv: &mut Canvas, mut x: u16, y: u16, segs: &[Seg], max_x: u16) -> u16 {
    for s in segs {
        x = cv.text(x, y, &s.text, s.fg, s.bg, s.flags, max_x);
    }
    x
}

/// Category used to group the key list.
fn category(action: &str) -> usize {
    match action {
        a if a.contains("session") || a == "choose-tree" || a == "detach" => 0,
        a if a.contains("window") => 1,
        a if a.starts_with("split")
            || a.starts_with("focus")
            || a.starts_with("navigate")
            || a.starts_with("move-pane")
            || a.starts_with("resize")
            || a == "zoom"
            || a == "equalize"
            || a == "kill-pane"
            || a == "last-pane" =>
        {
            2
        }
        a if a.starts_with("popup:") || a.starts_with("command:") || a.starts_with("run:") || a == "toggle-floating" => 3,
        _ => 4,
    }
}

const CATEGORIES: [&str; 5] = ["sessions", "windows", "panes", "popups & commands", "other"];

const COPY_KEYS: &[(&str, &str)] = &[
    ("h j k l", "move"),
    ("w b e  W B E", "word motions"),
    ("0 ^ $", "line start / first char / end"),
    ("H M L", "screen top / middle / bottom"),
    ("gg G", "history top / bottom"),
    ("C-u C-d", "half page up / down"),
    ("C-b C-f", "page up / down"),
    ("{ } %", "paragraph / bracket"),
    ("v V C-v", "select char / line / block"),
    ("y Enter", "yank selection and exit"),
    ("Y", "yank line"),
    ("/ ?", "search forward / backward (regex)"),
    ("n N", "next / previous match"),
    ("q Esc", "exit (Esc clears selection first)"),
];

const PICKER_KEYS: &[(&str, &str)] = &[
    ("j k  C-n C-p", "move"),
    ("Enter l", "open / run"),
    ("1-9", "jump to item"),
    ("/", "filter"),
    ("x", "kill session / window / pane"),
    ("q Esc", "close"),
];

impl Server {
    /// The pane drawn floating above the layout: a popup, or the session's floating pane.
    fn overlay_pane(&self, s: &Session) -> Option<(u64, u16, u16, String)> {
        if let Some(name) = &s.popup {
            if let (Some(p), Some(pc)) = (self.popups.get(name), self.cfg.popups.get(name)) {
                return Some((*p, pc.width, pc.height, pc.title.clone().unwrap_or_else(|| name.clone())));
            }
        }
        if s.float_visible {
            if let Some(f) = s.floating {
                return Some((f, self.cfg.floating.width, self.cfg.floating.height, "floating".into()));
            }
        }
        None
    }

    pub(super) fn compose(&self, cid: u64) -> Option<(Canvas, (u16, u16, CursorShape))> {
        let c = self.clients.get(&cid)?;
        let s = self.session(c.session)?;
        let th = &self.theme;
        let mut cv = Canvas::new(c.cols, c.rows, th.foreground, th.background);
        let top = self.status_top();
        let area = content_rect(c.cols, c.rows, top);
        let bar_y = if top { 0 } else { c.rows - 1 };
        let mut cursor = (0, 0, CursorShape::Hidden);
        let floating = self.overlay_pane(s);
        let ui_open = c.overlay.is_some() || c.settings.is_some() || c.prompt.is_some();

        if let Some(w) = s.windows.get(s.active) {
            let (rects, divs) = window_rects(w, area);
            let mut active_rect = None;
            for (pid, r) in &rects {
                if let Some(p) = self.panes.get(pid) {
                    let focus = *pid == w.active;
                    if focus {
                        active_rect = Some(*r);
                    }
                    if let Some(cur) = p.draw(&mut cv, *r, th, focus && floating.is_none() && !ui_open) {
                        cursor = cur;
                    }
                }
            }
            self.draw_dividers(&mut cv, &divs, active_rect, rects.len() > 1);
        }

        if let Some((pid, pw, ph, title)) = floating {
            let fr = float_rect(area, pw, ph);
            cv.fill(fr, th.foreground, th.background);
            cv.frame_titled(fr, th.ui_popup_border(), th.background, &title, th.ui_accent(), F_BOLD);
            if let Some(p) = self.panes.get(&pid) {
                let inner = Rect::new(fr.x + 1, fr.y + 1, fr.w.saturating_sub(2), fr.h.saturating_sub(2));
                if let Some(cur) = p.draw(&mut cv, inner, th, !ui_open) {
                    cursor = cur;
                }
            }
        }

        if let Some(cur) = self.draw_status(&mut cv, c, s, bar_y) {
            cursor = cur;
        }
        if let Some(o) = &c.overlay {
            if let Some(cur) = self.draw_overlay(&mut cv, o, area) {
                cursor = cur;
            } else {
                cursor.2 = CursorShape::Hidden;
            }
        }
        if let Some(st) = &c.settings {
            if let Some(cur) = self.draw_settings(&mut cv, st, area) {
                cursor = cur;
            } else {
                cursor.2 = CursorShape::Hidden;
            }
        }
        Some((cv, cursor))
    }

    fn draw_dividers(&self, cv: &mut Canvas, divs: &[super::layout::Divider], active: Option<Rect>, multi: bool) {
        if divs.is_empty() {
            return;
        }
        let (cols, rows) = (cv.cols as usize, cv.rows as usize);
        let mut grid = vec![false; cols * rows];
        let mut cells = vec![];
        for d in divs {
            for i in 0..d.len {
                let (x, y) = if d.vertical { (d.x, d.y + i) } else { (d.x + i, d.y) };
                if (x as usize) < cols && (y as usize) < rows {
                    grid[y as usize * cols + x as usize] = true;
                    cells.push((x, y));
                }
            }
        }
        let at = |x: i32, y: i32| {
            x >= 0 && y >= 0 && (x as usize) < cols && (y as usize) < rows && grid[y as usize * cols + x as usize]
        };
        let th = &self.theme;
        for (x, y) in cells {
            let (xi, yi) = (x as i32, y as i32);
            let ch = junction(at(xi, yi - 1), at(xi, yi + 1), at(xi - 1, yi), at(xi + 1, yi));
            let touches = multi
                && active.is_some_and(|a| x + 1 >= a.x && x <= a.right() && y + 1 >= a.y && y <= a.bottom());
            let fg = if touches { th.ui_border_active() } else { th.ui_border() };
            cv.put(x, y, ch, fg, th.background, 0);
        }
    }

    fn badge_seg(&self, b: Option<Badge>, bg: Rgb) -> Option<Seg> {
        let (icon, color) = self.badge_style(b?);
        Some(seg(format!("{icon} "), color, bg, F_BOLD))
    }

    fn plugin_segs(&self, outputs: &[String], cfgs: &[crate::config::PluginConfig], bar: Rgb) -> Vec<Seg> {
        let th = &self.theme;
        let sep = &self.cfg.status.separator;
        let mut v = vec![];
        for (i, t) in outputs.iter().enumerate().filter(|(_, t)| !t.is_empty()) {
            if !v.is_empty() && !sep.is_empty() {
                v.push(seg(sep.clone(), th.ui_border(), bar, 0));
            }
            let pc = cfgs.get(i);
            let fg = pc.and_then(|p| p.fg.as_deref()).and_then(Rgb::parse).unwrap_or_else(|| th.ui_muted());
            let fl = if pc.is_some_and(|p| p.bold) { F_BOLD } else { 0 };
            v.push(seg(format!(" {t} "), fg, bar, fl));
        }
        v
    }

    fn draw_status(&self, cv: &mut Canvas, c: &Client, s: &Session, y: u16) -> Option<(u16, u16, CursorShape)> {
        let th = &self.theme;
        let bar = th.ui_bar_bg();
        let muted = th.ui_muted();
        let cols = cv.cols;
        let st = &self.cfg.status;
        cv.fill(Rect::new(0, y, cols, 1), th.ui_bar_fg(), bar);

        // ---- left: session badge + mode + left plugins
        let focused = self.focused(s.id).and_then(|p| self.panes.get(&p));
        let copy = focused.is_some_and(|p| p.in_copy_mode());
        let mut left = vec![];
        if st.show_session {
            let u = &th.ui;
            let (badge_fg, badge_bg) = match (c.mode, copy) {
                (Mode::Prefix, _) => (
                    u.session_prefix_fg.unwrap_or(th.background),
                    u.session_prefix_bg.unwrap_or_else(|| th.ui_ask()),
                ),
                (_, true) => (u.session_fg.unwrap_or(th.background), u.session_bg.unwrap_or_else(|| th.ui_busy())),
                _ => (u.session_fg.unwrap_or(th.background), u.session_bg.unwrap_or_else(|| th.ui_accent())),
            };
            left.push(seg(format!(" {} ", s.name), badge_fg, badge_bg, F_BOLD));
        }
        if c.mode == Mode::Prefix {
            if st.show_prefix {
                left.push(seg(format!(" {} ", self.binds.prefix_spec), th.background, th.ui_ask(), F_BOLD));
            }
        } else if copy {
            left.push(seg(" COPY ", th.background, th.ui_busy(), F_BOLD));
        }
        let plugins = self.plugins.lock().unwrap();
        left.extend(self.plugin_segs(&plugins.0, &st.left, bar));

        // ---- right: right plugins + font size + global agent summary
        let mut right = self.plugin_segs(&plugins.1, &st.right, bar);
        drop(plugins);
        if st.show_font_size {
            if !right.is_empty() && !st.separator.is_empty() {
                right.push(seg(st.separator.clone(), th.ui_border(), bar, 0));
            }
            let fs = if c.font_size.fract() == 0.0 {
                format!(" {}pt ", c.font_size as i32)
            } else {
                format!(" {:.1}pt ", c.font_size)
            };
            right.push(seg(fs, muted, bar, 0));
        }
        let unseen = self.panes.values().filter(|p| p.agent_unseen);
        let (n, ask) = unseen.fold((0, false), |(n, a), p| (n + 1, a || p.agent == Some(AgentState::Ask)));
        let bell = &self.cfg.agents.icon_bell;
        if n == 0 {
            right.push(seg(format!(" {bell} "), muted, bar, 0));
        } else {
            let bg = if ask { th.ui_ask() } else { th.ui_done() };
            right.push(seg(format!(" {bell} {n} "), th.background, bg, F_BOLD));
        }

        let rw = segs_width(&right);
        let lx = draw_segs(cv, 0, y, &left, cols);
        let rx = cols.saturating_sub(rw).max(lx);
        draw_segs(cv, rx, y, &right, cols);

        // ---- middle: prompt / message / window list
        if let Some(p) = &c.prompt {
            let menu = th.ui_menu_bg();
            cv.fill(Rect::new(0, y, cols, 1), th.foreground, menu);
            let x = cv.text(1, y, &format!("{}: ", p.label), th.ui_accent(), menu, F_BOLD, cols);
            let end = cv.text(x, y, &p.buf, th.foreground, menu, 0, cols);
            return Some((end.min(cols.saturating_sub(1)), y, CursorShape::Beam));
        }
        if let Some((m, _)) = &c.message {
            let menu = th.ui_menu_bg();
            cv.fill(Rect::new(0, y, cols, 1), th.foreground, menu);
            cv.text(1, y, m, th.foreground, menu, 0, cols);
            return None;
        }

        let mut wl: Vec<Seg> = vec![];
        for (i, w) in s.windows.iter().enumerate() {
            let active = i == s.active;
            let (fg, bg, fl, fmt) = if active {
                (
                    th.ui.window_current_fg.unwrap_or(th.foreground),
                    th.ui.window_current_bg.unwrap_or(th.background),
                    if st.window_current_bold { F_BOLD } else { 0 },
                    &st.window_current_format,
                )
            } else {
                (th.ui.window_fg.unwrap_or(muted), th.ui.window_bg.unwrap_or(bar), 0, &st.window_format)
            };
            let mut label = fmt
                .replace("{index}", &(i + self.cfg.base_index).to_string())
                .replace("{name}", &self.window_name(w));
            if w.zoomed {
                label.push_str(" ⤢");
            }
            wl.push(seg(format!(" {label} "), fg, bg, fl));
            if let Some(b) = self.badge_seg(self.window_badge(w), bg) {
                wl.push(b);
            }
        }
        if let Some(b) = s.floating.and_then(|f| self.panes.get(&f)).and_then(|p| self.pane_badge(p)) {
            if let Some(sg) = self.badge_seg(Some(b), bar) {
                wl.push(seg(" ◱", muted, bar, 0));
                wl.push(sg);
            }
        }
        // Popups running agents (e.g. opencode / claude in a popup).
        let mut names: Vec<&String> = self.popups.keys().collect();
        names.sort();
        for name in names {
            let b = self.panes.get(&self.popups[name]).and_then(|p| self.pane_badge(p));
            if let Some(sg) = self.badge_seg(b, bar) {
                wl.push(seg(format!(" ◱{name} "), muted, bar, 0));
                wl.push(sg);
            }
        }
        // Other sessions with agents needing attention.
        for o in self.sessions.iter().filter(|o| o.id != s.id) {
            if let Some(b @ (Badge::Ask | Badge::Done)) = self.session_badge(o) {
                let (icon, color) = self.badge_style(b);
                wl.push(seg(format!(" [{}{icon}]", o.name), color, bar, 0));
            }
        }
        let ww = segs_width(&wl);
        let x = match st.window_list {
            Align::Left => lx,
            Align::Right => rx.saturating_sub(ww),
            Align::Center => cols.saturating_sub(ww) / 2,
        }
        .clamp(lx.min(cols), rx.saturating_sub(ww).max(lx));
        draw_segs(cv, x, y, &wl, rx);
        None
    }

    pub(super) fn open_overlay(&mut self, cid: u64, kind: OverlayKind) {
        let Some(sid) = self.client_session(cid) else { return };
        let o = self.build_overlay(kind, sid);
        if let Some(c) = self.clients.get_mut(&cid) {
            c.overlay = Some(o);
            c.dirty = true;
        }
    }

    fn state_label(&self, p: &Pane) -> (String, Rgb) {
        let a = &self.cfg.agents;
        let th = &self.theme;
        let ago = p.agent_since.map(|t| fmt_ago(t.elapsed().as_secs())).unwrap_or_default();
        match (p.agent, p.agent_unseen) {
            (Some(AgentState::Ask), _) => (format!("{} asking {ago}", a.icon_ask), th.ui_ask()),
            (Some(AgentState::Idle), true) => (format!("{} done {ago}", a.icon_done), th.ui_done()),
            (Some(AgentState::Idle), false) => (format!("idle {ago}"), th.ui_muted()),
            (Some(AgentState::Busy), _) => (format!("{} working {ago}", a.icon_busy), th.ui_busy()),
            (None, _) => (String::new(), th.ui_muted()),
        }
    }

    /// Agent panes matching `keep` everywhere (windows, floating panes, popups), with a location label.
    fn agent_rows(&self, keep: impl Fn(&Pane) -> bool) -> Vec<(&Pane, String, Target)> {
        let base = self.cfg.base_index;
        let ok = |p: &&Pane| p.agent.is_some() && keep(p);
        let mut rows = vec![];
        for s in &self.sessions {
            for (i, w) in s.windows.iter().enumerate() {
                for pid in w.root.panes() {
                    let Some(p) = self.panes.get(&pid).filter(ok) else { continue };
                    let label = format!("{} › {}:{} · {}", s.name, i + base, self.window_name(w), pane_label(p));
                    rows.push((p, label, Target::Pane(s.id, w.id, pid)));
                }
            }
            if let Some(p) = s.floating.and_then(|f| self.panes.get(&f)).filter(ok) {
                let label = format!("{} › floating · {}", s.name, pane_label(p));
                rows.push((p, label, Target::Pane(s.id, 0, p.id)));
            }
        }
        // Popups are global (not tied to one session).
        let mut names: Vec<&String> = self.popups.keys().collect();
        names.sort();
        for name in names {
            let Some(p) = self.panes.get(&self.popups[name]).filter(ok) else { continue };
            rows.push((p, format!("popup {name} · {}", pane_label(p)), Target::Popup(name.clone())));
        }
        rows
    }

    fn item(depth: u8, label: impl Into<String>, badge: Option<(String, Rgb)>, target: Target) -> Item {
        Item { depth, label: label.into(), badge, target, header: false }
    }

    fn build_overlay(&self, kind: OverlayKind, sid: u64) -> Overlay {
        let mut items = vec![];
        let mut sel = 0;
        let badge = |b: Option<Badge>| b.map(|b| self.badge_style(b));
        let base = self.cfg.base_index;
        match kind {
            OverlayKind::Sessions => {
                for s in &self.sessions {
                    if s.id == sid {
                        sel = items.len();
                    }
                    let n = s.windows.len();
                    items.push(Self::item(
                        0,
                        format!("{}  ({n} window{})", s.name, if n == 1 { "" } else { "s" }),
                        badge(self.session_badge(s)),
                        Target::Session(s.id),
                    ));
                }
            }
            OverlayKind::Tree => {
                for s in &self.sessions {
                    if s.id == sid {
                        sel = items.len();
                    }
                    items.push(Self::item(0, s.name.clone(), badge(self.session_badge(s)), Target::Session(s.id)));
                    for (i, w) in s.windows.iter().enumerate() {
                        if s.id == sid && i == s.active {
                            sel = items.len();
                        }
                        items.push(Self::item(
                            1,
                            format!("{}: {}", i + base, self.window_name(w)),
                            badge(self.window_badge(w)),
                            Target::Window(s.id, w.id),
                        ));
                        // Break agent panes down under their window.
                        for pid in w.root.panes() {
                            let Some(p) = self.panes.get(&pid) else { continue };
                            if p.agent.is_none() {
                                continue;
                            }
                            items.push(Self::item(2, pane_label(p), Some(self.state_label(p)), Target::Pane(s.id, w.id, pid)));
                        }
                    }
                }
                let mut names: Vec<&String> = self.popups.keys().collect();
                names.sort();
                let agent_popups: Vec<_> = names
                    .into_iter()
                    .filter_map(|n| self.panes.get(&self.popups[n]).filter(|p| p.agent.is_some()).map(|p| (n, p)))
                    .collect();
                if !agent_popups.is_empty() {
                    items.push(Item { depth: 0, label: "popups".into(), badge: None, target: Target::None, header: true });
                    for (name, p) in agent_popups {
                        items.push(Self::item(
                            1,
                            format!("{name} · {}", pane_label(p)),
                            Some(self.state_label(p)),
                            Target::Popup(name.clone()),
                        ));
                    }
                }
            }
            OverlayKind::Agents => {
                let rank = |p: &Pane| match self.pane_badge(p) {
                    Some(Badge::Ask) => 0,
                    Some(Badge::Done) => 1,
                    Some(Badge::Busy) => 2,
                    None => 3,
                };
                let mut rows = self.agent_rows(|_| true);
                rows.sort_by_key(|r| rank(r.0));
                for (p, label, target) in rows {
                    items.push(Self::item(0, label, Some(self.state_label(p)), target));
                }
                if items.is_empty() {
                    items.push(Self::item(0, "no agents reporting — see README: agent hooks", None, Target::None));
                }
            }
            OverlayKind::Notifications => {
                // Newest first.
                let mut rows = self.agent_rows(|p| p.agent_unseen);
                rows.sort_by_key(|r| std::cmp::Reverse(r.0.agent_since));
                for (p, label, target) in rows {
                    items.push(Self::item(0, label, Some(self.state_label(p)), target));
                }
                if items.is_empty() {
                    items.push(Self::item(0, "no notifications", None, Target::None));
                }
            }
            OverlayKind::Help => {
                let muted = self.theme.ui_muted();
                let header = |t: String| Item { depth: 0, label: t, badge: None, target: Target::None, header: true };
                let mut groups: Vec<Vec<(String, String)>> = vec![vec![]; CATEGORIES.len()];
                for (k, a) in &self.binds.prefixed {
                    groups[category(a)].push((format!("{} {}", self.binds.prefix_spec, key_label(k)), a.clone()));
                }
                for (gi, mut g) in groups.into_iter().enumerate() {
                    if g.is_empty() {
                        continue;
                    }
                    g.sort_by(|a, b| keys::describe(&a.1).cmp(&keys::describe(&b.1)).then(a.0.cmp(&b.0)));
                    items.push(header(format!("{} — after {}", CATEGORIES[gi], self.binds.prefix_spec)));
                    for (k, a) in g {
                        let repeat = if self.binds.prefixed.iter().any(|(kk, aa)| aa == &a && self.binds.repeat.contains(kk)) {
                            " (repeat)"
                        } else {
                            ""
                        };
                        let desc = self.action_desc(&a);
                        items.push(Self::item(
                            1,
                            format!("{k:<12} {desc}{repeat}"),
                            Some((a.clone(), muted)),
                            Target::Action(a),
                        ));
                    }
                }
                let mut g: Vec<_> = self.binds.global.iter().map(|(k, a)| (key_label(k), a.clone())).collect();
                if !g.is_empty() {
                    g.sort();
                    items.push(header("no prefix".into()));
                    for (k, a) in g {
                        let desc = self.action_desc(&a);
                        items.push(Self::item(1, format!("{k:<12} {desc}"), Some((a.clone(), muted)), Target::Action(a)));
                    }
                }
                items.push(header("copy mode".into()));
                for (k, d) in COPY_KEYS {
                    items.push(Self::item(1, format!("{k:<12} {d}"), None, Target::None));
                }
                items.push(header("pickers & this list".into()));
                for (k, d) in PICKER_KEYS {
                    items.push(Self::item(1, format!("{k:<12} {d}"), None, Target::None));
                }
                sel = 1;
            }
        }
        let title = match kind {
            OverlayKind::Sessions => "sessions",
            OverlayKind::Tree => "sessions / windows",
            OverlayKind::Agents => "agents",
            OverlayKind::Notifications => "notifications",
            OverlayKind::Help => "shortcuts",
        };
        Overlay { kind, title: title.into(), items, sel, filter: String::new(), filtering: false }
    }

    /// Description for the key list, including custom command descriptions.
    fn action_desc(&self, a: &str) -> String {
        if let Some(n) = a.strip_prefix("select-window-").and_then(|n| n.parse::<usize>().ok()) {
            let b = self.cfg.base_index;
            let idx = if n < b { 9 + n } else { n - b };
            return format!("select window {}", idx + b);
        }
        if let Some(n) = a.strip_prefix("command:") {
            if let Some(d) = self.cfg.commands.get(n).and_then(|c| c.description.clone()) {
                return d;
            }
        }
        if let Some(n) = a.strip_prefix("popup:") {
            if let Some(pc) = self.cfg.popups.get(n) {
                if let Some(t) = &pc.title {
                    return format!("popup: {t}");
                }
                let what = if pc.command.trim().is_empty() { "shell" } else { pc.command.trim() };
                return format!("popup: {what}");
            }
        }
        keys::describe(a)
    }

    fn draw_overlay(&self, cv: &mut Canvas, o: &Overlay, area: Rect) -> Option<(u16, u16, CursorShape)> {
        let th = &self.theme;
        let vis = o.visible();
        let w = area.w.saturating_sub(4).min(96).max(20.min(area.w));
        let max_rows = area.h.saturating_sub(4).max(1);
        let filter_row = (o.filtering || !o.filter.is_empty()) as u16;
        let h = ((vis.len().max(1) as u16).min(max_rows) + 2 + filter_row).min(area.h);
        let r = Rect::new(area.x + (area.w - w) / 2, area.y + (area.h - h) / 2, w, h);
        // No fill color: the panel sits on the terminal background, like lazygit.
        let bg = th.background;
        cv.fill(r, th.foreground, bg);
        cv.frame_titled(r, th.ui_popup_border(), bg, &o.title, th.ui_accent(), F_BOLD);
        let visible = (h.saturating_sub(2 + filter_row)) as usize;
        let start = o.sel.saturating_sub(visible.saturating_sub(1));
        let mut cursor = None;
        if filter_row == 1 {
            let y = r.y + 1;
            let x = cv.text(r.x + 2, y, "/", th.ui_accent(), bg, F_BOLD, r.right() - 1);
            let end = cv.text(x, y, &o.filter, th.foreground, bg, 0, r.right() - 1);
            if o.filtering {
                cursor = Some((end, y, CursorShape::Beam));
            }
        }
        for (row, (vi, &i)) in vis.iter().enumerate().skip(start).take(visible).enumerate() {
            let it = &o.items[i];
            let y = r.y + 1 + filter_row + row as u16;
            let selected = vi == o.sel;
            let rbg = if selected { th.selection_bg } else { bg };
            let rfg = if selected { th.selection_fg.unwrap_or(th.foreground) } else { th.foreground };
            cv.fill(Rect::new(r.x + 1, y, r.w - 2, 1), rfg, rbg);
            let indent = 2 + it.depth as u16 * 2;
            if selected {
                let arrow_fg = th.selection_fg.unwrap_or_else(|| th.ui_accent());
                cv.text(r.x + 1, y, "›", arrow_fg, rbg, F_BOLD, r.right() - 1);
            }
            let (fg, fl) = if selected {
                (rfg, if it.header || it.depth == 0 { F_BOLD } else { 0 })
            } else if it.header {
                (th.ui_accent(), F_BOLD)
            } else if it.depth == 0 {
                (th.foreground, F_BOLD)
            } else {
                (th.foreground, 0)
            };
            let badge_w = it.badge.as_ref().map(|(t, _)| str_width(t) + 2).unwrap_or(0);
            let max_x = r.right().saturating_sub(1 + badge_w);
            cv.text(r.x + indent, y, &it.label, fg, rbg, fl, max_x);
            if let Some((t, color)) = &it.badge {
                cv.text(r.right() - badge_w, y, t, *color, rbg, 0, r.right() - 1);
            }
        }
        if vis.is_empty() {
            cv.text(r.x + 3, r.y + 1 + filter_row, "no matches", th.ui_muted(), bg, 0, r.right() - 1);
        }
        let hint = match o.kind {
            OverlayKind::Help => "j/k move · / filter · enter run · q close",
            OverlayKind::Notifications => "j/k move · enter focus · x dismiss · X clear all · q close",
            _ => "j/k move · / filter · enter open · x kill · q close",
        };
        // Keys in the foreground, descriptions muted: "j/k move · enter open".
        let mut hs = vec![seg(" ", th.foreground, bg, 0)];
        for (i, part) in hint.split(" · ").enumerate() {
            if i > 0 {
                hs.push(seg(" · ", th.ui_border(), bg, 0));
            }
            let (key, desc) = part.split_once(' ').unwrap_or((part, ""));
            hs.push(seg(key, th.foreground, bg, F_BOLD));
            hs.push(seg(format!(" {desc}"), th.ui_muted(), bg, 0));
        }
        hs.push(seg(" ", th.foreground, bg, 0));
        draw_segs(cv, r.x + 2, r.bottom() - 1, &hs, r.right() - 1);
        cursor
    }

    pub(super) fn overlay_key(&mut self, cid: u64, key: Key) {
        let Some(sid) = self.client_session(cid) else { return };
        let Some(c) = self.clients.get_mut(&cid) else { return };
        let Some(o) = c.overlay.as_mut() else { return };
        let ctrl = key.mods.ctrl;
        c.dirty = true;
        if o.filtering {
            match key.code {
                KeyCode::Named(Named::Escape) => {
                    o.filtering = false;
                    o.filter.clear();
                }
                KeyCode::Named(Named::Enter) => o.filtering = false,
                KeyCode::Named(Named::Backspace) => {
                    o.filter.pop();
                }
                KeyCode::Char('u') if ctrl => o.filter.clear(),
                KeyCode::Char(ch) if !ctrl && !key.mods.alt => o.filter.push(ch),
                _ => {}
            }
            o.sel = 0;
            return;
        }
        let vis = o.visible();
        let n = vis.len().max(1);
        let target_at = |o: &Overlay, i: usize| vis.get(i).map(|&j| o.items[j].target.clone()).unwrap_or(Target::None);
        match key.code {
            KeyCode::Named(Named::Escape) if !o.filter.is_empty() => {
                o.filter.clear();
                o.sel = 0;
            }
            KeyCode::Named(Named::Escape) | KeyCode::Char('q') => c.overlay = None,
            KeyCode::Char('c') if ctrl => c.overlay = None,
            KeyCode::Char('/') => {
                o.filtering = true;
                o.sel = 0;
            }
            KeyCode::Char('j') | KeyCode::Named(Named::Down) => o.sel = (o.sel + 1) % n,
            KeyCode::Char('n') if ctrl => o.sel = (o.sel + 1) % n,
            KeyCode::Char('k') | KeyCode::Named(Named::Up) => o.sel = (o.sel + n - 1) % n,
            KeyCode::Char('p') if ctrl => o.sel = (o.sel + n - 1) % n,
            KeyCode::Char('d') if ctrl => o.sel = (o.sel + 10).min(n - 1),
            KeyCode::Char('u') if ctrl => o.sel = o.sel.saturating_sub(10),
            KeyCode::Char('g') => o.sel = 0,
            KeyCode::Char('G') => o.sel = n - 1,
            KeyCode::Char(d @ '1'..='9') if o.kind != OverlayKind::Help => {
                let i = d as usize - '1' as usize;
                if i < vis.len() {
                    let t = target_at(o, i);
                    c.overlay = None;
                    self.goto_target(cid, t);
                }
            }
            KeyCode::Named(Named::Enter) | KeyCode::Char('l') => {
                let t = target_at(o, o.sel);
                if t != Target::None {
                    c.overlay = None;
                }
                self.goto_target(cid, t);
            }
            KeyCode::Char(ch @ ('x' | 'X')) if o.kind == OverlayKind::Notifications => {
                let sel = o.sel;
                let target = target_at(o, sel);
                for p in self.panes.values_mut() {
                    let hit = match &target {
                        _ if ch == 'X' => true,
                        Target::Pane(_, _, pid) => p.id == *pid,
                        Target::Popup(name) => self.popups.get(name) == Some(&p.id),
                        _ => false,
                    };
                    if hit {
                        p.agent_unseen = false;
                    }
                }
                let mut o = self.build_overlay(OverlayKind::Notifications, sid);
                o.sel = sel.min(o.items.len().saturating_sub(1));
                if let Some(c) = self.clients.get_mut(&cid) {
                    c.overlay = Some(o);
                }
                self.mark_all();
            }
            KeyCode::Char('x') if o.kind != OverlayKind::Help => {
                let t = target_at(o, o.sel);
                let kind = o.kind;
                let sel = o.sel;
                let panes: Vec<u64> = match t {
                    Target::Session(s) => self
                        .session(s)
                        .map(|s| s.windows.iter().flat_map(|w| w.root.panes()).chain(s.floating).collect())
                        .unwrap_or_default(),
                    Target::Window(s, w) => self
                        .session(s)
                        .and_then(|s| s.windows.iter().find(|x| x.id == w))
                        .map(|w| w.root.panes())
                        .unwrap_or_default(),
                    Target::Pane(_, _, p) => vec![p],
                    _ => vec![],
                };
                for p in panes {
                    self.remove_pane(p);
                }
                let sid = self.client_session(cid).unwrap_or(sid);
                let mut o = self.build_overlay(kind, sid);
                o.sel = sel.min(o.items.len().saturating_sub(1));
                if let Some(c) = self.clients.get_mut(&cid) {
                    if c.overlay.is_some() {
                        c.overlay = Some(o);
                    }
                }
            }
            _ => {}
        }
    }

    fn goto_target(&mut self, cid: u64, t: Target) {
        let (sid, wid, pid) = match t {
            Target::None => return,
            Target::Action(a) => return self.run_action(cid, &a),
            Target::Popup(name) => {
                let Some(sid) = self.client_session(cid) else { return };
                let shown = self.session(sid).is_some_and(|s| s.popup.as_deref() == Some(name.as_str()));
                if !shown {
                    self.toggle_popup(cid, sid, &name);
                }
                if let Some(p) = self.popups.get(&name).and_then(|p| self.panes.get_mut(p)) {
                    p.agent_unseen = false;
                }
                return self.mark_all();
            }
            Target::Session(s) => (s, None, None),
            Target::Window(s, w) => (s, Some(w), None),
            Target::Pane(s, w, p) => (s, Some(w), Some(p)),
        };
        if self.session(sid).is_none() {
            return;
        }
        if let Some(s) = self.session_mut(sid) {
            if s.floating.is_some() && s.floating == pid {
                s.float_visible = true;
                s.popup = None;
            } else if let Some(wid) = wid {
                if let Some(i) = s.windows.iter().position(|w| w.id == wid) {
                    if i != s.active {
                        s.last = s.active;
                        s.active = i;
                    }
                    s.float_visible = false;
                    s.popup = None;
                    if let Some(p) = pid {
                        let w = &mut s.windows[i];
                        if w.root.contains(p) && w.active != p {
                            w.last_pane = Some(w.active);
                            w.active = p;
                            w.zoomed = false;
                        }
                    }
                }
            }
        }
        self.switch_session(cid, sid);
        if let Some(p) = pid.and_then(|p| self.panes.get_mut(&p)) {
            p.agent_unseen = false;
        }
        self.mark_all();
    }
}

fn pane_label(p: &Pane) -> String {
    let t = p.title.trim();
    if t.is_empty() {
        format!("pane {}", p.id)
    } else {
        t.chars().take(40).collect()
    }
}

fn fmt_ago(s: u64) -> String {
    match s {
        0..=59 => format!("{s}s"),
        60..=3599 => format!("{}m", s / 60),
        _ => format!("{}h", s / 3600),
    }
}

pub fn key_label(k: &Key) -> String {
    let mut s = String::new();
    if k.mods.sup {
        s.push_str("D-");
    }
    if k.mods.ctrl {
        s.push_str("C-");
    }
    if k.mods.alt {
        s.push_str("M-");
    }
    if k.mods.shift {
        s.push_str("S-");
    }
    match k.code {
        KeyCode::Char(' ') => s.push_str("Space"),
        KeyCode::Char(c) => s.push(c),
        KeyCode::Named(Named::F(n)) => s.push_str(&format!("F{n}")),
        KeyCode::Named(n) => s.push_str(&format!("{n:?}")),
    }
    s
}
