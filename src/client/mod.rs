//! GUI client: a winit window that renders frames from the server and
//! forwards keyboard input. Keyboard-only by design.

mod emoji;
mod font;
mod renderer;

use crate::config::Config;
use crate::protocol::{self, Cell, ClientMsg, CursorShape, Frame, Key, KeyCode, Mods, Named, ServerMsg};
use crate::theme::Rgb;
use renderer::Renderer;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::sync::Arc;
use std::time::Duration;
use winit::application::ApplicationHandler;
use winit::event::{ElementState, Ime, KeyEvent, Modifiers, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::keyboard::{Key as WKey, ModifiersKeyState, NamedKey};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
use winit::window::{Window, WindowId};

/// Connect to the server, starting it in the background if needed.
pub fn connect_or_spawn() -> anyhow::Result<UnixStream> {
    let path = protocol::socket_path();
    if let Ok(s) = UnixStream::connect(&path) {
        return Ok(s);
    }
    let exe = std::env::current_exe()?;
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("server")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    cmd.spawn()?;
    for _ in 0..200 {
        std::thread::sleep(Duration::from_millis(15));
        if let Ok(s) = UnixStream::connect(&path) {
            return Ok(s);
        }
    }
    anyhow::bail!("server did not start (see ~/.local/state/thermic/server.log)")
}

fn open_new_window() {
    if let Some(app) = protocol::app_bundle() {
        // Same app, new instance: one Dock icon, normal activation.
        let _ = std::process::Command::new("open").arg("-n").arg(app).spawn();
    } else if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).spawn();
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send};
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    // Private but widely used (Terminal.app, Ghostty, winit) window blur API.
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGSMainConnectionID() -> *mut AnyObject;
        fn CGSSetWindowBackgroundBlurRadius(connection: *mut AnyObject, window: isize, radius: i64) -> i32;
    }

    fn ns_window(window: &winit::window::Window) -> Option<*mut AnyObject> {
        let handle = window.window_handle().ok()?;
        let RawWindowHandle::AppKit(h) = handle.as_raw() else { return None };
        let view = h.ns_view.as_ptr() as *mut AnyObject;
        let win: *mut AnyObject = unsafe { msg_send![view, window] };
        (!win.is_null()).then_some(win)
    }

    /// Whether the window is in native (green button / split view) fullscreen.
    /// The style mask flips at the start of each transition, before the resizes.
    pub fn is_fullscreen(window: &winit::window::Window) -> bool {
        const NS_WINDOW_STYLE_MASK_FULL_SCREEN: usize = 1 << 14;
        let Some(win) = ns_window(window) else { return window.fullscreen().is_some() };
        let mask: usize = unsafe { msg_send![win, styleMask] };
        mask & NS_WINDOW_STYLE_MASK_FULL_SCREEN != 0
    }

    /// Blur what's behind the window with a specific radius (winit's set_blur is fixed at 80).
    pub fn set_blur(window: &winit::window::Window, radius: u32) {
        let Some(win) = ns_window(window) else { return };
        unsafe {
            let number: isize = msg_send![win, windowNumber];
            CGSSetWindowBackgroundBlurRadius(CGSMainConnectionID(), number, radius.min(200) as i64);
        }
    }

    /// Let AppKit paint the translucent background. It clips to the window's real
    /// corner shape, so there is no gap between our content and the window outline.
    pub fn set_background(window: &winit::window::Window, rgb: crate::theme::Rgb, alpha: f32) {
        let Some(win) = ns_window(window) else { return };
        let f = |v: u8| v as f64 / 255.0;
        unsafe {
            let color: *mut AnyObject = msg_send![
                class!(NSColor),
                colorWithSRGBRed: f(rgb.0),
                green: f(rgb.1),
                blue: f(rgb.2),
                alpha: alpha as f64
            ];
            let _: () = msg_send![win, setOpaque: Bool::NO];
            let _: () = msg_send![win, setBackgroundColor: color];
        }
    }

    const DOCK_ICON_PNG: &[u8] = include_bytes!("../../assets/icon-dock.png");

    /// Check whether this process is running from inside a `.app` bundle.
    fn running_from_app_bundle() -> bool {
        unsafe {
            let bundle: *mut AnyObject = msg_send![class!(NSBundle), mainBundle];
            if bundle.is_null() {
                return false;
            }
            let path: *mut AnyObject = msg_send![bundle, bundlePath];
            if path.is_null() {
                return false;
            }
            let cstr: *const std::ffi::c_char = msg_send![path, UTF8String];
            if cstr.is_null() {
                return false;
            }
            std::ffi::CStr::from_ptr(cstr).to_string_lossy().ends_with(".app")
        }
    }

    /// Set the Dock icon when launched as a standalone CLI binary (outside `thermic.app`).
    /// Inside `thermic.app`, leave the bundle's native macOS icon (`Assets.car` / `.icns`) untouched.
    pub fn set_app_icon() {
        if running_from_app_bundle() {
            return;
        }
        unsafe {
            let data: *mut AnyObject = msg_send![
                class!(NSData),
                dataWithBytes: DOCK_ICON_PNG.as_ptr() as *const std::ffi::c_void,
                length: DOCK_ICON_PNG.len()
            ];
            if data.is_null() {
                return;
            }
            let img: *mut AnyObject = msg_send![class!(NSImage), alloc];
            let img: *mut AnyObject = msg_send![img, initWithData: data];
            if !img.is_null() {
                let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
                let _: () = msg_send![app, setApplicationIconImage: img];
                let _: () = msg_send![img, release];
            }
        }
    }
}

