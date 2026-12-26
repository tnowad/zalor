//! `zalor icons extract <Zalo install>`: copies the icons of the user's own Zalo PC into zalor's
//! data directory, for the app to draw ([`zalor_model::zalo_icons`]), and the timing of its
//! reaction burst.
//!
//! The install is untrusted data: nothing in it is run, sizes are capped and every offset of the
//! binary font is bounds-checked.

mod burst;

pub use crate::cli::IconsCmd;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, bail};
use resvg::{tiny_skia, usvg};
use zalor_model::zalo_icons as set;

/// Largest file read from the install.
const MAX_FILE: u64 = 16 * 1024 * 1024;
/// The main bundle, which holds the burst, is larger (23 MB in 26.x).
const MAX_BUNDLE: u64 = 64 * 1024 * 1024;

pub fn run(cmd: &IconsCmd) -> anyhow::Result<()> {
    let IconsCmd::Extract(args) = cmd;
    let out = match &args.out {
        Some(out) => out.clone(),
        None => zalo_client::session::data_dir()?.join(set::DIR),
    };
    let report = extract(&args.source, &out)?;
    println!(
        "{} of {} icons and {} of {} file-type icons written to {}",
        report.glyphs,
        set::GLYPHS.len(),
        report.files,
        set::FILE_ICONS.len(),
        out.display()
    );
    if report.burst {
        println!("and Zalo's reaction burst");
    }
    if !report.missing.is_empty() {
        println!(
            "not in this version (zalor's own are used): {}",
            report.missing.join(", ")
        );
    }
    Ok(())
}

struct Report {
    glyphs: usize,
    files: usize,
    burst: bool,
    missing: Vec<String>,
}

fn extract(source: &Path, out: &Path) -> anyhow::Result<Report> {
    let dist = find_dist(source)?;
    let svg_font = find_hashed(&dist.join("assets"), "zalo-font", "svg")?
        .context("assets/zalo-font.*.svg (the icon names) is missing")?;
    let ttf = find_hashed(&dist.join("fonts"), "zalo-font", "ttf")?
        .context("fonts/zalo-font.*.ttf (the icon font) is missing")?;
    let names = glyph_names(&String::from_utf8_lossy(&read(&svg_font)?));
    let ttf = read(&ttf)?;
    let old = Cmap::parse(&ttf)?;

    let mut missing = Vec::new();
    let mut map = Vec::new();
    let mut icons = Vec::new();
    for &(name, code, zalo) in set::GLYPHS {
        match names.get(zalo).and_then(|&c| old.glyph(c)) {
            Some(glyph) => {
                map.push((u16::try_from(u32::from(code))?, glyph));
                icons.push(serde_json::json!({
                    "name": name, "codepoint": format!("{:04X}", u32::from(code)), "zalo": zalo,
                }));
            }
            None => missing.push(name.to_owned()),
        }
    }
    if map.is_empty() {
        bail!("none of the icons zalor knows are in this icon font");
    }
    map.sort_unstable();
    let font = with_cmap(&ttf, &cmap_table(&map)?)?;

    let files_dir = out.join(set::FILES);
    std::fs::create_dir_all(&files_dir)
        .with_context(|| format!("creating {}", files_dir.display()))?;
    let mut files = Vec::new();
    for &(kind, stem) in set::FILE_ICONS {
        let Some(path) = find_hashed(&dist.join("assets"), stem, "svg")? else {
            missing.push(stem.to_owned());
            continue;
        };
        let png = rasterize(&read(&path)?).with_context(|| format!("drawing {stem}"))?;
        write(&files_dir.join(format!("{kind}.png")), &png)?;
        files.push(serde_json::json!({ "kind": kind, "zalo": stem }));
    }
    write(&out.join(set::FONT), &font)?;
    let burst = match find_hashed(&dist, "compact-app-pc", "js")? {
        Some(path) => {
            burst::from_bundle(&String::from_utf8_lossy(&read_at_most(&path, MAX_BUNDLE)?))
        }
        None => None,
    };
    if let Some(art) = &burst {
        write(&out.join(set::BURST), &serde_json::to_vec(art)?)?;
    } else {
        // One of an earlier version would outlive the rest of the set.
        let _ = std::fs::remove_file(out.join(set::BURST));
        missing.push("reaction burst".to_owned());
    }
    let report = Report {
        glyphs: map.len(),
        files: files.len(),
        burst: burst.is_some(),
        missing,
    };
    let manifest = serde_json::json!({
        "icons": icons, "files": files, "missing": report.missing,
    });
    write(
        &out.join(set::MANIFEST),
        &serde_json::to_vec_pretty(&manifest)?,
    )?;
    Ok(report)
}

/// The web app's directory under `source`.
fn find_dist(source: &Path) -> anyhow::Result<PathBuf> {
    for tail in ["", "pc-dist", "app/pc-dist", "resources/app/pc-dist"] {
        let dir = source.join(tail);
        if dir.join("assets").is_dir() && dir.join("fonts").is_dir() {
            return Ok(dir);
        }
    }
    bail!(
        "no pc-dist with assets/ and fonts/ under {} (a packed app.asar has to be unpacked first)",
        source.display()
    )
}

