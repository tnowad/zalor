//! A small radix-2 FFT for real signals, sized for the echo canceller's
//! 128-point blocks.
//!
//! A real transform of `n` points runs as a complex transform of `n / 2`
//! points on the even and odd samples packed as real and imaginary parts, then
//! one split pass. The forward transform is unscaled; [`RealFft::inverse`]
//! divides by `n`, so `inverse(forward(x)) == x`.

// Indices and sizes are small powers of two.
#![allow(clippy::cast_precision_loss)]

use std::f64::consts::PI;
use std::ops::{Add, AddAssign, Mul, Sub};

/// A complex number in `f32`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct C {
    pub re: f32,
    pub im: f32,
}

impl C {
    pub const ZERO: Self = Self { re: 0.0, im: 0.0 };

    pub const fn new(re: f32, im: f32) -> Self {
        Self { re, im }
    }

    pub fn conj(self) -> Self {
        Self::new(self.re, -self.im)
    }

    pub fn norm_sqr(self) -> f32 {
        self.re * self.re + self.im * self.im
    }

    pub fn scale(self, k: f32) -> Self {
        Self::new(self.re * k, self.im * k)
    }

    /// `self * i`.
    fn mul_i(self) -> Self {
        Self::new(-self.im, self.re)
    }
}

impl Add for C {
    type Output = Self;
    fn add(self, o: Self) -> Self {
        Self::new(self.re + o.re, self.im + o.im)
    }
}

impl AddAssign for C {
    fn add_assign(&mut self, o: Self) {
        self.re += o.re;
        self.im += o.im;
    }
}

impl Sub for C {
    type Output = Self;
    fn sub(self, o: Self) -> Self {
        Self::new(self.re - o.re, self.im - o.im)
    }
}

impl Mul for C {
    type Output = Self;
    fn mul(self, o: Self) -> Self {
        Self::new(
            self.re * o.re - self.im * o.im,
            self.re * o.im + self.im * o.re,
        )
    }
}

/// In-place iterative radix-2 complex FFT of a fixed size.
#[derive(Debug, Clone)]
struct ComplexFft {
    n: usize,
    /// `e^{-2 pi i k / n}` for `k < n / 2`.
    twiddles: Vec<C>,
    bit_rev: Vec<usize>,
}

impl ComplexFft {
    fn new(n: usize) -> Self {
        assert!(
            n.is_power_of_two() && n >= 2,
            "FFT size must be a power of two"
        );
        let bits = n.trailing_zeros();
        let twiddles = (0..n / 2)
            .map(|k| {
                let a = -2.0 * PI * k as f64 / n as f64;
                C::new(a.cos() as f32, a.sin() as f32)
            })
            .collect();
        let bit_rev = (0..n)
            .map(|i: usize| i.reverse_bits() >> (usize::BITS - bits))
            .collect();
        Self {
            n,
            twiddles,
            bit_rev,
        }
    }

