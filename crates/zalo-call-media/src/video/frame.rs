//! Raw pictures: planar YUV 4:2:0 ([`I420Frame`]) for the codec and RGBA ([`RgbaImage`]) for the
//! screen, with the conversions between them and from the usual camera formats.
//!
//! Colour conversions use BT.601 limited range (what H.264 cameras and decoders default to), in
//! integer arithmetic. Scaling is nearest-neighbour: these pictures are at most 1280x720 and
//! scaled down for a preview or up to a rung, where speed matters more than filtering.

// Pixel maths reads best with the usual one-letter names (y, u, v, w, h, r, g, b).
#![allow(clippy::many_single_char_names, clippy::similar_names)]

/// A planar YUV 4:2:0 picture with tightly packed planes (stride = width).
#[derive(Clone, PartialEq, Eq)]
pub struct I420Frame {
    width: u32,
    height: u32,
    y: Vec<u8>,
    u: Vec<u8>,
    v: Vec<u8>,
}

impl std::fmt::Debug for I420Frame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "I420Frame({}x{})", self.width, self.height)
    }
}

/// An RGBA picture, 4 bytes per pixel, rows top to bottom.
#[derive(Clone, PartialEq, Eq)]
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl std::fmt::Debug for RgbaImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RgbaImage({}x{})", self.width, self.height)
    }
}

fn clamp8(v: i32) -> u8 {
    #[allow(clippy::cast_sign_loss)] // clamped to 0..=255
    let b = v.clamp(0, 255) as u8;
    b
}

/// BT.601 limited range, YUV to RGB.
pub fn yuv_to_rgb(y: u8, u: u8, v: u8) -> [u8; 3] {
    let c = 298 * (i32::from(y) - 16);
    let d = i32::from(u) - 128;
    let e = i32::from(v) - 128;
    [
        clamp8((c + 409 * e + 128) >> 8),
        clamp8((c - 100 * d - 208 * e + 128) >> 8),
        clamp8((c + 516 * d + 128) >> 8),
    ]
}

