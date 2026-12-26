"""Makes every icon of the app from the drawings in this directory.

python render.py    Needs Pillow, and Chrome or Edge to draw (or its path in the variable BROWSER).
"""

import io
import os
import pathlib
import shutil
import struct
import subprocess
import tempfile

from PIL import Image

SOURCE = pathlib.Path(__file__).resolve().parent
TAURI = SOURCE.parent.parent
ICONS = TAURI / "icons"
ROOT = TAURI.parent.parent.parent
# Up to this size, feathers and tail of the full drawing are only noise.
SMALL = 24
# The same sizes are in `badge.rs`.
TRAY = (16, 20, 24, 28, 32, 36, 40, 48)
# On Macs, icons leave a margin: the tile is 824 of 1024 pixels, with a shadow.
MAC_TILE = 824 / 1024


def browser():
    found = [
        os.environ.get("BROWSER"),
        *(shutil.which(name) for name in ("google-chrome", "chromium", "chrome", "msedge")),
        "C:/Program Files/Google/Chrome/Application/chrome.exe",
        "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe",
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    ]
    return next(path for path in found if path and pathlib.Path(path).exists())


def draw(jobs):
    """Draws (drawing, width, height, is_mac) all on one page, each at its own size, and cuts them out."""
    gap, y, tags = 8, 0, []
    for name, width, height, is_mac in jobs:
        uri = (SOURCE / name).as_uri()
        style = f"left:0;top:{y}px;width:{width}px;height:{height}px"
        if is_mac:
            tile = width * MAC_TILE
            edge = (width - tile) / 2
            shadow = f"drop-shadow(0 {width * 0.01}px {width * 0.012}px rgb(0 0 0/.3))"
            style = f"left:{edge}px;top:{y + edge}px;width:{tile}px;height:{tile}px;filter:{shadow}"
        tags.append(f'<img src="{uri}" style="position:absolute;{style}">')
        y += height + gap
    with tempfile.TemporaryDirectory() as directory:
        page, picture = pathlib.Path(directory, "page.html"), pathlib.Path(directory, "page.png")
        page.write_text("<body style='margin:0'>" + "".join(tags), encoding="utf-8")
        subprocess.run(
            [
                browser(),
                "--headless=new",
                "--disable-gpu",
                "--hide-scrollbars",
                "--force-device-scale-factor=1",
                "--default-background-color=00000000",
                f"--user-data-dir={pathlib.Path(directory, 'profile')}",
                f"--window-size=1100,{y}",
                f"--screenshot={picture}",
                page.as_uri(),
            ],
            check=True,
            capture_output=True,
        )
        whole = Image.open(picture).convert("RGBA")
        whole.load()
    pictures, y = [], 0
    for _, width, height, _ in jobs:
        pictures.append(whole.crop((0, y, width, y + height)))
        y += height + gap
    return pictures


def png(picture):
    data = io.BytesIO()
    picture.save(data, "PNG", optimize=True)
    return data.getvalue()


def ico(pictures):
    head, body, offset = struct.pack("<HHH", 0, 1, len(pictures)), b"", 6 + 16 * len(pictures)
    for picture in pictures:
        data, side = png(picture), picture.width % 256
        head += struct.pack("<BBBBHHII", side, side, 0, 0, 1, 32, len(data), offset + len(body))
        body += data
    return head + body


def packed(channel):
    """The run-length format of `is32` and `il32`, with only literal runs."""
    parts = [channel[at : at + 128] for at in range(0, len(channel), 128)]
    return b"".join(bytes([len(part) - 1]) + part for part in parts)


def icns(sizes):
    entries = []
    for side, colours, mask in ((16, b"is32", b"s8mk"), (32, b"il32", b"l8mk")):
        red, green, blue, alpha = (band.tobytes() for band in sizes[side].split())
        entries += [(colours, packed(red) + packed(green) + packed(blue)), (mask, alpha)]
    kinds = (("ic11", 32), ("ic12", 64), ("ic07", 128), ("ic13", 256), ("ic08", 256))
    for kind, side in (*kinds, ("ic14", 512), ("ic09", 512), ("ic10", 1024)):
        entries.append((kind.encode(), png(sizes[side])))
    body = b"".join(kind + struct.pack(">I", len(data) + 8) + data for kind, data in entries)
    return b"icns" + struct.pack(">I", len(body) + 8) + body


def main():
    drawing = lambda side: "icon-small.svg" if side <= SMALL else "icon.svg"
    # Tauri's own tool also puts 32 first, for programs that only read the first.
    # The taskbar takes 24, 30, 36 or 48, for a scale of 100 to 200 %.
    windows = (32, 16, 20, 24, 30, 36, 40, 48, 64, 256)
    mac = (16, 32, 64, 128, 256, 512, 1024)
    # Those of the tray for a scale of 100 to 300 %, where the number of unread messages is drawn on.
    tray = {ICONS / f"tray-{side}.png": ("icon-small.svg", side, side) for side in TRAY}
    single = {
        ICONS / "32x32.png": ("icon.svg", 32, 32),
        ICONS / "128x128.png": ("icon.svg", 128, 128),
        ICONS / "128x128@2x.png": ("icon.svg", 256, 256),
        ICONS / "tray.png": ("icon-small.svg", 64, 64),
        ROOT / "Colimail-icon.png": ("icon.svg", 1024, 1024),
        TAURI / "installer/logo.png": ("bird.svg", 352, 304),
        TAURI / "installer/icon.png": ("icon.svg", 304, 304),
        TAURI.parent / "src/assets/bird.png": ("bird.svg", 474, 408),
        **tray,
    }
    pictures = draw(
        [(drawing(side), side, side, False) for side in windows]
        + [(drawing(side), side, side, True) for side in mac]
        + [(*job, False) for job in single.values()]
    )
    (ICONS / "icon.ico").write_bytes(ico(pictures[: len(windows)]))
    pictures = pictures[len(windows) :]
    (ICONS / "icon.icns").write_bytes(icns(dict(zip(mac, pictures))))
    for path, picture in zip(single, pictures[len(mac) :]):
        path.write_bytes(png(picture))


if __name__ == "__main__":
    main()
