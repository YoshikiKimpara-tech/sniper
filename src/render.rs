//! Document rendering shared by the editor canvas and the flatten/export path.

use std::cell::RefCell;
use std::collections::HashMap;

use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::core::*;

use crate::doc::{Annotation, Document, Kind, dist, norm_rect};
use crate::gfx::{self, bitmap_from_image, rect, v2};
use crate::image::Image;

/// Device-dependent bitmaps for one document on one render target.
pub struct DocResources {
    pub doc_id: u64,
    pub base: ID2D1Bitmap,
    /// Pixelated variants per block size. The CPU pixels are not kept; the base PNG is decoded on a miss.
    mosaic: RefCell<HashMap<u32, ID2D1Bitmap>>,
}

impl DocResources {
    pub fn new(rt: &ID2D1RenderTarget, doc: &Document, base: &Image) -> Result<Self> {
        Ok(DocResources { doc_id: doc.id, base: bitmap_from_image(rt, base)?, mosaic: RefCell::new(HashMap::new()) })
    }

    /// Pixelated copy of the base image for the given block size, created on first use.
    pub fn mosaic(&self, rt: &ID2D1RenderTarget, doc: &Document, block: u32) -> Option<ID2D1Bitmap> {
        let block = block.max(2);
        let mut cache = self.mosaic.borrow_mut();
        if let Some(b) = cache.get(&block) {
            return Some(b.clone());
        }
        let base = doc.decode_base().ok()?;
        let bmp = bitmap_from_image(rt, &base.pixelated(block)).ok()?;
        cache.insert(block, bmp.clone());
        Some(bmp)
    }
}

#[derive(Clone)]
pub struct Painter {
    pub brush: ID2D1SolidColorBrush,
    pub style: ID2D1StrokeStyle,
    /// Flat-capped style for highlighter marks.
    pub flat: ID2D1StrokeStyle,
}

impl Painter {
    pub fn new(rt: &ID2D1RenderTarget) -> Result<Self> {
        Ok(Painter { brush: gfx::solid_brush(rt, gfx::Color::rgb(0, 0, 0))?, style: gfx::round_stroke_style()?, flat: gfx::flat_stroke_style()? })
    }

    /// Draw the base image and all annotations in image coordinates
    /// (the caller sets the transform).
    pub fn document(&self, rt: &ID2D1RenderTarget, res: &DocResources, doc: &Document, extra: Option<&Annotation>) {
        unsafe {
            let full = rect(0.0, 0.0, doc.width as f32, doc.height as f32);
            rt.DrawBitmap(&res.base, Some(&full), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
            rt.PushAxisAlignedClip(&full, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            for a in &doc.items {
                self.annotation(rt, res, doc, a);
            }
            if let Some(a) = extra {
                self.annotation(rt, res, doc, a);
            }
            rt.PopAxisAlignedClip();
        }
    }

    pub fn annotation(&self, rt: &ID2D1RenderTarget, res: &DocResources, doc: &Document, a: &Annotation) {
        unsafe {
            self.brush.SetColor(&a.color.d2d());
            match &a.kind {
                Kind::Stroke(pts) => {
                    if pts.len() == 1 {
                        let e = D2D1_ELLIPSE { point: v2(pts[0].0, pts[0].1), radiusX: a.width / 2.0, radiusY: a.width / 2.0 };
                        rt.FillEllipse(&e, &self.brush);
                    } else if let Ok(geo) = gfx::polyline_geometry(pts) {
                        rt.DrawGeometry(&geo, &self.brush, a.width, &self.style);
                    }
                }
                Kind::Highlight(pts) => {
                    // One geometry per mark, so overlapping segments of the same stroke do not
                    // stack their alpha.
                    if pts.len() == 1 {
                        let h = a.width / 2.0;
                        rt.FillRectangle(&rect(pts[0].0 - h, pts[0].1 - h, pts[0].0 + h, pts[0].1 + h), &self.brush);
                    } else if let Ok(geo) = gfx::polyline_geometry(pts) {
                        rt.DrawGeometry(&geo, &self.brush, a.width, &self.flat);
                    }
                }
                Kind::Rect(p, q) => {
                    let (l, t, r, b) = norm_rect(*p, *q);
                    rt.DrawRectangle(&rect(l, t, r, b), &self.brush, a.width, &self.style);
                }
                Kind::Ellipse(p, q) => {
                    let (l, t, r, b) = norm_rect(*p, *q);
                    let e = D2D1_ELLIPSE { point: v2((l + r) / 2.0, (t + b) / 2.0), radiusX: (r - l) / 2.0, radiusY: (b - t) / 2.0 };
                    rt.DrawEllipse(&e, &self.brush, a.width, &self.style);
                }
                Kind::Arrow(p, q) => {
                    rt.DrawLine(v2(p.0, p.1), v2(q.0, q.1), &self.brush, a.width, &self.style);
                    let len = dist(*p, *q);
                    if len > 1.0 {
                        let head = (a.width * 4.0).max(10.0).min(len);
                        let (ux, uy) = ((q.0 - p.0) / len, (q.1 - p.1) / len);
                        let (sin, cos) = (0.5f32, 0.866f32); // 30 degrees
                        let l = (q.0 - head * (ux * cos - uy * sin), q.1 - head * (uy * cos + ux * sin));
                        let r = (q.0 - head * (ux * cos + uy * sin), q.1 - head * (uy * cos - ux * sin));
                        rt.DrawLine(v2(q.0, q.1), v2(l.0, l.1), &self.brush, a.width, &self.style);
                        rt.DrawLine(v2(q.0, q.1), v2(r.0, r.1), &self.brush, a.width, &self.style);
                    }
                }
                Kind::Mosaic(p, q, block) => {
                    let Some(bmp) = res.mosaic(rt, doc, *block) else { return };
                    let (l, t, r, b) = norm_rect(*p, *q);
                    let size = bmp.GetSize();
                    let area = rect(l.max(0.0), t.max(0.0), r.min(size.width), b.min(size.height));
                    if area.right > area.left && area.bottom > area.top {
                        rt.DrawBitmap(&bmp, Some(&area), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, Some(&area));
                    }
                }
            }
        }
    }
}

/// Render the document with its annotations into a CPU image.
pub fn flatten(doc: &Document) -> Result<Image> {
    let base = doc.decode_base()?;
    if doc.items.is_empty() {
        return Ok(base);
    }
    let (wic_bmp, rt) = gfx::create_wic_target(doc.width, doc.height)?;
    let res = DocResources::new(&rt, doc, &base)?;
    let painter = Painter::new(&rt)?;
    unsafe {
        rt.BeginDraw();
        rt.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }));
        painter.document(&rt, &res, doc, None);
        rt.EndDraw(None, None)?;
    }
    gfx::wic_bitmap_to_image(&wic_bmp, doc.width, doc.height)
}
