//! A pane: one PTY + one emulated terminal (alacritty_terminal).

use super::canvas::Canvas;
use super::layout::Rect;
use super::Ev;
use crate::config::Config;
use crate::protocol::{AgentState, CursorShape, F_BOLD, F_ITALIC, F_SPACER, F_STRIKE, F_UNDERLINE, F_WIDE};
use crate::theme::{Rgb, Theme};
use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::search::RegexSearch;
use alacritty_terminal::term::{self, Term, TermMode};
use alacritty_terminal::tty;
use alacritty_terminal::vte::ansi::{Color, CursorShape as VteShape, NamedColor};
use crossbeam_channel::Sender;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

#[derive(Clone)]
pub struct Listener {
    pub id: u64,
    pub tx: Sender<Ev>,
}

impl EventListener for Listener {
    fn send_event(&self, ev: Event) {
        let msg = match ev {
            Event::Wakeup => Ev::PaneDirty(self.id),
            Event::Title(t) => Ev::PaneTitle(self.id, t),
            Event::ResetTitle => Ev::PaneTitle(self.id, String::new()),
            Event::Exit | Event::ChildExit(_) => Ev::PaneExit(self.id),
            Event::PtyWrite(s) => Ev::PtyWrite(self.id, s.into_bytes()),
            Event::ClipboardStore(_, s) => Ev::Clipboard(s),
            Event::ColorRequest(idx, f) => Ev::ColorRequest(self.id, idx, f),
            Event::TextAreaSizeRequest(f) => Ev::SizeRequest(self.id, f),
            Event::Bell => Ev::Bell,
            _ => return,
        };
        let _ = self.tx.send(msg);
    }
}

pub struct Size(pub usize, pub usize);

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.1
    }
    fn screen_lines(&self) -> usize {
        self.1
    }
    fn columns(&self) -> usize {
        self.0
    }
}

pub struct Pane {
    pub id: u64,
    pub term: Arc<FairMutex<Term<Listener>>>,
    pub sender: EventLoopSender,
    pub pid: u32,
    pub cols: u16,
    pub rows: u16,
    pub title: String,
    pub agent: Option<AgentState>,
    /// Agent finished/asked while nobody was looking.
    pub agent_unseen: bool,
    pub agent_since: Option<Instant>,
    pub search: Option<(String, RegexSearch)>,
    pub start_cwd: Option<PathBuf>,
    /// Duplicate of the PTY master, used to ask for the foreground process group.
    master: Option<std::fs::File>,
}

impl Pane {
    pub fn spawn(
        id: u64,
        cols: u16,
        rows: u16,
        cwd: Option<PathBuf>,
        command: Option<&str>,
        cfg: &Config,
        tx: Sender<Ev>,
    ) -> anyhow::Result<Pane> {
        let (cols, rows) = (cols.max(2), rows.max(1));
        let mut env = HashMap::new();
        env.insert("TERM".into(), "xterm-256color".into());
        env.insert("COLORTERM".into(), "truecolor".into());
        env.insert("TERM_PROGRAM".into(), "rgvaterm".into());
        if std::env::var_os("LANG").is_none() && std::env::var_os("LC_ALL").is_none() {
            env.insert("LANG".into(), "en_US.UTF-8".into());
        }
        env.insert("RGVATERM_PANE".into(), id.to_string());
        env.insert("RGVATERM_SOCKET".into(), crate::protocol::socket_path().display().to_string());
        if let Ok(exe) = std::env::current_exe() {
            env.insert("RGVATERM_BIN".into(), exe.display().to_string());
        }
        let cwd = cwd.filter(|p| p.is_dir()).or_else(dirs::home_dir);
        let opts = tty::Options {
            shell: Some(match command.filter(|c| !c.trim().is_empty()) {
                Some(c) => tty::Shell::new(cfg.shell(), vec!["-l".into(), "-c".into(), c.to_string()]),
                None => tty::Shell::new(cfg.shell(), vec!["-l".into()]),
            }),
            working_directory: cwd.clone(),
            drain_on_exit: false,
            env,
        };
        let ws = WindowSize { num_lines: rows, num_cols: cols, cell_width: 8, cell_height: 16 };
        let pty = tty::new(&opts, ws, id)?;
        let pid = pty.child().id();
        let master = pty.file().try_clone().ok();
        let listener = Listener { id, tx };
        let tcfg = term::Config { scrolling_history: cfg.scrollback, ..Default::default() };
        let term = Arc::new(FairMutex::new(Term::new(
            tcfg,
            &Size(cols as usize, rows as usize),
            listener.clone(),
        )));
        let el = EventLoop::new(term.clone(), listener, pty, false, false)?;
        let sender = el.channel();
        el.spawn();
        Ok(Pane {
            id,
            term,
            sender,
            pid,
            cols,
            rows,
            title: String::new(),
            agent: None,
            agent_unseen: false,
            agent_since: None,
            search: None,
            start_cwd: cwd,
            master,
        })
    }

