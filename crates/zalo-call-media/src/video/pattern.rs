//! A synthetic camera: colour bars, a white block that moves across the picture, and the frame
//! number written as 12 black or white blocks along the bottom, so a test (or a person looking
//! at the fake backend) can tell which frame came through a codec and a lossy network.

#![allow(clippy::many_single_char_names)] // pixel coordinates and colour components

use super::frame::{I420Frame, rgb_to_yuv};

/// Bits of the frame number in the bottom strip.
pub const COUNTER_BITS: u32 = 12;

/// Generates test frames of one size. `tint` shifts the bar colours, so two sides of a fake call
/// do not look alike.
#[derive(Debug, Clone)]
pub struct TestPattern {
    width: u32,
    height: u32,
    tint: u8,
}

const BARS: [[u8; 3]; 8] = [
    [235, 235, 235],
    [235, 235, 16],
    [16, 235, 235],
    [16, 235, 16],
    [235, 16, 235],
    [235, 16, 16],
    [16, 16, 235],
    [40, 40, 40],
];

impl TestPattern {
    /// Even sizes (the encoder needs them); odd ones are rounded down.
    pub fn new(width: u32, height: u32, tint: u8) -> Self {
        Self {
            width: (width & !1).max(32),
            height: (height & !1).max(32),
            tint,
        }
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn strip_top(&self) -> u32 {
        self.height - self.height / 6
    }

    /// Frame number `n`.
    pub fn frame(&self, n: u32) -> I420Frame {
        let (w, h) = (self.width, self.height);
        let mut f = I420Frame::new(w, h);
        let strip = self.strip_top();
        let block = (w / 8).max(4);
        let travel = w.saturating_sub(block).max(1);
        let bx = (n * 8) % (2 * travel);
        let bx = if bx > travel { 2 * travel - bx } else { bx };
        let by = strip / 3;
        let cw = f.chroma_width();
        let (yp, up, vp) = f.planes_mut();
        for y in 0..h {
            for x in 0..w {
                let rgb = if y >= strip {
                    let bit = x * COUNTER_BITS / w;
                    if (n >> (COUNTER_BITS - 1 - bit)) & 1 == 1 {
                        [235, 235, 235]
                    } else {
                        [16, 16, 16]
                    }
                } else if (bx..bx + block).contains(&x) && (by..by + block).contains(&y) {
                    [255, 255, 255]
                } else {
                    let b = BARS[(x * 8 / w) as usize];
                    [
                        b[0].saturating_add(self.tint / 4),
                        b[1],
                        b[2].wrapping_add(self.tint),
                    ]
                };
                let [yy, u, v] = rgb_to_yuv(rgb[0], rgb[1], rgb[2]);
                yp[(y * w + x) as usize] = yy;
                if x % 2 == 0 && y % 2 == 0 {
                    let ci = ((y / 2) * cw + x / 2) as usize;
                    up[ci] = u;
                    vp[ci] = v;
                }
            }
        }
        f
    }

    /// The frame number written in a picture of this pattern (after scaling it is read at the
    /// same relative places), or `None` when the strip is not clearly black and white.
    pub fn read_counter(frame: &I420Frame) -> Option<u32> {
        let (w, h) = (frame.width(), frame.height());
        let y = h - h / 12;
        let mut n = 0;
        for bit in 0..COUNTER_BITS {
            let x = (2 * bit + 1) * w / (2 * COUNTER_BITS);
            let luma = frame.pixel(x, y)[0];
            let one = match luma {
                0..=70 => false,
                180..=255 => true,
                _ => return None,
            };
            n = (n << 1) | u32::from(one);
        }
        Some(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counter_reads_back() {
        let p = TestPattern::new(320, 180, 0);
        for n in [0, 1, 77, 4095] {
            assert_eq!(TestPattern::read_counter(&p.frame(n)), Some(n));
        }
        assert_eq!(
            TestPattern::read_counter(&p.frame(300).scale_cover(160, 90)),
            Some(300)
        );
        assert_ne!(p.frame(1).y(), p.frame(2).y(), "the block moves");
    }
}
