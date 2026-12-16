#![allow(missing_docs)]

//! Animation slots: quads that update in place, without redrawing the element tree.
//!
//! Adapted to gpui v0.3.0: its scene has no transform stack, backdrop glass or fade
//! stack, so the slot carries no transform and there is no glass to raise above.

use std::{
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

use crate::{
    Bounds, ContentMask, DrawOrder, PaintQuad, Pixels, Quad, ScaledPixels, point,
    util::{ceil_to_device_pixel, floor_to_device_pixel, round_stroke_to_device_pixel, round_to_device_pixel},
};

/// The closure a slot reruns on each due frame: it pushes the quads that represent
/// the animated content and says whether the slot should keep asking for frames.
pub type SlotPaint = Rc<dyn Fn(Bounds<Pixels>, Instant, &mut Vec<PaintQuad>) -> bool>;

/// A slot that is due a few milliseconds early still counts as due, so a frame
/// requested exactly at the deadline is not skipped by clock jitter.
pub const DUE_TOLERANCE: Duration = Duration::from_millis(10);

#[derive(Clone)]
pub(crate) struct AnimationSlot {
    pub(crate) paint: SlotPaint,
    pub(crate) bounds: Bounds<Pixels>,
    pub(crate) scale: f32,
    pub(crate) mask: ContentMask<ScaledPixels>,
    pub(crate) opacity: f32,
    pub(crate) order: DrawOrder,
    pub(crate) insert_start: usize,
    pub(crate) count: usize,
    pub(crate) ops_start: usize,
    pub(crate) sorted_start: usize,
    pub(crate) interval: Duration,
    pub(crate) next_due: Option<Instant>,
}

impl AnimationSlot {
    pub(crate) fn damage(&self) -> Bounds<ScaledPixels> {
        self.mask.bounds
    }

    pub(crate) fn is_due(&self, now: Instant) -> bool {
        self.next_due.is_some_and(|due| now + DUE_TOLERANCE >= due)
    }

    pub(crate) fn advance(&mut self, now: Instant, keep: bool) {
        self.next_due = if keep { Some(next_due(self.next_due.unwrap_or(now), self.interval, now)) } else { None };
    }

    pub(crate) fn build(&self, quad: &PaintQuad) -> Quad {
        build_quad(quad, self.scale, &self.mask, self.opacity, self.order)
    }
}

/// The next deadline after `previous`, never drifting and never catching up:
/// if the slot fell behind (a frame was missed), the cadence restarts from `now`.
pub(crate) fn next_due(previous: Instant, interval: Duration, now: Instant) -> Instant {
    let next = previous + interval;
    if next + interval < now { now + interval } else { next }
}

pub(crate) fn snap_bounds(bounds: Bounds<Pixels>, scale: f32) -> Bounds<ScaledPixels> {
    let left = round_to_device_pixel(bounds.left().0, scale);
    let top = round_to_device_pixel(bounds.top().0, scale);
    let right = round_to_device_pixel(bounds.right().0, scale).max(left);
    let bottom = round_to_device_pixel(bounds.bottom().0, scale).max(top);
    Bounds::from_corners(point(ScaledPixels(left), ScaledPixels(top)), point(ScaledPixels(right), ScaledPixels(bottom)))
}

pub(crate) fn cover_bounds(bounds: Bounds<Pixels>, scale: f32) -> Bounds<ScaledPixels> {
    let left = floor_to_device_pixel(bounds.left().0, scale);
    let top = floor_to_device_pixel(bounds.top().0, scale);
    let right = ceil_to_device_pixel(bounds.right().0, scale).max(left);
    let bottom = ceil_to_device_pixel(bounds.bottom().0, scale).max(top);
    Bounds::from_corners(point(ScaledPixels(left), ScaledPixels(top)), point(ScaledPixels(right), ScaledPixels(bottom)))
}

/// Builds the scene quad for a paint quad: snapped to device pixels, masked,
/// faded by `opacity`, with borders rounded to whole device pixels ??the same
/// steps [`Window::paint_quads`] takes, so a slot quad is indistinguishable from
/// one painted through the element tree.
pub(crate) fn build_quad(
    quad: &PaintQuad,
    scale: f32,
    mask: &ContentMask<ScaledPixels>,
    opacity: f32,
    order: DrawOrder,
) -> Quad {
    Quad {
        order,
        bounds: snap_bounds(quad.bounds, scale),
        content_mask: mask.clone(),
        background: quad.background.opacity(opacity),
        border_color: quad.border_color.opacity(opacity),
        corner_radii: quad.corner_radii.scale(scale),
        border_widths: quad.border_widths.map(|width| ScaledPixels(round_stroke_to_device_pixel(width.0, scale))),
        border_style: quad.border_style,
    }
}

pub(crate) fn sorted_start(orders: impl Iterator<Item = DrawOrder>, order: DrawOrder, insert_start: usize) -> usize {
    let mut start = 0;
    for (index, other) in orders.enumerate() {
        if other < order || (other == order && index < insert_start) {
            start += 1;
        }
    }
    start
}

static GENERATION: AtomicU64 = AtomicU64::new(1);

/// A fresh generation number: every full scene rebuild gets one, and the renderer
/// keeps a retained target only while the scene generation matches it.
pub(crate) fn next_generation() -> u64 {
    GENERATION.fetch_add(1, Ordering::Relaxed)
}

pub(crate) fn earliest_due(slots: &[AnimationSlot]) -> Option<Instant> {
    slots.iter().filter_map(|slot| slot.next_due).min()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Background, BorderStyle, Corners, Edges, Hsla, px, size};

    fn paint_quad(x: f32, y: f32, w: f32, h: f32) -> PaintQuad {
        PaintQuad {
            bounds: Bounds { origin: point(px(x), px(y)), size: size(px(w), px(h)) },
            corner_radii: Corners::all(px(1.0)),
            background: Background::from(Hsla { h: 0.0, s: 0.0, l: 0.5, a: 1.0 }),
            border_widths: Edges::default(),
            border_color: Hsla::default(),
            border_style: BorderStyle::default(),
        }
    }

    #[test]
    fn sorted_start_counts_lower_orders_and_earlier_equal_orders() {
        let orders = [5u32, 3, 7, 5, 5, 1, 9];
        assert_eq!(sorted_start(orders.iter().copied(), 5, 3), 3);
        assert_eq!(sorted_start(orders.iter().copied(), 5, 0), 2);
        assert_eq!(sorted_start(orders.iter().copied(), 9, 6), 6);
        let mut sorted: Vec<(u32, usize)> = orders.iter().copied().zip(0..).collect();
        sorted.sort_by_key(|(order, _)| *order);
        let position = sorted.iter().position(|(_, index)| *index == 3).unwrap();
        assert_eq!(position, sorted_start(orders.iter().copied(), 5, 3));
    }

    #[test]
    fn cadence_does_not_drift_and_does_not_catch_up() {
        let start = Instant::now();
        let interval = Duration::from_millis(33);
        let due = next_due(start, interval, start + Duration::from_millis(5));
        assert_eq!(due, start + interval);
        let late = start + Duration::from_millis(200);
        assert_eq!(next_due(start, interval, late), late + interval);
    }

    #[test]
    fn built_quads_are_snapped_and_masked_like_paint_quad() {
        let mask = ContentMask { bounds: cover_bounds(Bounds { origin: point(px(10.0), px(10.0)), size: size(px(14.0), px(14.0)) }, 1.6) };
        let quad = build_quad(&paint_quad(10.3, 12.0, 2.1, 5.0), 1.6, &mask, 0.5, 42);
        assert_eq!(quad.order, 42);
        assert_eq!(quad.bounds.origin.x.0, (10.3f32 * 1.6).round());
        assert_eq!(quad.content_mask.bounds, mask.bounds);
        assert!((quad.background.solid.a - 0.5).abs() < 1e-6);
    }

    #[crate::test]
    fn a_slot_frame_replaces_only_its_own_quads_in_place(cx: &mut crate::TestAppContext) {
        use crate::AppContext as _;
        use crate::{Context, IntoElement, ParentElement, Render, Styled, Window, canvas, div, fill, rgb};
        struct View {
            start: Instant,
        }
        impl Render for View {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let start = self.start;
                div()
                    .size_full()
                    .child(div().size(px(50.0)).bg(rgb(0xff0000)))
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, _, window, _| {
                                window.paint_animation_slot(bounds, Duration::from_millis(30), move |bounds, now, quads| {
                                    let grown = (now.saturating_duration_since(start).as_millis() as f32 / 10.0).min(15.0);
                                    for column in 0..2 {
                                        quads.push(fill(
                                            Bounds {
                                                origin: point(bounds.origin.x + px(6.0 * column as f32), bounds.origin.y),
                                                size: size(px(4.0), px(2.0 + grown)),
                                            },
                                            rgb(0x00ff00),
                                        ));
                                    }
                                    true
                                });
                            },
                        )
                        .size(px(20.0)),
                    )
                    .child(div().size(px(50.0)).bg(rgb(0x0000ff)))
            }
        }
        let start = Instant::now();
        let window = cx.add_window(move |_, _| View { start });
        cx.update_window(window.into(), |_, window, cx| {
            window.draw(cx).clear(cx);
            let before = window.rendered_frame.scene.quads.clone();
            let slot = window.rendered_frame.scene.slots[0].clone();
            assert_eq!(slot.count, 2);
            let due = slot.next_due.expect("slot asks for frames");
            assert!(window.animation_slot_due(due));
            assert!(window.step_animation_slots(due + Duration::from_millis(60)));
            let after = window.rendered_frame.scene.quads.clone();
            assert_eq!(before.len(), after.len());
            let range = slot.sorted_start..slot.sorted_start + slot.count;
            for (index, (old, new)) in before.iter().zip(&after).enumerate() {
                if range.contains(&index) {
                    assert_eq!(old.order, slot.order);
                    assert!(new.bounds.size.height > old.bounds.size.height);
                    assert_eq!(new.content_mask.bounds, slot.mask.bounds);
                } else {
                    assert_eq!(format!("{old:?}"), format!("{new:?}"));
                }
            }
            assert!(window.rendered_frame.scene.damage.is_empty());
            assert!(window.next_animation_slot_due().is_some_and(|next| next > due));
        })
        .unwrap();
    }

    #[test]
    fn due_uses_the_tolerance_and_rest_never_is_due() {
        let now = Instant::now();
        let mut slot = AnimationSlot {
            paint: Rc::new(|_, _, _| true),
            bounds: Bounds::default(),
            scale: 1.0,
            mask: ContentMask::default(),
            opacity: 1.0,
            order: 0,
            insert_start: 0,
            count: 0,
            ops_start: 0,
            sorted_start: 0,
            interval: Duration::from_millis(33),
            next_due: Some(now + Duration::from_millis(8)),
        };
        assert!(slot.is_due(now));
        slot.next_due = Some(now + Duration::from_millis(20));
        assert!(!slot.is_due(now));
        slot.advance(now, false);
        assert!(!slot.is_due(now + Duration::from_secs(5)));
    }
}
