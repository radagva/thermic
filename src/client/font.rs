//! Font loading, glyph rasterization (fontdue) and a shelf-packed glyph atlas.
//! Box-drawing and block characters are drawn procedurally so splits and
//! TUI borders join seamlessly regardless of line height.

use crate::config::FontConfig;
use fontdue::{Font, FontSettings};
use std::collections::HashMap;

pub const ATLAS: u32 = 2048;

const REGULAR_CANDIDATES: &[&str] = &[
    "/System/Library/Fonts/Menlo.ttc#0",
    "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
];
const BOLD_CANDIDATES: &[&str] = &[
    "/System/Library/Fonts/Menlo.ttc#1",
    "/usr/share/fonts/TTF/DejaVuSansMono-Bold.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono-Bold.ttf",
];
const ITALIC_CANDIDATES: &[&str] = &["/System/Library/Fonts/Menlo.ttc#2"];
const FALLBACK_CANDIDATES: &[&str] = &[
    // Nerd Font icons (what Ghostty bundles): `brew install --cask font-symbols-only-nerd-font`
    "~/Library/Fonts/SymbolsNerdFontMono-Regular.ttf",
    "/Library/Fonts/SymbolsNerdFontMono-Regular.ttf",
    "~/Library/Fonts/SymbolsNerdFont-Regular.ttf",
    "/System/Library/Fonts/Apple Symbols.ttf",
    "/Library/Fonts/Arial Unicode.ttf",
    "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
];

fn load(spec: &str, scale: f32) -> Option<Font> {
    let (path, idx) = match spec.rsplit_once('#') {
        Some((p, i)) if i.parse::<u32>().is_ok() => (p, i.parse().unwrap()),
        _ => (spec, 0),
    };
    let path = shellexpand(path);
    let data = std::fs::read(&path).ok()?;
    Font::from_bytes(data, FontSettings { collection_index: idx, scale, ..Default::default() }).ok()
}

fn shellexpand(p: &str) -> String {
    match p.strip_prefix("~/") {
        Some(rest) => dirs::home_dir().map(|h| h.join(rest).display().to_string()).unwrap_or_else(|| p.into()),
        None => p.into(),
    }
}

#[derive(Clone, Copy)]
enum Which {
    Regular,
    Bold,
    Italic,
    Fallback(usize),
}

pub struct Fonts {
    pub regular: Font,
    pub bold: Option<Font>,
    pub italic: Option<Font>,
    pub fallback: Vec<Font>,
    /// Fallback font files not parsed yet (loaded on first missing glyph, in order).
    pending: std::collections::VecDeque<String>,
    /// char -> index into `fallback` found via the OS (None = nothing has it).
    os_lookup: HashMap<char, Option<usize>>,
    /// Fallback fonts already loaded from the OS, by "path#index".
    os_loaded: HashMap<String, usize>,
    pub px: f32,
    pub cell_w: f32,
    pub cell_h: f32,
    pub baseline: f32,
}

impl Fonts {
    pub fn new(cfg: &FontConfig, size: f32, scale_factor: f32) -> anyhow::Result<Fonts> {
        let px = (size * scale_factor).max(4.0);
        let pick = |user: Option<&String>, cands: &[&str]| -> Option<Font> {
            user.and_then(|u| load(u, px)).or_else(|| cands.iter().find_map(|c| load(c, px)))
        };
        let regular = pick(cfg.path.as_ref(), REGULAR_CANDIDATES)
            .ok_or_else(|| anyhow::anyhow!("no usable monospace font found; set [font] path"))?;
        let bold = if cfg.path.is_some() && cfg.bold_path.is_none() {
            None
        } else {
            pick(cfg.bold_path.as_ref(), BOLD_CANDIDATES)
        };
        let italic = match (&cfg.italic_path, &cfg.path) {
            (Some(p), _) => load(p, px),
            (None, Some(_)) => None,
            (None, None) => ITALIC_CANDIDATES.iter().find_map(|c| load(c, px)),
        };
        // Parsed lazily: most sessions never need them, and big ones cost ~100ms each.
        let fallback: Vec<Font> = vec![];
        let pending = cfg
            .fallback
            .iter()
            .map(|s| s.to_string())
            .chain(FALLBACK_CANDIDATES.iter().map(|s| s.to_string()))
            .collect();

        let m = regular.metrics('M', px);
        let cell_w = m.advance_width.round().max(1.0);
        let lm = regular.horizontal_line_metrics(px).expect("font has no horizontal metrics");
        let natural = lm.ascent - lm.descent;
        let cell_h = (natural * cfg.line_height.max(0.8)).round().max(1.0);
        let baseline = ((cell_h - natural) / 2.0 + lm.ascent).round();
        Ok(Fonts {
            regular,
            bold,
            italic,
            fallback,
            pending,
            os_lookup: HashMap::new(),
            os_loaded: HashMap::new(),
            px,
            cell_w,
            cell_h,
            baseline,
        })
    }

