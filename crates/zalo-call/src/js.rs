//! JavaScript number semantics the port has to reproduce.

/// ECMAScript `ToUint32` (what `x >>> 0` does): NaN and infinities give 0,
/// everything else is truncated and taken modulo 2^32.
pub(crate) fn to_uint32(x: f64) -> u32 {
    if !x.is_finite() {
        return 0;
    }
    let t = x.trunc();
    // |t| may exceed i64; rem_euclid on f64 is exact for these magnitudes.
    let m = t.rem_euclid(4_294_967_296.0);
    // 0 <= m < 2^32 and integral, so the cast is exact.
    #[allow(clippy::cast_sign_loss)]
    let v = m as u32;
    v
}

/// `Math.round`: halves round towards +infinity.
pub(crate) fn round(x: f64) -> f64 {
    let f = x.floor();
    if x - f >= 0.5 { f + 1.0 } else { f }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uint32() {
        assert_eq!(to_uint32(-1.0), 0xffff_ffff);
        assert_eq!(to_uint32(4_294_967_296.0 + 5.7), 5);
        assert_eq!(to_uint32(f64::NAN), 0);
        assert_eq!(to_uint32(f64::INFINITY), 0);
    }

    #[test]
    fn js_round() {
        assert!((round(2.5) - 3.0).abs() < f64::EPSILON);
        assert!((round(-2.5) - -2.0).abs() < f64::EPSILON);
        assert!((round(-2.6) - -3.0).abs() < f64::EPSILON);
    }
}
