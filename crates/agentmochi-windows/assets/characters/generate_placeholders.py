"""Generate TEMPORARY original AI-girl placeholder frames for v0.0.12.

These are intentionally simple programmatic placeholders to validate service binding,
per-state animation, transparent window and fallback. They are NOT final character art.
Run with the bundled Pillow runtime from repository root:
  python crates/agentmochi-windows/assets/characters/generate_placeholders.py
Output: <provider>/<state>.mchi (premultiplied BGRA frames, 64x64, 6 frames, 333ms).
"""
from __future__ import annotations

import math
import struct
from pathlib import Path
from PIL import Image, ImageDraw

SIZE = 64
SCALE = 4
CANVAS = SIZE * SCALE
FRAMES = 6
DELAY_MS = 333
STATES = ["idle", "sleepy", "wilted", "panic", "error", "recovered"]

PROVIDERS = {
    "claude_code": {
        "label": "Claude Code (placeholder: orange hair, flower, book)",
        "hair": (236, 139, 66, 255), "hair2": (255, 188, 112, 255),
        "eye": (96, 58, 38, 255), "dress": (250, 241, 224, 255),
        "accent": (224, 102, 84, 255), "style": "long", "prop": "book",
    },
    "codex": {
        "label": "Codex (placeholder: silver hair, terminal wings; mapping undecided)",
        "hair": (222, 230, 240, 255), "hair2": (180, 194, 212, 255),
        "eye": (44, 58, 78, 255), "dress": (38, 44, 58, 255),
        "accent": (108, 214, 180, 255), "style": "short", "prop": "terminal",
    },
    "cursor": {
        "label": "Cursor (placeholder: teal short hair, cursor motif)",
        "hair": (34, 56, 66, 255), "hair2": (60, 200, 190, 255),
        "eye": (46, 208, 194, 255), "dress": (30, 36, 48, 255),
        "accent": (72, 224, 208, 255), "style": "bob", "prop": "cursor",
    },
    "github_copilot": {
        "label": "GitHub Copilot (placeholder: green-white hair, goggles, scarf)",
        "hair": (214, 240, 226, 255), "hair2": (112, 202, 152, 255),
        "eye": (38, 92, 68, 255), "dress": (40, 62, 56, 255),
        "accent": (108, 224, 160, 255), "style": "bob", "prop": "goggles",
    },
    "deepseek": {
        "label": "DeepSeek (placeholder: blue long hair, whale tail, maid outfit)",
        "hair": (58, 124, 224, 255), "hair2": (126, 188, 255, 255),
        "eye": (34, 66, 152, 255), "dress": (38, 64, 132, 255),
        "accent": (244, 248, 255, 255), "style": "long", "prop": "whale_tail",
    },
    "kimi": {
        "label": "Kimi (placeholder: silver hair, crescent, music)",
        "hair": (214, 220, 238, 255), "hair2": (160, 176, 216, 255),
        "eye": (72, 86, 132, 255), "dress": (228, 236, 252, 255),
        "accent": (248, 214, 112, 255), "style": "long", "prop": "crescent_note",
    },
    "glm": {
        "label": "GLM (placeholder: violet hair, star ornament, scroll)",
        "hair": (132, 92, 208, 255), "hair2": (194, 154, 250, 255),
        "eye": (70, 42, 132, 255), "dress": (52, 40, 96, 255),
        "accent": (250, 206, 94, 255), "style": "twin", "prop": "star_scroll",
    },
    "siliconflow": {
        "label": "SiliconFlow China (placeholder: azure wave twin-tails, cloud/flow motif)",
        "hair": (72, 190, 232, 255), "hair2": (168, 238, 250, 255),
        "eye": (26, 108, 148, 255), "dress": (232, 248, 255, 255),
        "accent": (48, 160, 220, 255), "style": "twin", "prop": "wave",
    },
    "openrouter": {
        "label": "OpenRouter (placeholder: platform-neutral split hair, routing arrows)",
        "hair": (196, 112, 176, 255), "hair2": (112, 172, 224, 255),
        "eye": (66, 70, 112, 255), "dress": (52, 56, 82, 255),
        "accent": (246, 208, 106, 255), "style": "short", "prop": "routes",
    },
}