    pub fn write(&self, bytes: Vec<u8>) {
        let _ = self.sender.send(Msg::Input(bytes.into()));
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        let (cols, rows) = (cols.max(2), rows.max(1));
        if cols == self.cols && rows == self.rows {
            return;
        }
        self.cols = cols;
        self.rows = rows;
        self.term.lock().resize(Size(cols as usize, rows as usize));
        let _ = self.sender.send(Msg::Resize(WindowSize {
            num_lines: rows,
            num_cols: cols,
            cell_width: 8,
            cell_height: 16,
        }));
    }

    pub fn shutdown(&self) {
        let _ = self.sender.send(Msg::Shutdown);
        unsafe {
            libc::kill(self.pid as i32, libc::SIGHUP);
        }
    }

    pub fn mode(&self) -> TermMode {
        *self.term.lock().mode()
    }

    pub fn in_copy_mode(&self) -> bool {
        self.mode().contains(TermMode::VI)
    }

    /// Foreground process group leader of the PTY (what tmux calls pane_current_command).
    pub fn fg_pid(&self) -> Option<i32> {
        use std::os::fd::AsRawFd;
        let fd = self.master.as_ref()?.as_raw_fd();
        let pg = unsafe { libc::tcgetpgrp(fd) };
        (pg > 0).then_some(pg)
    }

    pub fn fg_name(&self) -> Option<String> {
        proc_name(self.fg_pid()?)
    }

    /// Full command line of the foreground process (for restoring programs).
    pub fn fg_args(&self) -> Option<String> {
        let pid = self.fg_pid()?;
        if pid == self.pid as i32 {
            return None;
        }
        let out = std::process::Command::new("ps").args(["-o", "args=", "-p", &pid.to_string()]).output().ok()?;
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (!s.is_empty()).then_some(s)
    }

    /// Plain text of the last `lines` lines (history + screen), trailing blanks trimmed.
    pub fn capture_text(&self, lines: usize) -> String {
        use alacritty_terminal::index::{Column, Line};
        let term = self.term.lock();
        let grid = term.grid();
        let top = (-(grid.history_size() as i32)).max(grid.screen_lines() as i32 - lines as i32);
        let mut out: Vec<String> = vec![];
        for l in top..grid.screen_lines() as i32 {
            let row = &grid[Line(l)];
            let mut s = String::new();
            for c in 0..grid.columns() {
                let cell = &row[Column(c)];
                if !cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    s.push(cell.c);
                }
            }
            out.push(s.trim_end().to_string());
        }
        while out.last().is_some_and(|l| l.is_empty()) {
            out.pop();
        }
        out.join("\n")
    }

    /// Feed text straight into the emulator (not the program), e.g. restored contents.
    pub fn inject(&self, text: &str) {
        let mut term = self.term.lock();
        let mut parser = alacritty_terminal::vte::ansi::Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new();
        let data = text.replace('\n', "\r\n");
        parser.advance(&mut *term, data.as_bytes());
        parser.advance(&mut *term, b"\r\n");
    }

    pub fn cwd(&self) -> Option<PathBuf> {
        pid_cwd(self.pid as i32).or_else(|| self.start_cwd.clone())
    }

    /// Draw into `canvas` at `r`. Returns the cursor position/shape when `focused`.
    pub fn draw(
        &self,
        cv: &mut Canvas,
        r: Rect,
        theme: &Theme,
        focused: bool,
    ) -> Option<(u16, u16, CursorShape)> {
        let term = self.term.lock();
        let content = term.renderable_content();
        let off = content.display_offset as i32;
        let colors = content.colors;
        let sel = content.selection;
        let vi = content.mode.contains(TermMode::VI);
        let cursor = content.cursor;
        for ind in content.display_iter {
            let vline = ind.point.line.0 + off;
            let col = ind.point.column.0;
            if vline < 0 || vline >= r.h as i32 || col >= r.w as usize {
                continue;
            }
            let cell = &*ind.cell;
            let f = cell.flags;
            let mut fg = resolve(cell.fg, colors, theme, f.contains(Flags::BOLD));
            let mut bg = resolve(cell.bg, colors, theme, false);
            if f.contains(Flags::DIM) {
                fg = fg.mix(bg, 0.4);
            }
            if f.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            if sel.is_some_and(|s| s.contains(ind.point)) {
                bg = theme.selection_bg;
                if let Some(sfg) = theme.selection_fg {
                    fg = sfg;
                }
            }
            let mut flags = 0u8;
            if f.contains(Flags::BOLD) {
                flags |= F_BOLD;
            }
            if f.contains(Flags::ITALIC) {
                flags |= F_ITALIC;
            }
            if f.intersects(Flags::ALL_UNDERLINES) {
                flags |= F_UNDERLINE;
            }
            if f.contains(Flags::STRIKEOUT) {
                flags |= F_STRIKE;
            }
            if f.contains(Flags::WIDE_CHAR) {
                flags |= F_WIDE;
            }
            if f.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                flags |= F_SPACER;
            }
            let ch = if f.contains(Flags::HIDDEN) || cell.c == '\t' { ' ' } else { cell.c };
            cv.put(r.x + col as u16, r.y + vline as u16, ch, fg, bg, flags);
        }
        if !focused {
            return None;
        }
        let (point, shape) = if vi {
            (term.vi_mode_cursor.point, CursorShape::Block)
        } else {
            let s = match cursor.shape {
                VteShape::Block | VteShape::HollowBlock => CursorShape::Block,
                VteShape::Beam => CursorShape::Beam,
                VteShape::Underline => CursorShape::Underline,
                VteShape::Hidden => CursorShape::Hidden,
            };
            (cursor.point, s)
        };
        let vline = point.line.0 + off;
        if vline < 0 || vline >= r.h as i32 || point.column.0 >= r.w as usize {
            return Some((0, 0, CursorShape::Hidden));
        }
        Some((r.x + point.column.0 as u16, r.y + vline as u16, shape))
    }
}

