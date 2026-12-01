//! Session persistence: layouts + working directories are saved to
//! `~/.local/state/rgvaterm/sessions.json` and restored when the server starts.
//! (While the server runs, sessions persist for real — processes keep running
//! after the GUI closes.)

use super::*;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct Snap {
    version: u32,
    sessions: Vec<SSession>,
}

#[derive(Serialize, Deserialize)]
struct SSession {
    name: String,
    active: usize,
    windows: Vec<SWindow>,
    #[serde(default)]
    floating_cwd: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct SWindow {
    name: Option<String>,
    /// Index of the active pane in leaf order.
    active: usize,
    root: SNode,
}

#[derive(Serialize, Deserialize)]
enum SNode {
    Leaf {
        cwd: Option<String>,
        /// Captured pane text (tmux-resurrect capture-pane-contents).
        #[serde(default)]
        contents: Option<String>,
        /// Foreground program to re-launch (e.g. "nvim notes.md").
        #[serde(default)]
        program: Option<String>,
    },
    Split { dir: Dir, ratio: f32, a: Box<SNode>, b: Box<SNode> },
}

fn snap_path() -> PathBuf {
    state_dir().join("sessions.json")
}

impl Server {
    fn snode(&self, n: &Node) -> SNode {
        match n {
            Node::Leaf(id) => {
                let p = self.panes.get(id);
                let pc = &self.cfg.persistence;
                let contents = p
                    .filter(|p| pc.capture_contents && !p.mode().contains(TermMode::ALT_SCREEN))
                    .map(|p| p.capture_text(pc.capture_lines))
                    .filter(|t| !t.is_empty());
                let program = p
                    .filter(|p| p.fg_name().is_some_and(|n| pc.restore_programs.iter().any(|r| *r == n)))
                    .and_then(|p| p.fg_args());
                SNode::Leaf { cwd: p.and_then(|p| p.cwd()).map(|p| p.display().to_string()), contents, program }
            }
            Node::Split { dir, ratio, a, b } => SNode::Split {
                dir: *dir,
                ratio: *ratio,
                a: Box::new(self.snode(a)),
                b: Box::new(self.snode(b)),
            },
        }
    }

    pub(super) fn save(&self) {
        let snap = Snap {
            version: 1,
            sessions: self
                .sessions
                .iter()
                .map(|s| SSession {
                    name: s.name.clone(),
                    active: s.active,
                    floating_cwd: s
                        .floating
                        .and_then(|f| self.panes.get(&f))
                        .and_then(|p| p.cwd())
                        .map(|p| p.display().to_string()),
                    windows: s
                        .windows
                        .iter()
                        .map(|w| SWindow {
                            name: w.name.clone(),
                            active: w.root.panes().iter().position(|p| *p == w.active).unwrap_or(0),
                            root: self.snode(&w.root),
                        })
                        .collect(),
                })
                .collect(),
        };
        let path = snap_path();
        if let Some(d) = path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        match serde_json::to_string_pretty(&snap) {
            Ok(s) => {
                let tmp = path.with_extension("json.tmp");
                if std::fs::write(&tmp, s).is_ok() {
                    let _ = std::fs::rename(&tmp, &path);
                }
            }
            Err(e) => log::error!("save failed: {e}"),
        }
    }

    fn build(&mut self, n: &SNode, size: (u16, u16)) -> Option<Node> {
        Some(match n {
            SNode::Leaf { cwd, contents, program } => {
                let id = self.new_pane(size.0, size.1, cwd.as_ref().map(PathBuf::from))?;
                if let Some(p) = self.panes.get(&id) {
                    if let Some(t) = contents {
                        p.inject(t);
                    }
                    if let Some(prog) = program {
                        // Typed into the shell; it runs once the shell is ready.
                        p.write(format!("{prog}\r").into_bytes());
                    }
                }
                Node::Leaf(id)
            }
            SNode::Split { dir, ratio, a, b } => {
                let a = self.build(a, size);
                let b = self.build(b, size);
                match (a, b) {
                    (Some(a), Some(b)) => Node::Split { dir: *dir, ratio: *ratio, a: Box::new(a), b: Box::new(b) },
                    (Some(x), None) | (None, Some(x)) => x,
                    (None, None) => return None,
                }
            }
        })
    }

    pub(super) fn restore(&mut self) {
        let Ok(s) = std::fs::read_to_string(snap_path()) else { return };
        let snap: Snap = match serde_json::from_str(&s) {
            Ok(s) => s,
            Err(e) => {
                log::warn!("ignoring unreadable sessions.json: {e}");
                return;
            }
        };
        let size = (120, 40);
        for ss in snap.sessions {
            let mut windows = vec![];
            for sw in ss.windows {
                let Some(root) = self.build(&sw.root, (60, 20)) else { continue };
                let panes = root.panes();
                let active = panes[sw.active.min(panes.len() - 1)];
                let id = self.id();
                windows.push(Window { id, name: sw.name, root, active, last_pane: None, zoomed: false });
            }
            if windows.is_empty() {
                continue;
            }
            let floating = ss.floating_cwd.and_then(|c| self.new_pane(40, 10, Some(PathBuf::from(c))));
            let id = self.id();
            let active = ss.active.min(windows.len() - 1);
            self.sessions.push(Session {
                id,
                name: ss.name,
                windows,
                active,
                last: active,
                floating,
                float_visible: false,
                popup: None,
                size,
            });
            self.relayout(id);
        }
        log::info!("restored {} sessions", self.sessions.len());
    }
}
