//! Pictures as another program hands them over (a `PipeWire` camera stream), so not to be trusted:
//! size, stride and length are checked before anything is converted.

use super::frame::I420Frame;

/// The largest side taken, far above what a call sends.
pub const MAX_SIDE: u32 = 4096;
/// Memory a JPEG may take while it is decoded.
const MAX_JPEG_ALLOC: u64 = 80 * 1024 * 1024;

/// The formats asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RawFormat {
    Yuy2,
    Nv12,
    Mjpeg,
}

/// One buffer as I420, or `None` when it is not what it says.
///
/// `stride` is the bytes from one row to the next (0: rows are packed). `chroma` is NV12's second
/// plane where it comes apart from the first; without it, it follows the first in `data`.
/// The size of a JPEG is its own, within [`MAX_SIDE`].
pub fn convert(
    format: RawFormat,
    width: u32,
    height: u32,
    stride: i32,
    data: &[u8],
    chroma: Option<&[u8]>,
) -> Option<I420Frame> {
    if format == RawFormat::Mjpeg {
        return jpeg(data);
    }
    if !(2..=MAX_SIDE).contains(&width) || !(2..=MAX_SIDE).contains(&height) || width % 2 != 0 {
        return None;
    }
    let (w, h) = (width as usize, height as usize);
    let row = if format == RawFormat::Yuy2 { w * 2 } else { w };
    let stride = match usize::try_from(stride).ok()? {
        0 => row,
        // Padding for alignment, not a way to make us read far.
        s if s >= row && s <= row * 2 + 4096 => s,
        _ => return None,
    };
    if format == RawFormat::Yuy2 {
        return I420Frame::from_yuyv(width, height, &rows(data, stride, row, h)?);
    }
    if height % 2 != 0 {
        return None;
    }
    let mut packed = rows(data, stride, row, h)?;
    let second = match chroma {
        Some(second) => second,
        None => data.get(stride * h..)?,
    };
    packed.extend(rows(second, stride, row, h / 2)?);
    I420Frame::from_nv12(width, height, &packed)
}

/// `count` rows of `row` bytes, `stride` apart, without the padding.
fn rows(data: &[u8], stride: usize, row: usize, count: usize) -> Option<Vec<u8>> {
    if data.len() < stride * (count - 1) + row {
        return None;
    }
    let mut out = Vec::with_capacity(row * count);
    for i in 0..count {
        out.extend_from_slice(&data[i * stride..][..row]);
    }
    Some(out)
}

fn jpeg(data: &[u8]) -> Option<I420Frame> {
    // Buffers are often longer than the picture. A picture without its end was cut.
    let end = data.iter().rposition(|&b| b != 0)?;
    let data = &data[..=end];
    if !data.ends_with(&[0xff, 0xd9]) {
        return None;
    }
    let mut reader =
        image::ImageReader::with_format(std::io::Cursor::new(data), image::ImageFormat::Jpeg);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_JPEG_ALLOC);
    reader.limits(limits);
    let rgb = reader.decode().ok()?.into_rgb8();
    I420Frame::from_rgb(rgb.width(), rgb.height(), rgb.as_raw())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(width: u32, height: u32) -> Vec<u8> {
        let rgb = image::RgbImage::from_pixel(width, height, image::Rgb([200, 30, 30]));
        let mut out = Vec::new();
        rgb.write_to(
            &mut std::io::Cursor::new(&mut out),
            image::ImageFormat::Jpeg,
        )
        .unwrap();
        out
    }

    #[test]
    fn yuy2_with_and_without_padding() {
        // Two rows of 4 pixels.
        let packed = [10, 100, 20, 200, 30, 101, 40, 201].repeat(2);
        let f = convert(RawFormat::Yuy2, 4, 2, 0, &packed, None).unwrap();
        assert_eq!(f.y(), [10, 20, 30, 40, 10, 20, 30, 40]);
        assert_eq!((f.u(), f.v()), (&[100, 101][..], &[200, 201][..]));
        let mut padded = packed[..8].to_vec();
        padded.extend([0; 4]);
        padded.extend(&packed[8..]);
        assert_eq!(
            convert(RawFormat::Yuy2, 4, 2, 12, &padded, None).unwrap(),
            f
        );
    }

    #[test]
    fn nv12_in_one_piece_or_two() {
        let y = [1, 2, 3, 4];
        let uv = [90, 240];
        let whole = [&y[..], &uv[..]].concat();
        let f = convert(RawFormat::Nv12, 2, 2, 2, &whole, None).unwrap();
        assert_eq!((f.y(), f.u(), f.v()), (&y[..], &[90][..], &[240][..]));
        assert_eq!(convert(RawFormat::Nv12, 2, 2, 0, &y, Some(&uv)).unwrap(), f);
    }

    #[test]
    fn a_jpeg_with_room_after_it() {
        let mut jpeg = picture(8, 6);
        jpeg.extend([0; 100]);
        let f = convert(RawFormat::Mjpeg, 640, 480, 0, &jpeg, None).unwrap();
        assert_eq!((f.width(), f.height()), (8, 6));
    }

    #[test]
    fn cut_and_absurd_pictures_are_refused() {
        let buffer = vec![0u8; 64 * 64 * 2];
        for format in [RawFormat::Yuy2, RawFormat::Nv12] {
            for (w, h, stride) in [
                (0, 0, 0),
                (1, 2, 0),
                (2, 1, 0),
                (3, 2, 0),
                (u32::MAX, u32::MAX, 0),
                (MAX_SIDE + 2, 2, 0),
                (64, 64, -1),
                (64, 64, 1),
                (64, 64, i32::MAX),
                (64, 64, 8000),
                (4096, 4096, 0),
            ] {
                assert!(
                    convert(format, w, h, stride, &buffer, None).is_none(),
                    "{format:?} {w}x{h} stride {stride}"
                );
            }
            assert!(convert(format, 64, 64, 0, &buffer[..63], None).is_none());
        }
        // A second plane that is too short.
        assert!(convert(RawFormat::Nv12, 4, 4, 0, &buffer, Some(&buffer[..7])).is_none());
        // The first plane alone, with nothing after it.
        assert!(convert(RawFormat::Nv12, 4, 4, 0, &buffer[..16], None).is_none());
        let jpeg = picture(64, 64);
        for bad in [
            &jpeg[..jpeg.len() / 2],
            &jpeg[..2],
            &[0; 40][..],
            &[0xff, 0xd9][..],
            &[][..],
        ] {
            assert!(convert(RawFormat::Mjpeg, 64, 64, 0, bad, None).is_none());
        }
        assert!(convert(RawFormat::Mjpeg, 8, 8, 0, &picture(5000, 8), None).is_none());
    }
}
