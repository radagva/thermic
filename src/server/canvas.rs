//! A cell grid the server composes the whole screen into.

use super::layout::Rect;
use crate::protocol::{Cell, F_SPACER, F_WIDE};
use crate::theme::Rgb;
use unicode_width::UnicodeWidthChar;

pub struct Canvas {
    pub cols: u16,
    pub rows: u16,
    pub cells: Vec<Cell>,
}

impl Canvas {
    pub fn new(cols: u16, rows: u16, fg: Rgb, bg: Rgb) -> Canvas {
        let blank = Cell { ch: ' ', fg, bg, flags: 0 };
        Canvas { cols, rows, cells: vec![blank; cols as usize * rows as usize] }
    }

    #[inline]
    pub fn put(&mut self, x: u16, y: u16, ch: char, fg: Rgb, bg: Rgb, flags: u8) {
        if x < self.cols && y < self.rows {
            self.cells[y as usize * self.cols as usize + x as usize] = Cell { ch, fg, bg, flags };
        }
    }

    pub fn fill(&mut self, r: Rect, fg: Rgb, bg: Rgb) {
        for y in r.y..r.bottom().min(self.rows) {
            for x in r.x..r.right().min(self.cols) {
                self.put(x, y, ' ', fg, bg, 0);
            }
        }
    }

    /// Draw text clipped to `max_x`; returns the x after the last cell written.
    pub fn text(&mut self, mut x: u16, y: u16, s: &str, fg: Rgb, bg: Rgb, flags: u8, max_x: u16) -> u16 {
        let max_x = max_x.min(self.cols);
        for ch in s.chars() {
            let w = ch.width().unwrap_or(0) as u16;
            if w == 0 {
                continue;
            }
            if x + w > max_x {
                break;
            }
            if w == 2 {
                self.put(x, y, ch, fg, bg, flags | F_WIDE);
                self.put(x + 1, y, ' ', fg, bg, F_SPACER);
            } else {
                self.put(x, y, ch, fg, bg, flags);
            }
            x += w;
        }
        x
    }

    /// Rounded single-line box (lazygit style) with the title set into the top
    /// border in its own color/flags (borders are often too faint to read text in).
    pub fn frame_titled(&mut self, r: Rect, fg: Rgb, bg: Rgb, title: &str, title_fg: Rgb, title_flags: u8) {
        if r.w < 2 || r.h < 2 {
            return;
        }
        let (x1, y1) = (r.right() - 1, r.bottom() - 1);
        for x in r.x..=x1 {
            self.put(x, r.y, '─', fg, bg, 0);
            self.put(x, y1, '─', fg, bg, 0);
        }
        for y in r.y..=y1 {
            self.put(r.x, y, '│', fg, bg, 0);
            self.put(x1, y, '│', fg, bg, 0);
        }
        self.put(r.x, r.y, '╭', fg, bg, 0);
        self.put(x1, r.y, '╮', fg, bg, 0);
        self.put(r.x, y1, '╰', fg, bg, 0);
        self.put(x1, y1, '╯', fg, bg, 0);
        if !title.is_empty() && r.w > 4 {
            self.text(r.x + 2, r.y, title, title_fg, bg, title_flags, x1 - 1);
        }
    }
}

pub fn str_width(s: &str) -> u16 {
    s.chars().map(|c| c.width().unwrap_or(0) as u16).sum()
}

/// Pick the box-drawing char for a divider cell from its neighbours.
pub fn junction(up: bool, down: bool, left: bool, right: bool) -> char {
    match (up, down, left, right) {
        (true, true, true, true) => '┼',
        (true, true, true, false) => '┤',
        (true, true, false, true) => '├',
        (false, true, true, true) => '┬',
        (true, false, true, true) => '┴',
        (_, _, false, false) => '│',
        (false, false, _, _) => '─',
        (false, true, false, true) => '┌',
        (false, true, true, false) => '┐',
        (true, false, false, true) => '└',
        (true, false, true, false) => '┘',
    }
}