fn window_is_fullscreen(window: &winit::window::Window) -> bool {
    #[cfg(target_os = "macos")]
    return macos::is_fullscreen(window);
    #[cfg(not(target_os = "macos"))]
    window.fullscreen().is_some()
}

enum UserEv {
    Server(ServerMsg),
    Disconnected,
}

struct Grid {
    cols: u16,
    rows: u16,
    cells: Vec<Cell>,
    cursor: (u16, u16),
    shape: CursorShape,
    cursor_color: Rgb,
    background: Rgb,
}

impl Grid {
    fn apply(&mut self, f: Frame) {
        if f.cols != self.cols || f.rows != self.rows || self.cells.len() != f.cols as usize * f.rows as usize {
            self.cols = f.cols;
            self.rows = f.rows;
            self.cells = vec![Cell { ch: ' ', fg: Rgb(200, 200, 200), bg: f.background, flags: 0 }; f.cols as usize * f.rows as usize];
        }
        let cols = self.cols as usize;
        for (y, row) in f.rows_data {
            let y = y as usize;
            if y < self.rows as usize && row.len() == cols {
                self.cells[y * cols..(y + 1) * cols].copy_from_slice(&row);
            }
        }
        self.cursor = f.cursor;
        self.shape = f.cursor_shape;
        self.cursor_color = f.cursor_color;
        self.background = f.background;
    }
}

struct App {
    cfg: Config,
    proxy: EventLoopProxy<UserEv>,
    stream: UnixStream,
    renderer: Option<Renderer>,
    grid: Grid,
    mods: Modifiers,
    session: Option<String>,
    attached: bool,
    font_size: f32,
    sent_size: (u16, u16),
    /// Background color last handed to the OS window (translucent mode).
    window_bg: Option<Rgb>,
    /// Pointer position (physical px) and fractional trackpad scroll not yet sent.
    pointer: (f64, f64),
    scroll_acc: f64,
    ime_preedit: bool,
}

impl App {
    fn send(&mut self, m: ClientMsg) {
        let _ = protocol::send(&mut self.stream, &m);
    }

    fn option_side_pressed(&self) -> bool {
        let (left_alt, right_alt) = self.cfg.option_as_alt.sides();
        (left_alt && self.mods.lalt_state() == ModifiersKeyState::Pressed)
            || (right_alt && self.mods.ralt_state() == ModifiersKeyState::Pressed)
            || (left_alt && right_alt && self.mods.state().alt_key())
    }

