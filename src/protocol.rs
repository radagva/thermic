//! Wire protocol between the GUI client / CLI and the server.
//! Messages are length-prefixed (u32 LE) bincode.

use crate::theme::Rgb;
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash, Default)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub sup: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum Named {
    Enter,
    Tab,
    Backspace,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    F(u8),
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum KeyCode {
    Char(char),
    Named(Named),
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub struct Key {
    pub code: KeyCode,
    pub mods: Mods,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum AgentState {
    Busy,
    Ask,
    Idle,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ClientMsg {
    /// GUI attaching: grid size and optional session name to attach/create.
    Attach { cols: u16, rows: u16, session: Option<String> },
    Resize { cols: u16, rows: u16 },
    Key(Key),
    Paste(String),
    /// From `thermic notify` inside a pane.
    Notify { pane: u64, state: AgentState },
    ListSessions,
    KillServer,
    /// From `thermic new-window` (e.g. inside a custom command).
    NewWindow { pane: Option<u64>, cwd: Option<String>, name: Option<String>, command: Option<String> },
    /// Agent session ended: clear the pane's marker.
    NotifyOff { pane: u64 },
    /// Mouse wheel / trackpad over grid cell (col, row); lines > 0 scrolls up (into history).
    Scroll { col: u16, row: u16, lines: i32 },
    /// From `thermic focus` inside a pane: move focus in that pane's session
    /// (`left` `right` `up` `down` `last`), or just report it when `dir` is None.
    Focus { pane: u64, dir: Option<String> },
    /// GUI window gained (true) or lost (false) OS focus.
    WindowFocus(bool),
    /// GUI window's active font size in points (updated on attach/zoom/reload).
    FontSize(f32),
    /// Open/toggle the tabbed Settings TUI (`Cmd+,`).
    OpenSettings,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Default)]
pub struct Cell {
    pub ch: char,
    pub fg: Rgb,
    pub bg: Rgb,
    /// bit 0 bold, 1 italic, 2 underline, 3 wide (first half), 4 wide spacer, 5 strikeout
    pub flags: u8,
}

pub const F_BOLD: u8 = 1;
pub const F_ITALIC: u8 = 2;
pub const F_UNDERLINE: u8 = 4;
pub const F_WIDE: u8 = 8;
pub const F_SPACER: u8 = 16;
pub const F_STRIKE: u8 = 32;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub enum CursorShape {
    Block,
    Beam,
    Underline,
    Hidden,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Frame {
    pub cols: u16,
    pub rows: u16,
    /// Changed rows only: (row index, cells). Full frame when `full`.
    pub rows_data: Vec<(u16, Vec<Cell>)>,
    pub full: bool,
    pub cursor: (u16, u16),
    pub cursor_shape: CursorShape,
    pub cursor_color: Rgb,
    pub background: Rgb,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ServerMsg {
    Frame(Frame),
    Title(String),
    Sessions(Vec<String>),
    /// Server asks the GUI to close (detach / server exit).
    Detach,
    Ok,
    /// Reply to `Focus`: the session's focused pane afterwards.
    Focused { pane: u64, zoomed: bool },
    /// Config was reloaded (<prefix> r): re-read window settings live.
    Reload,
}

pub fn send<T: Serialize, W: Write>(w: &mut W, msg: &T) -> io::Result<()> {
    let buf = bincode::serialize(msg).map_err(io::Error::other)?;
    w.write_all(&(buf.len() as u32).to_le_bytes())?;
    w.write_all(&buf)?;
    w.flush()
}

pub fn recv<T: for<'de> Deserialize<'de>, R: Read>(r: &mut R) -> io::Result<T> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len) as usize;
    if len > 64 << 20 {
        return Err(io::Error::other("message too large"));
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf)?;
    bincode::deserialize(&buf).map_err(io::Error::other)
}

/// The enclosing `.app` if this binary lives in a macOS bundle.
pub fn app_bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let macos = exe.parent()?;
    let app = macos.parent()?.parent()?;
    (macos.ends_with("MacOS") && app.extension().is_some_and(|e| e == "app")).then(|| app.to_path_buf())
}

pub fn socket_path() -> PathBuf {
    if let Ok(p) = std::env::var("THERMIC_SOCKET") {
        return PathBuf::from(p);
    }
    let uid = unsafe { libc::getuid() };
    PathBuf::from(user_temp_dir()).join(format!("thermic-{uid}")).join("default.sock")
}

/// Per-user temp dir. On macOS ask the OS directly so the .app (launched by
/// launchd) and terminals always agree, whatever $TMPDIR says.
fn user_temp_dir() -> String {
    #[cfg(target_os = "macos")]
    {
        let mut buf = [0u8; 1024];
        let n = unsafe { libc::confstr(libc::_CS_DARWIN_USER_TEMP_DIR, buf.as_mut_ptr() as *mut libc::c_char, buf.len()) };
        if n > 1 && n <= buf.len() {
            return String::from_utf8_lossy(&buf[..n - 1]).into_owned();
        }
    }
    std::env::var("TMPDIR").unwrap_or_else(|_| "/tmp".into())
}