    fn font_for(&mut self, ch: char, bold: bool, italic: bool) -> &Font {
        let which = self.pick(ch, bold, italic);
        self.face(which)
    }

    fn pick(&mut self, ch: char, bold: bool, italic: bool) -> Which {
        let styled = match (bold, italic) {
            (true, _) => self.bold.as_ref().map(|f| (f, Which::Bold)),
            (false, true) => self.italic.as_ref().map(|f| (f, Which::Italic)),
            _ => None,
        };
        if let Some((f, w)) = styled {
            if f.lookup_glyph_index(ch) != 0 {
                return w;
            }
        }
        if self.regular.lookup_glyph_index(ch) != 0 {
            return Which::Regular;
        }
        if let Some(i) = self.fallback.iter().position(|f| f.lookup_glyph_index(ch) != 0) {
            return Which::Fallback(i);
        }
        while let Some(spec) = self.pending.pop_front() {
            if let Some(f) = load(&spec, self.px) {
                let has = f.lookup_glyph_index(ch) != 0;
                self.fallback.push(f);
                if has {
                    return Which::Fallback(self.fallback.len() - 1);
                }
            }
        }
        self.os_fallback(ch).map(Which::Fallback).unwrap_or(Which::Regular)
    }

    fn face(&self, w: Which) -> &Font {
        match w {
            Which::Regular => &self.regular,
            Which::Bold => self.bold.as_ref().unwrap_or(&self.regular),
            Which::Italic => self.italic.as_ref().unwrap_or(&self.regular),
            Which::Fallback(i) => &self.fallback[i],
        }
    }

