//! A bounded 16 kHz mono PCM queue between a device thread and the call loop.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};

use crate::codec::{FRAME_SAMPLES, Frame};

/// Shared FIFO of samples. On overflow the oldest samples go, so a stalled
/// reader costs latency up to the capacity and no more.
#[derive(Debug, Clone)]
pub struct PcmQueue {
    inner: Arc<Mutex<VecDeque<i16>>>,
    capacity: usize,
}

impl PcmQueue {
    /// A queue holding at most `capacity_frames` 20 ms frames.
    pub fn new(capacity_frames: usize) -> Self {
        let capacity = capacity_frames.max(1) * FRAME_SAMPLES;
        Self {
            inner: Arc::new(Mutex::new(VecDeque::with_capacity(capacity))),
            capacity,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, VecDeque<i16>> {
        // Samples stay valid even if a holder panicked.
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn len(&self) -> usize {
        self.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn clear(&self) {
        self.lock().clear();
    }

    /// Append samples, dropping the oldest past capacity. Returns how many
    /// were dropped.
    pub fn push(&self, samples: &[i16]) -> usize {
        let mut q = self.lock();
        q.extend(samples.iter().copied());
        let over = q.len().saturating_sub(self.capacity);
        q.drain(..over);
        over
    }

    /// One whole frame, if one is queued.
    pub fn pop_frame(&self) -> Option<Frame> {
        let mut q = self.lock();
        if q.len() < FRAME_SAMPLES {
            return None;
        }
        let mut f = [0i16; FRAME_SAMPLES];
        for (d, s) in f.iter_mut().zip(q.drain(..FRAME_SAMPLES)) {
            *d = s;
        }
        Some(f)
    }

    /// Fill `out` from the front; returns how many samples were real (the
    /// rest is zeroed).
    pub fn pop_into(&self, out: &mut [i16]) -> usize {
        let mut q = self.lock();
        let n = out.len().min(q.len());
        for (d, s) in out.iter_mut().zip(q.drain(..n)) {
            *d = s;
        }
        out[n..].fill(0);
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_overflow_and_partial_pops() {
        let q = PcmQueue::new(2);
        assert!(q.pop_frame().is_none());
        let samples: Vec<i16> = (0..700).map(|i| i16::try_from(i).unwrap()).collect();
        assert_eq!(q.push(&samples), 60);
        let f = q.pop_frame().unwrap();
        assert_eq!(f[0], 60);
        let mut out = [7i16; 400];
        assert_eq!(q.pop_into(&mut out), 320);
        assert_eq!(out[0], 380);
        assert_eq!(out[399], 0);
        assert!(q.is_empty());
    }
}
