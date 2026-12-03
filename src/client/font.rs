//! Font loading, glyph rasterization (fontdue) and a shelf-packed glyph atlas.
//! Box-drawing and block characters are drawn procedurally so splits and
//! TUI borders join seamlessly regardless of line height.

use super::emoji::EmojiFont;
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
    /// Color emoji font, opened on first use (outer None = not tried yet).
    emoji: Option<Option<EmojiFont>>,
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
            emoji: None,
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

    fn emoji(&mut self) -> Option<&EmojiFont> {
        let px = self.px;
        self.emoji.get_or_insert_with(|| EmojiFont::new(px)).as_ref()
    }

    /// Whether `ch` should be drawn as a color emoji: wide (emoji presentation)
    /// characters the emoji font has, and anything only the emoji font has.
    fn wants_color(&mut self, ch: char, wide: bool) -> bool {
        if (ch as u32) < 0x80 || !self.emoji().is_some_and(|e| e.has(ch)) {
            return false;
        }
        if wide {
            return true;
        }
        let w = self.pick(ch, false, false);
        self.face(w).lookup_glyph_index(ch) == 0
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
    /// RGBA image drawn as is (emoji), instead of a coverage mask tinted with fg.
    pub color: bool,
}

pub struct Atlas {
    map: HashMap<(char, u8), Option<Glyph>>,
    x: u32,
    y: u32,
    row_h: u32,
    /// Pending uploads: (glyph, RGBA bitmap)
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
        let cw = (fonts.cell_w * if wide { 2.0 } else { 1.0 }) as u32;
        let chh = fonts.cell_h as u32;
        let mut color = false;
        let (w, h, bitmap, ox, oy) = if let Some(bm) = procedural(ch, fonts, wide) {
            (cw, fonts.cell_h as u32, bm, 0.0, 0.0)
        } else if fonts.wants_color(ch, wide)
            && let Some(bm) = fonts.emoji().and_then(|e| e.rasterize(ch, cw, chh))
        {
            color = true;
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
        let g = Glyph { ax, ay, w, h, ox, oy, color };
        let rgba = if color { bitmap } else { bitmap.iter().flat_map(|&a| [255, 255, 255, a]).collect() };
        self.uploads.push((g, rgba));
        self.map.insert((ch, style), Some(g));
        Some(g)
    }
}

/// Arm weights (up, down, left, right) of U+2500..=U+257F: 0 none, 1 light,
/// 2 heavy, 3 double. Empty entries (dashed, arcs, diagonals) are drawn apart.
const BOX_ARMS: [&str; 128] = [
    "0011", "0022", "1100", "2200", "", "", "", "", "", "", "", "", // ─━│┃ ┄┅┆┇┈┉┊┋
    "0101", "0102", "0201", "0202", "0110", "0120", "0210", "0220", // ┌┍┎┏┐┑┒┓
    "1001", "1002", "2001", "2002", "1010", "1020", "2010", "2020", // └┕┖┗┘┙┚┛
    "1101", "1102", "2101", "1201", "2201", "2102", "1202", "2202", // ├┝┞┟┠┡┢┣
    "1110", "1120", "2110", "1210", "2210", "2120", "1220", "2220", // ┤┥┦┧┨┩┪┫
    "0111", "0121", "0112", "0122", "0211", "0221", "0212", "0222", // ┬┭┮┯┰┱┲┳
    "1011", "1021", "1012", "1022", "2011", "2021", "2012", "2022", // ┴┵┶┷┸┹┺┻
    "1111", "1121", "1112", "1122", "2111", "1211", "2211", "2121", // ┼┽┾┿╀╁╂╃
    "2112", "1221", "1212", "2122", "1222", "2221", "2212", "2222", // ╄╅╆╇╈╉╊╋
    "", "", "", "", // ╌╍╎╏
    "0033", "3300", "0103", "0301", "0303", "0130", "0310", "0330", // ═║╒╓╔╕╖╗
    "1003", "3001", "3003", "1030", "3010", "3030", "1103", "3301", // ╘╙╚╛╜╝╞╟
    "3303", "1130", "3310", "3330", "0133", "0311", "0333", "1033", // ╠╡╢╣╤╥╦╧
    "3011", "3033", "1133", "3311", "3333", // ╨╩╪╫╬
    "", "", "", "", "", "", "", // ╭╮╯╰╱╲╳
    "0010", "1000", "0001", "0100", "0020", "2000", "0002", "0200", // ╴╵╶╷╸╹╺╻
    "0012", "1200", "0021", "2100", // ╼╽╾╿
];

/// A cell-sized coverage bitmap with clipped, integer-pixel drawing.
struct Canvas {
    w: i32,
    h: i32,
    px: Vec<u8>,
}

