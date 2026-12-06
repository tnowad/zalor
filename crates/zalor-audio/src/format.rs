//! What an audio file is, from its first bytes.

/// A voice message's container or codec.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// RIFF/WAVE.
    Wav,
    /// MPEG audio (MP3), with or without an ID3 tag.
    Mp3,
    /// AAC in ADTS frames (`.aac`), the usual shape of a Zalo voice message.
    Aac,
    /// An MP4/M4A container (AAC inside).
    Mp4,
    /// AMR narrowband (`#!AMR`).
    Amr,
    /// Ogg (Opus or Vorbis).
    Ogg,
    Unknown,
}

impl Format {
    /// A short name for messages.
    pub fn name(self) -> &'static str {
        match self {
            Self::Wav => "WAV",
            Self::Mp3 => "MP3",
            Self::Aac => "AAC",
            Self::Mp4 => "M4A",
            Self::Amr => "AMR",
            Self::Ogg => "Ogg",
            Self::Unknown => "unknown",
        }
    }
}

/// The format of `bytes`.
pub fn detect(bytes: &[u8]) -> Format {
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WAVE" {
        return Format::Wav;
    }
    if bytes.starts_with(b"#!AMR") {
        return Format::Amr;
    }
    if bytes.starts_with(b"OggS") {
        return Format::Ogg;
    }
    if bytes.len() >= 8 && &bytes[4..8] == b"ftyp" {
        return Format::Mp4;
    }
    if bytes.starts_with(b"ID3") {
        return Format::Mp3;
    }
    if bytes.len() >= 2 && bytes[0] == 0xFF {
        // A frame sync: 12 set bits. ADTS has layer bits 00; MPEG audio has layer 01..11.
        if bytes[1] & 0xF6 == 0xF0 {
            return Format::Aac;
        }
        if bytes[1] & 0xE0 == 0xE0 && bytes[1] & 0x06 != 0 {
            return Format::Mp3;
        }
    }
    Format::Unknown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_by_magic() {
        assert_eq!(detect(b"RIFF\x24\0\0\0WAVEfmt "), Format::Wav);
        assert_eq!(detect(b"#!AMR\n\x04"), Format::Amr);
        assert_eq!(detect(b"OggS\0\x02"), Format::Ogg);
        assert_eq!(detect(b"\0\0\0\x20ftypM4A "), Format::Mp4);
        assert_eq!(detect(b"ID3\x04\0\0"), Format::Mp3);
        // An MPEG-1 layer III frame header, and an ADTS AAC one.
        assert_eq!(detect(&[0xFF, 0xFB, 0x90, 0x00]), Format::Mp3);
        assert_eq!(detect(&[0xFF, 0xF1, 0x50, 0x80]), Format::Aac);
        assert_eq!(detect(b"hello world!"), Format::Unknown);
        assert_eq!(detect(b""), Format::Unknown);
    }
}
