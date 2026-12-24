//! `multipart/form-data` bodies (RFC 7578), for the chunked photo and file
//! uploads (`docs/re/attachments.md` §2).
//!
//! The official client posts each chunk as a browser `FormData` with one file
//! field, `chunkContent`; the encrypted `params` travel in the query string,
//! not in the body. [`Multipart::encode`] writes the body byte for byte so
//! that tests can check it and [`super::ReqwestTransport`] sends it as is.

use std::sync::Arc;

/// One field of a multipart body.
#[derive(Clone, PartialEq, Eq)]
pub struct Part {
    pub name: String,
    /// `filename=` of the `Content-Disposition`; `None` for a plain field.
    pub file_name: Option<String>,
    /// `Content-Type` of the part; `None` writes no header (plain fields).
    pub content_type: Option<String>,
    pub data: Arc<[u8]>,
}

zalo_redact::redacted_debug!(
    struct Part {}
);

impl Part {
    /// A plain text field.
    pub fn text(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            file_name: None,
            content_type: None,
            data: value.into().into_bytes().into(),
        }
    }

    /// A file field (a `Blob` appended with a file name).
    pub fn file(
        name: impl Into<String>,
        file_name: impl Into<String>,
        content_type: impl Into<String>,
        data: impl Into<Arc<[u8]>>,
    ) -> Self {
        Self {
            name: name.into(),
            file_name: Some(file_name.into()),
            content_type: Some(content_type.into()),
            data: data.into(),
        }
    }
}

/// A `multipart/form-data` body: its parts, in order, and the boundary.
#[derive(Clone, PartialEq, Eq)]
pub struct Multipart {
    pub boundary: String,
    pub parts: Vec<Part>,
}

zalo_redact::redacted_debug!(
    struct Multipart {}
);

impl Multipart {
    /// An empty body with a fresh random boundary in the style browsers use
    /// (`----WebKitFormBoundary` + 16 alphanumerics).
    pub fn new() -> Self {
        Self::with_boundary(random_boundary())
    }

    /// An empty body with a fixed boundary (tests).
    pub fn with_boundary(boundary: impl Into<String>) -> Self {
        Self {
            boundary: boundary.into(),
            parts: Vec::new(),
        }
    }

    #[must_use]
    pub fn part(mut self, part: Part) -> Self {
        self.parts.push(part);
        self
    }

    /// The `Content-Type` header value.
    pub fn content_type(&self) -> String {
        format!("multipart/form-data; boundary={}", self.boundary)
    }

    /// Total payload bytes of the parts (not counting headers), for progress.
    pub fn payload_len(&self) -> usize {
        self.parts.iter().map(|p| p.data.len()).sum()
    }

    /// The body bytes.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.payload_len() + 256 * (self.parts.len() + 1));
        for p in &self.parts {
            out.extend_from_slice(b"--");
            out.extend_from_slice(self.boundary.as_bytes());
            out.extend_from_slice(b"\r\nContent-Disposition: form-data; name=\"");
            out.extend_from_slice(escape_quoted(&p.name).as_bytes());
            out.push(b'"');
            if let Some(f) = &p.file_name {
                out.extend_from_slice(b"; filename=\"");
                out.extend_from_slice(escape_quoted(f).as_bytes());
                out.push(b'"');
            }
            out.extend_from_slice(b"\r\n");
            if let Some(ct) = &p.content_type {
                out.extend_from_slice(b"Content-Type: ");
                out.extend_from_slice(ct.as_bytes());
                out.extend_from_slice(b"\r\n");
            }
            out.extend_from_slice(b"\r\n");
            out.extend_from_slice(&p.data);
            out.extend_from_slice(b"\r\n");
        }
        out.extend_from_slice(b"--");
        out.extend_from_slice(self.boundary.as_bytes());
        out.extend_from_slice(b"--\r\n");
        out
    }

    /// Parses a body written by [`Multipart::encode`] (for fake servers in
    /// tests). Returns `None` when it is not one.
    pub fn decode(boundary: &str, body: &[u8]) -> Option<Self> {
        let delim = format!("--{boundary}");
        let mut rest = body.strip_prefix(delim.as_bytes())?;
        let mut parts = Vec::new();
        let sep = format!("\r\n--{boundary}");
        loop {
            if rest.starts_with(b"--") {
                return Some(Self {
                    boundary: boundary.to_owned(),
                    parts,
                });
            }
            rest = rest.strip_prefix(b"\r\n")?;
            let head_end = find(rest, b"\r\n\r\n")?;
            let head = std::str::from_utf8(&rest[..head_end]).ok()?;
            rest = &rest[head_end + 4..];
            let end = find(rest, sep.as_bytes())?;
            let data: Arc<[u8]> = rest[..end].into();
            rest = &rest[end + sep.len()..];
            let mut part = Part {
                name: String::new(),
                file_name: None,
                content_type: None,
                data,
            };
            for line in head.split("\r\n") {
                if let Some(ct) = line.strip_prefix("Content-Type: ") {
                    part.content_type = Some(ct.to_owned());
                } else if let Some(cd) = line.strip_prefix("Content-Disposition: form-data") {
                    part.name = quoted_param(cd, "name")?;
                    part.file_name = quoted_param(cd, "filename");
                }
            }
            parts.push(part);
        }
    }

    /// The first part named `name`.
    pub fn get(&self, name: &str) -> Option<&Part> {
        self.parts.iter().find(|p| p.name == name)
    }
}

