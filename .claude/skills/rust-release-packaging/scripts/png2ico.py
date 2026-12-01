"""Pack square PNG files into one Windows .ico (PNG-compressed entries, Vista+). Stdlib only.

Usage: python png2ico.py OUT.ico IN-16.png IN-24.png IN-32.png IN-48.png IN-256.png ...
Each input must be a PNG of at most 256x256; the size is read from its IHDR chunk.
"""
import struct
import sys
from pathlib import Path


def png_size(data: bytes) -> tuple[int, int]:
    if data[:8] != b"\x89PNG\r\n\x1a\n" or data[12:16] != b"IHDR":
        raise SystemExit("not a PNG file")
    return struct.unpack(">II", data[16:24])


def main() -> None:
    if len(sys.argv) < 3:
        raise SystemExit(__doc__)
    out, inputs = Path(sys.argv[1]), [Path(p) for p in sys.argv[2:]]
    images = []
    for path in inputs:
        data = path.read_bytes()
        width, height = png_size(data)
        if width != height or width > 256:
            raise SystemExit(f"{path}: {width}x{height}; icons must be square and at most 256 px")
        images.append((width, data))
    images.sort(key=lambda item: item[0])
    header = struct.pack("<HHH", 0, 1, len(images))
    offset = 6 + 16 * len(images)
    entries, blobs = b"", b""
    for size, data in images:
        dim = 0 if size == 256 else size  # 0 means 256 in an ICONDIRENTRY
        entries += struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(data), offset)
        blobs += data
        offset += len(data)
    out.write_bytes(header + entries + blobs)
    print(f"wrote {out} with sizes {[size for size, _ in images]}")


if __name__ == "__main__":
    main()
