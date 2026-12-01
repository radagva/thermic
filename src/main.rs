mod client;
mod config;
mod protocol;
mod server;
mod theme;
mod usage;

use clap::{Parser, Subcommand};
use protocol::{AgentState, ClientMsg, ServerMsg};
use std::os::unix::net::UnixStream;

#[derive(Parser)]
#[command(name = "thermic", version, about = "A fast, keyboard-first terminal with built-in multiplexing")]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Open a window attached to a session (default).
    Attach {
        /// Session name to attach to (created if missing).
        #[arg(short = 't', long)]
        session: Option<String>,
    },
    /// Run the server (normally started automatically).
    Server {
        /// Stay in the foreground and log to stderr.
        #[arg(long)]
        foreground: bool,
    },
    /// Report an AI agent's state for the current pane (use from agent hooks).
    Notify {
        #[arg(long, value_parser = ["ask", "idle", "busy", "done", "stop", "waiting", "off"])]
        state: String,
        /// Pane id (defaults to $THERMIC_PANE).
        #[arg(long)]
        pane: Option<u64>,
    },
    /// Open a new window in the current session (like `tmux new-window`).
    NewWindow {
        /// Working directory.
        #[arg(short = 'c', long)]
        cwd: Option<String>,
        /// Window name.
        #[arg(short = 'n', long)]
        name: Option<String>,
        /// Command to run instead of your shell.
        command: Option<String>,
    },
    /// Move focus from the current pane (for editor integrations such as smart-splits.nvim).
    /// Prints the focused pane id afterwards, plus ` zoomed` when its window is zoomed.
    Focus {
        /// left, right, up, down or last; omit to only print the focused pane.
        #[arg(value_parser = ["left", "right", "up", "down", "last"])]
        dir: Option<String>,
        /// Pane id (defaults to $THERMIC_PANE).
        #[arg(long)]
        pane: Option<u64>,
    },
    /// List sessions.
    Ls,
    /// Show quota / rate-limit usage of the AI agents installed and signed in here
    /// (Claude Code, GitHub Copilot CLI). Uses each agent's own stored sign-in.
    Usage {
        /// Keep it on screen and refresh (r refresh, q / Esc quit); used by `<prefix> q`.
        #[arg(long)]
        watch: bool,
        /// Seconds between refreshes with --watch.
        #[arg(long, default_value_t = 60)]
        every: u64,
    },
    /// Stop the server and all sessions (layout is saved first).
    KillServer,
    /// List available themes.
    Themes,
    /// Attach headlessly, send input, print the screen as text (debugging/tests).
    #[command(hide = true)]
    Capture {
        #[arg(long, default_value_t = 100)]
        cols: u16,
        #[arg(long, default_value_t = 30)]
        rows: u16,
        #[arg(short = 't', long)]
        session: Option<String>,
        /// Inputs in order: `key:C-a`, `sleep:200`, or literal text (\n = Enter).
        #[arg(long)]
        send: Vec<String>,
        /// Milliseconds to wait before capturing.
        #[arg(long, default_value_t = 400)]
        wait: u64,
    },
}