impl Default for Multipart {
    fn default() -> Self {
        Self::new()
    }
}

/// Browsers percent-encode `"`, CR and LF in field and file names (WHATWG
/// "multipart/form-data encoding algorithm").
fn escape_quoted(s: &str) -> String {
    s.replace('"', "%22")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

fn quoted_param(header: &str, key: &str) -> Option<String> {
    let pat = format!("; {key}=\"");
    let start = header.find(&pat)? + pat.len();
    let end = header[start..].find('"')? + start;
    Some(header[start..end].to_owned())
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn random_boundary() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut bytes = [0u8; 16];
    // getrandom failing leaves zeros: still a valid (if predictable) boundary.
    let _ = getrandom::getrandom(&mut bytes);
    let tail: String = bytes
        .iter()
        .map(|b| char::from(ALPHABET[usize::from(*b) % ALPHABET.len()]))
        .collect();
    format!("----WebKitFormBoundary{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_text_and_file_parts_byte_for_byte() {
        let m = Multipart::with_boundary("XyZ")
            .part(Part::text("a", "1"))
            .part(Part::file(
                "chunkContent",
                "p\"ic.jpg",
                "image/jpeg",
                b"\x00\xffAB".to_vec(),
            ));
        assert_eq!(m.content_type(), "multipart/form-data; boundary=XyZ");
        assert_eq!(
            m.encode(),
            b"--XyZ\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\n1\r\n\
--XyZ\r\nContent-Disposition: form-data; name=\"chunkContent\"; filename=\"p%22ic.jpg\"\r\n\
Content-Type: image/jpeg\r\n\r\n\x00\xffAB\r\n--XyZ--\r\n"
                .to_vec()
        );
        assert_eq!(m.payload_len(), 5);
    }

    #[test]
    fn decode_round_trips() {
        let m = Multipart::new()
            .part(Part::file(
                "chunkContent",
                "a.bin",
                "application/octet-stream",
                vec![13u8, 10, 45, 45, 0, 1, 2],
            ))
            .part(Part::text("x", "y"));
        assert!(m.boundary.starts_with("----WebKitFormBoundary"));
        assert_eq!(m.boundary.len(), 22 + 16);
        let back = Multipart::decode(&m.boundary, &m.encode()).unwrap();
        assert_eq!(back, m);
        assert_eq!(
            &*back.get("chunkContent").unwrap().data,
            &[13u8, 10, 45, 45, 0, 1, 2]
        );
        assert!(Multipart::decode("other", &m.encode()).is_none());
    }

    #[test]
    fn empty_body_is_just_the_close_delimiter() {
        assert_eq!(Multipart::with_boundary("b").encode(), b"--b--\r\n");
    }
}