/// `<stem>.<hex hash>.<ext>` (or `<stem>.<ext>`) in `dir`.
fn find_hashed(dir: &Path, stem: &str, ext: &str) -> anyhow::Result<Option<PathBuf>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let path = entry?.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let middle = name
            .strip_prefix(stem)
            .and_then(|r| r.strip_suffix(ext))
            .and_then(|r| r.strip_suffix('.'));
        let hashed = middle.is_some_and(|m| {
            m.is_empty()
                || m.strip_prefix('.')
                    .is_some_and(|h| h.bytes().all(|b| b.is_ascii_hexdigit()))
        });
        if hashed && path.is_file() {
            found.push(path);
        }
    }
    found.sort();
    Ok(found.pop())
}

fn read(path: &Path) -> anyhow::Result<Vec<u8>> {
    read_at_most(path, MAX_FILE)
}

fn read_at_most(path: &Path, max: u64) -> anyhow::Result<Vec<u8>> {
    let len = std::fs::metadata(path)
        .with_context(|| format!("reading {}", path.display()))?
        .len();
    if len > max {
        bail!("{} is too large", path.display());
    }
    std::fs::read(path).with_context(|| format!("reading {}", path.display()))
}

fn write(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    zalo_client::session::write_private(path, bytes)
        .with_context(|| format!("writing {}", path.display()))
}

/// `glyph-name` to character, from the `<glyph>` elements of an SVG font.
fn glyph_names(svg: &str) -> HashMap<String, char> {
    let mut names = HashMap::new();
    for element in svg.split("<glyph").skip(1) {
        let tag = element.split('>').next().unwrap_or_default();
        let (Some(name), Some(unicode)) = (attribute(tag, "glyph-name"), attribute(tag, "unicode"))
        else {
            continue;
        };
        let code = if let Some(hex) = unicode.strip_prefix("&#x") {
            let hex = hex.strip_suffix(';');
            hex.and_then(|h| u32::from_str_radix(h, 16).ok())
                .and_then(char::from_u32)
        } else {
            let mut chars = unicode.chars();
            chars.next().filter(|_| chars.next().is_none())
        };
        if let Some(code) = code {
            names.insert(name.to_owned(), code);
        }
    }
    names
}

fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    tag.split_whitespace()
        .find_map(|word| word.strip_prefix(name)?.strip_prefix("=\""))
        .and_then(|rest| rest.split('"').next())
}

fn u16_at(d: &[u8], at: usize) -> anyhow::Result<u16> {
    let b = d.get(at..at + 2).context("truncated font")?;
    Ok(u16::from_be_bytes([b[0], b[1]]))
}

fn u32_at(d: &[u8], at: usize) -> anyhow::Result<u32> {
    Ok(u32::from(u16_at(d, at)?) << 16 | u32::from(u16_at(d, at + 2)?))
}

/// `(tag, bytes)` of every table of a TrueType font.
fn tables(font: &[u8]) -> anyhow::Result<Vec<([u8; 4], &[u8])>> {
    if u32_at(font, 0)? != 0x0001_0000 {
        bail!("not a TrueType font");
    }
    (0..usize::from(u16_at(font, 4)?))
        .map(|i| {
            let record = 12 + 16 * i;
            let tag = font.get(record..record + 4).context("truncated font")?;
            let offset = u32_at(font, record + 8)? as usize;
            let len = u32_at(font, record + 12)? as usize;
            let bytes = offset
                .checked_add(len)
                .and_then(|end| font.get(offset..end))
                .context("table outside the font")?;
            Ok((tag.try_into()?, bytes))
        })
        .collect()
}

/// The Unicode subtable of a font's `cmap` (format 4 or 12).
struct Cmap<'a>(&'a [u8]);

impl<'a> Cmap<'a> {
    fn parse(font: &'a [u8]) -> anyhow::Result<Self> {
        let table = tables(font)?
            .into_iter()
            .find(|(tag, _)| tag == b"cmap")
            .context("the font has no cmap")?
            .1;
        for i in 0..usize::from(u16_at(table, 2)?) {
            let record = 4 + 8 * i;
            let platform = u16_at(table, record)?;
            let offset = u32_at(table, record + 4)? as usize;
            let sub = table.get(offset..).context("truncated cmap")?;
            if (platform == 0 || platform == 3) && matches!(u16_at(sub, 0)?, 4 | 12) {
                return Ok(Self(sub));
            }
        }
        bail!("the font has no Unicode cmap")
    }

    /// The glyph of `c`, if the font has one.
    fn glyph(&self, c: char) -> Option<u16> {
        self.lookup(u32::from(c)).ok().flatten().filter(|&g| g != 0)
    }

