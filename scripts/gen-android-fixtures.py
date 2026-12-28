#!/usr/bin/env python3
"""Generate original, deterministic EPUB and audiobook fixtures for Android debug comparisons.

Reproduces the mockup's Home books (The Waves, Dune, The Secret Garden,
The Odyssey) with original geometric jacket PNGs and original sample prose
licensed with Verso. No third-party book text or artwork is included.

The audiobooks and the readaloud's narration are silence; they need ffmpeg.

Outputs to mobile/androidApp/src/debug/assets/debug-fixtures/ so only debug
builds package them; release builds never include these fixtures.
"""
from __future__ import annotations

import io
import math
import re
import subprocess
import sys
import tempfile
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo

from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parents[1]
OUT_DIR = ROOT / "mobile/androidApp/src/debug/assets/debug-fixtures"
FONTS_DIR = ROOT / "assets/fonts"
ZIP_DATE = (2026, 1, 1, 0, 0, 0)

# Original sample prose matching notes/mockups/android/explorations/data.js.
PARAGRAPHS = [
    "From the open window I could see the sea, a narrow band of blue between the two white houses. A gull hung in the air above the chimney pots, perfectly still, as if someone had pinned it there.",
    "We had come down to the shore early that morning. The boats were out already, and the long line of the tide lay dark on the stones. I remember the sound of your shoes on the wooden steps.",
    "\u201cListen,\u201d you said. For a moment I could hear nothing but the thin whistle of the wind through the railings. Then came the bell, so far away that we felt it before we heard it.",
    "By noon the little square was full of people. A woman in a straw hat carried a paper bag of peaches against her hip. At the fountain a boy was trying to float a boat made from yesterday\u2019s newspaper.",
    "It was almost evening when we came back. The light had gone from the upper windows and the first lamps were coming on along the pier.",
]

HOME_BOOKS = [
    {
        "slug": "the-waves",
        "title": "The Waves",
        "author": "Virginia Woolf",
        "folder": "Fiction",
        "series": "",
        "series_index": None,
        "genres": ["Classics", "Literary fiction"],
        "synopsis": "Six friends speak in turn, from a childhood by the sea to old age. Their voices rise and fall with the light over the water between chapters, and each life is seen through the other five.",
        "bg": "#14264b",
        "ink": "#fff3d9",
        "lines": ["The Waves"],
        "sans_title": False,
        "art": "waves",
    },
    {
        "slug": "dune",
        "title": "Dune",
        "author": "Frank Herbert",
        "folder": "Fiction/Science fiction/Dune",
        "series": "Dune",
        "series_index": 1,
        "genres": ["Science fiction"],
        "synopsis": "Paul Atreides moves with his family to the desert planet Arrakis, the only source of the most valuable substance known. When the family is betrayed, he must learn to survive among the people of the deep desert, who have been waiting for someone like him.",
        "bg": "#eb652f",
        "ink": "#241e20",
        "lines": ["DUNE"],
        "sans_title": True,
        "art": "dune",
    },
    {
        "slug": "the-secret-garden",
        "title": "The Secret Garden",
        "author": "Frances Hodgson Burnett",
        "folder": "Classics",
        "series": "",
        "series_index": None,
        "genres": ["Classics", "Children\u2019s books"],
        "synopsis": "Mary Lennox is sent to live in a large, silent house on the moors. She finds the door to a garden that has been locked for ten years and begins to bring it back to life.",
        "bg": "#123d35",
        "ink": "#ffefa7",
        "lines": ["The Secret", "Garden"],
        "sans_title": False,
        "art": "garden",
    },
    {
        "slug": "the-odyssey",
        "title": "The Odyssey",
        "author": "Homer",
        "folder": "Classics",
        "series": "",
        "series_index": None,
        "genres": ["Classics", "Poetry"],
        "synopsis": "Ten years after the war at Troy, Odysseus is still trying to get home. Monsters, gods and his own curiosity stand in the way, while his wife and son hold off the men who want his place.",
        "bg": "#e9d5ae",
        "ink": "#222942",
        "lines": ["The Odyssey"],
        "sans_title": False,
        "art": "odyssey",
    },
]


