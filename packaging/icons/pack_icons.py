#!/usr/bin/env python3
"""Pack rendered PNGs into a Windows .ico and a macOS .icns (stdlib only).

Both formats accept embedded PNG data, so no image library is needed:
  * ICO: PNG entries are valid since Windows Vista.
  * ICNS: the ic07..ic10 and icp4..icp6 types hold PNG data (macOS 10.7+).

usage: pack_icons.py PNG_DIR OUT.ico OUT.icns
"""

import struct
import sys
from pathlib import Path

ICO_SIZES = [16, 24, 32, 48, 64, 128, 256]
# (OSType, pixel size)
ICNS_TYPES = [
    (b"icp4", 16),
    (b"icp5", 32),
    (b"icp6", 64),
    (b"ic07", 128),
    (b"ic08", 256),
    (b"ic09", 512),
    (b"ic10", 1024),  # 512@2x
    (b"ic11", 32),  # 16@2x
    (b"ic12", 64),  # 32@2x
    (b"ic13", 256),  # 128@2x
    (b"ic14", 512),  # 256@2x
]


def png(png_dir: Path, size: int) -> bytes:
    data = (png_dir / f"{size}x{size}.png").read_bytes()
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise SystemExit(f"{size}x{size}.png is not a PNG")
    return data


def write_ico(png_dir: Path, out: Path) -> None:
    images = [(size, png(png_dir, size)) for size in ICO_SIZES]
    header = struct.pack("<HHH", 0, 1, len(images))
    offset = 6 + 16 * len(images)
    entries, blobs = b"", b""
    for size, data in images:
        dim = 0 if size >= 256 else size  # 0 means 256
        entries += struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(data), offset)
        blobs += data
        offset += len(data)
    out.write_bytes(header + entries + blobs)


def write_icns(png_dir: Path, out: Path) -> None:
    body = b""
    for ostype, size in ICNS_TYPES:
        data = png(png_dir, size)
        body += ostype + struct.pack(">I", 8 + len(data)) + data
    out.write_bytes(b"icns" + struct.pack(">I", 8 + len(body)) + body)


def main() -> None:
    if len(sys.argv) != 4:
        raise SystemExit(__doc__)
    png_dir = Path(sys.argv[1])
    write_ico(png_dir, Path(sys.argv[2]))
    write_icns(png_dir, Path(sys.argv[3]))


if __name__ == "__main__":
    main()