def rgba(color, alpha=255):
    return (color[0], color[1], color[2], alpha)


def draw_hair_back(d, cfg, cx, cy, r, state, tilt):
    hair = cfg["hair"]
    style = cfg["style"]
    if style == "long":
        d.rounded_rectangle([cx - r * 1.05, cy - r * 0.6, cx + r * 1.05, cy + r * 2.5], radius=int(r * 0.55), fill=hair)
    elif style == "twin":
        d.rounded_rectangle([cx - r * 1.15, cy - r * 0.5, cx - r * 0.45, cy + r * 2.4], radius=int(r * 0.35), fill=hair)
        d.rounded_rectangle([cx + r * 0.45, cy - r * 0.5, cx + r * 1.15, cy + r * 2.4], radius=int(r * 0.35), fill=hair)
    elif style == "bob":
        d.rounded_rectangle([cx - r * 1.0, cy - r * 0.6, cx + r * 1.0, cy + r * 1.25], radius=int(r * 0.5), fill=hair)
    else:
        d.rounded_rectangle([cx - r * 0.95, cy - r * 0.55, cx + r * 0.95, cy + r * 1.45], radius=int(r * 0.5), fill=hair)


def draw_body(d, cfg, cx, by, state, bob):
    dy = bob
    if state == "wilted":
        dy += int(CANVAS * 0.06)
    dress = cfg["dress"]
    accent = cfg["accent"]
    if state == "wilted":
        d.ellipse([cx - CANVAS * 0.24, by - CANVAS * 0.07 + dy, cx + CANVAS * 0.24, by + CANVAS * 0.16 + dy], fill=dress)
        d.arc([cx - CANVAS * 0.2, by + CANVAS * 0.01 + dy, cx + CANVAS * 0.2, by + CANVAS * 0.15 + dy], 200, 340, fill=accent, width=SCALE * 3)
        return
    # Dress / torso
    d.polygon([
        (cx - CANVAS * 0.11, by + dy),
        (cx + CANVAS * 0.11, by + dy),
        (cx + CANVAS * 0.19, by + CANVAS * 0.27 + dy),
        (cx - CANVAS * 0.19, by + CANVAS * 0.27 + dy),
    ], fill=dress)
    d.rounded_rectangle([cx - CANVAS * 0.13, by - CANVAS * 0.01 + dy, cx + CANVAS * 0.13, by + CANVAS * 0.10 + dy], radius=SCALE * 8, fill=accent)
    # legs
    d.rounded_rectangle([cx - CANVAS * 0.10, by + CANVAS * 0.25 + dy, cx - CANVAS * 0.025, by + CANVAS * 0.36 + dy], radius=SCALE * 5, fill=rgba((245, 225, 210)))
    d.rounded_rectangle([cx + CANVAS * 0.025, by + CANVAS * 0.25 + dy, cx + CANVAS * 0.10, by + CANVAS * 0.36 + dy], radius=SCALE * 5, fill=rgba((245, 225, 210)))
    # arms
    arm_up = state in ("panic", "recovered")
    if arm_up:
        d.line([(cx - CANVAS * 0.10, by + CANVAS * 0.08 + dy), (cx - CANVAS * 0.24, by - CANVAS * 0.04 + dy)], fill=rgba((245, 225, 210)), width=int(CANVAS * 0.045))
        d.line([(cx + CANVAS * 0.10, by + CANVAS * 0.08 + dy), (cx + CANVAS * 0.24, by - CANVAS * 0.04 + dy)], fill=rgba((245, 225, 210)), width=int(CANVAS * 0.045))
    else:
        d.line([(cx - CANVAS * 0.10, by + CANVAS * 0.08 + dy), (cx - CANVAS * 0.17, by + CANVAS * 0.19 + dy)], fill=rgba((245, 225, 210)), width=int(CANVAS * 0.045))
        d.line([(cx + CANVAS * 0.10, by + CANVAS * 0.08 + dy), (cx + CANVAS * 0.17, by + CANVAS * 0.19 + dy)], fill=rgba((245, 225, 210)), width=int(CANVAS * 0.045))


