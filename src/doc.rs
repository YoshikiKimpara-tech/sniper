//! Document model: a captured base image plus vector annotations with undo/redo.

use std::sync::atomic::{AtomicU64, Ordering};

use windows::core::Result;

use crate::gfx::Color;
use crate::image::Image;

pub type Pt = (f32, f32);

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub fn next_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Pen,
    Highlighter,
    Eraser,
    Rect,
    Ellipse,
    Arrow,
    Mosaic,
}

#[derive(Clone, Debug)]
pub enum Kind {
    Stroke(Vec<Pt>),
    /// Wide translucent stroke with flat ends (the colour carries the alpha).
    Highlight(Vec<Pt>),
    Rect(Pt, Pt),
    Ellipse(Pt, Pt),
    Arrow(Pt, Pt),
    /// Pixelate the rectangle spanned by the two corners with the given block size (pixels).
    Mosaic(Pt, Pt, u32),
}

#[derive(Clone, Debug)]
pub struct Annotation {
    pub id: u64,
    pub kind: Kind,
    pub color: Color,
    pub width: f32,
}

impl Annotation {
    pub fn new(kind: Kind, color: Color, width: f32) -> Self {
        Annotation { id: next_id(), kind, color, width }
    }

    /// True when the annotation has enough extent to be worth keeping.
    pub fn is_meaningful(&self) -> bool {
        match &self.kind {
            Kind::Stroke(p) | Kind::Highlight(p) => !p.is_empty(),
            Kind::Rect(a, b) | Kind::Ellipse(a, b) | Kind::Mosaic(a, b, _) => (a.0 - b.0).abs() >= 2.0 || (a.1 - b.1).abs() >= 2.0,
            Kind::Arrow(a, b) => dist(*a, *b) >= 3.0,
        }
    }

    /// Distance-based hit test.
    pub fn hit(&self, p: Pt, radius: f32) -> bool {
        let tol = radius + self.width / 2.0;
        match &self.kind {
            Kind::Stroke(pts) | Kind::Highlight(pts) => polyline_distance(pts, p) <= tol,
            Kind::Arrow(a, b) => segment_distance(*a, *b, p) <= tol,
            Kind::Rect(a, b) => {
                let (l, t, r, bt) = norm_rect(*a, *b);
                let edges = [((l, t), (r, t)), ((r, t), (r, bt)), ((r, bt), (l, bt)), ((l, bt), (l, t))];
                edges.iter().any(|(s, e)| segment_distance(*s, *e, p) <= tol)
            }
            Kind::Ellipse(a, b) => {
                let (l, t, r, bt) = norm_rect(*a, *b);
                let (cx, cy, rx, ry) = ((l + r) / 2.0, (t + bt) / 2.0, (r - l) / 2.0, (bt - t) / 2.0);
                let pts: Vec<Pt> = (0..=48)
                    .map(|i| {
                        let th = i as f32 / 48.0 * std::f32::consts::TAU;
                        (cx + rx * th.cos(), cy + ry * th.sin())
                    })
                    .collect();
                polyline_distance(&pts, p) <= tol
            }
            Kind::Mosaic(a, b, _) => {
                // The whole filled area counts, not just the border.
                let (l, t, r, bt) = norm_rect(*a, *b);
                p.0 >= l - radius && p.0 <= r + radius && p.1 >= t - radius && p.1 <= bt + radius
            }
        }
    }
}

pub fn dist(a: Pt, b: Pt) -> f32 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

pub fn norm_rect(a: Pt, b: Pt) -> (f32, f32, f32, f32) {
    (a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1))
}

pub fn segment_distance(a: Pt, b: Pt, p: Pt) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    if len2 <= 1e-6 {
        return dist(a, p);
    }
    let t = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0);
    dist((a.0 + t * dx, a.1 + t * dy), p)
}

pub fn polyline_distance(pts: &[Pt], p: Pt) -> f32 {
    match pts {
        [] => f32::INFINITY,
        [single] => dist(*single, p),
        _ => pts.windows(2).map(|w| segment_distance(w[0], w[1], p)).fold(f32::INFINITY, f32::min),
    }
}

pub enum Op {
    Add(Annotation),
    Remove(usize, Annotation),
}

pub struct Document {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    /// Base image, PNG-encoded to keep the history small.
    pub base_png: Vec<u8>,
    pub thumb: Image,
    pub created: String,
    /// Default mosaic block size in pixels (the "medium" coarseness).
    pub block: u32,
    pub items: Vec<Annotation>,
    undo: Vec<Op>,
    redo: Vec<Op>,
}

impl Document {
    pub fn new(base: &Image, block_setting: u32) -> Result<Document> {
        let base_png = base.encode_png()?;
        let block = if block_setting >= 2 { block_setting } else { (base.width.min(base.height) / 50).clamp(6, 24) };
        Ok(Document {
            id: next_id(),
            width: base.width,
            height: base.height,
            base_png,
            thumb: base.thumbnail(160),
            created: local_time_label(),
            block,
            items: Vec::new(),
            undo: Vec::new(),
            redo: Vec::new(),
        })
    }