    /// Ask the OS which installed font covers `ch` (like Ghostty), load and cache it.
    fn os_fallback(&mut self, ch: char) -> Option<usize> {
        if let Some(r) = self.os_lookup.get(&ch) {
            return *r;
        }
        let found = system_font_for(ch).and_then(|spec| {
            if let Some(&i) = self.os_loaded.get(&spec) {
                return Some(i);
            }
            let f = load(&spec, self.px)?;
            self.fallback.push(f);
            let i = self.fallback.len() - 1;
            self.os_loaded.insert(spec, i);
            Some(i)
        })
        .filter(|&i| self.fallback[i].lookup_glyph_index(ch) != 0);
        self.os_lookup.insert(ch, found);
        found
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Glyph {
    /// Atlas pixel rect.
    pub ax: u32,
    pub ay: u32,
    pub w: u32,
    pub h: u32,
    /// Offset from the cell's top-left.
    pub ox: f32,
    pub oy: f32,
}

pub struct Atlas {
    map: HashMap<(char, u8), Option<Glyph>>,
    x: u32,
    y: u32,
    row_h: u32,
    /// Pending uploads: (glyph, bitmap)
    pub uploads: Vec<(Glyph, Vec<u8>)>,
    pub reset: bool,
}

impl Atlas {
    pub fn new() -> Atlas {
        Atlas { map: HashMap::new(), x: 1, y: 1, row_h: 0, uploads: vec![], reset: false }
    }

    pub fn clear(&mut self) {
        self.map.clear();
        self.x = 1;
        self.y = 1;
        self.row_h = 0;
        self.uploads.clear();
        self.reset = true;
    }

    fn alloc(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        if w + 2 > ATLAS || h + 2 > ATLAS {
            return None;
        }
        if self.x + w + 1 > ATLAS {
            self.x = 1;
            self.y += self.row_h + 1;
            self.row_h = 0;
        }
        if self.y + h + 1 > ATLAS {
            return None;
        }
        let at = (self.x, self.y);
        self.x += w + 1;
        self.row_h = self.row_h.max(h);
        Some(at)
    }

    /// `style`: bit0 bold, bit1 italic, bit2 wide.
    pub fn get(&mut self, fonts: &mut Fonts, ch: char, style: u8) -> Option<Glyph> {
        if let Some(g) = self.map.get(&(ch, style)) {
            return *g;
        }
        let wide = style & 4 != 0;
        let (w, h, bitmap, ox, oy) = if let Some(bm) = procedural(ch, fonts, wide) {
            let cw = (fonts.cell_w * if wide { 2.0 } else { 1.0 }) as u32;
            (cw, fonts.cell_h as u32, bm, 0.0, 0.0)
        } else {
            let (px, baseline) = (fonts.px, fonts.baseline);
            let font = fonts.font_for(ch, style & 1 != 0, style & 2 != 0);
            let (m, bm) = font.rasterize(ch, px);
            if m.width == 0 || m.height == 0 {
                self.map.insert((ch, style), None);
                return None;
            }
            let ox = m.xmin as f32;
            let oy = baseline - (m.ymin as f32 + m.height as f32);
            (m.width as u32, m.height as u32, bm, ox, oy)
        };
        let (ax, ay) = match self.alloc(w, h) {
            Some(p) => p,
            None => {
                // Atlas full: start over (the renderer re-uploads lazily).
                self.clear();
                self.alloc(w, h)?
            }
        };
        let g = Glyph { ax, ay, w, h, ox, oy };
        self.uploads.push((g, bitmap));
        self.map.insert((ch, style), Some(g));
        Some(g)
    }
}

/// Draw box-drawing (U+2500..) and block elements as crisp cell-sized bitmaps.
fn procedural(ch: char, f: &Fonts, wide: bool) -> Option<Vec<u8>> {
    let w = (f.cell_w * if wide { 2.0 } else { 1.0 }) as usize;
    let h = f.cell_h as usize;
    let t = ((f.px / 14.0).round() as usize).max(1); // stroke thickness
    let mut bm = vec![0u8; w * h];
    let mut rect = |x0: usize, y0: usize, x1: usize, y1: usize| {
        for y in y0.min(h)..y1.min(h) {
            for x in x0.min(w)..x1.min(w) {
                bm[y * w + x] = 255;
            }
        }
    };
    let (cx, cy) = (w / 2 - t / 2, h / 2 - t / 2);
    // (up, down, left, right)
    let lines = match ch {
        '─' | '━' => Some((false, false, true, true)),
        '│' | '┃' => Some((true, true, false, false)),
        '┌' | '╭' => Some((false, true, false, true)),
        '┐' | '╮' => Some((false, true, true, false)),
        '└' | '╰' => Some((true, false, false, true)),
        '┘' | '╯' => Some((true, false, true, false)),
        '├' => Some((true, true, false, true)),
        '┤' => Some((true, true, true, false)),
        '┬' => Some((false, true, true, true)),
        '┴' => Some((true, false, true, true)),
        '┼' => Some((true, true, true, true)),
        '╴' => Some((false, false, true, false)),
        '╶' => Some((false, false, false, true)),
        '╵' => Some((true, false, false, false)),
        '╷' => Some((false, true, false, false)),
        _ => None,
    };
    if let Some((u, d, l, r)) = lines {
        let t = if matches!(ch, '━' | '┃') { t * 2 } else { t };
        if u {
            rect(cx, 0, cx + t, cy + t);
        }
        if d {
            rect(cx, cy, cx + t, h);
        }
        if l {
            rect(0, cy, cx + t, cy + t);
        }
        if r {
            rect(cx, cy, w, cy + t);
        }
        return Some(bm);
    }
    match ch {
        '█' => rect(0, 0, w, h),
        '▀' => rect(0, 0, w, h / 2),
        '▄' => rect(0, h / 2, w, h),
        '▌' => rect(0, 0, w / 2, h),
        '▐' => rect(w / 2, 0, w, h),
        '▁'..='▇' => {
            let n = ch as usize - '▁' as usize + 1;
            rect(0, h - h * n / 8, w, h);
        }
        '░' | '▒' | '▓' => {
            let v = match ch {
                '░' => 64,
                '▒' => 128,
                _ => 192,
            };
            bm.iter_mut().for_each(|p| *p = v);
        }
        _ => return None,
    }
    Some(bm)
}

/// "path#collection_index" of the system font CoreText picks for `ch`.
#[cfg(target_os = "macos")]
fn system_font_for(ch: char) -> Option<String> {
    use std::ffi::c_void;
    type Ref = *const c_void;
    #[repr(C)]
    struct CFRange {
        location: isize,
        length: isize,
    }
    #[link(name = "CoreText", kind = "framework")]
    unsafe extern "C" {
        static kCTFontURLAttribute: Ref;
        fn CTFontCreateWithName(name: Ref, size: f64, matrix: *const c_void) -> Ref;
        fn CTFontCreateForString(current: Ref, string: Ref, range: CFRange) -> Ref;
        fn CTFontCopyAttribute(font: Ref, attribute: Ref) -> Ref;
        fn CTFontCopyPostScriptName(font: Ref) -> Ref;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithBytes(alloc: Ref, bytes: *const u8, len: isize, encoding: u32, external: u8) -> Ref;
        fn CFStringGetCString(s: Ref, buf: *mut u8, size: isize, encoding: u32) -> u8;
        fn CFURLGetFileSystemRepresentation(url: Ref, resolve: u8, buf: *mut u8, len: isize) -> u8;
        fn CFRelease(r: Ref);
    }
    const UTF8: u32 = 0x0800_0100;
    unsafe fn cfstr(s: &str) -> Ref {
        unsafe { CFStringCreateWithBytes(std::ptr::null(), s.as_ptr(), s.len() as isize, UTF8, 0) }
    }
    unsafe {
        let name = cfstr("Menlo");
        let base = CTFontCreateWithName(name, 13.0, std::ptr::null());
        let mut buf = [0u8; 4];
        let text = cfstr(ch.encode_utf8(&mut buf));
        let len = ch.len_utf16() as isize;
        let font = CTFontCreateForString(base, text, CFRange { location: 0, length: len });
        CFRelease(text);
        CFRelease(base);
        CFRelease(name);
        if font.is_null() {
            return None;
        }
        let mut ps = [0u8; 256];
        let ps_ref = CTFontCopyPostScriptName(font);
        let ok = !ps_ref.is_null() && CFStringGetCString(ps_ref, ps.as_mut_ptr(), ps.len() as isize, UTF8) != 0;
        if !ps_ref.is_null() {
            CFRelease(ps_ref);
        }
        let url = CTFontCopyAttribute(font, kCTFontURLAttribute);
        CFRelease(font);
        if !ok || url.is_null() {
            return None;
        }
        let mut path = [0u8; 1024];
        let got = CFURLGetFileSystemRepresentation(url, 1, path.as_mut_ptr(), path.len() as isize) != 0;
        CFRelease(url);
        if !got {
            return None;
        }
        let ps = std::ffi::CStr::from_ptr(ps.as_ptr() as *const _).to_string_lossy().into_owned();
        let path = std::ffi::CStr::from_ptr(path.as_ptr() as *const _).to_string_lossy().into_owned();
        // LastResort draws placeholder boxes; color emoji are bitmaps we can't rasterize.
        if ps == "LastResort" || ps.starts_with("AppleColorEmoji") {
            return None;
        }
        Some(format!("{path}#{}", collection_index(&path, &ps)))
    }
}

#[cfg(not(target_os = "macos"))]
fn system_font_for(_ch: char) -> Option<String> {
    None
}

/// Index of the face named `ps` inside a .ttc collection (0 for single fonts).
#[cfg(target_os = "macos")]
fn collection_index(path: &str, ps: &str) -> u32 {
    let Ok(data) = std::fs::read(path) else { return 0 };
    let n = ttf_parser::fonts_in_collection(&data).unwrap_or(1);
    (0..n)
        .find(|&i| {
            ttf_parser::Face::parse(&data, i).is_ok_and(|f| {
                f.names().into_iter().any(|nm| {
                    nm.name_id == ttf_parser::name_id::POST_SCRIPT_NAME && nm.to_string().is_some_and(|s| s == ps)
                })
            })
        })
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    /// Every icon in a typical prompt/TUI resolves to a real glyph (skips if the
    /// Nerd Font symbols aren't installed on this machine).
    #[test]
    fn icons_resolve() {
        let nerd = dirs::home_dir().unwrap().join("Library/Fonts/SymbolsNerdFontMono-Regular.ttf");
        let mut f = super::Fonts::new(&crate::config::FontConfig::default(), 14.0, 2.0).unwrap();
        let mut chars = vec!['\u{23F5}', '\u{2714}', '─'];
        if nerd.exists() {
            chars.extend(['\u{E0A0}', '\u{F07B}', '\u{F113}', '\u{E7A8}']);
        }
        for ch in chars {
            let w = f.pick(ch, false, false);
            assert_ne!(f.face(w).lookup_glyph_index(ch), 0, "no glyph for U+{:04X}", ch as u32);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn finds_system_fallback() {
        // U+23F5 isn't in Menlo; CoreText should name some other installed font.
        let spec = super::system_font_for('\u{23F5}').expect("a system font covers U+23F5");
        assert!(!spec.contains("Menlo"), "{spec}");
        let f = super::load(&spec, 14.0).expect("loads");
        assert_ne!(f.lookup_glyph_index('\u{23F5}'), 0);
    }
}
