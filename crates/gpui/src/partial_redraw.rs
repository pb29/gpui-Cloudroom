#![allow(missing_docs)]

//! Counters and switches for partial redraw.
//!
//! `GPUI_PARTIAL_REDRAW=0` turns the mechanism off; `GPUI_PARTIAL_VERIFY=1` makes
//! the Windows renderer compare a partial frame against a full one pixel by pixel.

use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FullReason {
    NoDamage,
    Generation,
    Retained,
    Dependency,
    Area,
}

const REASONS: usize = 5;

static SLOT_FRAMES: AtomicU64 = AtomicU64::new(0);
static SLOT_REFRESH: AtomicU64 = AtomicU64::new(0);
static PARTIAL: AtomicU64 = AtomicU64::new(0);
static FULL: [AtomicU64; REASONS] = [const { AtomicU64::new(0) }; REASONS];
static CHECKED: AtomicU64 = AtomicU64::new(0);
static MISMATCHED: AtomicU64 = AtomicU64::new(0);
static WORST: AtomicU64 = AtomicU64::new(0);
static BAD_PIXELS: AtomicU64 = AtomicU64::new(0);
static SWAP_MISMATCHED: AtomicU64 = AtomicU64::new(0);
static PIXELS: AtomicU64 = AtomicU64::new(0);

static NOTES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

pub fn note(text: String) {
    if let Ok(mut notes) = NOTES.lock() {
        if notes.len() < 8 && !notes.contains(&text) {
            notes.push(text);
        }
    }
}

pub fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("GPUI_PARTIAL_REDRAW").map_or(true, |value| value != "0"))
}

pub fn verifying() -> bool {
    static VERIFY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *VERIFY.get_or_init(|| std::env::var("GPUI_PARTIAL_VERIFY").is_ok_and(|value| value == "1"))
}

pub fn count_slot_frame() {
    SLOT_FRAMES.fetch_add(1, Ordering::Relaxed);
}

pub fn count_slot_refresh() {
    SLOT_REFRESH.fetch_add(1, Ordering::Relaxed);
}

pub fn count_partial(pixels: u64) {
    PARTIAL.fetch_add(1, Ordering::Relaxed);
    PIXELS.fetch_add(pixels, Ordering::Relaxed);
}

pub fn count_full(reason: FullReason) {
    FULL[reason as usize].fetch_add(1, Ordering::Relaxed);
}

pub fn count_checked(bad_pixels: u64, worst: u64, swap_bad: bool) {
    CHECKED.fetch_add(1, Ordering::Relaxed);
    if bad_pixels > 0 {
        MISMATCHED.fetch_add(1, Ordering::Relaxed);
        BAD_PIXELS.fetch_add(bad_pixels, Ordering::Relaxed);
        WORST.fetch_max(worst, Ordering::Relaxed);
    }
    if swap_bad {
        SWAP_MISMATCHED.fetch_add(1, Ordering::Relaxed);
    }
}

pub fn reset() {
    for counter in [&SLOT_FRAMES, &SLOT_REFRESH, &PARTIAL, &CHECKED, &MISMATCHED, &WORST, &BAD_PIXELS, &SWAP_MISMATCHED, &PIXELS] {
        counter.store(0, Ordering::Relaxed);
    }
    for counter in &FULL {
        counter.store(0, Ordering::Relaxed);
    }
}

pub fn counters() -> [u64; 4] {
    [
        SLOT_FRAMES.load(Ordering::Relaxed),
        PARTIAL.load(Ordering::Relaxed),
        CHECKED.load(Ordering::Relaxed),
        MISMATCHED.load(Ordering::Relaxed) + SWAP_MISMATCHED.load(Ordering::Relaxed),
    ]
}

pub fn report() -> String {
    let notes = NOTES.lock().map(|mut notes| std::mem::take(&mut *notes)).unwrap_or_default();
    let line = summary();
    if notes.is_empty() { line } else { format!("{line}\n{}", notes.join("\n")) }
}

fn summary() -> String {
    let full = |reason: FullReason| FULL[reason as usize].load(Ordering::Relaxed);
    let partial = PARTIAL.load(Ordering::Relaxed);
    format!(
        "partial redraw: {} | slot frames {} refresh {} | partial {} (avg {} px) full: no-damage {} generation {} retained {} dependency {} area {} | verify checked {} mismatched {} pixels {} worst {} swap-chain mismatched {}",
        if !enabled() { "off" } else if verifying() { "verify" } else { "on" },
        SLOT_FRAMES.load(Ordering::Relaxed),
        SLOT_REFRESH.load(Ordering::Relaxed),
        partial,
        PIXELS.load(Ordering::Relaxed) / partial.max(1),
        full(FullReason::NoDamage),
        full(FullReason::Generation),
        full(FullReason::Retained),
        full(FullReason::Dependency),
        full(FullReason::Area),
        CHECKED.load(Ordering::Relaxed),
        MISMATCHED.load(Ordering::Relaxed),
        BAD_PIXELS.load(Ordering::Relaxed),
        WORST.load(Ordering::Relaxed),
        SWAP_MISMATCHED.load(Ordering::Relaxed),
    )
}