impl Canvas {
    fn set(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, v: u8) {
        for y in y0.max(0)..y1.min(self.h) {
            for x in x0.max(0)..x1.min(self.w) {
                self.px[(y * self.w + x) as usize] = v;
            }
        }
    }
    fn fill(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        self.set(x0, y0, x1, y1, 255);
    }
    fn clear(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        self.set(x0, y0, x1, y1, 0);
    }
    /// Antialiased stroke of half-width `half` around the set where `dist` is 0.
    fn stroke(&mut self, half: f32, dist: impl Fn(f32, f32) -> f32) {
        for y in 0..self.h {
            for x in 0..self.w {
                let cov = (half + 0.5 - dist(x as f32 + 0.5, y as f32 + 0.5)).clamp(0.0, 1.0);
                let p = &mut self.px[(y * self.w + x) as usize];
                *p = (*p).max((cov * 255.0).round() as u8);
            }
        }
    }
}

fn seg_dist(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let (dx, dy) = (bx - ax, by - ay);
    let k = (((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy).max(1e-6)).clamp(0.0, 1.0);
    ((px - ax - k * dx).powi(2) + (py - ay - k * dy).powi(2)).sqrt()
}

/// Draw box-drawing (U+2500..U+257F), block elements (U+2580..U+259F) and
/// sextants (U+1FB00..U+1FB3B) as cell-sized bitmaps. Font glyphs for these
/// rarely fill the cell (especially with line_height > 1), which leaves gaps
/// between rows in borders, logos and TUI art.
fn procedural(ch: char, f: &Fonts, wide: bool) -> Option<Vec<u8>> {
    let cp = ch as u32;
    if !matches!(cp, 0x2500..=0x259F | 0x1FB00..=0x1FB3B) {
        return None;
    }
    let w = (f.cell_w * if wide { 2.0 } else { 1.0 }) as i32;
    let h = f.cell_h as i32;
    let t = ((f.px / 14.0).round() as i32).max(1); // light stroke thickness
    let mut c = Canvas { w, h, px: vec![0u8; (w * h) as usize] };
    let (mx, my) = (w / 2, h / 2);
    // Pixel span of a stroke of weight `wt` centred on `m` (double: both lines).
    let span = |m: i32, wt: u8| -> (i32, i32) {
        let b = m - t / 2;
        match wt {
            3 => (b - t, b + 2 * t),
            2 => (m - t, m + t),
            _ => (b, b + t),
        }
    };
    let center = |m: i32| (span(m, 1).0 + span(m, 1).1) as f32 / 2.0;
    match cp {
        0x2500..=0x257F => {
            let arms = BOX_ARMS[(cp - 0x2500) as usize].as_bytes();
            if arms.len() == 4 {
                let [u, d, l, r] = [arms[0] - b'0', arms[1] - b'0', arms[2] - b'0', arms[3] - b'0'];
                draw_box(&mut c, [u, d, l, r], t, &span);
                return Some(c.px);
            }
            match cp {
                // Dashed: (horizontal, heavy, segments)
                0x2504..=0x250B | 0x254C..=0x254F => {
                    let (i, n) = if cp >= 0x254C {
                        (cp - 0x254C, 2)
                    } else {
                        ((cp - 0x2504) % 4, if cp < 0x2508 { 3 } else { 4 })
                    };
                    let (horiz, wt) = (i < 2, if i % 2 == 1 { 2 } else { 1 });
                    let len = if horiz { w } else { h };
                    let gap = (len / n / 4).max(1);
                    for k in 0..n {
                        let (s, e) = (k * len / n + gap / 2, (k + 1) * len / n - (gap - gap / 2));
                        if horiz {
                            let (y0, y1) = span(my, wt);
                            c.fill(s, y0, e, y1);
                        } else {
                            let (x0, x1) = span(mx, wt);
                            c.fill(x0, s, x1, e);
                        }
                    }
                }
                // Rounded corners ╭╮╯╰: (towards x, towards y)
                0x256D..=0x2570 => {
                    let (sx, sy) = [(1.0, 1.0), (-1.0, 1.0), (-1.0, -1.0), (1.0, -1.0)][(cp - 0x256D) as usize];
                    let (cx, cy) = (center(mx), center(my));
                    let r = (w.min(h) as f32 / 2.0).min(if sx > 0.0 { w as f32 - cx } else { cx });
                    let (ox, oy) = (cx + sx * r, cy + sy * r);
                    let ey = if sy > 0.0 { h as f32 + 1.0 } else { -1.0 };
                    let ex = if sx > 0.0 { w as f32 + 1.0 } else { -1.0 };
                    c.stroke(t as f32 / 2.0, |px, py| {
                        let (qx, qy) = (px - ox, py - oy);
                        let arc = if qx * sx <= 0.0 && qy * sy <= 0.0 {
                            ((qx * qx + qy * qy).sqrt() - r).abs()
                        } else {
                            f32::INFINITY
                        };
                        arc.min(seg_dist(px, py, cx, oy, cx, ey)).min(seg_dist(px, py, ox, cy, ex, cy))
                    });
                }
                // Diagonals ╱╲╳, corner to corner so they join across cells.
                _ => {
                    let (wf, hf) = (w as f32, h as f32);
                    let len = (wf * wf + hf * hf).sqrt();
                    let rising = move |px: f32, py: f32| (hf * px + wf * py - wf * hf).abs() / len;
                    let falling = move |px: f32, py: f32| (hf * px - wf * py).abs() / len;
                    let half = t as f32 / 2.0;
                    match cp {
                        0x2571 => c.stroke(half, rising),
                        0x2572 => c.stroke(half, falling),
                        _ => c.stroke(half, |x, y| rising(x, y).min(falling(x, y))),
                    }
                }
            }
        }
        0x2580 => c.fill(0, 0, w, h / 2),
        0x2581..=0x2588 => {
            let n = (cp - 0x2580) as i32;
            c.fill(0, h - (h * n + 4) / 8, w, h);
        }
        0x2589..=0x258F => {
            let n = (0x2590 - cp) as i32;
            c.fill(0, 0, ((w * n + 4) / 8).max(1), h);
        }
        0x2590 => c.fill(w / 2, 0, w, h),
        0x2591..=0x2593 => c.px.iter_mut().for_each(|p| *p = [64, 128, 192][(cp - 0x2591) as usize]),
        0x2594 => c.fill(0, 0, w, ((h + 4) / 8).max(1)),
        0x2595 => c.fill(w - ((w + 4) / 8).max(1), 0, w, h),
        // Quadrants ▖▗▘▙▚▛▜▝▞▟: bits UL=1 UR=2 LL=4 LR=8.
        0x2596..=0x259F => {
            let q = [4, 8, 1, 13, 9, 7, 11, 2, 6, 14][(cp - 0x2596) as usize];
            for (bit, x0, y0, x1, y1) in [(1, 0, 0, mx, my), (2, mx, 0, w, my), (4, 0, my, mx, h), (8, mx, my, w, h)] {
                if q & bit != 0 {
                    c.fill(x0, y0, x1, y1);
                }
            }
        }
        // Sextants: 2x3 grid, bit k = row k/2, column k%2; the two full-column
        // patterns (▌▐) are skipped by the encoding.
        _ => {
            let mut v = cp - 0x1FB00 + 1;
            if v >= 21 {
                v += 1;
            }
            if v >= 42 {
                v += 1;
            }
            let rows = [0, h / 3, h * 2 / 3, h];
            for k in 0..6 {
                if v & (1 << k) != 0 {
                    let (col, row) = (k % 2, k / 2);
                    let (x0, x1) = if col == 0 { (0, mx) } else { (mx, w) };
                    c.fill(x0, rows[row], x1, rows[row + 1]);
                }
            }
        }
    }
    Some(c.px)
}

/// Lines from the cell centre to each edge with the given weights, joined so
/// light/heavy/double strokes meet the way fonts draw them.
fn draw_box(c: &mut Canvas, [u, d, l, r]: [u8; 4], t: i32, span: &impl Fn(i32, u8) -> (i32, i32)) {
    let (w, h) = (c.w, c.h);
    let (mx, my) = (w / 2, h / 2);
    let union = |m: i32, a: u8, b: u8| match (a, b) {
        (0, 0) => None,
        (0, x) | (x, 0) => Some(span(m, x)),
        (x, y) => {
            let (p, q) = (span(m, x), span(m, y));
            Some((p.0.min(q.0), p.1.max(q.1)))
        }
    };
    let single = |a: u8| a == 1 || a == 2;
    let (gx, gy) = (span(mx, 1), span(my, 1)); // gap between double lines
    let vx = union(mx, u, d);
    let hy = union(my, l, r);

    // Vertical arms reach across the horizontal strokes, except a single line
    // meeting a double line that runs through: it stops at the nearer line.
    let (top_end, bot_start) = match hy {
        None => {
            let s = span(my, u.max(d));
            (s.1, s.0)
        }
        Some((lo, hi)) if l == 3 && r == 3 && u != 3 && d != 3 => (lo + t, hi - t),
        Some((lo, hi)) => (hi, lo),
    };
    let (left_end, right_start) = match vx {
        None => {
            let s = span(mx, l.max(r));
            (s.1, s.0)
        }
        Some((lo, hi)) if u == 3 && d == 3 && l != 3 && r != 3 => (lo + t, hi - t),
        Some((lo, hi)) => (hi, lo),
    };
    if u != 0 {
        let (x0, x1) = span(mx, u);
        c.fill(x0, 0, x1, top_end);
    }
    if d != 0 {
        let (x0, x1) = span(mx, d);
        c.fill(x0, bot_start, x1, h);
    }
    if l != 0 {
        let (y0, y1) = span(my, l);
        c.fill(0, y0, left_end, y1);
    }
    if r != 0 {
        let (y0, y1) = span(my, r);
        c.fill(right_start, y0, w, y1);
    }

    // Hollow out double arms. The gap runs through the centre unless a single
    // line crosses there (or turns a corner into it).
    if u == 3 || d == 3 {
        let keep = (single(l) && single(r)) || ((single(l) || single(r)) && !(u != 0 && d != 0));
        let (te, bs) = if keep { (gy.0, gy.1) } else { (gy.1, gy.0) };
        if u == 3 {
            c.clear(gx.0, 0, gx.1, te);
        }
        if d == 3 {
            c.clear(gx.0, bs, gx.1, h);
        }
    }
    if l == 3 || r == 3 {
        let keep = (single(u) && single(d)) || ((single(u) || single(d)) && !(l != 0 && r != 0));
        let (le, rs) = if keep { (gx.0, gx.1) } else { (gx.1, gx.0) };
        if l == 3 {
            c.clear(0, gy.0, le, gy.1);
        }
        if r == 3 {
            c.clear(rs, gy.0, w, gy.1);
        }
    }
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

    /// Glyphs that continue into the next row/column must touch that cell edge,
    /// otherwise borders and logos show seams (with line_height > 1 especially).
    #[test]
    fn procedural_glyphs_reach_cell_edges() {
        let cfg = crate::config::FontConfig::default();
        let f = super::Fonts::new(&cfg, 14.0, 2.0).unwrap();
        let (w, h) = (f.cell_w as usize, f.cell_h as usize);
        let at = |bm: &[u8], x: usize, y: usize| bm[y * w + x] > 0;
        let row_has = |bm: &[u8], y: usize| (0..w).any(|x| at(bm, x, y));
        let col_has = |bm: &[u8], x: usize| (0..h).any(|y| at(bm, x, y));
        for ch in "│┃║▌▐▏▎▍█▛▜▙▟╳╲╱".chars() {
            let bm = super::procedural(ch, &f, false).unwrap_or_else(|| panic!("{ch} not procedural"));
            assert!(row_has(&bm, 0) && row_has(&bm, h - 1), "{ch} has a vertical seam");
        }
        for ch in "─━═▀▄█▛▜▙▟╳╲╱".chars() {
            let bm = super::procedural(ch, &f, false).unwrap();
            assert!(col_has(&bm, 0) && col_has(&bm, w - 1), "{ch} has a horizontal seam");
        }
        // Double lines stay two lines; ╬ keeps its centre open.
        let bm = super::procedural('║', &f, false).unwrap();
        assert!(!at(&bm, w / 2, h / 2));
        let bm = super::procedural('╬', &f, false).unwrap();
        assert!(!at(&bm, w / 2, h / 2));
        // Dump every glyph as a BMP grid for eyeballing: PROC_DUMP=/path/out.bmp
        if let Ok(out) = std::env::var("PROC_DUMP") {
            let chars: Vec<char> = (0x2500..=0x259F).chain(0x1FB00..=0x1FB3B).filter_map(char::from_u32).collect();
            let (cols, pad) = (16, 4);
            let rows = chars.len().div_ceil(cols);
            let (iw, ih) = (cols * (w + pad), rows * (h + pad));
            let mut img = vec![40u8; iw * ih];
            for (i, ch) in chars.iter().enumerate() {
                let bm = super::procedural(*ch, &f, false).unwrap();
                let (ox, oy) = ((i % cols) * (w + pad), (i / cols) * (h + pad));
                for y in 0..h {
                    for x in 0..w {
                        img[(oy + y) * iw + ox + x] = 70u8.max(bm[y * w + x]);
                    }
                }
            }
            let stride = (iw * 3).div_ceil(4) * 4;
            let size = 54 + stride * ih;
            let mut b = Vec::with_capacity(size);
            b.extend(b"BM");
            for v in [size as u32, 0, 54, 40, iw as u32, ih as u32] {
                b.extend(v.to_le_bytes());
            }
            b.extend(1u16.to_le_bytes());
            b.extend(24u16.to_le_bytes());
            b.extend([0u8; 24]);
            for y in (0..ih).rev() {
                for x in 0..iw {
                    b.extend([img[y * iw + x]; 3]);
                }
                b.extend(vec![0u8; stride - iw * 3]);
            }
            std::fs::write(out, b).unwrap();
        }
    }
}
