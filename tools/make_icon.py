"""Draw the Cairn icon (a stack of balanced stones) and write assets/cairn.ico and cairn.png.

    python tools/make_icon.py
Needs Pillow. The generated files are committed, so this only matters if you change the design.
"""
from pathlib import Path
from PIL import Image, ImageDraw

OUT = Path(__file__).resolve().parent.parent / "crates" / "app" / "assets"
BG = (30, 30, 46, 255)         # base
STONES = [                      # bottom to top: (width, height, color)
    (0.64, 0.20, (203, 166, 247, 255)),
    (0.50, 0.18, (137, 180, 250, 255)),
    (0.36, 0.16, (148, 226, 213, 255)),
    (0.22, 0.14, (249, 226, 175, 255)),
]


def draw(size: int) -> Image.Image:
    s = size * 4  # supersample for smooth edges
    img = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    d.rounded_rectangle([0, 0, s - 1, s - 1], radius=int(s * 0.22), fill=BG)
    base_y = s * 0.84
    for w, h, color in STONES:
        pw, ph = s * w, s * h
        x0 = (s - pw) / 2
        d.rounded_rectangle([x0, base_y - ph, x0 + pw, base_y], radius=ph / 2, fill=color)
        base_y -= ph * 0.86      # stones overlap slightly so the stack reads as one shape
    return img.resize((size, size), Image.LANCZOS)


if __name__ == "__main__":
    OUT.mkdir(parents=True, exist_ok=True)
    big = draw(256)
    big.save(OUT / "cairn.png")
    big.save(OUT / "cairn.ico", sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)])
    print("wrote", OUT / "cairn.ico")