    fn sync_ime_allowed(&self) {
        if self.ime_preedit {
            return;
        }
        let Some(r) = &self.renderer else { return };
        let m = self.mods.state();
        let alt_opt = cfg!(target_os = "macos")
            && !m.control_key()
            && !m.super_key()
            && self.option_side_pressed();
        r.window.set_ime_allowed(!alt_opt);
    }

    fn sync_size(&mut self) {
        let Some(r) = &self.renderer else { return };
        let (cols, rows) = r.grid_size();
        if (cols, rows) == self.sent_size {
            return;
        }
        self.sent_size = (cols, rows);
        if self.attached {
            self.send(ClientMsg::Resize { cols, rows });
        } else {
            self.attached = true;
            let session = self.session.clone();
            self.send(ClientMsg::Attach { cols, rows, session });
            self.send(ClientMsg::FontSize(self.font_size));
        }
    }

    /// <prefix> r: re-read window settings and apply them to this window live.
    fn reload_config(&mut self) {
        let Ok(new) = Config::try_load() else { return }; // the server shows the error
        let old = std::mem::replace(&mut self.cfg, new);
        // A new [font] size wins; otherwise keep any Cmd-+/- zoom.
        let size_changed = old.font.size != self.cfg.font.size;
        if size_changed {
            self.font_size = self.cfg.font.size;
            self.send(ClientMsg::FontSize(self.font_size));
        }
        let Some(r) = &mut self.renderer else { return };
        r.apply_config(&old, &self.cfg, self.font_size, size_changed);
        let w = &self.cfg.window;
        if old.window.titlebar_style() != w.titlebar_style() {
            log::info!("titlebar style changes apply to new windows");
        }
        r.window.set_transparent(w.opacity() < 1.0);
        #[cfg(target_os = "macos")]
        {
            use winit::platform::macos::{OptionAsAlt as O, WindowExtMacOS};
            r.window.set_option_as_alt(match self.cfg.option_as_alt.sides() {
                (true, true) => O::Both,
                (true, false) => O::OnlyLeft,
                (false, true) => O::OnlyRight,
                (false, false) => O::None,
            });
            let theme = crate::theme::Theme::from_config(&self.cfg);
            let bg = self.window_bg.unwrap_or(theme.background);
            // Opaque windows still get the color so the title bar area matches.
            macos::set_background(&r.window, bg, w.opacity());
            self.window_bg = Some(bg);
            macos::set_blur(&r.window, if w.opacity() < 1.0 { w.background_blur } else { 0 });
            macos::set_app_icon();
        }
        r.window.request_redraw();
        self.sync_ime_allowed();
        self.sync_size();
    }

    fn set_font_size(&mut self, size: f32) {
        self.font_size = size.clamp(6.0, 72.0);
        if let Some(r) = &mut self.renderer {
            r.set_font(&self.cfg, self.font_size);
            r.window.request_redraw();
        }
        self.send(ClientMsg::FontSize(self.font_size));
        self.sync_size();
    }

