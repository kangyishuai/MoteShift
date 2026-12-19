"""Build MoteShift's ring and center-key icon using only the standard library."""

import math
from pathlib import Path
import struct
import zlib


def chunk(kind: bytes, data: bytes) -> bytes:
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))


def pixel(x: float, y: float, size: int) -> bytes:
    u = abs(x)
    v = abs(y)
    dx, dy = max(0, u - 0.58), max(0, v - 0.58)
    d = math.hypot(dx, dy)
    alpha = min(1, max(0, (0.255 - d) * size / 2 + 0.5))
    if not alpha:
        return bytes(4)
    r = math.hypot(x, y)
    weight = (1 - y) * 0.32 + (1 - x) * 0.18
    color = [7+15*weight, 81+85*weight, 78+62*weight]
    gap = min(abs(0.966*x + 0.259*y), abs(0.966*y - 0.259*x))
    stroke = max(min(0.068 - abs(r - 0.513), gap - 0.086), 0.209 - r)
    light = min(1, max(0, stroke * size/2 + 0.5))
    ink = (182, 254, 219) if r < 0.30 else (241, 255, 251)
    rgb = [round((1-light)*c + light*f) for c, f in zip(color, ink)]
    return bytes([*rgb, round(alpha*255)])


def png(size: int) -> bytes:
    rows = bytearray()
    for y in range(size):
        rows.append(0)
        for x in range(size):
            rows.extend(pixel((2*x+1)/size-1, (2*y+1)/size-1, size))
    header = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(rows, 9)) + chunk(b"IEND", b"")


def mac(folder: Path) -> Path:
    directory = folder / "MoteShift.iconset"
    directory.mkdir()
    images = {size: png(size) for size in (16, 32, 64, 128, 256, 512, 1024)}
    for size in (16, 32, 128, 256, 512):
        (directory / f"icon_{size}x{size}.png").write_bytes(images[size])
        (directory / f"icon_{size}x{size}@2x.png").write_bytes(images[size*2])
    return directory


def windows() -> bytes:
    sizes = (16, 32, 48, 64, 128, 256)
    headers = bytearray(struct.pack("<HHH", 0, 1, len(sizes)))
    images = bytearray()
    offset = 6 + 16*len(sizes)
    for size in sizes:
        data = png(size)
        headers.extend(struct.pack("<BBBBHHII", size%256, size%256, 0, 0, 1, 32, len(data), offset))
        images.extend(data)
        offset += len(data)
    return bytes(headers + images)
