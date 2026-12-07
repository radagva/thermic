//! The thermic server: owns sessions, windows, panes (PTYs) and composes
//! each client's screen. Clients are thin renderers that forward keys.

pub mod canvas;
mod copy;
pub mod keys;
pub mod layout;
pub mod pane;
mod persist;
mod settings;
mod ui;

use crate::config::{config_dir, state_dir, Config};
use crate::protocol::{self, AgentState, Cell, ClientMsg, CursorShape, Frame, Key, KeyCode, Named, ServerMsg};
use crate::theme::{Rgb, Theme};
use alacritty_terminal::event::WindowSize;
use alacritty_terminal::grid::Scroll;
use alacritty_terminal::term::TermMode;
use crossbeam_channel::{unbounded, Receiver, RecvTimeoutError, Sender, TrySendError};
use keys::{Bindings, DeadKeyComposer};
use layout::{Dir, Divider, Node, Rect, Towards};
use pane::Pane;
use std::collections::HashMap;
use std::io::Write;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const FRAME: Duration = Duration::from_millis(4);

pub type ColorFmt = Arc<dyn Fn(alacritty_terminal::vte::ansi::Rgb) -> String + Sync + Send + 'static>;
pub type SizeFmt = Arc<dyn Fn(WindowSize) -> String + Sync + Send + 'static>;

pub enum Ev {
    Conn(u64, Sender<ServerMsg>),
    Msg(u64, ClientMsg),
    Gone(u64),
    PaneDirty(u64),
    PaneTitle(u64, String),
    PaneExit(u64),
    PtyWrite(u64, Vec<u8>),
    Clipboard(String),
    ColorRequest(u64, usize, ColorFmt),
    SizeRequest(u64, SizeFmt),
    Bell,
    Redraw,
    Tick,
    /// A `run:`/`command:` finished: (client, error message).
    RunDone(u64, Option<String>),
}

pub struct Window {
    pub id: u64,
    pub name: Option<String>,
    pub root: Node,
    pub active: u64,
    pub last_pane: Option<u64>,
    pub zoomed: bool,
}

pub struct Session {
    pub id: u64,
    pub name: String,
    pub windows: Vec<Window>,
    pub active: usize,
    pub last: usize,
    pub floating: Option<u64>,
    pub float_visible: bool,
    /// Name of the popup shown in this session, if any.
    pub popup: Option<String>,
    pub size: (u16, u16),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Prefix,
    /// A repeatable key was used; more repeatable keys work without the prefix until then.
    Repeat(Instant),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum OverlayKind {
    Sessions,
    Tree,
    Agents,
    Notifications,
    Help,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Target {
    None,
    Session(u64),
    Window(u64, u64),
    Pane(u64, u64, u64),
    /// Run an action (key list: Enter runs the shortcut).
    Action(String),
    /// Show a popup by name in the client's session.
    Popup(String),
}

pub struct Item {
    pub depth: u8,
    pub label: String,
    pub badge: Option<(String, Rgb)>,
    pub target: Target,
    /// Section heading (not filtered by itself).
    pub header: bool,
}

pub struct Overlay {
    pub kind: OverlayKind,
    pub title: String,
    pub items: Vec<Item>,
    /// Index into `visible()`.
    pub sel: usize,
    pub filter: String,
    pub filtering: bool,
}

impl Overlay {
    /// Indices of items matching the filter (headers only when the filter is empty).
    pub fn visible(&self) -> Vec<usize> {
        if self.filter.is_empty() {
            return (0..self.items.len()).collect();
        }
        let f = self.filter.to_lowercase();
        (0..self.items.len())
            .filter(|&i| {
                let it = &self.items[i];
                !it.header
                    && (it.label.to_lowercase().contains(&f)
                        || it.badge.as_ref().is_some_and(|(b, _)| b.to_lowercase().contains(&f)))
            })
            .collect()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum PromptKind {
    RenameWindow,
    RenameSession,
    NewSession,
    SearchForward,
    SearchBackward,
    /// A `[commands.NAME]` prompt chain; `answers` collected so far.
    Command { name: String, answers: Vec<String> },
}

pub struct Prompt {
    pub kind: PromptKind,
    pub label: String,
    pub buf: String,
}

pub struct Client {
    pub id: u64,
    pub tx: Sender<ServerMsg>,
    pub attached: bool,
    pub session: u64,
    pub last_session: Option<u64>,
    pub cols: u16,
    pub rows: u16,
    pub mode: Mode,
    pub overlay: Option<Overlay>,
    settings: Option<settings::SettingsUi>,
    pub prompt: Option<Prompt>,
    pub message: Option<(String, Instant)>,
    pub pending_g: bool,
    pub dirty: bool,
    /// The GUI window has OS focus (assumed until it reports otherwise).
    pub window_focused: bool,
    pub font_size: f32,
    pub dead_keys: DeadKeyComposer,
    last: Option<Vec<Cell>>,
    last_cursor: (u16, u16, CursorShape),
    last_title: String,
}

pub struct Server {
    pub cfg: Config,
    pub theme: Theme,
    pub binds: Bindings,
    pub sessions: Vec<Session>,
    pub panes: HashMap<u64, Pane>,
    pub clients: HashMap<u64, Client>,
    next_id: u64,
    tx: Sender<Ev>,
    plugins: Arc<Mutex<(Vec<String>, Vec<String>)>>,
    plugin_gen: Arc<AtomicU64>,
    last_save: Instant,
    last_render: Instant,
    recent_session: Option<u64>,
    quit: bool,
    /// Live popup panes by name (global, like tmux's "popup" session).
    pub popups: HashMap<String, u64>,
    /// The key that triggered the current action (for navigate-* pass-through).
    last_key: Option<Key>,
}

pub fn content_rect(cols: u16, rows: u16, top: bool) -> Rect {
    if rows < 2 {
        Rect::new(0, 0, cols, rows)
    } else if top {
        Rect::new(0, 1, cols, rows - 1)
    } else {
        Rect::new(0, 0, cols, rows - 1)
    }
}

pub fn float_rect(area: Rect, pw: u16, ph: u16) -> Rect {
    let w = ((area.w as u32 * pw.clamp(10, 100) as u32 / 100) as u16).clamp(area.w.min(12), area.w);
    let h = ((area.h as u32 * ph.clamp(10, 100) as u32 / 100) as u16).clamp(area.h.min(5), area.h);
    Rect::new(area.x + (area.w - w) / 2, area.y + (area.h - h) / 2, w, h)
}

pub fn window_rects(w: &Window, area: Rect) -> (Vec<(u64, Rect)>, Vec<Divider>) {
    let (mut r, mut d) = (vec![], vec![]);
    if w.zoomed {
        r.push((w.active, area));
    } else {
        w.root.layout(area, &mut r, &mut d);
    }
    (r, d)
}

/// What a pane, window or session should display as its agent marker.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Badge {
    Busy,
    Done,
    Ask,
}

pub fn spawn_sound(path: &str) {
    if path.is_empty() {
        return;
    }
    let player = if cfg!(target_os = "macos") { "afplay" } else { "paplay" };
    let _ = std::process::Command::new(player)
        .arg(path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

/// Bytes that scroll a full-screen app by `lines` (> 0 = up) at pane cell (x, y), 1-based:
/// wheel events when it asked for the mouse, arrow keys on a plain alternate screen.
/// None when the terminal's own scrollback should move instead.
pub fn app_scroll_bytes(mode: TermMode, x: u16, y: u16, lines: i32) -> Option<Vec<u8>> {
    let n = lines.unsigned_abs().min(200) as usize;
    if mode.intersects(TermMode::MOUSE_MODE) {
        // The app asked for mouse events (nvim mouse=a, lazygit, copilot...): send wheel buttons.
        let button: u8 = if lines > 0 { 64 } else { 65 };
        let one = if mode.contains(TermMode::SGR_MOUSE) {
            format!("\x1b[<{button};{x};{y}M").into_bytes()
        } else {
            let enc = |v: u16| (32 + v).min(255) as u8;
            vec![0x1b, b'[', b'M', 32 + button, enc(x), enc(y)]
        };
        Some(one.repeat(n))
    } else if mode.contains(TermMode::ALT_SCREEN) {
        // less/man/htop without mouse support: the wheel becomes arrow keys.
        let seq: &[u8] = match (lines > 0, mode.contains(TermMode::APP_CURSOR)) {
            (true, true) => b"\x1bOA",
            (true, false) => b"\x1b[A",
            (false, true) => b"\x1bOB",
            (false, false) => b"\x1b[B",
        };
        Some(seq.repeat(n))
    } else {
        None
    }
}

pub fn clipboard_set(s: &str) {
    let cmd: (&str, Vec<&str>) = if cfg!(target_os = "macos") { ("pbcopy", vec![]) } else { ("wl-copy", vec![]) };
    if let Ok(mut child) = std::process::Command::new(cmd.0)
        .args(cmd.1)
        .stdin(std::process::Stdio::piped())
        .spawn()
    {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(s.as_bytes());
        }
        let _ = child.wait();
    }
}

pub fn clipboard_get() -> String {
    let cmd = if cfg!(target_os = "macos") { "pbpaste" } else { "wl-paste" };
    std::process::Command::new(cmd)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// Running from thermic.app: launchd gives us a bare PATH. Import
/// PATH and friends from an interactive login shell so plugins, `run:` and
/// `command:` see the same tools as your terminal.
fn import_login_env() {
    if protocol::app_bundle().is_none() {
        return;
    }
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    const M: &str = "__THERMIC_ENV__";
    let script = format!("printf '{M}'; env; printf '{M}'");
    let child = std::process::Command::new(&shell)
        .args(["-l", "-i", "-c", &script])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .spawn();
    let Ok(mut child) = child else { return };
    // Never hang startup on a broken shell config.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                log::warn!("login shell env import timed out");
                return;
            }
        }
    }
    let mut out = String::new();
    if let Some(mut so) = child.stdout.take() {
        use std::io::Read;
        let _ = so.read_to_string(&mut out);
    }
    let Some(body) = out.split(M).nth(1) else { return };
    for line in body.lines() {
        if let Some((k, v)) = line.split_once('=') {
            if matches!(k, "PATH" | "LANG" | "LC_ALL" | "LC_CTYPE" | "MANPATH" | "HOMEBREW_PREFIX" | "SSH_AUTH_SOCK") {
                unsafe { std::env::set_var(k, v) };
            }
        }
    }
    log::info!("imported login shell environment (PATH={})", std::env::var("PATH").unwrap_or_default());
}

pub fn run(foreground: bool) -> anyhow::Result<()> {
    if !foreground {
        let dir = state_dir();
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(f) = std::fs::File::create(dir.join("server.log")) {
            let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
                .target(env_logger::Target::Pipe(Box::new(f)))
                .try_init();
        }
    } else {
        let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).try_init();
    }
    let path = protocol::socket_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    if path.exists() {
        if UnixStream::connect(&path).is_ok() {
            anyhow::bail!("server already running at {}", path.display());
        }
        let _ = std::fs::remove_file(&path);
    }
    unsafe {
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
    import_login_env();
    alacritty_terminal::tty::setup_env();

    let listener = UnixListener::bind(&path).inspect_err(|e| log::error!("bind {}: {e}", path.display()))?;
    let (tx, rx) = unbounded::<Ev>();

    {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let mut next = 1u64;
            for stream in listener.incoming().flatten() {
                let id = next;
                next += 1;
                let (wtx, wrx) = crossbeam_channel::bounded::<ServerMsg>(6);
                let mut w = match stream.try_clone() {
                    Ok(w) => w,
                    Err(_) => continue,
                };
                std::thread::spawn(move || {
                    for msg in wrx {
                        if protocol::send(&mut w, &msg).is_err() {
                            break;
                        }
                    }
                    let _ = w.shutdown(std::net::Shutdown::Both);
                });
                let _ = tx.send(Ev::Conn(id, wtx));
                let tx = tx.clone();
                let mut r = stream;
                std::thread::spawn(move || {
                    while let Ok(m) = protocol::recv::<ClientMsg, _>(&mut r) {
                        if tx.send(Ev::Msg(id, m)).is_err() {
                            break;
                        }
                    }
                    let _ = tx.send(Ev::Gone(id));
                });
            }
        });
    }
    {
        let tx = tx.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(1));
            if tx.send(Ev::Tick).is_err() {
                break;
            }
        });
    }

    let cfg = Config::load();
    let mut srv = Server {
        theme: Theme::load(&cfg.theme).with_ui(&cfg.colors),
        binds: Bindings::from_config(&cfg.keys),
        cfg,
        sessions: vec![],
        panes: HashMap::new(),
        clients: HashMap::new(),
        next_id: 1,
        tx,
        plugins: Arc::new(Mutex::new((vec![], vec![]))),
        plugin_gen: Arc::new(AtomicU64::new(0)),
        last_save: Instant::now(),
        last_render: Instant::now(),
        recent_session: None,
        quit: false,
        popups: HashMap::new(),
        last_key: None,
    };
    if srv.cfg.persistence.enabled {
        srv.restore();
    }
    srv.start_plugins();
    log::info!("thermic server listening on {}", path.display());
    srv.main_loop(rx);
    if srv.cfg.persistence.enabled {
        srv.save();
    }
    for p in srv.panes.values() {
        p.shutdown();
    }
    let _ = std::fs::remove_file(&path);
    Ok(())
}

