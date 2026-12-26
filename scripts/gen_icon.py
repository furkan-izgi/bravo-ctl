"""Generate a crisp multi-resolution obsidian/crimson turbine icon (ICO + PNG)."""

from __future__ import annotations

import math
import os
import struct
import zlib

ASSETS_DIR = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "assets")


def clamp(v: float, lo: float = 0.0, hi: float = 1.0) -> float:
    return lo if v < lo else hi if v > hi else v


def smoothstep(edge0: float, edge1: float, x: float) -> float:
    t = clamp((x - edge0) / (edge1 - edge0))
    return t * t * (3.0 - 2.0 * t)


def render_rgba(size: int) -> bytes:
    """Render an anti-aliased aerospace 7-blade turbine emblem onto RGBA8 bytes."""
    samples = 2 if size <= 64 else 1
    out = bytearray(size * size * 4)

    bg_outer = (12, 14, 18)       # #0C0E12
    bg_inner = (26, 30, 39)       # #1A1E27
    ring_col = (56, 65, 82)       # #384152
    crimson = (224, 62, 54)       # #E03E36
    crimson_hi = (242, 112, 92)   # #F2705C
    hub_col = (237, 241, 247)     # #EDF1F7
    teal = (56, 178, 196)         # #38B2C4

    blades = 7
    for y in range(size):
        for x in range(size):
            ar = ag = ab = aa = 0.0
            for sy in range(samples):
                for sx in range(samples):
                    px = (x + (sx + 0.5) / samples) / size * 2.0 - 1.0
                    py = (y + (sy + 0.5) / samples) / size * 2.0 - 1.0
                    # Rounded-square squircle SDF for crisp desktop/tray icon
                    qx = max(abs(px) - 0.62, 0.0)
                    qy = max(abs(py) - 0.62, 0.0)
                    squircle = math.hypot(qx, qy) - 0.30
                    if squircle > 0.02:
                        continue
                    mask = 1.0 - smoothstep(-0.02, 0.02, squircle)

                    r = math.hypot(px, py)
                    theta = math.atan2(py, px)

                    # Base dark chassis
                    grad = 1.0 - clamp(r / 0.95)
                    cr = bg_outer[0] + (bg_inner[0] - bg_outer[0]) * grad
                    cg = bg_outer[1] + (bg_inner[1] - bg_outer[1]) * grad
                    cb = bg_outer[2] + (bg_inner[2] - bg_outer[2]) * grad

                    # Crisp outer instrument bezel ring
                    ring_d = abs(r - 0.74)
                    if ring_d < 0.045:
                        rt = 1.0 - smoothstep(0.015, 0.045, ring_d)
                        cr = cr * (1.0 - rt) + ring_col[0] * rt
                        cg = cg * (1.0 - rt) + ring_col[1] * rt
                        cb = cb * (1.0 - rt) + ring_col[2] * rt

                    # Small telemetry arc indicator in teal (top-left)
                    if 0.70 < r < 0.78 and (-2.65 < theta < -1.85):
                        at = 1.0 - smoothstep(0.018, 0.04, abs(r - 0.74))
                        cr = cr * (1.0 - at) + teal[0] * at
                        cg = cg * (1.0 - at) + teal[1] * at
                        cb = cb * (1.0 - at) + teal[2] * at

                    # 7 swept turbine blades
                    if 0.16 < r < 0.66:
                        swirl = theta + 1.55 * (r - 0.16)
                        phase = (swirl * blades / (2.0 * math.pi)) % 1.0
                        blade_w = 0.42 - 0.10 * (r - 0.16)
                        if phase < blade_w:
                            edge = min(phase, blade_w - phase)
                            bt = smoothstep(0.0, 0.045, edge)
                            tip_hi = clamp((r - 0.25) / 0.40)
                            br = crimson[0] * (1.0 - 0.35 * tip_hi) + crimson_hi[0] * (0.35 * tip_hi)
                            bg_c = crimson[1] * (1.0 - 0.35 * tip_hi) + crimson_hi[1] * (0.35 * tip_hi)
                            bb = crimson[2] * (1.0 - 0.35 * tip_hi) + crimson_hi[2] * (0.35 * tip_hi)
                            cr = cr * (1.0 - bt) + br * bt
                            cg = cg * (1.0 - bt) + bg_c * bt
                            cb = cb * (1.0 - bt) + bb * bt

                    # Center bearing ring + dot
                    if r < 0.23:
                        ht = 1.0 - smoothstep(0.18, 0.22, r)
                        cr = cr * (1.0 - ht) + 22.0 * ht
                        cg = cg * (1.0 - ht) + 26.0 * ht
                        cb = cb * (1.0 - ht) + 33.0 * ht
                    if r < 0.14:
                        dt = 1.0 - smoothstep(0.095, 0.125, r)
                        cr = cr * (1.0 - dt) + hub_col[0] * dt
                        cg = cg * (1.0 - dt) + hub_col[1] * dt
                        cb = cb * (1.0 - dt) + hub_col[2] * dt
                    if r < 0.055:
                        ct = 1.0 - smoothstep(0.035, 0.055, r)
                        cr = cr * (1.0 - ct) + crimson[0] * ct
                        cg = cg * (1.0 - ct) + crimson[1] * ct
                        cb = cb * (1.0 - ct) + crimson[2] * ct

                    ar += cr * mask
                    ag += cg * mask
                    ab += cb * mask
                    aa += mask

            n = float(samples * samples)
            idx = (y * size + x) * 4
            if aa > 0.0:
                out[idx] = int(clamp(ar / aa, 0.0, 255.0))
                out[idx + 1] = int(clamp(ag / aa, 0.0, 255.0))
                out[idx + 2] = int(clamp(ab / aa, 0.0, 255.0))
                out[idx + 3] = int(clamp((aa / n) * 255.0, 0.0, 255.0))
    return bytes(out)