    /// Unscaled transform; `inverse` uses the conjugate twiddles.
    fn run(&self, buf: &mut [C], inverse: bool) {
        debug_assert_eq!(buf.len(), self.n);
        for (i, &j) in self.bit_rev.iter().enumerate() {
            if i < j {
                buf.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= self.n {
            let half = len / 2;
            let step = self.n / len;
            for block in buf.chunks_exact_mut(len) {
                let (lo, hi) = block.split_at_mut(half);
                for (k, (a, b)) in lo.iter_mut().zip(hi.iter_mut()).enumerate() {
                    let w = self.twiddles[k * step];
                    let w = if inverse { w.conj() } else { w };
                    let t = *b * w;
                    *b = *a - t;
                    *a += t;
                }
            }
            len *= 2;
        }
    }
}

/// FFT of `n` real samples to `n / 2 + 1` bins, and back.
#[derive(Debug, Clone)]
pub(crate) struct RealFft {
    n: usize,
    half: ComplexFft,
    /// `e^{-2 pi i k / n}` for `k <= n / 2`.
    split: Vec<C>,
    scratch: Vec<C>,
}

impl RealFft {
    pub fn new(n: usize) -> Self {
        assert!(
            n.is_power_of_two() && n >= 4,
            "FFT size must be a power of two"
        );
        let split = (0..=n / 2)
            .map(|k| {
                let a = -2.0 * PI * k as f64 / n as f64;
                C::new(a.cos() as f32, a.sin() as f32)
            })
            .collect();
        Self {
            n,
            half: ComplexFft::new(n / 2),
            split,
            scratch: vec![C::ZERO; n / 2],
        }
    }

    /// Number of bins, `n / 2 + 1`.
    #[cfg(test)]
    pub fn bins(&self) -> usize {
        self.n / 2 + 1
    }

    pub fn forward(&mut self, input: &[f32], out: &mut [C]) {
        let m = self.n / 2;
        debug_assert_eq!(input.len(), self.n);
        debug_assert_eq!(out.len(), m + 1);
        for (z, pair) in self.scratch.iter_mut().zip(input.as_chunks::<2>().0) {
            *z = C::new(pair[0], pair[1]);
        }
        self.half.run(&mut self.scratch, false);
        let z = &self.scratch;
        for (k, o) in out.iter_mut().enumerate() {
            let zk = z[k % m];
            let zmk = z[(m - k) % m].conj();
            let even = (zk + zmk).scale(0.5);
            // (zk - zmk) / 2i
            let odd = (zk - zmk).mul_i().scale(-0.5);
            *o = even + self.split[k] * odd;
        }
    }

    /// Inverse of [`forward`](Self::forward). The imaginary parts of the DC
    /// and Nyquist bins are ignored.
    pub fn inverse(&mut self, input: &[C], out: &mut [f32]) {
        let m = self.n / 2;
        debug_assert_eq!(input.len(), m + 1);
        debug_assert_eq!(out.len(), self.n);
        let first = C::new(input[0].re, 0.0);
        let last = C::new(input[m].re, 0.0);
        let bin = |k: usize| match k {
            0 => first,
            k if k == m => last,
            k => input[k],
        };
        for (k, z) in self.scratch.iter_mut().enumerate() {
            let a = bin(k);
            let b = bin(m - k).conj();
            let even = (a + b).scale(0.5);
            let odd = ((a - b) * self.split[k].conj()).scale(0.5);
            *z = even + odd.mul_i();
        }
        self.half.run(&mut self.scratch, true);
        let scale = 1.0 / m as f32;
        for (pair, z) in out.as_chunks_mut::<2>().0.iter_mut().zip(&self.scratch) {
            pair[0] = z.re * scale;
            pair[1] = z.im * scale;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_a_direct_dft_and_round_trips() {
        let n = 128;
        let x: Vec<f32> = (0..n)
            .map(|i| ((i * 37 % 11) as f32 - 5.0) * 0.1 + (i as f32 * 0.3).sin())
            .collect();
        let mut fft = RealFft::new(n);
        let mut spec = vec![C::ZERO; fft.bins()];
        fft.forward(&x, &mut spec);
        for (k, s) in spec.iter().enumerate() {
            let (mut re, mut im) = (0.0f64, 0.0f64);
            for (i, &v) in x.iter().enumerate() {
                let a = -2.0 * PI * (k * i) as f64 / n as f64;
                re += f64::from(v) * a.cos();
                im += f64::from(v) * a.sin();
            }
            assert!((f64::from(s.re) - re).abs() < 1e-3, "bin {k} re");
            assert!((f64::from(s.im) - im).abs() < 1e-3, "bin {k} im");
        }
        let mut back = vec![0.0; n];
        fft.inverse(&spec, &mut back);
        for (a, b) in x.iter().zip(&back) {
            assert!((a - b).abs() < 1e-5);
        }
    }
}
