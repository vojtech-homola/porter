#!/usr/bin/env python3
"""Regenerate Porter icons from assets/porter-icon.png. Requires Pillow."""

from pathlib import Path

from PIL import Image

SIZES = (16, 32, 48, 64, 128, 256)


def main() -> None:
    assets = Path(__file__).resolve().parent.parent / "assets"
    with Image.open(assets / "porter-icon.png") as source:
        image = source.convert("RGBA")
        icons = {
            size: image.resize((size, size), Image.Resampling.LANCZOS)
            for size in SIZES
        }
        for size in (32, 64):
            icons[size].save(assets / f"porter-{size}.png")
        image.save(
            assets / "porter.ico",
            sizes=[(size, size) for size in SIZES],
            append_images=list(icons.values()),
        )


if __name__ == "__main__":
    main()
