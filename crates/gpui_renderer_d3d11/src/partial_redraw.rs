#![allow(missing_docs)]

//! Damage-rectangle helpers for partial redraw, adapted to gpui v0.3.0 (no
//! backdrop glass / blur layers; the scene records damage rectangles for
//! animation slots and the renderer redraws only those).

use std::collections::VecDeque;

use gpui::{Bounds, ContentMask, PrimitiveBatch, Scene, ScaledPixels};

pub(crate) const MAX_RECTS: usize = 8;
pub(crate) const MARGIN: f32 = 2.0;
pub(crate) const IDLE_RELEASE_FRAMES: u32 = 600;

pub(crate) type Rect = [u32; 4];

/// Turns scene damage bounds into whole-pixel rectangles with a margin, clamped to
/// the target surface.
pub(crate) fn pixel_rects(damage: &[Bounds<ScaledPixels>], width: u32, height: u32) -> Vec<Rect> {
    let mut rects = Vec::with_capacity(damage.len());
    for bounds in damage {
        let left = (bounds.origin.x.0 - 1.0).floor().clamp(0.0, width as f32) as u32;
        let top = (bounds.origin.y.0 - 1.0).floor().clamp(0.0, height as f32) as u32;
        let right = (bounds.origin.x.0 + bounds.size.width.0 + 1.0).ceil().clamp(0.0, width as f32) as u32;
        let bottom = (bounds.origin.y.0 + bounds.size.height.0 + 1.0).ceil().clamp(0.0, height as f32) as u32;
        if right > left && bottom > top {
            rects.push([left, top, right, bottom]);
        }
    }
    rects
}

pub(crate) fn area(rects: &[Rect]) -> u64 {
    rects.iter().map(|r| (r[2] - r[0]) as u64 * (r[3] - r[1]) as u64).sum()
}

pub(crate) fn touches(rect: Rect, extent: [f32; 4]) -> bool {
    extent[0] < rect[2] as f32 && extent[2] > rect[0] as f32 && extent[1] < rect[3] as f32 && extent[3] > rect[1] as f32
}

pub(crate) fn grow(bounds: &Bounds<ScaledPixels>, by: f32) -> [f32; 4] {
    [
        bounds.origin.x.0 - by,
        bounds.origin.y.0 - by,
        bounds.origin.x.0 + bounds.size.width.0 + by,
        bounds.origin.y.0 + bounds.size.height.0 + by,
    ]
}

fn clipped(extent: [f32; 4], mask: &ContentMask<ScaledPixels>) -> [f32; 4] {
    let m = grow(&mask.bounds, MARGIN);
    [extent[0].max(m[0]), extent[1].max(m[1]), extent[2].min(m[2]), extent[3].min(m[3])]
}

fn any_touch<T>(items: &[T], rect: Rect, extent: impl Fn(&T) -> [f32; 4]) -> bool {
    items.iter().any(|item| touches(rect, extent(item)))
}

/// Whether a primitive batch has anything inside `rect`. Surfaces and native views
/// are not partially redrawable (native views are composited by the platform).
pub(crate) fn batch_touches(batch: &PrimitiveBatch, scene: &Scene, rect: Rect) -> bool {
    match batch {
        PrimitiveBatch::Shadows(range) => any_touch(&scene.shadows[range.clone()], rect, |shadow| {
            clipped(grow(&shadow.bounds, 3.0 * shadow.blur_radius.0 + MARGIN), &shadow.content_mask)
        }),
        PrimitiveBatch::Quads(range) => any_touch(&scene.quads[range.clone()], rect, |quad| {
            clipped(grow(&quad.bounds, MARGIN), &quad.content_mask)
        }),
        PrimitiveBatch::Paths(range) => any_touch(&scene.paths[range.clone()], rect, |path| {
            grow(&path.bounds(), MARGIN)
        }),
        PrimitiveBatch::Underlines(range) => any_touch(&scene.underlines[range.clone()], rect, |line| {
            clipped(grow(&line.bounds, line.thickness.0 + MARGIN), &line.content_mask)
        }),
        PrimitiveBatch::MonochromeSprites { range, .. } => any_touch(&scene.monochrome_sprites[range.clone()], rect, |sprite| {
            clipped(grow(&sprite.bounds, MARGIN), &sprite.content_mask)
        }),
        PrimitiveBatch::SubpixelSprites { range, .. } => any_touch(&scene.subpixel_sprites[range.clone()], rect, |sprite| {
            clipped(grow(&sprite.bounds, MARGIN), &sprite.content_mask)
        }),
        PrimitiveBatch::PolychromeSprites { range, .. } => any_touch(&scene.polychrome_sprites[range.clone()], rect, |sprite| {
            clipped(grow(&sprite.bounds, MARGIN), &sprite.content_mask)
        }),
        PrimitiveBatch::Surfaces(_) | PrimitiveBatch::NativeViews(_) => false,
    }
}

/// Tracks which regions of the swap-chain buffers hold valid pixels, so a partial
/// frame can copy forward only what the ring may still need.
pub(crate) struct History {
    depth: usize,
    entries: VecDeque<Option<Vec<Rect>>>,
}