    fn on_key(&mut self, ev: &KeyEvent, el: &ActiveEventLoop) {
        if ev.state != ElementState::Pressed {
            return;
        }
        let m = self.mods.state();
        // Cmd shortcuts are handled by the GUI itself; Cmd + named keys (arrows, ...)
        // go to the server as `D-` keys so they can be bound.
        if m.super_key() && !matches!(ev.logical_key, WKey::Named(n) if n != NamedKey::Space) {
            if let WKey::Character(s) = ev.key_without_modifiers() {
                match s.as_str() {
                    "f" if m.control_key() => {
                        if let Some(r) = &self.renderer {
                            let fs = r.window.fullscreen().is_some();
                            r.window.set_fullscreen((!fs).then_some(winit::window::Fullscreen::Borderless(None)));
                        }
                    }
                    "v" => {
                        let text = crate::server::clipboard_get();
                        self.send(ClientMsg::Paste(text));
                    }
                    "=" | "+" => self.set_font_size(self.font_size + 1.0),
                    "-" => self.set_font_size(self.font_size - 1.0),
                    "0" => self.set_font_size(self.cfg.font.size),
                    "q" | "w" => el.exit(),
                    "n" => open_new_window(),
                    "," => self.send(ClientMsg::OpenSettings),
                    _ => {}
                }
            }
            return;
        }
        // Option never composes a character on named keys, so either side is Alt there.
        let named = matches!(ev.logical_key, WKey::Named(_));
        let alt = if cfg!(target_os = "macos") {
            (named && m.alt_key()) || self.option_side_pressed()
        } else {
            m.alt_key()
        };
        let ctrl = m.control_key();
        let shift = m.shift_key();
        let code = match &ev.logical_key {
            WKey::Named(n) => match n {
                NamedKey::Enter => KeyCode::Named(Named::Enter),
                NamedKey::Tab => KeyCode::Named(Named::Tab),
                NamedKey::Backspace => KeyCode::Named(Named::Backspace),
                NamedKey::Escape => KeyCode::Named(Named::Escape),
                NamedKey::ArrowUp => KeyCode::Named(Named::Up),
                NamedKey::ArrowDown => KeyCode::Named(Named::Down),
                NamedKey::ArrowLeft => KeyCode::Named(Named::Left),
                NamedKey::ArrowRight => KeyCode::Named(Named::Right),
                NamedKey::Home => KeyCode::Named(Named::Home),
                NamedKey::End => KeyCode::Named(Named::End),
                NamedKey::PageUp => KeyCode::Named(Named::PageUp),
                NamedKey::PageDown => KeyCode::Named(Named::PageDown),
                NamedKey::Insert => KeyCode::Named(Named::Insert),
                NamedKey::Delete => KeyCode::Named(Named::Delete),
                NamedKey::Space => KeyCode::Char(' '),
                NamedKey::F1 => KeyCode::Named(Named::F(1)),
                NamedKey::F2 => KeyCode::Named(Named::F(2)),
                NamedKey::F3 => KeyCode::Named(Named::F(3)),
                NamedKey::F4 => KeyCode::Named(Named::F(4)),
                NamedKey::F5 => KeyCode::Named(Named::F(5)),
                NamedKey::F6 => KeyCode::Named(Named::F(6)),
                NamedKey::F7 => KeyCode::Named(Named::F(7)),
                NamedKey::F8 => KeyCode::Named(Named::F(8)),
                NamedKey::F9 => KeyCode::Named(Named::F(9)),
                NamedKey::F10 => KeyCode::Named(Named::F(10)),
                NamedKey::F11 => KeyCode::Named(Named::F(11)),
                NamedKey::F12 => KeyCode::Named(Named::F(12)),
                _ => return,
            },
            WKey::Character(s) => {
                let s = if alt || ctrl {
                    match ev.key_without_modifiers() {
                        WKey::Character(raw) => {
                            let mut c = raw.chars().next().unwrap_or(' ');
                            if shift {
                                // Re-apply shift for letters and use the shifted symbol otherwise.
                                c = if c.is_alphabetic() {
                                    c.to_ascii_uppercase()
                                } else {
                                    s.chars().next().filter(|x| !x.is_control()).unwrap_or(c)
                                };
                            }
                            c
                        }
                        _ => return,
                    }
                } else {
                    match s.chars().next() {
                        Some(c) => c,
                        None => return,
                    }
                };
                KeyCode::Char(s)
            }
            WKey::Dead(Some(c)) if alt || ctrl => {
                let c = match ev.key_without_modifiers() {
                    WKey::Character(raw) => raw.chars().next().unwrap_or(*c),
                    _ => *c,
                };
                let c = if shift && c.is_alphabetic() { c.to_ascii_uppercase() } else { c };
                KeyCode::Char(c)
            }
            _ => return,
        };
        let mods = Mods { ctrl, alt, shift, sup: m.super_key() };
        self.send(ClientMsg::Key(Key { code, mods }));
    }
}