fn to_rgb(c: alacritty_terminal::vte::ansi::Rgb) -> Rgb {
    Rgb(c.r, c.g, c.b)
}

pub fn resolve(c: Color, colors: &Colors, theme: &Theme, bold: bool) -> Rgb {
    match c {
        Color::Spec(rgb) => to_rgb(rgb),
        Color::Indexed(i) => {
            let i = if bold && i < 8 { i + 8 } else { i } as usize;
            colors[i].map(to_rgb).unwrap_or(theme.palette[i])
        }
        Color::Named(n) => {
            let mut idx = n as usize;
            if bold && idx < 8 {
                idx += 8;
            }
            if let Some(c) = colors[idx] {
                return to_rgb(c);
            }
            match n {
                NamedColor::Foreground | NamedColor::BrightForeground => theme.foreground,
                NamedColor::Background => theme.background,
                NamedColor::Cursor => theme.cursor,
                NamedColor::DimForeground => theme.foreground.mix(theme.background, 0.35),
                _ if idx < 16 => theme.palette[idx],
                // Dim variants (DimBlack..DimWhite).
                _ if (259..=266).contains(&idx) => theme.palette[idx - 259].mix(theme.background, 0.35),
                _ => theme.foreground,
            }
        }
    }
}

#[cfg(target_os = "macos")]
pub fn proc_name(pid: i32) -> Option<String> {
    let mut buf = [0u8; 256];
    let n = unsafe { libc::proc_name(pid, buf.as_mut_ptr() as *mut libc::c_void, buf.len() as u32) };
    (n > 0).then(|| String::from_utf8_lossy(&buf[..n as usize]).into_owned())
}

#[cfg(not(target_os = "macos"))]
pub fn proc_name(pid: i32) -> Option<String> {
    std::fs::read_to_string(format!("/proc/{pid}/comm")).ok().map(|s| s.trim().to_string())
}

/// vim-tmux-navigator's check: `(\S+/)?g?\.?(view|l?n?vim?x?|fzf)(diff)?(-wrapped)?`
pub fn is_vim_like(name: &str) -> bool {
    let n = name.rsplit('/').next().unwrap_or(name);
    let n = n.strip_suffix("-wrapped").unwrap_or(n);
    let n = n.strip_suffix("diff").unwrap_or(n);
    let n = n.strip_prefix('g').unwrap_or(n);
    let n = n.strip_prefix('.').unwrap_or(n);
    if n == "view" || n == "fzf" {
        return true;
    }
    // l?n?vim?x?
    let n = n.strip_prefix('l').unwrap_or(n);
    let n = n.strip_prefix('n').unwrap_or(n);
    let Some(n) = n.strip_prefix("vi") else { return false };
    let n = n.strip_prefix('m').unwrap_or(n);
    let n = n.strip_prefix('x').unwrap_or(n);
    n.is_empty()
}

#[cfg(target_os = "macos")]
pub fn pid_cwd(pid: i32) -> Option<PathBuf> {
    use std::ffi::CStr;
    let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as i32;
    let r = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            &mut info as *mut _ as *mut libc::c_void,
            size,
        )
    };
    if r <= 0 {
        return None;
    }
    let ptr = &info.pvi_cdir.vip_path as *const _ as *const libc::c_char;
    let s = unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned();
    (!s.is_empty()).then(|| PathBuf::from(s))
}

#[cfg(not(target_os = "macos"))]
pub fn pid_cwd(pid: i32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
}