pub(crate) enum CopyPlan {
    Full,
    Rects(Vec<Rect>),
}

impl History {
    pub(crate) fn new(depth: usize) -> Self {
        Self { depth: depth.max(1), entries: VecDeque::new() }
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
    }

    pub(crate) fn push_full(&mut self) {
        self.push(None);
    }

    pub(crate) fn push_rects(&mut self, rects: Vec<Rect>) {
        self.push(Some(rects));
    }

    fn push(&mut self, entry: Option<Vec<Rect>>) {
        self.entries.push_back(entry);
        while self.entries.len() > self.depth {
            self.entries.pop_front();
        }
    }

    /// The regions to copy from the retained buffer into the swap chain for a frame
    /// that redrew `current`. Falls back to [`CopyPlan::Full`] when any buffered
    /// frame was a full draw (its pixels are not tracked per rectangle).
    pub(crate) fn copy_plan(&self, current: &[Rect]) -> CopyPlan {
        let older = self.depth - 1;
        if self.entries.len() < older {
            return CopyPlan::Full;
        }
        let mut rects = current.to_vec();
        for entry in self.entries.iter().rev().take(older) {
            match entry {
                None => return CopyPlan::Full,
                Some(previous) => rects.extend(previous.iter().copied()),
            }
        }
        rects.sort_unstable();
        rects.dedup();
        CopyPlan::Rects(rects)
    }
}

pub(crate) fn compare_pixels(a: &[u8], b: &[u8]) -> (u64, u64) {
    if a.len() != b.len() {
        return ((a.len().max(b.len()) / 4) as u64, 255);
    }
    let mut bad = 0u64;
    let mut worst = 0u64;
    for (left, right) in a.chunks_exact(4).zip(b.chunks_exact(4)) {
        if left != right {
            bad += 1;
            for (x, y) in left.iter().zip(right) {
                worst = worst.max((*x as i32 - *y as i32).unsigned_abs() as u64);
            }
        }
    }
    (bad, worst)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, size};

    fn bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<ScaledPixels> {
        Bounds { origin: point(ScaledPixels(x), ScaledPixels(y)), size: size(ScaledPixels(w), ScaledPixels(h)) }
    }

    #[test]
    fn damage_becomes_whole_pixels_with_a_margin_clamped_to_the_target() {
        let rects = pixel_rects(&[bounds(10.4, 20.6, 22.0, 22.0), bounds(-5.0, -5.0, 3.0, 3.0), bounds(95.0, 45.0, 30.0, 30.0)], 100, 50);
        assert_eq!(rects, vec![[9, 19, 34, 44], [95 - 1, 45 - 1, 100, 50]]);
        assert_eq!(area(&rects), 25 * 25 + 6 * 6);
    }

    #[test]
    fn pixel_comparison_counts_pixels_and_the_worst_channel() {
        let a = [1u8, 2, 3, 4, 9, 9, 9, 9, 0, 0, 0, 0];
        let b = [1u8, 2, 3, 4, 9, 7, 9, 9, 0, 0, 0, 5];
        assert_eq!(compare_pixels(&a, &b), (2, 5));
        assert_eq!(compare_pixels(&a, &a), (0, 0));
        assert_eq!(compare_pixels(&a, &b[..8]), (3, 255));
    }

    #[test]
    fn touching_needs_a_real_overlap() {
        assert!(touches([10, 10, 20, 20], [19.5, 19.5, 30.0, 30.0]));
        assert!(!touches([10, 10, 20, 20], [20.0, 0.0, 30.0, 30.0]));
        assert!(!touches([10, 10, 20, 20], [0.0, 0.0, 10.0, 10.0]));
    }

    #[test]
    fn copy_plan_covers_every_buffer_the_ring_may_hold() {
        let mut history = History::new(3);
        assert!(matches!(history.copy_plan(&[[0, 0, 1, 1]]), CopyPlan::Full));
        history.push_full();
        history.push_rects(vec![[1, 1, 2, 2]]);
        assert!(matches!(history.copy_plan(&[[0, 0, 1, 1]]), CopyPlan::Full));
        history.push_rects(vec![[2, 2, 3, 3]]);
        match history.copy_plan(&[[0, 0, 1, 1]]) {
            CopyPlan::Rects(rects) => assert_eq!(rects, vec![[0, 0, 1, 1], [1, 1, 2, 2], [2, 2, 3, 3]]),
            CopyPlan::Full => panic!("expected rects"),
        }
        history.push_rects(vec![[0, 0, 1, 1]]);
        match history.copy_plan(&[[0, 0, 1, 1]]) {
            CopyPlan::Rects(rects) => assert_eq!(rects, vec![[0, 0, 1, 1], [2, 2, 3, 3]]),
            CopyPlan::Full => panic!("expected rects"),
        }
        history.clear();
        assert!(matches!(history.copy_plan(&[[0, 0, 1, 1]]), CopyPlan::Full));
    }
}