# Extra titles seeded by scenarios, like the mockup loads extra titles for one.
# Dune Messiah is the next volume of Dune's series, for the finish screen;
# Children of Dune is its long-titled last volume, still unread.
SCENARIO_BOOKS = [
    {
        "slug": "dune-messiah",
        "title": "Dune Messiah",
        "author": "Frank Herbert",
        "folder": "Fiction/Science fiction/Dune",
        "series": "Dune",
        "series_index": 2,
        "genres": ["Science fiction"],
        "synopsis": "Twelve years into his rule, Paul sees where his legend is leading and looks for a way to end it.",
        "bg": "#3b2a55",
        "ink": "#f3e3c3",
        "lines": ["DUNE", "MESSIAH"],
        "sans_title": True,
        "art": "dune",
    },
    {
        "slug": "children-of-dune",
        "title": "Children of Dune: The Second Book of the Dune Chronicles",
        "author": "Frank Herbert",
        "folder": "Fiction/Science fiction/Dune",
        "series": "Dune",
        "series_index": 3,
        "genres": ["Science fiction"],
        "synopsis": "Paul\u2019s twin children inherit an empire, a changing desert and memories that are not their own.",
        "bg": "#1f4d46",
        "ink": "#f6e7c1",
        "lines": ["CHILDREN", "OF DUNE"],
        "sans_title": True,
        "art": "dune",
    },
]


# The Folders scenario's own books: two without a cover image, so the previews
# show the drawn title cover, and one with art, so a tile's cover-first pick
# can be seen.
PREVIEW_BOOKS = [
    {
        "slug": "field-notes",
        "title": "Field Notes",
        "author": "Unknown author",
        "folder": "Plain",
        "series": "",
        "series_index": None,
        "genres": ["Essays"],
        "synopsis": "Short entries kept beside a window over one winter: the weather, the birds at the feeder and the light on the far hill.",
        "cover": False,
    },
    {
        "slug": "pocket-almanac",
        "title": "Pocket Almanac",
        "author": "Edith Marlow",
        "folder": "Plain",
        "series": "",
        "series_index": None,
        "genres": ["Nature"],
        "synopsis": "A year of tides, first frosts and the small changes in a garden, written to be read a page at a time.",
        "cover": False,
    },
    {
        "slug": "winter-ledger",
        "title": "Winter Ledger",
        "author": "Ada Reed",
        "folder": "Plain",
        "series": "",
        "series_index": None,
        "genres": ["Essays"],
        "synopsis": "A month of short entries from a house above the harbour, with the accounts of small repairs and the boats that came in.",
        "bg": "#274a6d",
        "ink": "#f2e6c9",
        "lines": ["Winter", "Ledger"],
        "sans_title": False,
        "art": "none",
    },
]


AUDIOBOOK_SLUG = "the-lighthouse-road"
PLAIN_AUDIOBOOK_SLUG = "letters-from-the-coast"
AUDIOBOOK_CHAPTERS = [("The harbour", 5), ("A lamp in the window", 5), ("The keeper’s daughter", 6), ("Low tide", 4)]

# The Audio scenario's ebook of its audiobook, with the same chapters, so the two get linked.
COMPANION_BOOKS = [
    {
        "slug": AUDIOBOOK_SLUG,
        "title": "The Lighthouse Road",
        "author": "Ada Marsh",
        "folder": "Fiction",
        "series": "",
        "series_index": None,
        "genres": ["Literary fiction"],
        "synopsis": "A keeper’s daughter comes home to a harbour that has stopped lighting its lamp.",
        "bg": "#3b1f3d",
        "ink": "#fff3d9",
        "lines": ["The Lighthouse", "Road"],
        "sans_title": False,
        "art": "none",
        "chapters": [title for title, _ in AUDIOBOOK_CHAPTERS],
    },
    # Its subtitle is in the ebook alone, so Verso only suggests linking the two.
    {
        "slug": PLAIN_AUDIOBOOK_SLUG,
        "title": "Letters from the Coast: The Winter Years",
        "author": "Ines Moreau",
        "folder": "Fiction",
        "series": "",
        "series_index": None,
        "genres": ["Literary fiction"],
        "synopsis": "Forty years of letters between two sisters on either side of an estuary.",
        "bg": "#22524a",
        "ink": "#f4ecd8",
        "lines": ["Letters from", "the Coast"],
        "sans_title": False,
        "art": "none",
    },
]