fn capture(cols: u16, rows: u16, session: Option<String>, send: Vec<String>, wait: u64) -> anyhow::Result<()> {
    use protocol::{Cell, Key, KeyCode, Mods, Named};
    use std::sync::{Arc, Mutex};
    let mut s = client::connect_or_spawn()?;
    protocol::send(&mut s, &ClientMsg::Attach { cols, rows, session })?;
    let screen = Arc::new(Mutex::new(vec![Cell::default(); cols as usize * rows as usize]));
    {
        let screen = screen.clone();
        let mut r = s.try_clone()?;
        std::thread::spawn(move || {
            while let Ok(m) = protocol::recv::<ServerMsg, _>(&mut r) {
                if let ServerMsg::Frame(f) = m {
                    let mut sc = screen.lock().unwrap();
                    let c = f.cols as usize;
                    if sc.len() != c * f.rows as usize {
                        *sc = vec![Cell::default(); c * f.rows as usize];
                    }
                    for (y, row) in f.rows_data {
                        sc[y as usize * c..(y as usize + 1) * c].copy_from_slice(&row);
                    }
                }
            }
        });
    }
    std::thread::sleep(std::time::Duration::from_millis(300));
    for item in send {
        if let Some(k) = item.strip_prefix("key:") {
            let key = server::keys::parse_key(k).ok_or_else(|| anyhow::anyhow!("bad key {k}"))?;
            protocol::send(&mut s, &ClientMsg::Key(key))?;
        } else if let Some(spec) = item.strip_prefix("scroll:") {
            // scroll:N or scroll:N@col,row (N > 0 = up into history)
            let (n, at) = spec.split_once('@').unwrap_or((spec, "5,3"));
            let (c, r) = at.split_once(',').unwrap_or(("5", "3"));
            protocol::send(&mut s, &ClientMsg::Scroll { col: c.parse()?, row: r.parse()?, lines: n.parse()? })?;
        } else if let Some(ms) = item.strip_prefix("sleep:") {
            std::thread::sleep(std::time::Duration::from_millis(ms.parse()?));
        } else {
            for ch in item.replace("\\n", "\n").chars() {
                let code = if ch == '\n' { KeyCode::Named(Named::Enter) } else { KeyCode::Char(ch) };
                protocol::send(&mut s, &ClientMsg::Key(Key { code, mods: Mods::default() }))?;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(60));
    }
    std::thread::sleep(std::time::Duration::from_millis(wait));
    let sc = screen.lock().unwrap();
    for row in sc.chunks(cols as usize) {
        let line: String = row.iter().map(|c| if c.ch == '\0' { ' ' } else { c.ch }).collect();
        println!("{}", line.trim_end());
    }
    Ok(())
}

fn oneshot(msg: ClientMsg) -> anyhow::Result<Option<ServerMsg>> {
    let mut s = UnixStream::connect(protocol::socket_path())?;
    s.set_read_timeout(Some(std::time::Duration::from_secs(2)))?;
    protocol::send(&mut s, &msg)?;
    Ok(protocol::recv::<ServerMsg, _>(&mut s).ok())
}

fn main() -> anyhow::Result<()> {
    // Finder used to pass a process serial number argument; ignore it.
    let cli = Cli::parse_from(std::env::args().filter(|a| !a.starts_with("-psn_")));
    match cli.cmd {
        None => client::run(None),
        Some(Cmd::Attach { session }) => client::run(session),
        Some(Cmd::Server { foreground }) => server::run(foreground),
        Some(Cmd::Notify { state, pane }) => {
            let Some(pane) = pane.or_else(|| std::env::var("THERMIC_PANE").ok().and_then(|p| p.parse().ok())) else {
                // Not inside thermic: silently succeed so agent hooks never fail.
                return Ok(());
            };
            if state == "off" {
                let _ = oneshot(ClientMsg::NotifyOff { pane });
                return Ok(());
            }
            let state = match state.as_str() {
                "ask" | "waiting" => AgentState::Ask,
                "busy" => AgentState::Busy,
                _ => AgentState::Idle,
            };
            let _ = oneshot(ClientMsg::Notify { pane, state });
            Ok(())
        }
        Some(Cmd::NewWindow { cwd, name, command }) => {
            let pane = std::env::var("THERMIC_PANE").ok().and_then(|p| p.parse().ok());
            let cwd = cwd.or_else(|| std::env::current_dir().ok().map(|d| d.display().to_string()));
            oneshot(ClientMsg::NewWindow { pane, cwd, name, command })
                .map_err(|_| anyhow::anyhow!("no server running"))?;
            Ok(())
        }
        Some(Cmd::Focus { dir, pane }) => {
            let pane = pane
                .or_else(|| std::env::var("THERMIC_PANE").ok().and_then(|p| p.parse().ok()))
                .ok_or_else(|| anyhow::anyhow!("not inside thermic (no $THERMIC_PANE)"))?;
            match oneshot(ClientMsg::Focus { pane, dir }) {
                Ok(Some(ServerMsg::Focused { pane, zoomed })) => {
                    println!("{pane}{}", if zoomed { " zoomed" } else { "" });
                    Ok(())
                }
                Ok(_) => anyhow::bail!("unknown pane"),
                Err(_) => anyhow::bail!("no server running"),
            }
        }
        Some(Cmd::Ls) => {
            match oneshot(ClientMsg::ListSessions) {
                Ok(Some(ServerMsg::Sessions(list))) => list.iter().for_each(|l| println!("{l}")),
                _ => println!("no server running"),
            }
            Ok(())
        }
        Some(Cmd::KillServer) => {
            if oneshot(ClientMsg::KillServer).is_err() {
                println!("no server running");
            }
            Ok(())
        }
        Some(Cmd::Capture { cols, rows, session, send, wait }) => capture(cols, rows, session, send, wait),
        Some(Cmd::Usage { watch, every }) => usage::run(watch, std::time::Duration::from_secs(every.max(10))),
        Some(Cmd::Themes) => {
            let mut names = vec!["thermic-dark".to_string(), "thermic-light".to_string()];
            for dir in theme::Theme::dirs() {
                if let Ok(rd) = std::fs::read_dir(&dir) {
                    names.extend(rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()));
                }
            }
            names.sort();
            names.dedup();
            names.iter().for_each(|n| println!("{n}"));
            Ok(())
        }
    }
}
