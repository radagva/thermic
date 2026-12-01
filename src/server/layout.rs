//! Binary split tree for panes inside a window.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Dir {
    /// Children side by side (vertical divider).
    Horizontal,
    /// Children stacked (horizontal divider).
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

impl Rect {
    pub fn new(x: u16, y: u16, w: u16, h: u16) -> Rect {
        Rect { x, y, w, h }
    }
    pub fn right(&self) -> u16 {
        self.x + self.w
    }
    pub fn bottom(&self) -> u16 {
        self.y + self.h
    }
}

#[derive(Clone, Debug)]
pub enum Node {
    Leaf(u64),
    Split { dir: Dir, ratio: f32, a: Box<Node>, b: Box<Node> },
}

/// A divider line: cells the renderer draws as box-drawing characters.
#[derive(Clone, Copy, Debug)]
pub struct Divider {
    pub x: u16,
    pub y: u16,
    pub len: u16,
    pub vertical: bool,
}

impl Node {
    pub fn layout(&self, r: Rect, out: &mut Vec<(u64, Rect)>, divs: &mut Vec<Divider>) {
        match self {
            Node::Leaf(id) => out.push((*id, r)),
            Node::Split { dir, ratio, a, b } => match dir {
                Dir::Horizontal if r.w >= 3 => {
                    let wa = (((r.w - 1) as f32) * ratio).round().clamp(1.0, (r.w - 2) as f32) as u16;
                    a.layout(Rect::new(r.x, r.y, wa, r.h), out, divs);
                    divs.push(Divider { x: r.x + wa, y: r.y, len: r.h, vertical: true });
                    b.layout(Rect::new(r.x + wa + 1, r.y, r.w - wa - 1, r.h), out, divs);
                }
                Dir::Vertical if r.h >= 3 => {
                    let ha = (((r.h - 1) as f32) * ratio).round().clamp(1.0, (r.h - 2) as f32) as u16;
                    a.layout(Rect::new(r.x, r.y, r.w, ha), out, divs);
                    divs.push(Divider { x: r.x, y: r.y + ha, len: r.w, vertical: false });
                    b.layout(Rect::new(r.x, r.y + ha + 1, r.w, r.h - ha - 1), out, divs);
                }
                // Too small to split visibly: give everything to `a`, `b` gets a 1x1 hidden rect.
                _ => {
                    a.layout(r, out, divs);
                    b.layout(Rect::new(r.x, r.y, 1, 1), out, divs);
                }
            },
        }
    }

    pub fn contains(&self, id: u64) -> bool {
        match self {
            Node::Leaf(x) => *x == id,
            Node::Split { a, b, .. } => a.contains(id) || b.contains(id),
        }
    }

    pub fn panes(&self) -> Vec<u64> {
        let mut v = vec![];
        self.collect(&mut v);
        v
    }

    fn collect(&self, v: &mut Vec<u64>) {
        match self {
            Node::Leaf(x) => v.push(*x),
            Node::Split { a, b, .. } => {
                a.collect(v);
                b.collect(v);
            }
        }
    }

    /// Replace leaf `target` with a split of (target, new).
    pub fn split(&mut self, target: u64, new: u64, dir: Dir) -> bool {
        match self {
            Node::Leaf(x) if *x == target => {
                *self = Node::Split {
                    dir,
                    ratio: 0.5,
                    a: Box::new(Node::Leaf(target)),
                    b: Box::new(Node::Leaf(new)),
                };
                true
            }
            Node::Leaf(_) => false,
            Node::Split { a, b, .. } => a.split(target, new, dir) || b.split(target, new, dir),
        }
    }

    /// Remove a leaf; returns the remaining tree (None if it was the only leaf).
    pub fn remove(self, target: u64) -> Option<Node> {
        match self {
            Node::Leaf(x) if x == target => None,
            Node::Leaf(_) => Some(self),
            Node::Split { dir, ratio, a, b } => match (a.remove(target), b.remove(target)) {
                (Some(a), Some(b)) => Some(Node::Split { dir, ratio, a: Box::new(a), b: Box::new(b) }),
                (Some(x), None) | (None, Some(x)) => Some(x),
                (None, None) => None,
            },
        }
    }

    /// Move the nearest divider of `dir` around `target` by `delta` (ratio units).
    pub fn resize(&mut self, target: u64, dir: Dir, delta: f32) -> bool {
        match self {
            Node::Leaf(_) => false,
            Node::Split { dir: d, ratio, a, b } => {
                let child_hit = if a.contains(target) {
                    a.resize(target, dir, delta)
                } else if b.contains(target) {
                    b.resize(target, dir, delta)
                } else {
                    return false;
                };
                if child_hit {
                    return true;
                }
                if *d == dir {
                    *ratio = (*ratio + delta).clamp(0.05, 0.95);
                    return true;
                }
                false
            }
        }
    }

