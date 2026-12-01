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

pub struct Fonts {
    pub regular: Font,
    pub bold: Option<Font>,
    pub italic: Option<Font>,
    pub fallback: Vec<Font>,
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
        let mut fallback: Vec<Font> = cfg.fallback.iter().filter_map(|f| load(f, px)).collect();
        fallback.extend(FALLBACK_CANDIDATES.iter().filter_map(|c| load(c, px)));

        let m = regular.metrics('M', px);
        let cell_w = m.advance_width.round().max(1.0);
        let lm = regular.horizontal_line_metrics(px).expect("font has no horizontal metrics");
        let natural = lm.ascent - lm.descent;
        let cell_h = (natural * cfg.line_height.max(0.8)).round().max(1.0);
        let baseline = ((cell_h - natural) / 2.0 + lm.ascent).round();
        Ok(Fonts { regular, bold, italic, fallback, px, cell_w, cell_h, baseline })
    }

    fn font_for(&self, ch: char, bold: bool, italic: bool) -> &Font {
        let primary = match (bold, italic) {
            (true, _) => self.bold.as_ref().unwrap_or(&self.regular),
            (false, true) => self.italic.as_ref().unwrap_or(&self.regular),
            _ => &self.regular,
        };
        if primary.lookup_glyph_index(ch) != 0 {
            return primary;
        }
        if self.regular.lookup_glyph_index(ch) != 0 {
            return &self.regular;
        }
        self.fallback.iter().find(|f| f.lookup_glyph_index(ch) != 0).unwrap_or(&self.regular)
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
    pub fn get(&mut self, fonts: &Fonts, ch: char, style: u8) -> Option<Glyph> {
        if let Some(g) = self.map.get(&(ch, style)) {
            return *g;
        }
        let wide = style & 4 != 0;
        let (w, h, bitmap, ox, oy) = if let Some(bm) = procedural(ch, fonts, wide) {
            let cw = (fonts.cell_w * if wide { 2.0 } else { 1.0 }) as u32;
            (cw, fonts.cell_h as u32, bm, 0.0, 0.0)
        } else {
            let font = fonts.font_for(ch, style & 1 != 0, style & 2 != 0);
            let (m, bm) = font.rasterize(ch, fonts.px);
            if m.width == 0 || m.height == 0 {
                self.map.insert((ch, style), None);
                return None;
            }
            let ox = m.xmin as f32;
            let oy = fonts.baseline - (m.ymin as f32 + m.height as f32);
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
