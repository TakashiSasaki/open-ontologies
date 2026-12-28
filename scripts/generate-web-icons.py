#!/usr/bin/env python3
"""Render the SVG originals with Chromium; no third-party Python packages.

Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)
"""
from pathlib import Path
import os
import shutil
import struct
import subprocess
import tempfile

WEB = Path(__file__).resolve().parents[1] / "web"
DEST = WEB / "icons"


def chromium():
    configured = os.environ.get("CHROME_BIN")
    if configured:
        return configured
    for name in ("headless_shell", "chromium", "chromium-browser", "google-chrome"):
        if executable := shutil.which(name):
            return executable
    cached = sorted((Path.home() / ".cache/ms-playwright").glob("chromium_headless_shell-*/chrome-linux/headless_shell"))
    if cached:
        return str(cached[-1])
    raise SystemExit("Install Chromium or set CHROME_BIN to its executable.")


def main():
    browser = chromium()
    DEST.mkdir(exist_ok=True)
    exports = [(size, f"icon-{size}.png", WEB / "favicon.svg") for size in (16, 32, 48, 192, 512)]
    exports += [(180, "apple-touch-icon.png", Path(__file__).with_name("apple.svg")), (512, "icon-maskable-512.png", DEST / "maskable.svg")]
    with tempfile.TemporaryDirectory(prefix="ontology-icons-") as tmp:
        temp = Path(tmp)
        for size, name, source in exports:
            page = temp / "render.html"
            page.write_text(f'<html><head><style>html,body{{margin:0;width:{size}px;height:{size}px;background:transparent}}svg{{display:block;width:100%;height:100%}}</style></head><body>{source.read_text()}</body></html>')
            png = temp / name
            subprocess.run([browser, "--headless", "--no-sandbox", "--disable-gpu", "--hide-scrollbars", "--default-background-color=00000000", f"--window-size={size},{size}", f"--screenshot={png}", page.as_uri()], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, timeout=30)
            data = png.read_bytes()
            if data[:8] != b"\x89PNG\r\n\x1a\n" or struct.unpack("!II", data[16:24]) != (size, size):
                raise RuntimeError(f"Chromium returned incorrect dimensions for {name}")
            (DEST / name).write_bytes(data)
            print(name)


    images = [(size, (DEST / f"icon-{size}.png").read_bytes()) for size in (16, 32, 48)]
    table = struct.pack("<HHH", 0, 1, len(images))
    offset = 6 + len(images) * 16
    for size, image in images:
        table += struct.pack("<BBBBHHII", size, size, 0, 0, 1, 32, len(image), offset)
        offset += len(image)
    (WEB / "favicon.ico").write_bytes(table + b"".join(data for _, data in images))


if __name__ == "__main__":
    main()