/// BT.601 limited range, RGB to YUV.
pub fn rgb_to_yuv(r: u8, g: u8, b: u8) -> [u8; 3] {
    let (r, g, b) = (i32::from(r), i32::from(g), i32::from(b));
    [
        clamp8(((66 * r + 129 * g + 25 * b + 128) >> 8) + 16),
        clamp8(((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128),
        clamp8(((112 * r - 94 * g - 18 * b + 128) >> 8) + 128),
    ]
}

impl I420Frame {
    /// A black picture. Odd sizes are allowed (the chroma planes round up).
    pub fn new(width: u32, height: u32) -> Self {
        let (cw, ch) = (width.div_ceil(2), height.div_ceil(2));
        Self {
            width,
            height,
            y: vec![16; (width * height) as usize],
            u: vec![128; (cw * ch) as usize],
            v: vec![128; (cw * ch) as usize],
        }
    }

    /// From packed planes; `None` when a plane has the wrong length.
    pub fn from_planes(
        width: u32,
        height: u32,
        y: Vec<u8>,
        u: Vec<u8>,
        v: Vec<u8>,
    ) -> Option<Self> {
        let chroma = (width.div_ceil(2) * height.div_ceil(2)) as usize;
        (y.len() == (width * height) as usize && u.len() == chroma && v.len() == chroma).then_some(
            Self {
                width,
                height,
                y,
                u,
                v,
            },
        )
    }

    /// From planes with row strides (what a decoder gives).
    #[allow(clippy::too_many_arguments)]
    pub fn from_strided(
        width: u32,
        height: u32,
        (y, u, v): (&[u8], &[u8], &[u8]),
        (sy, su, sv): (usize, usize, usize),
    ) -> Option<Self> {
        let (w, h) = (width as usize, height as usize);
        let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
        let copy = |plane: &[u8], stride: usize, pw: usize, ph: usize| -> Option<Vec<u8>> {
            if ph == 0 {
                return Some(Vec::new());
            }
            if stride < pw || plane.len() < stride * (ph - 1) + pw {
                return None;
            }
            let mut out = Vec::with_capacity(pw * ph);
            for row in 0..ph {
                out.extend_from_slice(&plane[row * stride..row * stride + pw]);
            }
            Some(out)
        };
        Self::from_planes(
            width,
            height,
            copy(y, sy, w, h)?,
            copy(u, su, cw, ch)?,
            copy(v, sv, cw, ch)?,
        )
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// Width of the chroma planes.
    pub fn chroma_width(&self) -> u32 {
        self.width.div_ceil(2)
    }

    pub fn y(&self) -> &[u8] {
        &self.y
    }

    pub fn u(&self) -> &[u8] {
        &self.u
    }

    pub fn v(&self) -> &[u8] {
        &self.v
    }

    /// Mutable planes `(y, u, v)`, for drawing.
    pub fn planes_mut(&mut self) -> (&mut [u8], &mut [u8], &mut [u8]) {
        (&mut self.y, &mut self.u, &mut self.v)
    }

    /// The colour of pixel `(x, y)` as YUV.
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 3] {
        let ci = ((y / 2) * self.chroma_width() + x / 2) as usize;
        [
            self.y[(y * self.width + x) as usize],
            self.u[ci],
            self.v[ci],
        ]
    }

    /// Scaled to exactly `width` x `height`, filling it: the centre of the picture is cut to the
    /// target's aspect ratio (no black bars), then sampled nearest-neighbour.
    #[must_use]
    pub fn scale_cover(&self, width: u32, height: u32) -> Self {
        if (width, height) == (self.width, self.height) {
            return self.clone();
        }
        if width == 0 || height == 0 || self.width == 0 || self.height == 0 {
            return Self::new(width, height);
        }
        // The source window with the target's aspect ratio.
        let (sw, sh) = (u64::from(self.width), u64::from(self.height));
        let (tw, th) = (u64::from(width), u64::from(height));
        let (cw, ch) = if sw * th > sh * tw {
            ((sh * tw / th).max(1), sh)
        } else {
            (sw, (sw * th / tw).max(1))
        };
        let (cx, cy) = ((sw - cw) / 2, (sh - ch) / 2);
        let map =
            |t: u64, tn: u64, c: u64, off: u64| -> u32 { (off + (t * c + c / 2) / tn) as u32 };
        let xs: Vec<u32> = (0..tw).map(|x| map(x, tw, cw, cx)).collect();
        let ys: Vec<u32> = (0..th).map(|y| map(y, th, ch, cy)).collect();
        let mut out = Self::new(width, height);
        for (ty, &sy) in ys.iter().enumerate() {
            let src = &self.y[(sy * self.width) as usize..][..self.width as usize];
            let dst = &mut out.y[ty * width as usize..][..width as usize];
            for (d, &sx) in dst.iter_mut().zip(&xs) {
                *d = src[sx as usize];
            }
        }
        let (scw, ocw) = (self.chroma_width() as usize, out.chroma_width() as usize);
        for ty in 0..height.div_ceil(2) as usize {
            let sy = ys[(ty * 2).min(ys.len() - 1)] as usize / 2;
            for tx in 0..ocw {
                let sx = xs[(tx * 2).min(xs.len() - 1)] as usize / 2;
                out.u[ty * ocw + tx] = self.u[sy * scw + sx];
                out.v[ty * ocw + tx] = self.v[sy * scw + sx];
            }
        }
        out
    }

    /// Scaled down (never up) so that its longer side is at most `max_side`, aspect kept, even
    /// sizes.
    #[must_use]
    pub fn scale_to_fit(&self, max_side: u32) -> Self {
        let long = self.width.max(self.height);
        if long <= max_side || long == 0 {
            return self.clone();
        }
        let w =
            ((u64::from(self.width) * u64::from(max_side) / u64::from(long)) as u32 & !1).max(2);
        let h =
            ((u64::from(self.height) * u64::from(max_side) / u64::from(long)) as u32 & !1).max(2);
        self.scale_cover(w, h)
    }

    /// The picture as RGBA (alpha 255).
    pub fn to_rgba(&self) -> RgbaImage {
        let (w, h) = (self.width as usize, self.height as usize);
        let cw = self.chroma_width() as usize;
        let mut pixels = vec![255u8; w * h * 4];
        for row in 0..h {
            let yrow = &self.y[row * w..][..w];
            let urow = &self.u[(row / 2) * cw..][..cw];
            let vrow = &self.v[(row / 2) * cw..][..cw];
            let out = &mut pixels[row * w * 4..][..w * 4];
            for (x, px) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let [r, g, b] = yuv_to_rgb(yrow[x], urow[x / 2], vrow[x / 2]);
                px[0] = r;
                px[1] = g;
                px[2] = b;
            }
        }
        RgbaImage {
            width: self.width,
            height: self.height,
            pixels,
        }
    }

    /// From RGBA (alpha ignored); chroma is the average of each 2x2 block. `None` when `rgba`
    /// is too short.
    pub fn from_rgba(width: u32, height: u32, rgba: &[u8]) -> Option<Self> {
        Self::from_packed_rgb(width, height, rgba, 4)
    }

    /// From packed RGB, 3 bytes per pixel.
    pub fn from_rgb(width: u32, height: u32, rgb: &[u8]) -> Option<Self> {
        Self::from_packed_rgb(width, height, rgb, 3)
    }

    fn from_packed_rgb(width: u32, height: u32, data: &[u8], bpp: usize) -> Option<Self> {
        let (w, h) = (width as usize, height as usize);
        if data.len() < w * h * bpp {
            return None;
        }
        let mut f = Self::new(width, height);
        let cw = f.chroma_width() as usize;
        let mut sums = vec![[0i32; 3]; cw * h.div_ceil(2)];
        let mut counts = vec![0i32; cw * h.div_ceil(2)];
        for row in 0..h {
            for x in 0..w {
                let p = &data[(row * w + x) * bpp..];
                let [y, u, v] = rgb_to_yuv(p[0], p[1], p[2]);
                f.y[row * w + x] = y;
                let ci = (row / 2) * cw + x / 2;
                sums[ci][0] += i32::from(u);
                sums[ci][1] += i32::from(v);
                counts[ci] += 1;
            }
        }
        for (i, (s, n)) in sums.iter().zip(&counts).enumerate() {
            let n = (*n).max(1);
            f.u[i] = clamp8((s[0] + n / 2) / n);
            f.v[i] = clamp8((s[1] + n / 2) / n);
        }
        Some(f)
    }

    /// From packed YUYV 4:2:2 (`Y0 U Y1 V`), what most webcams send uncompressed. Chroma rows
    /// are taken from the even lines. `None` when the data is too short or the width odd.
    pub fn from_yuyv(width: u32, height: u32, data: &[u8]) -> Option<Self> {
        let (w, h) = (width as usize, height as usize);
        if w % 2 != 0 || data.len() < w * h * 2 {
            return None;
        }
        let mut f = Self::new(width, height);
        let cw = w / 2;
        for row in 0..h {
            let src = &data[row * w * 2..][..w * 2];
            for (i, quad) in src.as_chunks::<4>().0.iter().enumerate() {
                f.y[row * w + 2 * i] = quad[0];
                f.y[row * w + 2 * i + 1] = quad[2];
                if row % 2 == 0 {
                    f.u[(row / 2) * cw + i] = quad[1];
                    f.v[(row / 2) * cw + i] = quad[3];
                }
            }
        }
        Some(f)
    }

    /// From NV12 (a Y plane, then interleaved U/V at half resolution).
    pub fn from_nv12(width: u32, height: u32, data: &[u8]) -> Option<Self> {
        let (w, h) = (width as usize, height as usize);
        let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
        if data.len() < w * h + cw * ch * 2 {
            return None;
        }
        let mut f = Self::new(width, height);
        f.y.copy_from_slice(&data[..w * h]);
        for (i, uv) in data[w * h..w * h + cw * ch * 2]
            .as_chunks::<2>()
            .0
            .iter()
            .enumerate()
        {
            f.u[i] = uv[0];
            f.v[i] = uv[1];
        }
        Some(f)
    }
}

impl RgbaImage {
    /// The RGB of pixel `(x, y)`.
    pub fn rgb(&self, x: u32, y: u32) -> [u8; 3] {
        let i = ((y * self.width + x) * 4) as usize;
        [self.pixels[i], self.pixels[i + 1], self.pixels[i + 2]]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_survive_a_round_trip() {
        for rgb in [
            [255, 0, 0],
            [0, 255, 0],
            [0, 0, 255],
            [255, 255, 255],
            [20, 20, 20],
            [200, 120, 40],
        ] {
            let [y, u, v] = rgb_to_yuv(rgb[0], rgb[1], rgb[2]);
            let back = yuv_to_rgb(y, u, v);
            for c in 0..3 {
                assert!(back[c].abs_diff(rgb[c]) <= 3, "{rgb:?} -> {back:?}");
            }
        }
    }

    #[test]
    fn rgba_and_yuyv_and_nv12() {
        let rgba: Vec<u8> = [[255u8, 0, 0, 255]; 16].concat();
        let f = I420Frame::from_rgba(4, 4, &rgba).unwrap();
        let back = f.to_rgba();
        assert!(back.rgb(3, 3)[0] > 240 && back.rgb(3, 3)[1] < 15);
        // YUYV: two grey pixels per quad.
        let yuyv = [100u8, 128, 100, 128].repeat(4);
        let f = I420Frame::from_yuyv(4, 2, &yuyv).unwrap();
        assert_eq!(f.pixel(3, 1), [100, 128, 128]);
        assert!(I420Frame::from_yuyv(3, 2, &yuyv).is_none());
        let mut nv12 = vec![50u8; 16];
        nv12.extend_from_slice(&[90, 160, 90, 160, 90, 160, 90, 160]);
        let f = I420Frame::from_nv12(4, 4, &nv12).unwrap();
        assert_eq!(f.pixel(2, 2), [50, 90, 160]);
    }

    #[test]
    fn scale_cover_crops_the_centre() {
        // 8x4: left half black, right half white; scaled to a 2x2 square keeps the middle.
        let mut f = I420Frame::new(8, 4);
        for row in 0..4 {
            for x in 4..8 {
                f.y[row * 8 + x] = 235;
            }
        }
        let s = f.scale_cover(2, 2);
        assert_eq!((s.width(), s.height()), (2, 2));
        assert_eq!(s.y(), &[16, 235, 16, 235]);
        let small = I420Frame::new(1280, 720).scale_to_fit(320);
        assert_eq!((small.width(), small.height()), (320, 180));
        let odd = I420Frame::new(5, 3).scale_cover(7, 9);
        assert_eq!(odd.u().len(), 4 * 5);
    }

    #[test]
    fn strided_planes() {
        let y = [1u8, 2, 0, 0, 3, 4, 0, 0];
        let f = I420Frame::from_strided(2, 2, (&y, &[5, 0], &[6, 0]), (4, 2, 2)).unwrap();
        assert_eq!(f.y(), &[1, 2, 3, 4]);
        assert_eq!((f.u(), f.v()), (&[5][..], &[6][..]));
        assert!(I420Frame::from_strided(2, 2, (&y[..5], &[5], &[6]), (4, 2, 2)).is_none());
    }
}