# The Readaloud scenario's book: each sentence has its clip of silence.
NARRATED_BOOKS = [
    {
        "slug": "the-tide-clock",
        "title": "The Tide Clock",
        "author": "Ada Marsh",
        "folder": "Fiction",
        "series": "",
        "series_index": None,
        "genres": ["Literary fiction"],
        "synopsis": "A clockmaker sets one last clock by the sea, and the town begins to keep its hours.",
        "bg": "#7a2e2a",
        "ink": "#fbe9cf",
        "lines": ["The Tide", "Clock"],
        "sans_title": False,
        "art": "none",
        "narrated": True,
    },
]
SENTENCE_SECS = 4


def load_font(size: int, bold: bool = False) -> ImageFont.FreeTypeFont | ImageFont.ImageFont:
    candidates = [
        FONTS_DIR / ("Literata-Bold.ttf" if bold else "Literata-Regular.ttf"),
        FONTS_DIR / "Literata-Regular.ttf",
    ]
    for path in candidates:
        if path.is_file():
            return ImageFont.truetype(str(path), size=size)
    return ImageFont.load_default()


def draw_waves_art(draw: ImageDraw.ImageDraw) -> None:
    draw.ellipse((219 - 51, 216 - 51, 219 + 51, 216 + 51), fill="#ffdd9e")
    palette = ["#72dacc", "#3c90bc", "#236094", "#b5ecdc"]
    for j in range(24):
        y0 = 210 + j * 10
        amp = max(-90, -100 + j * 7) * 0.45
        pts = []
        for x in range(-8, 316, 6):
            t = (x + 8) / 159.0
            y = y0 + math.sin(t * math.pi) * amp
            pts.append((x, y))
        width = 2 if j % 4 == 3 else 7
        draw.line(pts, fill=palette[j % 4], width=width, joint="curve")


def draw_dune_art(draw: ImageDraw.ImageDraw) -> None:
    draw.ellipse((145 - 89, 238 - 89, 145 + 89, 238 + 89), fill="#ffd792")
    # Back dune: M0 192 Q100 320 300 282 V450 H0
    back = []
    for step in range(41):
        t = step / 40.0
        x = (1 - t) ** 2 * 0 + 2 * (1 - t) * t * 100 + t ** 2 * 300
        y = (1 - t) ** 2 * 192 + 2 * (1 - t) * t * 320 + t ** 2 * 282
        back.append((x, y))
    back.extend([(300, 450), (0, 450)])
    draw.polygon(back, fill="#b63922")
    # Front dune: M300 215 Q235 304 0 356 V450 H300
    front = []
    for step in range(41):
        t = step / 40.0
        x = (1 - t) ** 2 * 300 + 2 * (1 - t) * t * 235 + t ** 2 * 0
        y = (1 - t) ** 2 * 215 + 2 * (1 - t) * t * 304 + t ** 2 * 356
        front.append((x, y))
    front.extend([(0, 450), (300, 450)])
    draw.polygon(front, fill="#291b21")


def draw_garden_art(img: Image.Image, ink: str) -> None:
    # Draw 16 rotated petals around (150, 291)
    for j in range(16):
        layer = Image.new("RGBA", img.size, (0, 0, 0, 0))
        d = ImageDraw.Draw(layer)
        petal_color = "#7ab887" if j % 2 else "#518263"
        d.ellipse((150 - 14, 192 - 46, 150 + 14, 192 + 46), fill=petal_color)
        d.ellipse((150 - 9, 244 - 9, 150 + 9, 244 + 9), fill="#f29476")
        rotated = layer.rotate(-j * 22.5, center=(150, 291), resample=Image.Resampling.BICUBIC)
        img.alpha_composite(rotated)
    draw = ImageDraw.Draw(img)
    draw.ellipse((150 - 27, 291 - 27, 150 + 27, 291 + 27), fill=ink)