    pub fn decode_base(&self) -> Result<Image> {
        Image::decode_png(&self.base_png)
    }

    pub fn label(&self) -> String {
        format!("{}  {}×{}", self.created, self.width, self.height)
    }

    pub fn add(&mut self, a: Annotation) {
        self.items.push(a.clone());
        self.undo.push(Op::Add(a));
        self.redo.clear();
    }

    pub fn remove_at(&mut self, idx: usize) {
        if idx < self.items.len() {
            let a = self.items.remove(idx);
            self.undo.push(Op::Remove(idx, a));
            self.redo.clear();
        }
    }

    /// Topmost annotation under `p`.
    pub fn hit_test(&self, p: Pt, radius: f32) -> Option<usize> {
        self.items.iter().rposition(|a| a.hit(p, radius))
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        match self.undo.pop() {
            Some(Op::Add(a)) => {
                if let Some(i) = self.items.iter().rposition(|x| x.id == a.id) {
                    self.items.remove(i);
                }
                self.redo.push(Op::Add(a));
                true
            }
            Some(Op::Remove(idx, a)) => {
                let idx = idx.min(self.items.len());
                self.items.insert(idx, a.clone());
                self.redo.push(Op::Remove(idx, a));
                true
            }
            None => false,
        }
    }

    pub fn redo(&mut self) -> bool {
        match self.redo.pop() {
            Some(Op::Add(a)) => {
                self.items.push(a.clone());
                self.undo.push(Op::Add(a));
                true
            }
            Some(Op::Remove(idx, a)) => {
                if let Some(i) = self.items.iter().rposition(|x| x.id == a.id) {
                    self.items.remove(i);
                }
                self.undo.push(Op::Remove(idx, a));
                true
            }
            None => false,
        }
    }
}

fn local_time_label() -> String {
    use windows::Win32::System::SystemInformation::GetLocalTime;
    let t = unsafe { GetLocalTime() };
    format!("{:02}:{:02}:{:02}", t.wHour, t.wMinute, t.wSecond)
}

pub fn timestamp_filename() -> String {
    use windows::Win32::System::SystemInformation::GetLocalTime;
    let t = unsafe { GetLocalTime() };
    format!("Sniper_{:04}{:02}{:02}_{:02}{:02}{:02}.png", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc() -> Document {
        Document::new(&Image::new(100, 80), 10).unwrap()
    }

    #[test]
    fn hit_tests() {
        let red = Color::rgb(255, 0, 0);
        let stroke = Annotation::new(Kind::Stroke(vec![(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)]), red, 2.0);
        assert!(stroke.hit((10.0, 5.0), 1.0));
        assert!(!stroke.hit((20.0, 20.0), 1.0));
        let hl = Annotation::new(Kind::Highlight(vec![(0.0, 0.0), (40.0, 0.0)]), red, 20.0);
        assert!(hl.hit((20.0, 9.0), 0.0), "highlighter is hit anywhere across its width");
        assert!(!hl.hit((20.0, 12.0), 0.0));
        let rect = Annotation::new(Kind::Rect((0.0, 0.0), (20.0, 20.0)), red, 2.0);
        assert!(rect.hit((20.0, 10.0), 1.0));
        assert!(!rect.hit((10.0, 10.0), 1.0), "rect interior must not hit");
        let ell = Annotation::new(Kind::Ellipse((0.0, 0.0), (20.0, 20.0)), red, 2.0);
        assert!(ell.hit((20.0, 10.0), 1.0));
        assert!(!ell.hit((10.0, 10.0), 1.0));
        let mosaic = Annotation::new(Kind::Mosaic((20.0, 30.0), (40.0, 50.0), 10), red, 0.0);
        assert!(mosaic.hit((30.0, 40.0), 0.0), "mosaic interior must hit");
        assert!(!mosaic.hit((5.0, 5.0), 0.0));
    }

    #[test]
    fn undo_redo_roundtrip() {
        let mut d = doc();
        let red = Color::rgb(255, 0, 0);
        d.add(Annotation::new(Kind::Arrow((0.0, 0.0), (10.0, 10.0)), red, 2.0));
        d.add(Annotation::new(Kind::Arrow((0.0, 0.0), (20.0, 20.0)), red, 2.0));
        assert_eq!(d.items.len(), 2);
        d.remove_at(0);
        assert_eq!(d.items.len(), 1);
        assert!(d.undo());
        assert_eq!(d.items.len(), 2);
        assert!(d.undo());
        assert_eq!(d.items.len(), 1);
        assert!(d.redo());
        assert!(d.redo());
        assert_eq!(d.items.len(), 1);
        assert!(!d.redo());
    }
}
