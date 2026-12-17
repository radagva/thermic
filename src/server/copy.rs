//! Vim-style copy/history mode on top of alacritty_terminal's vi mode.

use super::*;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Boundary, Column, Direction, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::search::RegexSearch;
use alacritty_terminal::term::Term;
use alacritty_terminal::vi_mode::ViMotion;
use alacritty_terminal::vte::ansi::{Color, NamedColor};

pub(super) fn vi_scroll<T: alacritty_terminal::event::EventListener>(term: &mut Term<T>, lines: i32) {
    let old = term.grid().display_offset() as i32;
    term.scroll_display(Scroll::Delta(lines));
    let moved = term.grid().display_offset() as i32 - old;
    // At the edge of history keep moving the cursor like vim does.
    let rest = lines - moved;
    let cur = term.vi_mode_cursor;
    term.vi_mode_cursor = cur.scroll(term, moved);
    if rest != 0 {
        let mut p = term.vi_mode_cursor.point;
        p.line = (p.line - rest).grid_clamp(term, Boundary::Grid);
        term.vi_mode_cursor.point = p;
    }
    let p = term.vi_mode_cursor.point;
    if let Some(sel) = term.selection.as_mut().filter(|s| !s.is_empty()) {
        sel.update(p, Side::Left);
        sel.include_all();
    }
}

fn toggle_selection<T: alacritty_terminal::event::EventListener>(term: &mut Term<T>, ty: SelectionType) {
    let p = term.vi_mode_cursor.point;
    match term.selection.as_mut() {
        Some(s) if s.ty == ty => term.selection = None,
        Some(s) => s.ty = ty,
        None => {
            let mut s = Selection::new(ty, p, Side::Left);
            s.include_all();
            term.selection = Some(s);
        }
    }
}

fn is_scrollbar_glyph(c: char) -> bool {
    matches!(
        c,
        '│' | '┃'
            | '║'
            | '┆'
            | '┇'
            | '┊'
            | '┋'
            | '╎'
            | '╏'
            | '╵'
            | '╷'
            | '╹'
            | '╻'
            | '╽'
            | '╿'
            | '█'
            | '▉'
            | '▊'
            | '▋'
            | '▌'
            | '▍'
            | '▎'
            | '▏'
            | '▐'
            | '▕'
            | '░'
            | '▒'
            | '▓'
            | '▀'
            | '▄'
    )
}

/// Detect a 1-column left-edge TUI scrollbar (glyphs or colored space track/thumb)
/// at column 0 of the visible terminal grid.
fn has_left_scrollbar<T: alacritty_terminal::event::EventListener>(term: &Term<T>) -> bool {
    let rows = term.screen_lines();
    let cols = term.columns();
    if rows == 0 || cols < 2 {
        return false;
    }
    let grid = term.grid();
    let off = grid.display_offset() as i32;
    let mut marks = 0usize;
    let mut has_content = false;
    for r in 0..rows {
        let line = Line(r as i32 - off);
        let c0 = &grid[line][Column(0)];
        let is_bg_bar = c0.c == ' ' && c0.bg != Color::Named(NamedColor::Background);
        if is_scrollbar_glyph(c0.c) || is_bg_bar {
            marks += 1;
        } else if c0.c != ' ' {
            return false;
        }
        if !has_content {
            for col in 1..cols {
                if grid[line][Column(col)].c != ' ' {
                    has_content = true;
                    break;
                }
            }
        }
    }
    has_content && marks >= 2
}

/// Strip a left-edge TUI scrollbar column (if present) and remove trailing spaces
/// and trailing empty lines from yanked text.
fn clean_yank(text: &str, strip_col0: bool, skip_first_line: bool) -> String {
    let mut lines: Vec<&str> = text.lines().collect();
    while lines.last().is_some_and(|l| l.trim_end().is_empty()) {
        lines.pop();
    }
    if lines.is_empty() {
        return String::new();
    }

    // Also detect glyph-based left scrollbars directly from the yanked text
    // (e.g. if the selection spanned scrollback above the visible viewport).
    let mut has_glyph = false;
    let glyph_col = lines
        .iter()
        .enumerate()
        .filter(|(i, l)| !l.is_empty() && !(skip_first_line && *i == 0))
        .all(|(_, l)| {
            let Some(first) = l.chars().next() else { return true };
            if is_scrollbar_glyph(first) {
                has_glyph = true;
                true
            } else {
                first == ' '
            }
        });
    let strip = strip_col0 || (glyph_col && has_glyph);

    let cleaned: Vec<&str> = lines
        .into_iter()
        .enumerate()
        .map(|(i, l)| {
            let l = if strip && !(skip_first_line && i == 0) {
                if let Some(first) = l.chars().next() {
                    &l[first.len_utf8()..]
                } else {
                    l
                }
            } else {
                l
            };
            l.trim_end()
        })
        .collect();

    cleaned.join("\n")
}