def draw_odyssey_art(draw: ImageDraw.ImageDraw, ink: str) -> None:
    draw.polygon([(39, 291), (274, 291), (227, 331), (85, 331)], fill=ink)
    draw.polygon([(145, 152), (65, 275), (145, 275)], fill=ink)
    draw.polygon([(156, 152), (156, 275), (251, 275)], fill=ink)
    for j in range(6):
        y0 = 339 + j * 14
        pts = []
        for x in range(0, 306, 5):
            y = y0 - math.sin((x / 50.0) * math.pi * 2) * 8
            pts.append((x, y))
        draw.line(pts, fill="#396d83", width=5, joint="curve")


def render_cover_png(book: dict) -> bytes:
    img = Image.new("RGBA", (300, 450), book["bg"])
    draw = ImageDraw.Draw(img)
    art = book["art"]
    if art == "waves":
        draw_waves_art(draw)
    elif art == "dune":
        draw_dune_art(draw)
    elif art == "garden":
        draw_garden_art(img, book["ink"])
        draw = ImageDraw.Draw(img)
    elif art == "odyssey":
        draw_odyssey_art(draw, book["ink"])

    author = book["author"].upper()
    author_size = 12 if len(author) > 21 else 15
    author_font = load_font(author_size, bold=False)
    draw.text((150, 34), author, fill=book["ink"], font=author_font, anchor="mm")

    lines = book["lines"]
    for idx, line in enumerate(lines):
        max_size = 44 if len(lines) > 1 else 72
        size = int(min(max_size, 440 / max(len(line), 1)))
        title_font = load_font(size, bold=True)
        y = 104 if len(lines) == 1 else 84 + idx * 44
        draw.text((150, y), line, fill=book["ink"], font=title_font, anchor="mm")

    # Subtle spine shadow matching explorations/data.js
    spine = Image.new("RGBA", img.size, (0, 0, 0, 0))
    ImageDraw.Draw(spine).rectangle((0, 0, 10, 450), fill=(0, 0, 0, 36))
    img.alpha_composite(spine)

    out = io.BytesIO()
    img.convert("RGB").save(out, format="PNG", optimize=True)
    return out.getvalue()


def xml_escape(text: str) -> str:
    return (
        text.replace("&", "&amp;")
        .replace("<", "&lt;")
        .replace(">", "&gt;")
        .replace('"', "&quot;")
    )


def sentences(text: str) -> list[str]:
    return re.split(r"(?<=[.”]) (?=[A-Z“])", text)


def silent_track(seconds: int) -> bytes:
    with tempfile.TemporaryDirectory() as tmp:
        target = Path(tmp) / "track.m4a"
        subprocess.run(
            [
                "ffmpeg", "-v", "error", "-f", "lavfi", "-t", str(seconds), "-i", "anullsrc=r=8000:cl=mono",
                "-c:a", "aac", "-b:a", "8k", "-fflags", "+bitexact", "-flags:a", "+bitexact", "-f", "ipod", str(target),
            ],
            check=True,
        )
        return target.read_bytes()


def media_overlay(chapter: int, count: int) -> bytes:
    pars = "\n".join(
        f'    <par><text src="ch{chapter}.xhtml#s{n}"/>'
        f'<audio src="ch{chapter}.m4a" clipBegin="{n * SENTENCE_SECS}s" clipEnd="{(n + 1) * SENTENCE_SECS}s"/></par>'
        for n in range(count)
    )
    return (
        '<?xml version="1.0" encoding="UTF-8"?>\n'
        '<smil xmlns="http://www.w3.org/ns/SMIL" version="3.0">\n'
        f"  <body>\n{pars}\n  </body>\n</smil>\n"
    ).encode("utf-8")