def draw_face(d, cfg, cx, cy, r, state):
    skin = rgba((252, 228, 214))
    d.ellipse([cx - r, cy - r, cx + r, cy + r], fill=skin)
    # bangs
    hair = cfg["hair"]
    d.pieslice([cx - r * 1.02, cy - r * 1.05, cx + r * 1.02, cy + r * 0.75], 190, 350, fill=hair)
    if cfg["style"] in ("long", "twin", "bob"):
        d.ellipse([cx - r * 1.0, cy - r * 0.75, cx - r * 0.55, cy + r * 0.65], fill=cfg["hair2"])
        d.ellipse([cx + r * 0.55, cy - r * 0.75, cx + r * 1.0, cy + r * 0.65], fill=cfg["hair2"])
    eye = cfg["eye"]
    ex1, ex2 = cx - r * 0.38, cx + r * 0.38
    ey = cy + r * 0.05
    ew = max(2, int(r * 0.13))
    if state in ("idle", "recovered"):
        if state == "recovered":
            d.arc([ex1 - r * 0.18, ey - r * 0.16, ex1 + r * 0.18, ey + r * 0.16], 200, 340, fill=eye, width=ew)
            d.arc([ex2 - r * 0.18, ey - r * 0.16, ex2 + r * 0.18, ey + r * 0.16], 200, 340, fill=eye, width=ew)
            d.arc([cx - r * 0.22, cy + r * 0.25, cx + r * 0.22, cy + r * 0.62], 10, 170, fill=rgba((196, 84, 104)), width=ew)
        else:
            d.ellipse([ex1 - r * 0.12, ey - r * 0.18, ex1 + r * 0.12, ey + r * 0.18], fill=eye)
            d.ellipse([ex2 - r * 0.12, ey - r * 0.18, ex2 + r * 0.12, ey + r * 0.18], fill=eye)
            d.ellipse([ex1 - r * 0.04, ey - r * 0.10, ex1 + r * 0.04, ey - r * 0.02], fill=rgba((255, 255, 255)))
            d.ellipse([ex2 - r * 0.04, ey - r * 0.10, ex2 + r * 0.04, ey - r * 0.02], fill=rgba((255, 255, 255)))
    elif state == "sleepy":
        d.line([(ex1 - r * 0.18, ey), (ex1 + r * 0.18, ey + r * 0.04)], fill=eye, width=ew)
        d.line([(ex2 - r * 0.18, ey), (ex2 + r * 0.18, ey + r * 0.04)], fill=eye, width=ew)
        d.ellipse([cx - r * 0.12, cy + r * 0.38, cx + r * 0.12, cy + r * 0.52], outline=rgba((196, 84, 104)), width=max(1, ew // 2))
    elif state == "wilted":
        d.arc([ex1 - r * 0.18, ey - r * 0.05, ex1 + r * 0.18, ey + r * 0.25], 20, 160, fill=eye, width=ew)
        d.arc([ex2 - r * 0.18, ey - r * 0.05, ex2 + r * 0.18, ey + r * 0.25], 20, 160, fill=eye, width=ew)
        d.arc([cx - r * 0.16, cy + r * 0.34, cx + r * 0.16, cy + r * 0.54], 190, 350, fill=rgba((196, 84, 104)), width=ew)
    elif state == "panic":
        d.ellipse([ex1 - r * 0.18, ey - r * 0.24, ex1 + r * 0.18, ey + r * 0.24], fill=rgba((255, 255, 255)), outline=eye, width=ew)
        d.ellipse([ex2 - r * 0.18, ey - r * 0.24, ex2 + r * 0.18, ey + r * 0.24], fill=rgba((255, 255, 255)), outline=eye, width=ew)
        d.ellipse([ex1 - r * 0.07, ey - r * 0.09, ex1 + r * 0.07, ey + r * 0.09], fill=eye)
        d.ellipse([ex2 - r * 0.07, ey - r * 0.09, ex2 + r * 0.07, ey + r * 0.09], fill=eye)
        d.ellipse([cx - r * 0.16, cy + r * 0.32, cx + r * 0.16, cy + r * 0.58], fill=rgba((160, 62, 78)))
    elif state == "error":
        for sx, ex in ((ex1, 1), (ex2, -1)):
            d.line([(sx - r * 0.15, ey - r * 0.15), (sx + r * 0.15, ey + r * 0.15)], fill=eye, width=ew)
            d.line([(sx + r * 0.15, ey - r * 0.15), (sx - r * 0.15, ey + r * 0.15)], fill=eye, width=ew)
        d.arc([cx - r * 0.16, cy + r * 0.34, cx + r * 0.16, cy + r * 0.54], 190, 350, fill=rgba((120, 100, 120)), width=ew)
    # blush
    d.ellipse([cx - r * 0.65, cy + r * 0.28, cx - r * 0.42, cy + r * 0.40], fill=rgba((248, 176, 176), 150))
    d.ellipse([cx + r * 0.42, cy + r * 0.28, cx + r * 0.65, cy + r * 0.40], fill=rgba((248, 176, 176), 150))


def draw_accessory(d, cfg, cx, cy, r, state):
    accent = cfg["accent"]
    prop = cfg["prop"]
    if prop == "book":
        bx, by = cx + r * 0.85, cy + r * 0.95
        if state == "wilted":
            by += r * 0.35
        if state == "error":
            bx += r * 0.35
            by += r * 0.55
        if state == "recovered":
            d.polygon([(bx - r * 0.42, by - r * 0.18), (bx, by), (bx - r * 0.42, by + r * 0.28)], fill=rgba((248, 244, 232)))
            d.polygon([(bx + r * 0.42, by - r * 0.18), (bx, by), (bx + r * 0.42, by + r * 0.28)], fill=rgba((232, 224, 208)))
            d.line([(bx, by), (bx, by + r * 0.28)], fill=accent, width=SCALE * 2)
        else:
            d.rectangle([bx - r * 0.42, by - r * 0.25, bx + r * 0.42, by + r * 0.25], fill=accent, outline=rgba((92, 52, 42)), width=SCALE * 2)
            d.line([(bx, by - r * 0.25), (bx, by + r * 0.25)], fill=rgba((255, 244, 224)), width=SCALE * 2)
    elif prop == "terminal":
        bx, by = cx - r * 1.25, cy + r * 0.65
        d.rounded_rectangle([bx, by, bx + r * 0.9, by + r * 0.62], radius=SCALE * 4, fill=rgba((28, 34, 44)), outline=accent, width=SCALE * 2)
        d.line([(bx + r * 0.16, by + r * 0.22), (bx + r * 0.34, by + r * 0.34), (bx + r * 0.16, by + r * 0.46)], fill=accent, width=SCALE * 2)
    elif prop == "cursor":
        bx, by = cx + r * 0.95, cy + r * 0.25
        d.polygon([(bx, by), (bx + r * 0.5, by + r * 0.2), (bx + r * 0.24, by + r * 0.32), (bx + r * 0.38, by + r * 0.62), (bx + r * 0.2, by + r * 0.7), (bx + r * 0.08, by + r * 0.38)], fill=rgba((238, 252, 250)), outline=accent)
    elif prop == "goggles":
        d.arc([cx - r * 0.75, cy - r * 0.95, cx + r * 0.75, cy + r * 0.15], 200, 340, fill=accent, width=SCALE * 3)
        for ex in (cx - r * 0.34, cx + r * 0.34):
            d.ellipse([ex - r * 0.17, cy - r * 0.78, ex + r * 0.17, cy - r * 0.44], outline=rgba((240, 252, 246)), width=SCALE * 2)
    elif prop == "whale_tail":
        bx, by = cx + r * 1.25, cy + r * 1.45
        d.pieslice([bx - r * 0.35, by - r * 0.55, bx + r * 0.55, by + r * 0.25], 200, 20, fill=rgba((42, 104, 208)))
        d.pieslice([bx - r * 0.65, by - r * 0.35, bx + r * 0.25, by + r * 0.45], 160, 340, fill=rgba((86, 154, 244)))
        d.ellipse([cx - r * 0.78, cy - r * 0.9, cx - r * 0.48, cy - r * 0.55], fill=rgba((126, 188, 255)))
    elif prop == "crescent_note":
        bx, by = cx - r * 1.0, cy - r * 0.7
        d.ellipse([bx, by, bx + r * 0.62, by + r * 0.62], fill=accent)
        d.ellipse([bx + r * 0.16, by - r * 0.05, bx + r * 0.68, by + r * 0.52], fill=rgba((0, 0, 0, 0)))
        nx, ny = cx + r * 1.0, cy + r * 0.55
        d.ellipse([nx, ny, nx + r * 0.24, ny + r * 0.18], fill=accent)
        d.line([(nx + r * 0.22, ny + r * 0.08), (nx + r * 0.22, ny - r * 0.5)], fill=accent, width=SCALE * 2)
    elif prop == "star_scroll":
        sx, sy = cx + r * 1.0, cy - r * 0.55
        pts = []
        for i in range(10):
            ang = -math.pi / 2 + i * math.pi / 5
            rad = r * 0.34 if i % 2 == 0 else r * 0.15
            pts.append((sx + math.cos(ang) * rad, sy + math.sin(ang) * rad))
        d.polygon(pts, fill=accent)
        bx, by = cx - r * 1.2, cy + r * 0.8
        d.rounded_rectangle([bx, by, bx + r * 0.55, by + r * 0.9], radius=SCALE * 4, fill=rgba((244, 238, 224)), outline=accent, width=SCALE * 2)
    elif prop == "wave":
        for k in range(2):
            yy = cy + r * (0.65 + k * 0.26)
            d.arc([cx - r * 1.35, yy - r * 0.2, cx - r * 0.25, yy + r * 0.36], 190, 350, fill=rgba((72, 190, 232)), width=SCALE * 3)
            d.arc([cx + r * 0.25, yy - r * 0.2, cx + r * 1.35, yy + r * 0.36], 190, 350, fill=rgba((168, 238, 250)), width=SCALE * 3)
    elif prop == "routes":
        for idx, color in enumerate([(236, 120, 176), (112, 172, 224), (246, 208, 106)]):
            yy = cy + r * (0.35 + idx * 0.3)
            d.line([(cx - r * 1.35, yy), (cx - r * 0.95, yy)], fill=rgba(color), width=SCALE * 3)
            d.polygon([(cx - r * 0.78, yy), (cx - r * 0.98, yy - r * 0.12), (cx - r * 0.98, yy + r * 0.12)], fill=rgba(color))
            d.line([(cx + r * 0.95, yy), (cx + r * 1.35, yy)], fill=rgba(color), width=SCALE * 3)


def draw_state_effects(d, cfg, cx, cy, r, state, phase):
    accent = cfg["accent"]
    if state == "sleepy":
        for k in range(2):
            zx = cx + r * (0.75 + k * 0.34)
            zy = cy - r * (0.55 + ((phase * 0.4 + k * 0.35) % 1.0) * 0.9)
            s = r * (0.16 + k * 0.06)
            d.line([(zx - s, zy - s), (zx + s, zy - s), (zx - s, zy + s), (zx + s, zy + s)], fill=accent, width=SCALE * 2)
    elif state == "wilted":
        sx, sy = cx + r * 0.78, cy - r * 0.3 + r * 0.25 * phase
        d.ellipse([sx - r * 0.08, sy - r * 0.12, sx + r * 0.08, sy + r * 0.18], fill=rgba((142, 206, 246)))
    elif state == "panic":
        for side in (-1, 1):
            x = cx + side * r * 1.25
            d.line([(x, cy - r * 0.9), (x, cy - r * 0.35)], fill=rgba((236, 92, 92)), width=SCALE * 3)
            d.ellipse([x - r * 0.06, cy - r * 0.2, x + r * 0.06, cy - r * 0.08], fill=rgba((236, 92, 92)))
    elif state == "error":
        for k in range(3):
            ang = phase * math.tau + k * math.tau / 3
            x = cx + math.cos(ang) * r * 1.05
            y = cy - r * 0.9 + math.sin(ang) * r * 0.22
            d.line([(x - r * 0.1, y - r * 0.1), (x + r * 0.1, y + r * 0.1)], fill=rgba((240, 126, 126)), width=SCALE * 2)
            d.line([(x + r * 0.1, y - r * 0.1), (x - r * 0.1, y + r * 0.1)], fill=rgba((240, 126, 126)), width=SCALE * 2)
    elif state == "recovered":
        for k in range(3):
            ang = phase * math.tau + k * math.tau / 3
            x = cx + math.cos(ang) * r * 1.18
            y = cy - r * 0.75 + math.sin(ang) * r * 0.45
            s = r * 0.12
            d.line([(x - s, y), (x + s, y)], fill=accent, width=SCALE * 2)
            d.line([(x, y - s), (x, y + s)], fill=accent, width=SCALE * 2)


def render_frame(cfg, state, frame):
    img = Image.new("RGBA", (CANVAS, CANVAS), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    phase = frame / FRAMES
    bob = int(math.sin(phase * math.tau) * CANVAS * 0.015)
    shake = 0
    if state in ("panic", "error"):
        shake = int(math.sin(phase * math.tau * 2) * CANVAS * 0.022)
    tilt = 0
    if state in ("sleepy", "wilted"):
        tilt = int(math.sin(phase * math.tau) * CANVAS * 0.018) + CANVAS * 0.025
    cx = CANVAS // 2 + shake
    cy = int(CANVAS * 0.40) + bob + tilt
    r = int(CANVAS * 0.215)
    draw_hair_back(d, cfg, cx, cy, r, state, tilt)
    draw_body(d, cfg, cx, int(CANVAS * 0.60), state, bob)
    draw_face(d, cfg, cx, cy, r, state)
    draw_accessory(d, cfg, cx, cy, r, state)
    draw_state_effects(d, cfg, cx, cy, r, state, phase)
    # subtle outline for readability on light/dark taskbars
    return img.resize((SIZE, SIZE), Image.Resampling.LANCZOS)


def encode(img: Image.Image) -> bytes:
    pixels = img.convert("RGBA").load()
    out = bytearray()
    for y in range(SIZE):
        for x in range(SIZE):
            r, g, b, a = pixels[x, y]
            if a == 0:
                r = g = b = 0
            else:
                r = r * a // 255
                g = g * a // 255
                b = b * a // 255
            out.extend((b, g, r, a))
    return bytes(out)


def main():
    root = Path(__file__).resolve().parent
    header_fmt = "<4sHHHHHH"
    for provider, cfg in PROVIDERS.items():
        pdir = root / provider
        pdir.mkdir(parents=True, exist_ok=True)
        for state in STATES:
            frames = b"".join(encode(render_frame(cfg, state, i)) for i in range(FRAMES))
            header = struct.pack(header_fmt, b"MCHI", 1, SIZE, SIZE, DELAY_MS, FRAMES, 0)
            (pdir / f"{state}.mchi").write_bytes(header + frames)
    # Contact sheet for visual review only (not loaded at runtime).
    preview = Image.new("RGBA", (64 * len(STATES), 64 * len(PROVIDERS)), (30, 32, 44, 255))
    for row, (provider, cfg) in enumerate(PROVIDERS.items()):
        for col, state in enumerate(STATES):
            img = render_frame(cfg, state, 0)
            preview.alpha_composite(img, (col * 64, row * 64))
    preview.save(root / "placeholder-contact-sheet.png")
    print(f"generated {len(PROVIDERS)} providers x {len(STATES)} states x {FRAMES} frames")


if __name__ == "__main__":
    main()
