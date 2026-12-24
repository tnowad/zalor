//! A camera picture given as three planes with their own strides (Android's `YUV_420_888`)
//! turned into an upright [`I420Frame`].

use super::frame::I420Frame;

/// The planes of one picture. `u_stride` and `u_step` also describe `v`.
#[derive(Debug, Clone, Copy)]
pub struct Planes<'a> {
    pub y: &'a [u8],
    pub y_stride: usize,
    pub u: &'a [u8],
    pub v: &'a [u8],
    pub uv_stride: usize,
    /// Bytes from one chroma sample to the next in a row: 1 planar, 2 interleaved.
    pub uv_step: usize,
}

/// How far clockwise the sensor's picture must be turned to be upright, from the angle the
/// sensor is mounted at and how far the display is turned from the phone's natural position.
pub fn upright_rotation(sensor: u32, display: u32, front: bool) -> u32 {
    if front {
        (sensor + display) % 360
    } else {
        (sensor % 360 + 360 - display % 360) % 360
    }
}

/// A plane as it lies in memory.
#[derive(Clone, Copy)]
struct Plane<'a> {
    data: &'a [u8],
    stride: usize,
    step: usize,
    width: usize,
    height: usize,
}

impl Plane<'_> {
    /// Whether every sample is inside `data` (the last row may stop short of the stride).
    fn fits(&self) -> bool {
        self.width > 0
            && self.height > 0
            && self.step > 0
            && self.data.len() > (self.height - 1) * self.stride + (self.width - 1) * self.step
    }

    /// Writes the plane turned `rotation` degrees clockwise into `out`, `out_width` wide.
    fn turn_into(&self, rotation: u32, out: &mut [u8], out_width: usize) {
        let (w, h) = (self.width, self.height);
        for (y, row) in out.chunks_exact_mut(out_width).enumerate() {
            for (x, pixel) in row.iter_mut().enumerate() {
                let (sx, sy) = match rotation {
                    90 => (y, h - 1 - x),
                    180 => (w - 1 - x, h - 1 - y),
                    270 => (w - 1 - y, x),
                    _ => (x, y),
                };
                *pixel = self.data[sy * self.stride + sx * self.step];
            }
        }
    }
}

/// The `width` x `height` picture in `planes`, turned `rotation` degrees clockwise (0, 90, 180
/// or 270). Odd sizes lose their last row or column. `None` when a plane is too short.
#[expect(clippy::many_single_char_names, reason = "the planes' own names")]
pub fn from_yuv420(
    planes: &Planes<'_>,
    width: u32,
    height: u32,
    rotation: u32,
) -> Option<I420Frame> {
    let (width, height) = (width & !1, height & !1);
    let (w, h) = (width as usize, height as usize);
    let y = Plane {
        data: planes.y,
        stride: planes.y_stride,
        step: 1,
        width: w,
        height: h,
    };
    let chroma = |data| Plane {
        data,
        stride: planes.uv_stride,
        step: planes.uv_step,
        width: w / 2,
        height: h / 2,
    };
    let (u, v) = (chroma(planes.u), chroma(planes.v));
    if !(y.fits() && u.fits() && v.fits()) {
        return None;
    }
    let (out_w, out_h) = match rotation {
        90 | 270 => (height, width),
        _ => (width, height),
    };
    let mut frame = I420Frame::new(out_w, out_h);
    let (out_y, out_u, out_v) = frame.planes_mut();
    y.turn_into(rotation, out_y, out_w as usize);
    u.turn_into(rotation, out_u, out_w as usize / 2);
    v.turn_into(rotation, out_v, out_w as usize / 2);
    Some(frame)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 4x2 luma `0..8` with padded rows; interleaved chroma, U = 10, 11 and V = 20, 21.
    fn turned(rotation: u32) -> I420Frame {
        let y = [0, 1, 2, 3, 99, 4, 5, 6, 7];
        let uv = [10, 20, 11, 21];
        let planes = Planes {
            y: &y,
            y_stride: 5,
            u: &uv[..3],
            v: &uv[1..],
            uv_stride: 4,
            uv_step: 2,
        };
        from_yuv420(&planes, 4, 2, rotation).unwrap()
    }

    #[test]
    fn strides_are_skipped_and_the_picture_is_turned() {
        for (rotation, size, y, u, v) in [
            (0, (4, 2), [0, 1, 2, 3, 4, 5, 6, 7], [10, 11], [20, 21]),
            (90, (2, 4), [4, 0, 5, 1, 6, 2, 7, 3], [10, 11], [20, 21]),
            (180, (4, 2), [7, 6, 5, 4, 3, 2, 1, 0], [11, 10], [21, 20]),
            (270, (2, 4), [3, 7, 2, 6, 1, 5, 0, 4], [11, 10], [21, 20]),
        ] {
            let mut f = turned(rotation);
            assert_eq!((f.width(), f.height()), size, "{rotation}");
            let (got_y, got_u, got_v) = f.planes_mut();
            assert_eq!(got_y, y, "{rotation}");
            assert_eq!(got_u, u, "{rotation}");
            assert_eq!(got_v, v, "{rotation}");
        }
    }

    #[test]
    fn a_short_plane_is_refused() {
        let planes = Planes {
            y: &[0; 7],
            y_stride: 4,
            u: &[0; 2],
            v: &[0; 2],
            uv_stride: 2,
            uv_step: 1,
        };
        assert!(from_yuv420(&planes, 4, 2, 0).is_none());
    }

    #[test]
    fn a_phone_held_upright_or_on_its_side() {
        // The usual mounting: back 90 degrees, front 270.
        assert_eq!(upright_rotation(90, 0, false), 90);
        assert_eq!(upright_rotation(270, 0, true), 270);
        assert_eq!(upright_rotation(90, 90, false), 0);
        assert_eq!(upright_rotation(270, 90, true), 0);
        assert_eq!(upright_rotation(90, 270, false), 180);
    }
}