def build_epub(book: dict, index: int) -> bytes:
    narrated = book.get("narrated", False)
    with_cover = book.get("cover", True)
    chapters = list(enumerate(book.get("chapters", ["Chapter 1", "Chapter 2"]), start=1))
    chapter_items = "\n    ".join(
        f'<item id="ch{n}" href="ch{n}.xhtml" media-type="application/xhtml+xml"'
        + (f' media-overlay="mo{n}"' if narrated else "") + "/>"
        for n, _ in chapters
    )
    if narrated:
        chapter_items += "".join(
            f'\n    <item id="mo{n}" href="ch{n}.smil" media-type="application/smil+xml"/>'
            f'\n    <item id="au{n}" href="ch{n}.m4a" media-type="audio/mp4"/>'
            for n, _ in chapters
        )
    spine_items = "\n    ".join(f'<itemref idref="ch{n}"/>' for n, _ in chapters)
    nav_items = "\n      ".join(f'<li><a href="ch{n}.xhtml">{xml_escape(name)}</a></li>' for n, name in chapters)
    cover_png = render_cover_png(book) if with_cover else None
    title = xml_escape(book["title"])
    author = xml_escape(book["author"])
    synopsis = xml_escape(book["synopsis"])
    subjects = "".join(f"<dc:subject>{xml_escape(g)}</dc:subject>" for g in book["genres"])
    series_meta = ""
    if book["series"]:
        series = xml_escape(book["series"])
        series_meta = (
            f'<meta property="belongs-to-collection" id="c1">{series}</meta>'
            f'<meta refines="#c1" property="collection-type">series</meta>'
            f'<meta name="calibre:series" content="{series}"/>'
        )
        if book["series_index"] is not None:
            series_meta += (
                f'<meta refines="#c1" property="group-position">{book["series_index"]}</meta>'
                f'<meta name="calibre:series_index" content="{book["series_index"]}"/>'
            )

    cover_meta = '<meta name="cover" content="cover-image"/>' if with_cover else ""
    cover_item = '<item id="cover-image" href="cover.png" media-type="image/png" properties="cover-image"/>' if with_cover else ""
    opf = f"""<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="uid">verso-android-fixture-{book['slug']}</dc:identifier>
    <dc:title>{title}</dc:title>
    <dc:creator>{author}</dc:creator>
    <dc:language>en</dc:language>
    <dc:description>{synopsis}</dc:description>
    {subjects}
    {cover_meta}
    {series_meta}
  </metadata>
  <manifest>
    <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
    {cover_item}
    {chapter_items}
  </manifest>
  <spine>
    {spine_items}
  </spine>
</package>
"""

    nav = f"""<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
<head><title>{title}</title></head>
<body>
  <nav epub:type="toc">
    <ol>
      {nav_items}
    </ol>
  </nav>
</body>
</html>
"""

    counts: dict[int, int] = {}

    def chapter_xhtml(chapter_num: int, name: str) -> bytes:
        paras = []
        count = 0
        for i in range(18):
            text = PARAGRAPHS[(i + index + chapter_num) % len(PARAGRAPHS)]
            if not narrated:
                paras.append(f"  <p>{xml_escape(text)}</p>")
                continue
            spans = []
            for sentence in sentences(text):
                spans.append(f'<span id="s{count}">{xml_escape(sentence)}</span>')
                count += 1
            paras.append(f"  <p>{' '.join(spans)}</p>")
        counts[chapter_num] = count
        body = "\n".join(paras)
        return (
            f'<?xml version="1.0" encoding="UTF-8"?>\n'
            f'<html xmlns="http://www.w3.org/1999/xhtml">\n'
            f"<head><title>{title} — {xml_escape(name)}</title></head>\n"
            f"<body>\n"
            f"  <h1>{xml_escape(name)}</h1>\n"
            f"{body}\n"
            f"</body>\n"
            f"</html>\n"
        ).encode("utf-8")

    entries = [
        ("mimetype", b"application/epub+zip", 0),
        (
            "META-INF/container.xml",
            b'<?xml version="1.0" encoding="UTF-8"?>'
            b'<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">'
            b'<rootfiles><rootfile full-path="OPS/book.opf" media-type="application/oebps-package+xml"/>'
            b"</rootfiles></container>",
            ZIP_DEFLATED,
        ),
        ("OPS/book.opf", opf.encode("utf-8"), ZIP_DEFLATED),
        ("OPS/nav.xhtml", nav.encode("utf-8"), ZIP_DEFLATED),
        *((f"OPS/ch{n}.xhtml", chapter_xhtml(n, name), ZIP_DEFLATED) for n, name in chapters),
    ]
    if narrated:
        for n, count in counts.items():
            entries.append((f"OPS/ch{n}.smil", media_overlay(n, count), ZIP_DEFLATED))
            # Stored, so the player can read it in place.
            entries.append((f"OPS/ch{n}.m4a", silent_track(count * SENTENCE_SECS), 0))
    if cover_png is not None:
        entries.insert(4, ("OPS/cover.png", cover_png, ZIP_DEFLATED))

    buf = io.BytesIO()
    with ZipFile(buf, "w") as archive:
        for name, data, compress_type in entries:
            info = ZipInfo(name, ZIP_DATE)
            info.compress_type = compress_type
            archive.writestr(info, data)
    return buf.getvalue()