def encode_png(size: int, rgba: bytes) -> bytes:
    def chunk(tag: bytes, data: bytes) -> bytes:
        crc = zlib.crc32(tag + data) & 0xFFFFFFFF
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", crc)

    raw = bytearray()
    stride = size * 4
    for y in range(size):
        raw.append(0)
        raw.extend(rgba[y * stride : (y + 1) * stride])

    ihdr = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(bytes(raw), 9))
        + chunk(b"IEND", b"")
    )


def write_ico(path: str, png_entries: list[tuple[int, bytes]]) -> None:
    count = len(png_entries)
    header = struct.pack("<HHH", 0, 1, count)
    offset = 6 + 16 * count
    directory = bytearray()
    body = bytearray()
    for size, png in png_entries:
        dim_byte = 0 if size >= 256 else size
        directory.extend(struct.pack("<BBBBHHII", dim_byte, dim_byte, 0, 0, 1, 32, len(png), offset))
        body.extend(png)
        offset += len(png)
    with open(path, "wb") as f:
        f.write(header)
        f.write(directory)
        f.write(body)


def main() -> None:
    os.makedirs(ASSETS_DIR, exist_ok=True)
    entries: list[tuple[int, bytes]] = []
    for sz in (16, 32, 48, 64, 256):
        rgba = render_rgba(sz)
        png = encode_png(sz, rgba)
        entries.append((sz, png))
        if sz == 32:
            with open(os.path.join(ASSETS_DIR, "tray_32.rgba"), "wb") as f:
                f.write(rgba)
        if sz == 64:
            with open(os.path.join(ASSETS_DIR, "icon_64.png"), "wb") as f:
                f.write(png)
    ico_path = os.path.join(ASSETS_DIR, "icon.ico")
    write_ico(ico_path, entries)
    print(f"Generated {ico_path} ({os.path.getsize(ico_path)} bytes) + tray_32.rgba + icon_64.png")


if __name__ == "__main__":
    main()
