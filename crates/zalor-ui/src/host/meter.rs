//! SPIKE: frame times of the main window and of the surface host.

use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

/// Frames kept for the figures.
const WINDOW: usize = 300;
/// A longer gap is the screen at rest, not a slow frame.
const IDLE_MS: f32 = 100.0;

pub(crate) struct Meter(Mutex<Inner>);

#[derive(Default)]
struct Inner {
    last: Option<Instant>,
    intervals: VecDeque<f32>,
    costs: VecDeque<f32>,
    frames: u64,
}

fn keep(list: &mut VecDeque<f32>, value: f32) {
    if list.len() == WINDOW {
        list.pop_front();
    }
    list.push_back(value);
}

fn at(sorted: &[f32], percent: usize) -> f32 {
    sorted
        .get((sorted.len().saturating_sub(1)) * percent / 100)
        .copied()
        .unwrap_or(0.0)
}

impl Meter {
    pub const fn new() -> Self {
        Self(Mutex::new(Inner {
            last: None,
            intervals: VecDeque::new(),
            costs: VecDeque::new(),
            frames: 0,
        }))
    }

    /// Call once per drawn frame, with what the frame cost if known.
    pub fn frame(&self, cost_ms: Option<f32>) {
        let mut inner = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        if let Some(last) = inner.last.replace(now) {
            let gap = now.duration_since(last).as_secs_f32() * 1000.0;
            if gap < IDLE_MS {
                keep(&mut inner.intervals, gap);
            }
        }
        if let Some(cost) = cost_ms {
            keep(&mut inner.costs, cost);
        }
        inner.frames += 1;
    }

    /// One line; `period_ms` is the display's refresh period.
    pub fn line(&self, period_ms: f32) -> String {
        let inner = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let mut gaps: Vec<f32> = inner.intervals.iter().copied().collect();
        gaps.sort_by(f32::total_cmp);
        let late = gaps.iter().filter(|g| **g > period_ms * 1.5).count();
        let mut costs: Vec<f32> = inner.costs.iter().copied().collect();
        costs.sort_by(f32::total_cmp);
        let mut line = format!(
            "frames {} gap p50 {:.1} p95 {:.1} max {:.1} ms, late {late}/{}",
            inner.frames,
            at(&gaps, 50),
            at(&gaps, 95),
            at(&gaps, 100),
            gaps.len(),
        );
        if !costs.is_empty() {
            line += &format!(
                ", work p50 {:.1} p95 {:.1} ms",
                at(&costs, 50),
                at(&costs, 95)
            );
        }
        line
    }

    pub fn reset(&self) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Inner::default();
    }
}

pub(crate) static MAIN: Meter = Meter::new();
pub(crate) static HOST: Meter = Meter::new();