    fn lookup(&self, c: u32) -> anyhow::Result<Option<u16>> {
        let d = self.0;
        if u16_at(d, 0)? == 12 {
            for i in 0..u32_at(d, 12)?.min(0x1_0000) as usize {
                let group = 16 + 12 * i;
                let (start, end) = (u32_at(d, group)?, u32_at(d, group + 4)?);
                if (start..=end).contains(&c) {
                    let glyph = u32_at(d, group + 8)?.checked_add(c - start);
                    return Ok(glyph.and_then(|g| u16::try_from(g).ok()));
                }
            }
            return Ok(None);
        }
        let Ok(c) = u16::try_from(c) else {
            return Ok(None);
        };
        let segments = usize::from(u16_at(d, 6)? / 2);
        for i in 0..segments {
            let end = u16_at(d, 14 + 2 * i)?;
            let start = u16_at(d, 16 + 2 * segments + 2 * i)?;
            if !(start..=end).contains(&c) {
                continue;
            }
            let delta = u16_at(d, 16 + 4 * segments + 2 * i)?;
            let at = 16 + 6 * segments + 2 * i;
            let range = usize::from(u16_at(d, at)?);
            if range == 0 {
                return Ok(Some(c.wrapping_add(delta)));
            }
            let glyph = u16_at(d, at + range + 2 * usize::from(c - start))?;
            return Ok((glyph != 0).then(|| glyph.wrapping_add(delta)));
        }
        Ok(None)
    }
}

/// A `cmap` table with one format 4 subtable for `map` (code point, glyph), sorted by code point.
fn cmap_table(map: &[(u16, u16)]) -> anyhow::Result<Vec<u8>> {
    // One segment per character, and the required 0xFFFF one.
    let segments: Vec<(u16, u16)> = map
        .iter()
        .map(|&(c, glyph)| (c, glyph.wrapping_sub(c)))
        .chain([(0xFFFF, 1)])
        .collect();
    let count = u16::try_from(segments.len())?;
    let selector = count.ilog2() as u16;
    let search = 2u16 << selector;
    let mut sub = Vec::new();
    let mut push = |v: u16| sub.extend(v.to_be_bytes());
    for v in [
        4,
        16 + 8 * count,
        0,
        2 * count,
        search,
        selector,
        2 * count - search,
    ] {
        push(v);
    }
    for &(end, _) in &segments {
        push(end);
    }
    push(0);
    for &(start, _) in &segments {
        push(start);
    }
    for &(_, delta) in &segments {
        push(delta);
    }
    for _ in &segments {
        push(0);
    }
    // Header: two encoding records (Unicode and Windows BMP) for the same subtable.
    let mut table = Vec::new();
    for v in [0u16, 2, 0, 3, 0, 20, 3, 1, 0, 20] {
        table.extend(v.to_be_bytes());
    }
    table.extend(sub);
    Ok(table)
}

fn checksum(bytes: &[u8]) -> u32 {
    bytes.chunks(4).fold(0, |sum, chunk| {
        let mut word = [0; 4];
        word[..chunk.len()].copy_from_slice(chunk);
        sum.wrapping_add(u32::from_be_bytes(word))
    })
}

/// `font` with its `cmap` replaced.
fn with_cmap(font: &[u8], cmap: &[u8]) -> anyhow::Result<Vec<u8>> {
    let tables = tables(font)?;
    let count = u16::try_from(tables.len())?;
    let selector = count.checked_ilog2().context("a font with no tables")? as u16;
    let search = 16u16 << selector;
    let mut out = 0x0001_0000u32.to_be_bytes().to_vec();
    for v in [count, search, selector, 16 * count - search] {
        out.extend(v.to_be_bytes());
    }
    let mut offset = 12 + 16 * tables.len();
    let mut body = Vec::new();
    let mut head = None;
    for (tag, bytes) in &tables {
        let mut bytes = if tag == b"cmap" { cmap } else { bytes }.to_vec();
        if tag == b"head" {
            bytes.get_mut(8..12).context("truncated head")?.fill(0);
            head = Some(offset);
        }
        out.extend(tag);
        for v in [
            checksum(&bytes),
            u32::try_from(offset)?,
            u32::try_from(bytes.len())?,
        ] {
            out.extend(v.to_be_bytes());
        }
        bytes.resize(bytes.len().next_multiple_of(4), 0);
        offset += bytes.len();
        body.extend(bytes);
    }
    out.extend(body);
    let head = head.context("the font has no head table")?;
    let adjustment = 0xB1B0_AFBA_u32.wrapping_sub(checksum(&out));
    out[head + 8..head + 12].copy_from_slice(&adjustment.to_be_bytes());
    Ok(out)
}

/// A square PNG of [`set::FILE_PIXELS`] from an SVG. Linked files are not read.
fn rasterize(svg: &[u8]) -> anyhow::Result<Vec<u8>> {
    let mut options = usvg::Options::default();
    options.image_href_resolver.resolve_string = Box::new(|_, _| None);
    let tree = usvg::Tree::from_data(svg, &options)?;
    let size = set::FILE_PIXELS;
    let mut pixmap = tiny_skia::Pixmap::new(size, size).context("pixmap")?;
    #[expect(clippy::cast_precision_loss, reason = "a few hundred pixels")]
    let width = size as f32;
    let scale = (width / tree.size().width()).min(width / tree.size().height());
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    Ok(pixmap.encode_png()?)
}

#[cfg(test)]
mod tests;