impl Server {
    fn main_loop(&mut self, rx: Receiver<Ev>) {
        loop {
            let timeout = if self.any_dirty() {
                FRAME.saturating_sub(self.last_render.elapsed())
            } else {
                Duration::from_secs(1)
            };
            match rx.recv_timeout(timeout) {
                Ok(ev) => {
                    self.handle(ev);
                    // Coalesce bursts of PTY output into one frame.
                    let start = Instant::now();
                    while let Ok(ev) = rx.try_recv() {
                        self.handle(ev);
                        if start.elapsed() > FRAME {
                            break;
                        }
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            if self.quit {
                break;
            }
            if self.any_dirty() && self.last_render.elapsed() >= FRAME {
                self.render_all();
            }
        }
    }

    fn any_dirty(&self) -> bool {
        self.clients.values().any(|c| c.attached && c.dirty)
    }

    pub fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn handle(&mut self, ev: Ev) {
        match ev {
            Ev::Conn(id, tx) => {
                self.clients.insert(
                    id,
                    Client {
                        id,
                        tx,
                        attached: false,
                        session: 0,
                        last_session: None,
                        cols: 80,
                        rows: 24,
                        mode: Mode::Normal,
                        overlay: None,
                        settings: None,
                        prompt: None,
                        message: None,
                        pending_g: false,
                        dirty: false,
                        window_focused: true,
                        font_size: self.cfg.font.size,
                        dead_keys: DeadKeyComposer::new(),
                        last: None,
                        last_cursor: (0, 0, CursorShape::Hidden),
                        last_title: String::new(),
                    },
                );
            }
            Ev::Gone(id) => {
                // Hand the session size back to another client still attached to it.
                if let Some(c) = self.clients.remove(&id).filter(|c| c.attached) {
                    let other = self.clients.values().find(|o| o.attached && o.session == c.session);
                    if let Some(size) = other.map(|o| (o.cols, o.rows)) {
                        for o in self.clients.values_mut() {
                            o.last = None;
                        }
                        self.set_session_size(c.session, size);
                    }
                }
            }
            Ev::Msg(id, m) => self.on_msg(id, m),
            Ev::PaneDirty(p) => self.mark_pane_dirty(p),
            Ev::PaneTitle(p, t) => {
                if let Some(pane) = self.panes.get_mut(&p) {
                    pane.title = t;
                }
                self.mark_all();
            }
            Ev::PaneExit(p) => self.remove_pane(p),
            Ev::PtyWrite(p, b) => {
                if let Some(pane) = self.panes.get(&p) {
                    pane.write(b);
                }
            }
            Ev::Clipboard(s) => clipboard_set(&s),
            Ev::ColorRequest(p, idx, f) => {
                if let Some(pane) = self.panes.get(&p) {
                    let rgb = {
                        let term = pane.term.lock();
                        term.colors()[idx].map(|c| Rgb(c.r, c.g, c.b))
                    }
                    .unwrap_or(match idx {
                        0..=255 => self.theme.palette[idx],
                        257 => self.theme.background,
                        258 => self.theme.cursor,
                        _ => self.theme.foreground,
                    });
                    let s = f(alacritty_terminal::vte::ansi::Rgb { r: rgb.0, g: rgb.1, b: rgb.2 });
                    pane.write(s.into_bytes());
                }
            }
            Ev::SizeRequest(p, f) => {
                if let Some(pane) = self.panes.get(&p) {
                    let s = f(WindowSize {
                        num_lines: pane.rows,
                        num_cols: pane.cols,
                        cell_width: 8,
                        cell_height: 16,
                    });
                    pane.write(s.into_bytes());
                }
            }
            Ev::Bell => {}
            Ev::Redraw => self.mark_all(),
            Ev::Tick => self.tick(),
            Ev::RunDone(cid, err) => {
                if let Some(e) = err {
                    self.message(cid, e);
                }
                self.mark_all();
            }
        }
    }

    fn tick(&mut self) {
        // Window names follow the foreground process; refresh (frames are diffed).
        self.mark_all();
        let ids: Vec<u64> = self.clients.values().filter(|c| c.attached).map(|c| c.id).collect();
        for cid in ids {
            if let Some(sid) = self.client_session(cid) {
                let title = self.title_for(sid);
                if let Some(c) = self.clients.get_mut(&cid) {
                    if c.last_title != title {
                        c.last_title = title.clone();
                        let _ = c.tx.try_send(ServerMsg::Title(title));
                    }
                }
            }
        }
        for c in self.clients.values_mut() {
            if let Some((_, t)) = &c.message {
                if t.elapsed() > Duration::from_secs(3) {
                    c.message = None;
                    c.dirty = true;
                }
            }
        }
        if self.cfg.persistence.enabled
            && self.last_save.elapsed() > Duration::from_secs(self.cfg.persistence.interval.max(5))
        {
            self.save();
            self.last_save = Instant::now();
        }
    }

    fn reply(&self, cid: u64, m: ServerMsg) {
        if let Some(c) = self.clients.get(&cid) {
            let _ = c.tx.try_send(m);
        }
    }

    fn on_msg(&mut self, cid: u64, m: ClientMsg) {
        match m {
            ClientMsg::Attach { cols, rows, session } => self.attach(cid, cols, rows, session),
            ClientMsg::Resize { cols, rows } => {
                if let Some(c) = self.clients.get_mut(&cid) {
                    c.cols = cols.max(10);
                    c.rows = rows.max(3);
                    c.last = None;
                    c.dirty = true;
                    let (sid, sz) = (c.session, (c.cols, c.rows));
                    self.set_session_size(sid, sz);
                }
            }
            ClientMsg::Key(k) => self.on_key(cid, k),
            ClientMsg::NewWindow { pane, cwd, name, command } => {
                let sid = pane
                    .and_then(|p| self.session_of_pane(p))
                    .or(self.recent_session.filter(|s| self.session(*s).is_some()))
                    .or_else(|| self.sessions.first().map(|s| s.id));
                if let Some(sid) = sid {
                    let cwd = cwd.map(|c| crate::config::expand_tilde(&c));
                    self.new_window(sid, cwd, name, command.as_deref());
                }
                self.reply(cid, ServerMsg::Ok);
            }
            ClientMsg::Focus { pane, dir } => {
                let Some(sid) = self.session_of_pane(pane) else {
                    return self.reply(cid, ServerMsg::Ok);
                };
                if let Some(d) = dir.filter(|d| ["left", "right", "up", "down", "last"].contains(&d.as_str())) {
                    let action = if d == "last" { "last-pane".to_string() } else { format!("focus-{d}") };
                    self.run_action_in(cid, sid, &action);
                    self.mark_session(sid);
                }
                let zoomed = self.session(sid).and_then(|s| s.windows.get(s.active)).is_some_and(|w| w.zoomed);
                match self.focused(sid) {
                    Some(p) => self.reply(cid, ServerMsg::Focused { pane: p, zoomed }),
                    None => self.reply(cid, ServerMsg::Ok),
                }
            }
            ClientMsg::Paste(s) => self.paste(cid, s),
            ClientMsg::Scroll { col, row, lines } => self.on_scroll(cid, col, row, lines),
            ClientMsg::NotifyOff { pane } => {
                if let Some(p) = self.panes.get_mut(&pane) {
                    p.agent = None;
                    p.agent_unseen = false;
                    p.agent_since = None;
                }
                self.mark_all();
                self.reply(cid, ServerMsg::Ok);
            }
            ClientMsg::WindowFocus(f) => {
                if let Some(c) = self.clients.get_mut(&cid) {
                    c.window_focused = f;
                    if !f {
                        c.dead_keys.clear();
                    }
                }
                if f && self.clients.get(&cid).is_some_and(|c| c.attached) {
                    self.touch(cid);
                }
            }
            ClientMsg::FontSize(size) => {
                if let Some(c) = self.clients.get_mut(&cid) {
                    c.font_size = size;
                    c.dirty = true;
                }
            }
            ClientMsg::OpenSettings => self.open_settings(cid),
            ClientMsg::Notify { pane, state } => {
                self.agent_notify(pane, state);
                self.reply(cid, ServerMsg::Ok);
            }
            ClientMsg::ListSessions => {
                let list = self
                    .sessions
                    .iter()
                    .map(|s| {
                        let attached = self.clients.values().filter(|c| c.attached && c.session == s.id).count();
                        let badge = match self.session_badge(s) {
                            Some(Badge::Ask) => format!(" {}", self.cfg.agents.icon_ask),
                            Some(Badge::Done) => format!(" {}", self.cfg.agents.icon_done),
                            Some(Badge::Busy) => format!(" {}", self.cfg.agents.icon_busy),
                            None => String::new(),
                        };
                        format!(
                            "{}: {} windows{}{}",
                            s.name,
                            s.windows.len(),
                            if attached > 0 { " (attached)" } else { "" },
                            badge
                        )
                    })
                    .collect();
                self.reply(cid, ServerMsg::Sessions(list));
            }
            ClientMsg::KillServer => {
                self.reply(cid, ServerMsg::Ok);
                for c in self.clients.values() {
                    if c.attached {
                        let _ = c.tx.try_send(ServerMsg::Detach);
                    }
                }
                self.quit = true;
            }
        }
    }

    // ---------------------------------------------------------------- sessions

    pub fn session(&self, sid: u64) -> Option<&Session> {
        self.sessions.iter().find(|s| s.id == sid)
    }

    pub fn session_mut(&mut self, sid: u64) -> Option<&mut Session> {
        self.sessions.iter_mut().find(|s| s.id == sid)
    }

    fn unique_session_name(&self) -> String {
        (0..).map(|i| i.to_string()).find(|n| !self.sessions.iter().any(|s| &s.name == n)).unwrap()
    }

    pub fn new_pane(&mut self, cols: u16, rows: u16, cwd: Option<PathBuf>) -> Option<u64> {
        self.new_pane_cmd(cols, rows, cwd, None)
    }

    pub fn new_pane_cmd(&mut self, cols: u16, rows: u16, cwd: Option<PathBuf>, cmd: Option<&str>) -> Option<u64> {
        let id = self.id();
        match Pane::spawn(id, cols, rows, cwd, cmd, &self.cfg, self.tx.clone()) {
            Ok(p) => {
                self.panes.insert(id, p);
                Some(id)
            }
            Err(e) => {
                log::error!("failed to spawn pane: {e}");
                None
            }
        }
    }

    pub fn create_session(&mut self, name: Option<String>, size: (u16, u16), cwd: Option<PathBuf>) -> Option<u64> {
        let name = name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| self.unique_session_name());
        let area = content_rect(size.0, size.1, self.status_top());
        let pid = self.new_pane(area.w, area.h, cwd)?;
        let (sid, wid) = (self.id(), self.id());
        self.sessions.push(Session {
            id: sid,
            name,
            windows: vec![Window { id: wid, name: None, root: Node::Leaf(pid), active: pid, last_pane: None, zoomed: false }],
            active: 0,
            last: 0,
            floating: None,
            float_visible: false,
            popup: None,
            size,
        });
        Some(sid)
    }

    pub fn status_top(&self) -> bool {
        self.cfg.status.position == "top"
    }

    fn attach(&mut self, cid: u64, cols: u16, rows: u16, name: Option<String>) {
        let size = (cols.max(10), rows.max(3));
        let sid = match name {
            Some(n) => match self.sessions.iter().find(|s| s.name == n) {
                Some(s) => Some(s.id),
                None => self.create_session(Some(n), size, None),
            },
            None => self
                .recent_session
                .filter(|id| self.session(*id).is_some())
                .or_else(|| self.sessions.first().map(|s| s.id))
                .or_else(|| self.create_session(None, size, None)),
        };
        let Some(sid) = sid else {
            self.reply(cid, ServerMsg::Detach);
            return;
        };
        if let Some(c) = self.clients.get_mut(&cid) {
            c.attached = true;
            c.session = sid;
            c.cols = size.0;
            c.rows = size.1;
            c.dirty = true;
            c.last = None;
        }
        self.set_session_size(sid, size);
        self.touch(cid);
    }

    fn set_session_size(&mut self, sid: u64, size: (u16, u16)) {
        if let Some(s) = self.session_mut(sid) {
            s.size = size;
        }
        self.relayout(sid);
    }

    /// Recompute pane rects for a session and resize PTYs to fit.
    pub fn relayout(&mut self, sid: u64) {
        let top = self.status_top();
        let (fw, fh) = (self.cfg.floating.width, self.cfg.floating.height);
        let Some(s) = self.sessions.iter().find(|s| s.id == sid) else { return };
        let area = content_rect(s.size.0, s.size.1, top);
        let mut sizes = vec![];
        for w in &s.windows {
            let (rects, _) = window_rects(w, area);
            for (pid, r) in rects {
                sizes.push((pid, r.w, r.h));
            }
            // Panes hidden by zoom keep their split size.
            if w.zoomed {
                let (mut r, mut d) = (vec![], vec![]);
                w.root.layout(area, &mut r, &mut d);
                for (pid, r) in r {
                    if pid != w.active {
                        sizes.push((pid, r.w, r.h));
                    }
                }
            }
        }
        if let Some(f) = s.floating {
            let fr = float_rect(area, fw, fh);
            sizes.push((f, fr.w.saturating_sub(2), fr.h.saturating_sub(2)));
        }
        if let Some(name) = &s.popup {
            if let (Some(p), Some(pc)) = (self.popups.get(name), self.cfg.popups.get(name)) {
                let fr = float_rect(area, pc.width, pc.height);
                sizes.push((*p, fr.w.saturating_sub(2), fr.h.saturating_sub(2)));
            }
        }
        for (pid, w, h) in sizes {
            if let Some(p) = self.panes.get_mut(&pid) {
                p.resize(w, h);
            }
        }
        self.mark_session(sid);
    }

    /// The pane receiving input for a session.
    pub fn focused(&self, sid: u64) -> Option<u64> {
        let s = self.session(sid)?;
        if let Some(p) = s.popup.as_ref().and_then(|n| self.popups.get(n)) {
            return Some(*p);
        }
        if s.float_visible {
            if let Some(f) = s.floating {
                return Some(f);
            }
        }
        s.windows.get(s.active).map(|w| w.active)
    }

    /// The session part of `touch`, for changes not made from an attached window.
    fn touch_session(&mut self, sid: u64) {
        self.recent_session = Some(sid);
        if let Some(p) = self.focused(sid).and_then(|p| self.panes.get_mut(&p)) {
            p.agent_unseen = false;
        }
    }

    fn client_session(&self, cid: u64) -> Option<u64> {
        self.clients.get(&cid).map(|c| c.session)
    }

    /// After focus changes: remember session, clear "unseen" agent markers, redraw.
    fn touch(&mut self, cid: u64) {
        let Some(sid) = self.client_session(cid) else { return };
        self.touch_session(sid);
        let title = self.title_for(sid);
        if let Some(c) = self.clients.get_mut(&cid) {
            c.dirty = true;
            if c.last_title != title {
                c.last_title = title.clone();
                let _ = c.tx.try_send(ServerMsg::Title(title));
            }
        }
        self.mark_all();
    }

    fn title_for(&self, sid: u64) -> String {
        let Some(s) = self.session(sid) else { return "thermic".into() };
        let w = s.windows.get(s.active).map(|w| self.window_name(w)).unwrap_or_default();
        self.cfg
            .window
            .title
            .replace("{session}", &s.name)
            .replace("{window}", &w)
            .replace("{index}", &(s.active + self.cfg.base_index).to_string())
    }

    pub fn window_name(&self, w: &Window) -> String {
        if let Some(n) = &w.name {
            return n.clone();
        }
        let pane = self.panes.get(&w.active);
        if self.cfg.status.window_name == "process" {
            if let Some(n) = pane.and_then(|p| p.fg_name()) {
                return n;
            }
        }
        let t = pane.map(|p| p.title.trim().to_string()).unwrap_or_default();
        if t.is_empty() {
            let sh = self.cfg.shell();
            return sh.rsplit('/').next().unwrap_or("sh").to_string();
        }
        t.chars().take(24).collect()
    }

    fn switch_session(&mut self, cid: u64, sid: u64) {
        let Some(c) = self.clients.get_mut(&cid) else { return };
        if c.session != sid {
            c.last_session = Some(c.session);
        }
        c.session = sid;
        c.last = None;
        let size = (c.cols, c.rows);
        self.set_session_size(sid, size);
        self.touch(cid);
    }

    fn message(&mut self, cid: u64, msg: impl Into<String>) {
        if let Some(c) = self.clients.get_mut(&cid) {
            c.message = Some((msg.into(), Instant::now()));
            c.dirty = true;
        }
    }

    fn mark_all(&mut self) {
        for c in self.clients.values_mut() {
            c.dirty = true;
        }
    }

    fn mark_session(&mut self, sid: u64) {
        for c in self.clients.values_mut() {
            if c.session == sid {
                c.dirty = true;
            }
        }
    }

    /// Redraw every session where `pid` is visible: in the active window, as the
    /// floating pane, or as the shown popup (popups are global, so possibly several).
    fn mark_pane_dirty(&mut self, pid: u64) {
        let sids: Vec<u64> = self
            .sessions
            .iter()
            .filter(|s| {
                s.floating == Some(pid)
                    || s.popup.as_ref().and_then(|n| self.popups.get(n)) == Some(&pid)
                    || s.windows.get(s.active).is_some_and(|w| w.root.contains(pid))
            })
            .map(|s| s.id)
            .collect();
        for sid in sids {
            self.mark_session(sid);
        }
    }

    pub fn remove_pane(&mut self, pid: u64) {
        let Some(pane) = self.panes.remove(&pid) else { return };
        pane.shutdown();
        let mut touched = vec![];
        let dead_popups: Vec<String> = self.popups.iter().filter(|(_, p)| **p == pid).map(|(n, _)| n.clone()).collect();
        self.popups.retain(|_, p| *p != pid);
        for s in self.sessions.iter_mut() {
            if s.popup.as_ref().is_some_and(|n| dead_popups.contains(n)) {
                s.popup = None;
                touched.push(s.id);
            }
            if s.floating == Some(pid) {
                s.floating = None;
                s.float_visible = false;
                touched.push(s.id);
            }
            let before = s.windows.len();
            s.windows.retain_mut(|w| {
                if !w.root.contains(pid) {
                    return true;
                }
                let root = std::mem::replace(&mut w.root, Node::Leaf(0));
                match root.remove(pid) {
                    Some(n) => {
                        w.root = n;
                        w.zoomed = false;
                        if w.active == pid {
                            let panes = w.root.panes();
                            w.active = w.last_pane.filter(|p| panes.contains(p)).unwrap_or(panes[0]);
                        }
                        true
                    }
                    None => false,
                }
            });
            if s.windows.len() != before || touched.last() != Some(&s.id) {
                touched.push(s.id);
            }
            if s.active >= s.windows.len() {
                s.active = s.windows.len().saturating_sub(1);
            }
            s.last = s.last.min(s.windows.len().saturating_sub(1));
        }
        self.cleanup_sessions();
        for sid in touched {
            self.relayout(sid);
        }
        self.mark_all();
    }

    /// Drop sessions without windows; move their clients elsewhere.
    fn cleanup_sessions(&mut self) {
        let dead: Vec<u64> = self.sessions.iter().filter(|s| s.windows.is_empty()).map(|s| s.id).collect();
        for sid in &dead {
            if let Some(s) = self.session(*sid) {
                if let Some(f) = s.floating {
                    if let Some(p) = self.panes.remove(&f) {
                        p.shutdown();
                    }
                }
            }
        }
        self.sessions.retain(|s| !s.windows.is_empty());
        if dead.is_empty() {
            return;
        }
        let cids: Vec<u64> = self.clients.values().filter(|c| dead.contains(&c.session)).map(|c| c.id).collect();
        for cid in cids {
            let next = self
                .clients
                .get(&cid)
                .and_then(|c| c.last_session)
                .filter(|s| self.session(*s).is_some())
                .or_else(|| self.sessions.first().map(|s| s.id));
            match next {
                Some(sid) => self.switch_session(cid, sid),
                None => self.reply(cid, ServerMsg::Detach),
            }
        }
        if self.sessions.is_empty() {
            log::info!("no sessions left, exiting");
            self.quit = true;
        }
    }

    // ---------------------------------------------------------------- agents

    pub fn pane_badge(&self, p: &Pane) -> Option<Badge> {
        match p.agent? {
            AgentState::Ask => Some(Badge::Ask),
            AgentState::Idle if p.agent_unseen => Some(Badge::Done),
            AgentState::Busy => Some(Badge::Busy),
            AgentState::Idle => None,
        }
    }

    pub fn window_badge(&self, w: &Window) -> Option<Badge> {
        w.root.panes().iter().filter_map(|p| self.panes.get(p)).filter_map(|p| self.pane_badge(p)).max()
    }

    pub fn session_badge(&self, s: &Session) -> Option<Badge> {
        let f = s.floating.and_then(|f| self.panes.get(&f)).and_then(|p| self.pane_badge(p));
        s.windows.iter().filter_map(|w| self.window_badge(w)).chain(f).max()
    }

    pub fn badge_style(&self, b: Badge) -> (String, Rgb) {
        let a = &self.cfg.agents;
        match b {
            Badge::Ask => (a.icon_ask.clone(), self.theme.ui_ask()),
            Badge::Done => (a.icon_done.clone(), self.theme.ui_done()),
            Badge::Busy => (a.icon_busy.clone(), self.theme.ui_busy()),
        }
    }

    fn is_focused_anywhere(&self, pid: u64) -> bool {
        self.clients.values().any(|c| c.attached && c.window_focused && self.focused(c.session) == Some(pid))
    }

    fn agent_notify(&mut self, pid: u64, state: AgentState) {
        let watched = self.is_focused_anywhere(pid);
        let Some(p) = self.panes.get_mut(&pid) else { return };
        let prev = p.agent;
        p.agent = Some(state);
        p.agent_since = Some(Instant::now());
        let a = &self.cfg.agents;
        match state {
            AgentState::Ask => {
                p.agent_unseen = !watched;
                if prev != Some(AgentState::Ask) && a.sounds {
                    spawn_sound(&a.sound_ask);
                }
            }
            AgentState::Idle => {
                p.agent_unseen = !watched;
                if prev != Some(AgentState::Idle) && a.sounds {
                    spawn_sound(&a.sound_done);
                }
            }
            AgentState::Busy => p.agent_unseen = false,
        }
        self.mark_all();
    }

    // ---------------------------------------------------------------- input

    fn paste(&mut self, cid: u64, s: String) {
        let Some(sid) = self.client_session(cid) else { return };
        let Some(p) = self.focused(sid).and_then(|p| self.panes.get(&p)) else { return };
        let s = s.replace("\r\n", "\r").replace('\n', "\r");
        if p.mode().contains(TermMode::BRACKETED_PASTE) {
            p.write(format!("\x1b[200~{}\x1b[201~", s.replace('\x1b', "")).into_bytes());
        } else {
            p.write(s.into_bytes());
        }
    }

    fn on_key(&mut self, cid: u64, key: Key) {
        let key = keys::normalize(key);
        let (mode, prompt, overlay_filtering, overlay_open, sid) = match self.clients.get_mut(&cid) {
            Some(c) if c.attached => {
                c.dirty = true;
                (
                    c.mode,
                    c.prompt.is_some(),
                    c.overlay.as_ref().is_some_and(|o| o.filtering)
                        || c.settings.as_ref().is_some_and(|s| s.editing.is_some() || s.picker.is_some()),
                    c.overlay.is_some() || c.settings.is_some(),
                    c.session,
                )
            }
            _ => return,
        };

        let bypass = if prompt || overlay_filtering {
            false
        } else if overlay_open || mode == Mode::Prefix {
            true
        } else {
            let focused = self.focused(sid);
            let copy = focused.is_some_and(|pid| self.panes.get(&pid).is_some_and(|p| p.in_copy_mode()));
            let repeat_hit = matches!(mode, Mode::Repeat(until) if Instant::now() < until && self.binds.repeat.contains(&key))
                && self.binds.prefixed.contains_key(&key);
            let pending = self.clients.get(&cid).is_some_and(|c| c.dead_keys.is_pending());
            let bound = !pending
                && (key == self.binds.prefix
                    || self.binds.global.get(&key).is_some_and(|a| !(copy && a.starts_with("send-keys:"))));
            copy || repeat_hit || bound
        };

        if bypass {
            if let Some(c) = self.clients.get_mut(&cid) {
                c.dead_keys.clear();
            }
            return self.dispatch_key(cid, key);
        }

        let Some(keys) = self.clients.get_mut(&cid).and_then(|c| c.dead_keys.step(key)) else {
            return;
        };
        for k in keys {
            self.dispatch_key(cid, k);
        }
    }

    fn dispatch_key(&mut self, cid: u64, key: Key) {
        let Some(c) = self.clients.get_mut(&cid) else { return };
        if !c.attached {
            return;
        }
        c.dirty = true;
        if c.prompt.is_some() {
            return self.prompt_key(cid, key);
        }
        if c.overlay.is_some() {
            return self.overlay_key(cid, key);
        }
        if c.settings.is_some() {
            return self.settings_key(cid, key);
        }
        self.last_key = Some(key);
        if let Mode::Repeat(until) = c.mode {
            c.mode = Mode::Normal;
            if Instant::now() < until && self.binds.repeat.contains(&key) {
                if let Some(a) = self.binds.prefixed.get(&key).cloned() {
                    self.run_action(cid, &a);
                    self.arm_repeat(cid);
                    return;
                }
            }
        }
        let Some(c) = self.clients.get_mut(&cid) else { return };
        if c.mode == Mode::Prefix {
            c.mode = Mode::Normal;
            if let Some(a) = self.binds.prefixed.get(&key).cloned() {
                self.run_action(cid, &a);
                if self.binds.repeat.contains(&key) {
                    self.arm_repeat(cid);
                }
            }
            return;
        }
        if key == self.binds.prefix {
            c.mode = Mode::Prefix;
            return;
        }
        let sid = c.session;
        let focused = self.focused(sid);
        let copy = focused.is_some_and(|pid| self.panes.get(&pid).is_some_and(|p| p.in_copy_mode()));
        if let Some(a) = self.binds.global.get(&key).cloned() {
            // Typing shortcuts (send-keys) don't reach the shell from copy mode.
            if !(copy && a.starts_with("send-keys:")) {
                return self.run_action(cid, &a);
            }
        }
        // Unbound Cmd combinations do nothing.
        if key.mods.sup {
            return;
        }
        let Some(pid) = focused else { return };
        if copy {
            return self.copy_key(cid, pid, key);
        }
        let Some(p) = self.panes.get_mut(&pid) else { return };
        if p.agent == Some(AgentState::Ask) && key.code == KeyCode::Named(Named::Enter) {
            p.agent = Some(AgentState::Busy);
            p.agent_unseen = false;
            self.mark_all();
        }
        let p = &self.panes[&pid];
        let mode = {
            let mut term = p.term.lock();
            if term.grid().display_offset() != 0 {
                term.scroll_display(Scroll::Bottom);
            }
            *term.mode()
        };
        p.write(keys::encode(key, mode.contains(TermMode::APP_CURSOR)));
    }

    /// Pane under a grid cell for this client, with its rect (popups/floating first).
    fn pane_at(&self, cid: u64, col: u16, row: u16) -> Option<(u64, Rect)> {
        let c = self.clients.get(&cid)?;
        let s = self.session(c.session)?;
        let area = content_rect(c.cols, c.rows, self.status_top());
        let inside = |r: Rect| col >= r.x && col < r.right() && row >= r.y && row < r.bottom();
        let float = s
            .popup
            .as_ref()
            .and_then(|n| Some((*self.popups.get(n)?, self.cfg.popups.get(n)?)))
            .map(|(p, pc)| (p, float_rect(area, pc.width, pc.height)))
            .or_else(|| {
                s.floating.filter(|_| s.float_visible).map(|f| (f, float_rect(area, self.cfg.floating.width, self.cfg.floating.height)))
            });
        if let Some((p, fr)) = float {
            // While a popup is open it owns the wheel (like a modal).
            let inner = Rect::new(fr.x + 1, fr.y + 1, fr.w.saturating_sub(2), fr.h.saturating_sub(2));
            return Some((p, inner));
        }
        let w = s.windows.get(s.active)?;
        let (rects, _) = window_rects(w, area);
        rects.into_iter().find(|(_, r)| inside(*r))
    }

    /// Mouse wheel / trackpad: history scroll, or wheel events / arrows for full-screen apps.
    fn on_scroll(&mut self, cid: u64, col: u16, row: u16, lines: i32) {
        if lines == 0 || self.clients.get(&cid).is_none_or(|c| c.overlay.is_some() || c.settings.is_some() || c.prompt.is_some()) {
            return;
        }
        let Some((pid, r)) = self.pane_at(cid, col, row) else { return };
        let Some(p) = self.panes.get(&pid) else { return };
        let arc = p.term.clone();
        let mut term = arc.lock();
        let mode = *term.mode();
        let (x, y) = (col.saturating_sub(r.x) + 1, row.saturating_sub(r.y) + 1);
        let to_app = app_scroll_bytes(mode, x, y, lines);
        if to_app.is_none() {
            if mode.contains(TermMode::VI) {
                copy::vi_scroll(&mut term, lines);
            } else {
                term.scroll_display(Scroll::Delta(lines));
            }
        }
        drop(term);
        if let Some(bytes) = to_app {
            p.write(bytes);
        }
        self.mark_pane_dirty(pid);
    }

    fn arm_repeat(&mut self, cid: u64) {
        let t = self.binds.repeat_time;
        if let Some(c) = self.clients.get_mut(&cid) {
            if c.prompt.is_none() && c.overlay.is_none() {
                c.mode = Mode::Repeat(Instant::now() + t);
            }
        }
    }

    fn open_prompt(&mut self, cid: u64, kind: PromptKind, label: impl Into<String>, buf: String) {
        if let Some(c) = self.clients.get_mut(&cid) {
            c.prompt = Some(Prompt { kind, label: label.into(), buf });
        }
    }

    fn session_of_pane(&self, pid: u64) -> Option<u64> {
        self.sessions
            .iter()
            .find(|s| s.floating == Some(pid) || s.windows.iter().any(|w| w.root.contains(pid)))
            .map(|s| s.id)
    }

    /// Create a window after the active one and select it.
    pub fn new_window(&mut self, sid: u64, cwd: Option<PathBuf>, name: Option<String>, cmd: Option<&str>) {
        let Some(size) = self.session(sid).map(|s| s.size) else { return };
        let area = content_rect(size.0, size.1, self.status_top());
        let Some(pid) = self.new_pane_cmd(area.w, area.h, cwd, cmd) else { return };
        let wid = self.id();
        if let Some(s) = self.session_mut(sid) {
            let at = (s.active + 1).min(s.windows.len());
            s.windows.insert(
                at,
                Window {
                    id: wid,
                    name: name.filter(|n| !n.trim().is_empty()),
                    root: Node::Leaf(pid),
                    active: pid,
                    last_pane: None,
                    zoomed: false,
                },
            );
            s.last = s.active;
            s.active = at;
            s.float_visible = false;
            s.popup = None;
        }
        self.relayout(sid);
    }

    /// Run a shell command in the background (for `run:` / `command:`).
    fn run_shell(&mut self, cid: u64, template: &str, answers: &[String]) {
        let Some(sid) = self.client_session(cid) else { return };
        let focused = self.focused(sid);
        let cwd = focused.and_then(|p| self.panes.get(&p)).and_then(|p| p.cwd()).or_else(dirs::home_dir);
        let q = |v: &str| format!("'{}'", v.replace('\'', "'\\''"));
        let mut cmd = template.to_string();
        for (i, a) in answers.iter().enumerate() {
            cmd = cmd.replace(&format!("{{{}}}", i + 1), &q(a));
        }
        let session = self.session(sid).map(|s| s.name.clone()).unwrap_or_default();
        let window = self.session(sid).and_then(|s| s.windows.get(s.active)).map(|w| self.window_name(w)).unwrap_or_default();
        cmd = cmd
            .replace("{pane_cwd}", &q(&cwd.as_ref().map(|c| c.display().to_string()).unwrap_or_default()))
            .replace("{session}", &q(&session))
            .replace("{window}", &q(&window));
        let tx = self.tx.clone();
        let exe = std::env::current_exe().map(|e| e.display().to_string()).unwrap_or_default();
        let sock = protocol::socket_path().display().to_string();
        std::thread::spawn(move || {
            let mut c = std::process::Command::new("sh");
            c.arg("-c").arg(&cmd).stdin(std::process::Stdio::null());
            if let Some(d) = cwd {
                c.current_dir(d);
            }
            c.env("THERMIC_BIN", exe).env("THERMIC_SOCKET", sock);
            if let Some(p) = focused {
                c.env("THERMIC_PANE", p.to_string());
            }
            let err = match c.output() {
                Ok(o) if o.status.success() => None,
                Ok(o) => {
                    let e = String::from_utf8_lossy(&o.stderr);
                    Some(e.lines().find(|l| !l.trim().is_empty()).unwrap_or("command failed").trim().to_string())
                }
                Err(e) => Some(format!("run failed: {e}")),
            };
            let _ = tx.send(Ev::RunDone(cid, err));
        });
    }

    fn toggle_popup(&mut self, cid: u64, sid: u64, name: &str) {
        let Some(pc) = self.cfg.popups.get(name).cloned() else {
            return self.message(cid, format!("no [popups.{name}] in config"));
        };
        if self.session(sid).is_some_and(|s| s.popup.as_deref() == Some(name)) {
            if let Some(s) = self.session_mut(sid) {
                s.popup = None;
            }
            return self.relayout(sid);
        }
        if !self.popups.get(name).is_some_and(|p| self.panes.contains_key(p)) {
            let cwd = if pc.cwd == "pane" {
                self.focused(sid).and_then(|p| self.panes.get(&p)).and_then(|p| p.cwd())
            } else {
                Some(crate::config::expand_tilde(&pc.cwd))
            };
            let cmd = (!pc.command.trim().is_empty()).then_some(pc.command.as_str());
            match self.new_pane_cmd(40, 10, cwd, cmd) {
                Some(p) => {
                    self.popups.insert(name.to_string(), p);
                }
                None => return self.message(cid, format!("popup '{name}' failed to start")),
            }
        }
        if let Some(s) = self.session_mut(sid) {
            s.popup = Some(name.to_string());
            s.float_visible = false;
        }
        self.relayout(sid);
    }

    fn prompt_key(&mut self, cid: u64, key: Key) {
        let Some(c) = self.clients.get_mut(&cid) else { return };
        let Some(p) = c.prompt.as_mut() else { return };
        let ctrl = key.mods.ctrl;
        match key.code {
            KeyCode::Named(Named::Escape) => c.prompt = None,
            KeyCode::Char('c') | KeyCode::Char('g') if ctrl => c.prompt = None,
            KeyCode::Char('u') if ctrl => p.buf.clear(),
            KeyCode::Char('w') if ctrl => {
                let t = p.buf.trim_end().rfind(' ').map(|i| i + 1).unwrap_or(0);
                p.buf.truncate(t);
            }
            KeyCode::Named(Named::Backspace) => {
                p.buf.pop();
            }
            KeyCode::Char(ch) if !ctrl && !key.mods.alt => p.buf.push(ch),
            KeyCode::Named(Named::Enter) => {
                let p = c.prompt.take().unwrap();
                self.apply_prompt(cid, p);
            }
            _ => {}
        }
    }

    fn apply_prompt(&mut self, cid: u64, p: Prompt) {
        let Some(sid) = self.client_session(cid) else { return };
        let buf = p.buf.trim().to_string();
        match p.kind {
            PromptKind::Command { name, mut answers } => {
                let Some(cc) = self.cfg.commands.get(&name).cloned() else { return };
                answers.push(p.buf.clone());
                if let Some(label) = cc.prompts.get(answers.len()) {
                    return self.open_prompt(cid, PromptKind::Command { name, answers }, label.clone(), String::new());
                }
                self.run_shell(cid, &cc.run, &answers);
            }
            PromptKind::RenameWindow => {
                if let Some(s) = self.session_mut(sid) {
                    if let Some(w) = s.windows.get_mut(s.active) {
                        w.name = (!buf.is_empty()).then_some(buf);
                    }
                }
                self.touch(cid);
            }
            PromptKind::RenameSession => {
                if buf.is_empty() {
                    return;
                }
                if self.sessions.iter().any(|s| s.name == buf && s.id != sid) {
                    return self.message(cid, format!("session '{buf}' already exists"));
                }
                if let Some(s) = self.session_mut(sid) {
                    s.name = buf;
                }
                self.touch(cid);
            }
            PromptKind::NewSession => {
                if let Some(s) = self.sessions.iter().find(|s| s.name == buf) {
                    let id = s.id;
                    return self.switch_session(cid, id);
                }
                let size = self.clients.get(&cid).map(|c| (c.cols, c.rows)).unwrap_or((80, 24));
                let cwd = self.focused(sid).and_then(|p| self.panes.get(&p)).and_then(|p| p.cwd());
                if let Some(new) = self.create_session(Some(buf), size, cwd) {
                    self.switch_session(cid, new);
                }
            }
            PromptKind::SearchForward | PromptKind::SearchBackward => {
                let fwd = matches!(p.kind, PromptKind::SearchForward);
                self.copy_search_start(cid, &buf, fwd);
            }
        }
    }

    // ---------------------------------------------------------------- actions

    fn run_action(&mut self, cid: u64, action: &str) {
        let Some(sid) = self.client_session(cid) else { return };
        self.run_action_in(cid, sid, action)
    }

    fn run_action_in(&mut self, cid: u64, sid: u64, action: &str) {
        let size = self.session(sid).map(|s| s.size).unwrap_or((80, 24));
        let float_focused = self.session(sid).is_some_and(|s| s.float_visible && s.floating.is_some());
        let focused_cwd = || self.focused(sid).and_then(|p| self.panes.get(&p)).and_then(|p| p.cwd());
        match action {
            "new-window" => {
                let cwd = focused_cwd();
                self.new_window(sid, cwd, None, None);
            }
            "next-window" | "prev-window" | "last-window" => {
                if let Some(s) = self.session_mut(sid) {
                    let n = s.windows.len();
                    let next = match action {
                        "next-window" => (s.active + 1) % n,
                        "prev-window" => (s.active + n - 1) % n,
                        _ => s.last.min(n - 1),
                    };
                    s.last = s.active;
                    s.active = next;
                }
            }
            a if a.starts_with("popup:") => {
                let name = a["popup:".len()..].to_string();
                self.toggle_popup(cid, sid, &name);
            }
            a if a.starts_with("command:") => {
                let name = &a["command:".len()..];
                let Some(cc) = self.cfg.commands.get(name).cloned() else {
                    return self.message(cid, format!("no [commands.{name}] in config"));
                };
                match cc.prompts.first() {
                    Some(label) => self.open_prompt(
                        cid,
                        PromptKind::Command { name: name.to_string(), answers: vec![] },
                        label.clone(),
                        String::new(),
                    ),
                    None => self.run_shell(cid, &cc.run, &[]),
                }
            }
            a if a.starts_with("run:") => {
                let cmd = a["run:".len()..].to_string();
                self.run_shell(cid, &cmd, &[]);
            }
            a if a.starts_with("send-keys:") => {
                if let Some(p) = self.focused(sid).and_then(|p| self.panes.get(&p)) {
                    p.write(keys::unescape(&a["send-keys:".len()..]));
                }
            }
            a if a.starts_with("navigate-") => {
                let vim = self.focused(sid).and_then(|p| self.panes.get(&p)).and_then(|p| p.fg_name()).is_some_and(|n| pane::is_vim_like(&n));
                if vim {
                    if let (Some(p), Some(k)) = (self.focused(sid).and_then(|p| self.panes.get(&p)), self.last_key) {
                        p.write(keys::encode(k, p.mode().contains(TermMode::APP_CURSOR)));
                    }
                    return;
                }
                let to = match &a["navigate-".len()..] {
                    "last" => "last-pane".to_string(),
                    dir => format!("focus-{dir}"),
                };
                return self.run_action(cid, &to);
            }
            a if a.starts_with("move-pane-") => {
                let to = match &a["move-pane-".len()..] {
                    "left" => Towards::Left,
                    "right" => Towards::Right,
                    "up" => Towards::Up,
                    _ => Towards::Down,
                };
                if let Some(s) = self.session_mut(sid) {
                    if let Some(w) = s.windows.get_mut(s.active) {
                        let root = std::mem::replace(&mut w.root, Node::Leaf(0));
                        w.root = layout::move_to_edge(root, w.active, to);
                        w.zoomed = false;
                    }
                }
                self.relayout(sid);
            }
            a if a.starts_with("select-window-") => {
                let n: usize = a["select-window-".len()..].parse().unwrap_or(1);
                let base = self.cfg.base_index;
                let idx = if n < base { 9 + n } else { n - base };
                if let Some(s) = self.session_mut(sid) {
                    if idx < s.windows.len() && idx != s.active {
                        s.last = s.active;
                        s.active = idx;
                    }
                }
            }
            "rename-window" => {
                let cur = self.session(sid).and_then(|s| s.windows.get(s.active)).and_then(|w| w.name.clone());
                self.open_prompt(cid, PromptKind::RenameWindow, "rename window", cur.unwrap_or_default());
            }
            "rename-session" => {
                let cur = self.session(sid).map(|s| s.name.clone()).unwrap_or_default();
                self.open_prompt(cid, PromptKind::RenameSession, "rename session", cur);
            }
            "new-session" => self.open_prompt(cid, PromptKind::NewSession, "new session", String::new()),
            "kill-window" => {
                let panes = self.session(sid).and_then(|s| s.windows.get(s.active)).map(|w| w.root.panes());
                for p in panes.unwrap_or_default() {
                    self.remove_pane(p);
                }
            }
            "kill-pane" => {
                if let Some(p) = self.focused(sid) {
                    self.remove_pane(p);
                }
            }
            "kill-session" => {
                let panes: Vec<u64> = self
                    .session(sid)
                    .map(|s| s.windows.iter().flat_map(|w| w.root.panes()).collect())
                    .unwrap_or_default();
                for p in panes {
                    self.remove_pane(p);
                }
            }
            "split-right" | "split-down" => {
                if float_focused {
                    return self.message(cid, "can't split the floating pane");
                }
                let dir = if action == "split-right" { Dir::Horizontal } else { Dir::Vertical };
                let cwd = focused_cwd();
                if let Some(new) = self.new_pane(size.0 / 2, size.1 / 2, cwd) {
                    if let Some(s) = self.session_mut(sid) {
                        if let Some(w) = s.windows.get_mut(s.active) {
                            w.zoomed = false;
                            w.root.split(w.active, new, dir);
                            w.last_pane = Some(w.active);
                            w.active = new;
                        }
                    }
                    self.relayout(sid);
                }
            }
            "focus-left" | "focus-right" | "focus-up" | "focus-down" => {
                let to = match action {
                    "focus-left" => Towards::Left,
                    "focus-right" => Towards::Right,
                    "focus-up" => Towards::Up,
                    _ => Towards::Down,
                };
                let area = content_rect(size.0, size.1, self.status_top());
                if let Some(s) = self.session_mut(sid) {
                    s.float_visible = false;
                    if let Some(w) = s.windows.get_mut(s.active) {
                        let (mut r, mut d) = (vec![], vec![]);
                        w.root.layout(area, &mut r, &mut d);
                        if let Some(n) = layout::neighbour(&r, w.active, to) {
                            w.zoomed = false;
                            w.last_pane = Some(w.active);
                            w.active = n;
                        }
                    }
                }
                self.relayout(sid);
            }
            "focus-next" | "last-pane" => {
                if let Some(s) = self.session_mut(sid) {
                    s.float_visible = false;
                    if let Some(w) = s.windows.get_mut(s.active) {
                        let panes = w.root.panes();
                        let next = if action == "last-pane" {
                            w.last_pane.filter(|p| panes.contains(p))
                        } else {
                            let i = panes.iter().position(|p| *p == w.active).unwrap_or(0);
                            Some(panes[(i + 1) % panes.len()])
                        };
                        if let Some(n) = next {
                            w.last_pane = Some(w.active);
                            w.active = n;
                        }
                    }
                }
            }
            "zoom" => {
                if let Some(s) = self.session_mut(sid) {
                    if let Some(w) = s.windows.get_mut(s.active) {
                        w.zoomed = !w.zoomed && w.root.panes().len() > 1;
                    }
                }
                self.relayout(sid);
            }
            "equalize" => {
                if let Some(s) = self.session_mut(sid) {
                    if let Some(w) = s.windows.get_mut(s.active) {
                        w.root.equalize();
                    }
                }
                self.relayout(sid);
            }
            "resize-left" | "resize-right" | "resize-up" | "resize-down" => {
                let (dir, delta) = match action {
                    "resize-left" => (Dir::Horizontal, -0.05),
                    "resize-right" => (Dir::Horizontal, 0.05),
                    "resize-up" => (Dir::Vertical, -0.05),
                    _ => (Dir::Vertical, 0.05),
                };
                if let Some(s) = self.session_mut(sid) {
                    if let Some(w) = s.windows.get_mut(s.active) {
                        let a = w.active;
                        w.root.resize(a, dir, delta);
                    }
                }
                self.relayout(sid);
            }
            "next-session" | "prev-session" | "last-session" => {
                let n = self.sessions.len();
                let Some(i) = self.sessions.iter().position(|s| s.id == sid) else { return };
                let target = match action {
                    "next-session" => Some(self.sessions[(i + 1) % n].id),
                    "prev-session" => Some(self.sessions[(i + n - 1) % n].id),
                    _ => self.clients.get(&cid).and_then(|c| c.last_session).filter(|s| self.session(*s).is_some()),
                };
                if let Some(t) = target {
                    self.switch_session(cid, t);
                }
            }
            "choose-session" => self.open_overlay(cid, OverlayKind::Sessions),
            "choose-tree" => self.open_overlay(cid, OverlayKind::Tree),
            "agents" => self.open_overlay(cid, OverlayKind::Agents),
            "notifications" => self.open_overlay(cid, OverlayKind::Notifications),
            "help" | "list-keys" => self.open_overlay(cid, OverlayKind::Help),
            "toggle-floating" => {
                let has = self.session(sid).and_then(|s| s.floating);
                match has {
                    Some(_) => {
                        if let Some(s) = self.session_mut(sid) {
                            s.float_visible = !s.float_visible;
                            s.popup = None;
                        }
                    }
                    None => {
                        let cwd = focused_cwd();
                        if let Some(pid) = self.new_pane(40, 10, cwd) {
                            if let Some(s) = self.session_mut(sid) {
                                s.floating = Some(pid);
                                s.float_visible = true;
                                s.popup = None;
                            }
                        }
                    }
                }
                self.relayout(sid);
            }
            "copy-mode" => {
                if let Some(p) = self.focused(sid).and_then(|p| self.panes.get(&p)) {
                    let mut term = p.term.lock();
                    if !term.mode().contains(TermMode::VI) {
                        term.toggle_vi_mode();
                    }
                }
            }
            "paste" => {
                let s = clipboard_get();
                self.paste(cid, s);
            }
            "detach" => self.reply(cid, ServerMsg::Detach),
            "reload-config" => self.reload_config(cid, true),
            "settings" => self.open_settings(cid),
            "send-prefix" => {
                if let Some(p) = self.focused(sid).and_then(|p| self.panes.get(&p)) {
                    p.write(keys::encode(self.binds.prefix, false));
                }
            }
            other => return self.message(cid, format!("unknown action: {other}")),
        }
        if self.clients.get(&cid).is_some_and(|c| c.attached && c.session == sid) {
            self.touch(cid);
        } else {
            self.touch_session(sid);
            self.mark_all();
        }
    }

    pub(super) fn reload_config(&mut self, cid: u64, show_message: bool) {
        match Config::try_load() {
            Ok(c) => self.cfg = c,
            Err(e) => return self.message(cid, e),
        }
        self.theme = Theme::load(&self.cfg.theme).with_ui(&self.cfg.colors);
        self.binds = Bindings::from_config(&self.cfg.keys);
        self.start_plugins();
        let ids: Vec<u64> = self.sessions.iter().map(|s| s.id).collect();
        for id in ids {
            self.relayout(id);
        }
        for c in self.clients.values_mut() {
            c.last = None;
        }
        // Windows re-read their own settings (opacity, blur, font, padding...).
        for c in self.clients.values() {
            if c.attached {
                let _ = c.tx.try_send(ServerMsg::Reload);
            }
        }
        if show_message {
            self.message(cid, format!("reloaded {}", config_dir().join("config.toml").display()));
        }
    }

    // ---------------------------------------------------------------- plugins

    fn start_plugins(&mut self) {
        let generation = self.plugin_gen.fetch_add(1, Ordering::SeqCst) + 1;
        {
            let mut o = self.plugins.lock().unwrap();
            o.0 = vec![String::new(); self.cfg.status.left.len()];
            o.1 = vec![String::new(); self.cfg.status.right.len()];
        }
        let lists = [(0usize, self.cfg.status.left.clone()), (1usize, self.cfg.status.right.clone())];
        for (side, list) in lists {
            for (i, p) in list.into_iter().enumerate() {
                let (out, gens, tx) = (self.plugins.clone(), self.plugin_gen.clone(), self.tx.clone());
                std::thread::spawn(move || loop {
                    if gens.load(Ordering::SeqCst) != generation {
                        break;
                    }
                    let text = std::process::Command::new("sh")
                        .arg("-c")
                        .arg(&p.command)
                        .stdin(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .output()
                        .map(|o| String::from_utf8_lossy(&o.stdout).lines().next().unwrap_or("").trim().to_string())
                        .unwrap_or_default();
                    let text = match &p.format {
                        Some(f) if !text.is_empty() => f.replace("{}", &text),
                        _ => text,
                    };
                    {
                        let mut o = out.lock().unwrap();
                        if gens.load(Ordering::SeqCst) != generation {
                            break;
                        }
                        let slot = if side == 0 { &mut o.0 } else { &mut o.1 };
                        if slot.get(i) != Some(&text) {
                            if let Some(s) = slot.get_mut(i) {
                                *s = text;
                            }
                            let _ = tx.send(Ev::Redraw);
                        }
                    }
                    std::thread::sleep(Duration::from_secs(p.interval.max(1)));
                });
            }
        }
    }

    // ---------------------------------------------------------------- render

    fn render_all(&mut self) {
        self.last_render = Instant::now();
        let ids: Vec<u64> = self.clients.values().filter(|c| c.attached && c.dirty).map(|c| c.id).collect();
        for cid in ids {
            self.render_client(cid);
        }
    }

    fn render_client(&mut self, cid: u64) {
        let Some((cv, cursor)) = self.compose(cid) else { return };
        let bg = self.theme.background;
        let cc = self.theme.cursor;
        let Some(c) = self.clients.get_mut(&cid) else { return };
        let cols = cv.cols as usize;
        let full = c.last.as_ref().is_none_or(|l| l.len() != cv.cells.len());
        let mut rows_data = vec![];
        for y in 0..cv.rows as usize {
            let row = &cv.cells[y * cols..(y + 1) * cols];
            if full || c.last.as_ref().is_some_and(|l| &l[y * cols..(y + 1) * cols] != row) {
                rows_data.push((y as u16, row.to_vec()));
            }
        }
        if rows_data.is_empty() && cursor == c.last_cursor {
            c.dirty = false;
            return;
        }
        let frame = Frame {
            cols: cv.cols,
            rows: cv.rows,
            rows_data,
            full,
            cursor: (cursor.0, cursor.1),
            cursor_shape: cursor.2,
            cursor_color: cc,
            background: bg,
        };
        match c.tx.try_send(ServerMsg::Frame(frame)) {
            Ok(()) => {
                c.last = Some(cv.cells);
                c.last_cursor = cursor;
                c.dirty = false;
            }
            Err(TrySendError::Full(_)) => {} // client is slow; retry next frame
            Err(TrySendError::Disconnected(_)) => c.dirty = false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_server(cfg: Config) -> (Server, u64) {
        let (tx, _rx) = unbounded::<Ev>();
        let (wtx, _wrx) = crossbeam_channel::bounded::<ServerMsg>(16);
        let mut srv = Server {
            theme: Theme::load(&cfg.theme).with_ui(&cfg.colors),
            binds: Bindings::from_config(&cfg.keys),
            cfg,
            sessions: vec![],
            panes: HashMap::new(),
            clients: HashMap::new(),
            next_id: 1,
            tx,
            plugins: Arc::new(Mutex::new((vec![], vec![]))),
            plugin_gen: Arc::new(AtomicU64::new(0)),
            last_save: Instant::now(),
            last_render: Instant::now(),
            recent_session: None,
            quit: false,
            popups: HashMap::new(),
            last_key: None,
        };
        let cid = 1;
        srv.handle(Ev::Conn(cid, wtx));
        if let Some(c) = srv.clients.get_mut(&cid) {
            c.attached = true;
        }
        (srv, cid)
    }

    #[test]
    fn prompt_and_overlay_compose_dead_keys() {
        let (mut srv, cid) = test_server(Config::default());
        srv.open_prompt(cid, PromptKind::RenameWindow, "rename", String::new());
        srv.on_key(cid, keys::parse_key("M-e").unwrap());
        srv.on_key(cid, keys::parse_key("a").unwrap());
        srv.on_key(cid, keys::parse_key("M-n").unwrap());
        srv.on_key(cid, keys::parse_key("n").unwrap());
        assert_eq!(srv.clients[&cid].prompt.as_ref().unwrap().buf, "áñ");

        srv.clients.get_mut(&cid).unwrap().prompt = None;
        srv.open_overlay(cid, OverlayKind::Help);
        srv.on_key(cid, keys::parse_key("/").unwrap());
        srv.on_key(cid, keys::parse_key("M-e").unwrap());
        srv.on_key(cid, keys::parse_key("o").unwrap());
        assert_eq!(srv.clients[&cid].overlay.as_ref().unwrap().filter, "ó");
    }

    #[test]
    fn focus_loss_clears_pending_dead_key_and_global_binding_wins() {
        let mut cfg = Config::default();
        cfg.keys.global.insert("M-e".into(), "new-session".into());
        let (mut srv, cid) = test_server(cfg);

        // Unbound M-n arms dead key, cleared on focus loss.
        srv.on_key(cid, keys::parse_key("M-n").unwrap());
        assert!(srv.clients[&cid].dead_keys.is_pending());
        srv.on_msg(cid, ClientMsg::WindowFocus(false));
        assert!(!srv.clients[&cid].dead_keys.is_pending());

        // Explicitly bound M-e executes immediately instead of arming dead key.
        srv.on_key(cid, keys::parse_key("M-e").unwrap());
        assert!(!srv.clients[&cid].dead_keys.is_pending());
        assert!(srv.clients[&cid].prompt.is_some());
    }
}
