//! The video layers to publish, and reading audio levels.

use super::QUALITY_ANY;
use crate::rtp::SfuExt;
use crate::zrtp::VidQualLayer;
use serde_json::Value;
use std::time::Duration;

/// One layer row of `zrtcConfig.groupcall.spatialLayers` (temporal layer 0).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupLayer {
    pub id: u8,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub kbps: u32,
}

/// How our camera goes out in a group call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupVideoPlan {
    /// Every layer the config describes (`id = spatial * 3 + temporal`), as the receiver asks
    /// for them.
    pub layers: Vec<VidQualLayer>,
    /// Temporal layer 0 of each spatial layer: the sizes we can encode.
    pub rows: Vec<GroupLayer>,
    /// The row we encode (the second one when there are two or more, as the macOS client's
    /// second layer is what the others ask for).
    pub start: usize,
    /// Key frames at least this often.
    pub key_interval: Duration,
    /// The SFU extension of the call's mode (`None`: no extension).
    pub sfu: Option<SfuExt>,
}

impl GroupVideoPlan {
    /// The row we encode.
    pub fn encode(&self) -> GroupLayer {
        self.rows[self.start]
    }

    /// What sub 12 announces: only the encoded row, as layer 0.
    pub fn send(&self) -> Vec<VidQualLayer> {
        let r = self.encode();
        vec![VidQualLayer {
            id: 0,
            a: r.kbps,
            b: r.width as u16,
            c: r.height as u16,
        }]
    }

    /// The layer id to ask the SFU for, for a tile `width` pixels wide (0: unknown, the lowest).
    pub fn quality_for(&self, width: u32) -> u8 {
        let mut spatial: Vec<&VidQualLayer> = Vec::new();
        for l in &self.layers {
            if !spatial.iter().any(|s| s.id / 3 == l.id / 3) {
                spatial.push(l);
            }
        }
        let Some(first) = spatial.first() else {
            return QUALITY_ANY;
        };
        if width == 0 {
            return first.id;
        }
        let mut top = spatial.len();
        if spatial.len() >= 3 {
            let hi = spatial[spatial.len() - 1];
            if width < u32::from(hi.b.max(hi.c)) {
                top -= 1;
            }
        }
        spatial[..top]
            .iter()
            .rev()
            .find(|l| u32::from(l.b.min(l.c)) <= width)
            .map_or(first.id, |l| l.id)
    }
}

/// The plan of `zrtcConfig` (`groupcall.spatialLayers`, `temporalNum`, `codec`, `maxWidth`,
/// `maxHeight`, `keyFrameIntervalMs`). `None` without a usable table (no camera layers then).
#[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)] // JSON numbers, checked positive
pub fn group_video_plan(cfg: &Value) -> Option<GroupVideoPlan> {
    let gc = cfg.get("groupcall")?;
    let spatial_layers = gc.get("spatialLayers")?.as_array()?;
    let num = |v: Option<&Value>| {
        v.and_then(|v| {
            v.as_f64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
        })
    };
    let temporal = num(gc.get("temporalNum")).unwrap_or(0.0) as u32 & 0xff;
    if temporal == 0 {
        return None;
    }
    let pos = |k: &str, d: f64| num(cfg.get(k)).filter(|n| *n > 0.0).unwrap_or(d);
    let max_w = pos("maxWidth", 1280.0) as u32;
    let max_h = pos("maxHeight", 720.0) as u32;
    let key_ms = pos("keyFrameIntervalMs", 1000.0) as u64;
    let mut layers = Vec::new();
    let mut rows = Vec::new();
    let mut spatial = 0u32;
    for raw in spatial_layers {
        let (Some(fnum), Some(fden)) = (num(raw.get("factorNum")), num(raw.get("factorDen")))
        else {
            continue;
        };
        let fnum = fnum as u32 & 0xff;
        let fden = fden as u32 & 0xff;
        let (Some(kbps), Some(fps)) = (num(raw.get("bitrateKbps")), num(raw.get("fps"))) else {
            continue;
        };
        if fden == 0 || fps <= 0.0 {
            continue;
        }
        let width = (max_w * fnum / fden) & !1;
        let height = (max_h * fnum / fden) & !1;
        if width == 0 || height == 0 {
            continue;
        }
        let kbps = kbps.max(0.0) as u32;
        for t in 0..temporal {
            let wire = kbps >> (temporal - 1 - t).min(31);
            let id = (spatial * 3 + t) as u8;
            layers.push(VidQualLayer {
                id,
                a: wire,
                b: width as u16,
                c: height as u16,
            });
            if t == 0 {
                rows.push(GroupLayer {
                    id,
                    width,
                    height,
                    fps: fps as u32,
                    kbps: wire,
                });
            }
        }
        spatial += 1;
    }
    if rows.is_empty() {
        return None;
    }
    let codec = num(gc.get("codec")).unwrap_or(0.0) as i64;
    let sfu = match codec {
        60 | 61 => Some(SfuExt {
            id: 12,
            long: false,
        }),
        4 => None,
        _ => Some(SfuExt { id: 14, long: true }),
    };
    Some(GroupVideoPlan {
        start: 1.min(rows.len() - 1),
        layers,
        rows,
        key_interval: Duration::from_millis(key_ms),
        sfu,
    })
}

/// Drops the H.264 SVC units (14 prefix, 15 subset SPS, 20 extension) of a group member's frame,
/// so the base layer decodes as plain AVC.
pub fn strip_svc(annexb: &[u8]) -> Vec<u8> {
    let units = crate::video::nal_units(annexb);
    if !units
        .iter()
        .any(|u| matches!(u.first().map(|b| b & 0x1f), Some(14 | 15 | 20)))
    {
        return annexb.to_vec();
    }
    let mut out = Vec::with_capacity(annexb.len());
    for u in units {
        if matches!(u.first().map(|b| b & 0x1f), Some(14 | 15 | 20) | None) {
            continue;
        }
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(u);
    }
    out
}

/// The RFC 6464 audio level (0..=127, -dBov) of an RTP packet's one-byte extension id 2.
pub fn rtp_audio_level(rtp: &[u8]) -> Option<u8> {
    if rtp.len() < 16 || rtp[0] & 0x10 == 0 {
        return None;
    }
    let o = 12 + 4 * usize::from(rtp[0] & 0x0f);
    if o + 4 > rtp.len() || rtp[o..o + 2] != [0xbe, 0xde] {
        return None;
    }
    let words = usize::from(u16::from_be_bytes([rtp[o + 2], rtp[o + 3]]));
    let end = (o + 4 + words * 4).min(rtp.len());
    let mut i = o + 4;
    while i < end {
        let b = rtp[i];
        if b == 0 {
            i += 1;
            continue;
        }
        let id = b >> 4;
        let len = usize::from(b & 0x0f) + 1;
        if id == 15 {
            break;
        }
        if id == 2 && i + 1 < end {
            return Some(rtp[i + 1] & 0x7f);
        }
        i += 1 + len;
    }
    None
}

/// The level (-dBov) of a 16-bit PCM frame, for our audio's extension.
#[allow(clippy::cast_precision_loss, clippy::cast_sign_loss)] // a level in 0..=127
pub fn pcm_level(pcm: &[i16]) -> u8 {
    if pcm.is_empty() {
        return 127;
    }
    let sum: f64 = pcm.iter().map(|s| f64::from(*s) * f64::from(*s)).sum();
    let rms = (sum / pcm.len() as f64).sqrt() / 32768.0;
    if rms <= 0.0 {
        return 127;
    }
    (-20.0 * rms.log10()).clamp(0.0, 127.0) as u8
}