impl ApplicationHandler<UserEv> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.renderer.is_some() {
            return;
        }
        let mut attrs = Window::default_attributes()
            .with_title("thermic")
            .with_inner_size(winit::dpi::LogicalSize::new(self.cfg.window.width, self.cfg.window.height));
        if self.cfg.window.decorations == "none" {
            attrs = attrs.with_decorations(false);
        }
        #[cfg(target_os = "macos")]
        {
            use winit::platform::macos::WindowAttributesExtMacOS;
            match self.cfg.window.titlebar_style() {
                "transparent" => {
                    attrs = attrs.with_titlebar_transparent(true).with_title_hidden(true).with_fullsize_content_view(true);
                }
                "hidden" => {
                    attrs = attrs
                        .with_titlebar_transparent(true)
                        .with_title_hidden(true)
                        .with_titlebar_buttons_hidden(true)
                        .with_fullsize_content_view(true)
                        .with_movable_by_window_background(true);
                }
                _ => {}
            }
            use winit::platform::macos::OptionAsAlt as O;
            attrs = attrs.with_option_as_alt(match self.cfg.option_as_alt.sides() {
                (true, true) => O::Both,
                (true, false) => O::OnlyLeft,
                (false, true) => O::OnlyRight,
                (false, false) => O::None,
            });
        }
        if self.cfg.window.opacity() < 1.0 {
            attrs = attrs.with_transparent(true);
        }
        let window = Arc::new(el.create_window(attrs).expect("create window"));
        #[cfg(target_os = "macos")]
        if self.cfg.window.opacity() < 1.0 && self.cfg.window.background_blur > 0 {
            macos::set_blur(&window, self.cfg.window.background_blur);
        }
        #[cfg(target_os = "macos")]
        {
            let theme = crate::theme::Theme::from_config(&self.cfg);
            macos::set_app_icon();
            if self.cfg.window.opacity() < 1.0 {
                // Paint the theme background right away (before the first frame arrives).
                macos::set_background(&window, theme.background, self.cfg.window.opacity());
                self.window_bg = Some(theme.background);
            }
        }
        match Renderer::new(window, &self.cfg, self.font_size) {
            Ok(r) => self.renderer = Some(r),
            Err(e) => {
                eprintln!("thermic: renderer init failed: {e}");
                el.exit();
                return;
            }
        }
        self.sync_ime_allowed();
        self.sync_size();
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, ev: WindowEvent) {
        match ev {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::Resized(s) => {
                if let Some(r) = &mut self.renderer {
                    r.set_fullscreen(window_is_fullscreen(&r.window));
                    r.resize(s.width, s.height);
                    r.window.request_redraw();
                }
                self.sync_size();
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                let size = self.font_size;
                self.set_font_size(size);
            }
            WindowEvent::ModifiersChanged(m) => {
                self.mods = m;
                self.sync_ime_allowed();
            }
            WindowEvent::Focused(f) => {
                if !f {
                    self.ime_preedit = false;
                    self.sync_ime_allowed();
                }
                self.send(ClientMsg::WindowFocus(f));
            }
            WindowEvent::Ime(ime) => match ime {
                Ime::Enabled | Ime::Disabled => {
                    self.ime_preedit = false;
                }
                Ime::Preedit(s, _) => {
                    self.ime_preedit = !s.is_empty();
                }
                Ime::Commit(text) => {
                    self.ime_preedit = false;
                    self.sync_ime_allowed();
                    for ch in text.chars() {
                        if !ch.is_control() {
                            self.send(ClientMsg::Key(Key { code: KeyCode::Char(ch), mods: Mods::default() }));
                        }
                    }
                }
            },
            WindowEvent::CursorMoved { position, .. } => self.pointer = (position.x, position.y),
            WindowEvent::MouseWheel { delta, phase, .. } => {
                let Some(r) = &self.renderer else { return };
                let lines = match delta {
                    winit::event::MouseScrollDelta::LineDelta(_, y) => {
                        self.scroll_acc = 0.0;
                        (y * self.cfg.scroll_lines.max(1) as f32).round() as i32
                    }
                    winit::event::MouseScrollDelta::PixelDelta(p) => {
                        // Trackpad: accumulate pixels into whole lines for smooth scrolling.
                        if phase == winit::event::TouchPhase::Started {
                            self.scroll_acc = 0.0;
                        }
                        self.scroll_acc += p.y / r.cell_height() as f64;
                        let whole = self.scroll_acc.trunc();
                        self.scroll_acc -= whole;
                        whole as i32
                    }
                };
                if lines != 0 {
                    let (col, row) = r.cell_at(self.pointer.0, self.pointer.1);
                    self.send(ClientMsg::Scroll { col, row, lines });
                }
            }
            WindowEvent::KeyboardInput { event, is_synthetic: false, .. } => self.on_key(&event, el),
            WindowEvent::RedrawRequested => {
                // Catch fullscreen changes that landed after the last resize.
                if let Some(r) = &mut self.renderer
                    && r.set_fullscreen(window_is_fullscreen(&r.window))
                {
                    self.sync_size();
                }
                if let Some(r) = &mut self.renderer {
                    let g = &self.grid;
                    if !g.cells.is_empty() {
                        r.render(g.cols, g.rows, &g.cells, g.cursor, g.shape, g.cursor_color, g.background);
                    }
                }
            }
            _ => {}
        }
    }

    fn user_event(&mut self, el: &ActiveEventLoop, ev: UserEv) {
        match ev {
            UserEv::Server(ServerMsg::Frame(f)) => {
                #[cfg(target_os = "macos")]
                if self.window_bg.is_some() && self.window_bg != Some(f.background) {
                    if let Some(r) = &self.renderer {
                        macos::set_background(&r.window, f.background, self.cfg.window.opacity());
                    }
                    self.window_bg = Some(f.background);
                }
                self.grid.apply(f);
                if let Some(r) = &self.renderer {
                    r.window.request_redraw();
                }
            }
            UserEv::Server(ServerMsg::Reload) => self.reload_config(),
            UserEv::Server(ServerMsg::Title(t)) => {
                if let Some(r) = &self.renderer {
                    r.window.set_title(&t);
                }
            }
            UserEv::Server(ServerMsg::Detach) | UserEv::Disconnected => el.exit(),
            UserEv::Server(_) => {}
        }
    }
}