fn yank_selection<T: alacritty_terminal::event::EventListener>(term: &Term<T>) -> Option<String> {
    let raw = term.selection_to_string()?;
    let strip_col0 = has_left_scrollbar(term);
    let skip_first = term.selection.as_ref().is_some_and(|s| {
        s.ty == SelectionType::Simple && s.to_range(term).is_some_and(|r| r.start.column.0 > 0)
    });
    Some(clean_yank(&raw, strip_col0, skip_first))
}

fn exit_copy<T: alacritty_terminal::event::EventListener>(term: &mut Term<T>) {
    term.selection = None;
    if term.mode().contains(TermMode::VI) {
        term.toggle_vi_mode();
    }
    term.scroll_display(Scroll::Bottom);
}

fn search_jump<T: alacritty_terminal::event::EventListener>(
    term: &mut Term<T>,
    re: &mut RegexSearch,
    forward: bool,
) -> bool {
    let p = term.vi_mode_cursor.point;
    let (origin, dir) = if forward {
        (p.add(term, Boundary::None, 1), Direction::Right)
    } else {
        (p.sub(term, Boundary::None, 1), Direction::Left)
    };
    match term.search_next(re, origin, dir, Side::Left, None) {
        Some(m) => {
            term.vi_goto_point(*m.start());
            true
        }
        None => false,
    }
}

impl Server {
    pub(super) fn copy_key(&mut self, cid: u64, pid: u64, key: Key) {
        let pending_g = self.clients.get_mut(&cid).map(|c| std::mem::take(&mut c.pending_g)).unwrap_or(false);
        let Some(pane) = self.panes.get_mut(&pid) else { return };
        let arc = pane.term.clone();
        let mut term = arc.lock();
        let ctrl = key.mods.ctrl;
        let half = (pane.rows / 2).max(1) as i32;
        let full = pane.rows.max(1) as i32;
        // Full-screen apps (copilot, less...) keep their history to themselves: scrolling past
        // the screen asks the app to scroll, aimed at the middle of the pane.
        let alt = term.mode().contains(TermMode::ALT_SCREEN);
        let center = (pane.cols / 2 + 1, pane.rows / 2 + 1);
        let mut to_app: Vec<u8> = vec![];
        let mut scroll = |term: &mut Term<_>, lines: i32| match alt {
            true => to_app.extend(app_scroll_bytes(*term.mode(), center.0, center.1, lines).unwrap_or_default()),
            false => vi_scroll(term, lines),
        };
        let line = term.vi_mode_cursor.point.line.0;
        let bottom = term.screen_lines() as i32 - 1;
        let mut msg = None;
        let mut prompt = None;
        let motion = |m| Some(m);
        let mv: Option<ViMotion> = match key.code {
            KeyCode::Char('h') | KeyCode::Named(Named::Left) if !ctrl => motion(ViMotion::Left),
            KeyCode::Char('j') | KeyCode::Named(Named::Down) if !ctrl => motion(ViMotion::Down),
            KeyCode::Char('k') | KeyCode::Named(Named::Up) if !ctrl => motion(ViMotion::Up),
            KeyCode::Char('l') | KeyCode::Named(Named::Right) if !ctrl => motion(ViMotion::Right),
            KeyCode::Char('w') if !ctrl => motion(ViMotion::SemanticRight),
            KeyCode::Char('b') if !ctrl => motion(ViMotion::SemanticLeft),
            KeyCode::Char('e') if !ctrl => motion(ViMotion::SemanticRightEnd),
            KeyCode::Char('W') => motion(ViMotion::WordRight),
            KeyCode::Char('B') => motion(ViMotion::WordLeft),
            KeyCode::Char('E') => motion(ViMotion::WordRightEnd),
            KeyCode::Char('0') | KeyCode::Named(Named::Home) => motion(ViMotion::First),
            KeyCode::Char('^') => motion(ViMotion::FirstOccupied),
            KeyCode::Char('$') | KeyCode::Named(Named::End) => motion(ViMotion::Last),
            KeyCode::Char('H') => motion(ViMotion::High),
            KeyCode::Char('M') => motion(ViMotion::Middle),
            KeyCode::Char('L') => motion(ViMotion::Low),
            KeyCode::Char('{') => motion(ViMotion::ParagraphUp),
            KeyCode::Char('}') => motion(ViMotion::ParagraphDown),
            KeyCode::Char('%') => motion(ViMotion::Bracket),
            _ => None,
        };
        if alt && mv == Some(ViMotion::Up) && line <= 0 {
            scroll(&mut term, 1);
        } else if alt && mv == Some(ViMotion::Down) && line >= bottom {
            scroll(&mut term, -1);
        } else if let Some(m) = mv {
            term.vi_motion(m);
        } else {
            match key.code {
                KeyCode::Named(Named::Escape) if term.selection.is_some() => term.selection = None,
                KeyCode::Char('q') | KeyCode::Named(Named::Escape) => exit_copy(&mut term),
                KeyCode::Char('c') if ctrl => exit_copy(&mut term),
                KeyCode::Char('u') if ctrl => scroll(&mut term, half),
                KeyCode::Char('d') if ctrl => scroll(&mut term, -half),
                KeyCode::Char('b') if ctrl => scroll(&mut term, full),
                KeyCode::Named(Named::PageUp) => scroll(&mut term, full),
                KeyCode::Char('f') if ctrl => scroll(&mut term, -full),
                KeyCode::Named(Named::PageDown) => scroll(&mut term, -full),
                KeyCode::Char('y') if ctrl => scroll(&mut term, 1),
                KeyCode::Char('e') if ctrl => scroll(&mut term, -1),
                KeyCode::Char('g') if !ctrl => {
                    if pending_g {
                        let p = Point::new(term.topmost_line(), Column(0));
                        term.vi_goto_point(p);
                    } else if let Some(c) = self.clients.get_mut(&cid) {
                        c.pending_g = true;
                    }
                }
                KeyCode::Char('G') => {
                    let p = Point::new(term.bottommost_line(), Column(0));
                    term.vi_goto_point(p);
                }
                KeyCode::Char('v') if ctrl => toggle_selection(&mut term, SelectionType::Block),
                KeyCode::Char('v') => toggle_selection(&mut term, SelectionType::Simple),
                KeyCode::Char('V') => toggle_selection(&mut term, SelectionType::Lines),
                KeyCode::Char('y') | KeyCode::Named(Named::Enter) => {
                    if let Some(text) = yank_selection(&term) {
                        clipboard_set(&text);
                        msg = Some(format!("copied {} chars", text.chars().count()));
                    }
                    exit_copy(&mut term);
                }
                KeyCode::Char('Y') => {
                    // Yank the current line.
                    let p = term.vi_mode_cursor.point;
                    let mut s = Selection::new(SelectionType::Lines, p, Side::Left);
                    s.include_all();
                    term.selection = Some(s);
                    if let Some(text) = yank_selection(&term) {
                        clipboard_set(&text);
                        msg = Some("copied line".to_string());
                    }
                    exit_copy(&mut term);
                }
                KeyCode::Char('/') => prompt = Some((PromptKind::SearchForward, "search ↓")),
                KeyCode::Char('?') => prompt = Some((PromptKind::SearchBackward, "search ↑")),
                KeyCode::Char('n') | KeyCode::Char('N') => {
                    let fwd = key.code == KeyCode::Char('n');
                    if let Some((pat, re)) = pane.search.as_mut() {
                        if !search_jump(&mut term, re, fwd) {
                            msg = Some(format!("pattern not found: {pat}"));
                        }
                    }
                }
                _ => {}
            }
        }
        drop(term);
        if !to_app.is_empty() {
            pane.write(to_app);
        }
        if let Some(m) = msg {
            self.message(cid, m);
        }
        if let Some((kind, label)) = prompt {
            self.open_prompt(cid, kind, label, String::new());
        }
        self.mark_pane_dirty(pid);
        if let Some(c) = self.clients.get_mut(&cid) {
            c.dirty = true;
        }
    }