    /// Reset all ratios to 0.5.
    pub fn equalize(&mut self) {
        if let Node::Split { ratio, a, b, .. } = self {
            *ratio = 0.5;
            a.equalize();
            b.equalize();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Towards {
    Left,
    Right,
    Up,
    Down,
}

/// Find the neighbouring pane of `from` in a direction using geometry.
pub fn neighbour(rects: &[(u64, Rect)], from: u64, to: Towards) -> Option<u64> {
    let (_, a) = *rects.iter().find(|(id, _)| *id == from)?;
    let overlap = |a0: u16, a1: u16, b0: u16, b1: u16| a1.min(b1) as i32 - a0.max(b0) as i32;
    rects
        .iter()
        .filter(|(id, _)| *id != from)
        .filter_map(|(id, b)| {
            let (dist, ov) = match to {
                Towards::Left if b.right() <= a.x => (a.x - b.right(), overlap(a.y, a.bottom(), b.y, b.bottom())),
                Towards::Right if b.x >= a.right() => (b.x - a.right(), overlap(a.y, a.bottom(), b.y, b.bottom())),
                Towards::Up if b.bottom() <= a.y => (a.y - b.bottom(), overlap(a.x, a.right(), b.x, b.right())),
                Towards::Down if b.y >= a.bottom() => (b.y - a.bottom(), overlap(a.x, a.right(), b.x, b.right())),
                _ => return None,
            };
            (ov > 0).then_some((*id, dist, ov))
        })
        .min_by_key(|(_, d, ov)| (*d, -ov))
        .map(|(id, _, _)| id)
}

/// Move a pane to a full-height/width edge of the window (tmux `move-pane -f`).
pub fn move_to_edge(root: Node, pid: u64, to: Towards) -> Node {
    let Some(rest) = root.clone().remove(pid) else { return root };
    let (dir, first) = match to {
        Towards::Left => (Dir::Horizontal, true),
        Towards::Right => (Dir::Horizontal, false),
        Towards::Up => (Dir::Vertical, true),
        Towards::Down => (Dir::Vertical, false),
    };
    let (leaf, rest) = (Box::new(Node::Leaf(pid)), Box::new(rest));
    if first {
        Node::Split { dir, ratio: 0.5, a: leaf, b: rest }
    } else {
        Node::Split { dir, ratio: 0.5, a: rest, b: leaf }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn move_edge() {
        let mut n = Node::Leaf(1);
        n.split(1, 2, Dir::Horizontal);
        n.split(2, 3, Dir::Vertical);
        let n = move_to_edge(n, 3, Towards::Down);
        let (mut r, mut d) = (vec![], vec![]);
        n.layout(Rect::new(0, 0, 81, 41), &mut r, &mut d);
        let r3 = r.iter().find(|(id, _)| *id == 3).unwrap().1;
        assert_eq!((r3.x, r3.w), (0, 81)); // full width at the bottom
        assert!(r3.y > 0);
    }

    use super::*;

    #[test]
    fn split_and_remove() {
        let mut n = Node::Leaf(1);
        assert!(n.split(1, 2, Dir::Horizontal));
        assert!(n.split(2, 3, Dir::Vertical));
        assert_eq!(n.panes(), vec![1, 2, 3]);
        let n = n.remove(2).unwrap();
        assert_eq!(n.panes(), vec![1, 3]);
        let n = n.remove(1).unwrap();
        assert_eq!(n.panes(), vec![3]);
        assert!(n.remove(3).is_none());
    }

    #[test]
    fn layout_and_neighbour() {
        let mut n = Node::Leaf(1);
        n.split(1, 2, Dir::Horizontal);
        n.split(2, 3, Dir::Vertical);
        let (mut r, mut d) = (vec![], vec![]);
        n.layout(Rect::new(0, 0, 81, 41), &mut r, &mut d);
        assert_eq!(r[0].1, Rect::new(0, 0, 40, 41));
        assert_eq!(r[1].1, Rect::new(41, 0, 40, 20));
        assert_eq!(neighbour(&r, 1, Towards::Right), Some(2));
        assert_eq!(neighbour(&r, 2, Towards::Down), Some(3));
        assert_eq!(neighbour(&r, 3, Towards::Left), Some(1));
        assert_eq!(neighbour(&r, 1, Towards::Left), None);
    }
}