def render_square_cover() -> Image.Image:
    img = Image.new("RGB", (600, 600), "#3b1f3d")
    draw = ImageDraw.Draw(img)
    draw.polygon([(300, 215), (0, 165), (0, 330)], fill="#e8a65a")
    draw.polygon([(270, 250), (330, 250), (352, 520), (248, 520)], fill="#fff3d9")
    draw.rectangle((262, 190, 338, 250), fill="#c8553d")
    draw.rectangle((0, 520, 600, 600), fill="#1d1024")
    draw.text((300, 128), "The Lighthouse Road", fill="#fff3d9", font=load_font(52, bold=True), anchor="mm")
    return img


def build_plain_audiobook() -> bytes:
    """An M4B of 45 silent minutes with neither cover nor chapters."""
    with tempfile.TemporaryDirectory() as tmp:
        target = Path(tmp) / "book.m4b"
        subprocess.run(
            [
                "ffmpeg", "-v", "error", "-f", "lavfi", "-t", "2700", "-i", "anullsrc=r=8000:cl=mono",
                "-metadata", "title=Letters from the Coast", "-metadata", "album=Letters from the Coast",
                "-metadata", "artist=Ines Moreau", "-c:a", "aac", "-b:a", "8k",
                "-fflags", "+bitexact", "-flags:a", "+bitexact", "-f", "ipod", str(target),
            ],
            check=True,
        )
        return target.read_bytes()


def build_audiobook() -> bytes:
    """An M4B of 20 silent minutes, so it is small."""
    meta = [";FFMETADATA1", "title=The Lighthouse Road", "album=The Lighthouse Road", "artist=Ada Marsh", "composer=Tom Ellery"]
    start = 0
    for title, minutes in AUDIOBOOK_CHAPTERS:
        end = start + minutes * 60_000
        meta += ["[CHAPTER]", "TIMEBASE=1/1000", f"START={start}", f"END={end}", f"title={title}"]
        start = end
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        (folder / "meta.txt").write_text("\n".join(meta) + "\n", encoding="utf-8")
        render_square_cover().save(folder / "cover.png", optimize=True)
        subprocess.run(
            [
                "ffmpeg", "-v", "error", "-f", "lavfi", "-t", str(start // 1000), "-i", "anullsrc=r=8000:cl=mono",
                "-i", str(folder / "cover.png"), "-i", str(folder / "meta.txt"),
                "-map", "0:a", "-map", "1:v", "-map_metadata", "2", "-map_chapters", "2",
                "-c:a", "aac", "-b:a", "8k", "-c:v", "copy", "-disposition:v", "attached_pic",
                "-fflags", "+bitexact", "-flags:a", "+bitexact", "-f", "ipod", str(folder / "book.m4b"),
            ],
            check=True,
        )
        return (folder / "book.m4b").read_bytes()


def main() -> None:
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    # With slugs, only those books are written; indexes still follow the full list.
    wanted = set(sys.argv[1:])
    for idx, book in enumerate(HOME_BOOKS + SCENARIO_BOOKS + PREVIEW_BOOKS + COMPANION_BOOKS + NARRATED_BOOKS):
        if wanted and book["slug"] not in wanted:
            continue
        target = OUT_DIR / f"{book['slug']}.epub"
        data = build_epub(book, idx)
        target.write_bytes(data)
        print(f"wrote {target.relative_to(ROOT)} ({len(data)} bytes)")
    for slug, build in ((AUDIOBOOK_SLUG, build_audiobook), (PLAIN_AUDIOBOOK_SLUG, build_plain_audiobook)):
        if wanted and slug not in wanted:
            continue
        target = OUT_DIR / f"{slug}.m4b"
        target.write_bytes(build())
        print(f"wrote {target.relative_to(ROOT)} ({target.stat().st_size} bytes)")


if __name__ == "__main__":
    main()