pub fn run(session: Option<String>) -> anyhow::Result<()> {
    let cfg = Config::load();
    let stream = connect_or_spawn()?;
    let event_loop = EventLoop::<UserEv>::with_user_event().build()?;
    let proxy = event_loop.create_proxy();
    {
        let mut r = stream.try_clone()?;
        let proxy = proxy.clone();
        std::thread::spawn(move || {
            while let Ok(m) = protocol::recv::<ServerMsg, _>(&mut r) {
                if proxy.send_event(UserEv::Server(m)).is_err() {
                    return;
                }
            }
            let _ = proxy.send_event(UserEv::Disconnected);
        });
    }
    let font_size = cfg.font.size;
    let mut app = App {
        cfg,
        proxy,
        stream,
        renderer: None,
        grid: Grid {
            cols: 0,
            rows: 0,
            cells: vec![],
            cursor: (0, 0),
            shape: CursorShape::Hidden,
            cursor_color: Rgb(255, 255, 255),
            background: Rgb(0, 0, 0),
        },
        mods: Modifiers::default(),
        session,
        attached: false,
        font_size,
        sent_size: (0, 0),
        window_bg: None,
        pointer: (0.0, 0.0),
        scroll_acc: 0.0,
        ime_preedit: false,
    };
    let _ = &app.proxy;
    event_loop.run_app(&mut app)?;
    Ok(())
}