    pub(super) fn copy_search_start(&mut self, cid: u64, pat: &str, forward: bool) {
        if pat.is_empty() {
            return;
        }
        let Some(sid) = self.client_session(cid) else { return };
        let Some(pid) = self.focused(sid) else { return };
        let Some(pane) = self.panes.get_mut(&pid) else { return };
        let mut re = match RegexSearch::new(pat) {
            Ok(r) => r,
            Err(e) => return self.message(cid, format!("bad regex: {e}")),
        };
        let found = {
            let mut term = pane.term.lock();
            search_jump(&mut term, &mut re, forward)
        };
        pane.search = Some((pat.to_string(), re));
        if !found {
            self.message(cid, format!("pattern not found: {pat}"));
        }
        self.mark_pane_dirty(pid);
    }
}

#[cfg(test)]
mod tests {
    use super::clean_yank;

    #[test]
    fn strips_left_scrollbar_and_trailing_empty_content() {
        let raw = "█  hello world   \n█  foo bar\n   baz   \n   \n\n";
        assert_eq!(clean_yank(raw, false, false), "  hello world\n  foo bar\n  baz");
    }

    #[test]
    fn strips_colored_space_scrollbar_with_simple_selection() {
        let raw = "  hello world   \n   foo bar\n   baz   \n";
        assert_eq!(clean_yank(raw, true, true), "  hello world\n  foo bar\n  baz");
    }

    #[test]
    fn preserves_normal_code_without_scrollbar() {
        let raw = "fn main() {   \n    println!(\"hi\");  \n}\n\n";
        assert_eq!(clean_yank(raw, false, false), "fn main() {\n    println!(\"hi\");\n}");
    }
}
