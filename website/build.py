#!/usr/bin/env python3
"""Build foreshell.dev:  website/build.py OUT_DIR   (or --review FILE: every page in one document)."""
import base64, html, re, shutil, struct, sys, zlib
from pathlib import Path

HERE = Path(__file__).parent
PAGES = ["index", "install", "usage", "privacy", "help"]
GITHUB = "https://github.com/thisisnsh/foreshell"
INSTALL = f"git clone {GITHUB}.git\n./foreshell/install.sh"

# 16x16 pixel pictures: '#' solid, '+' ghost
ART = {
"next": """
................
##..............
.##.............
..##............
...##...........
....##..++++++..
.....##.++++++..
......##++++++..
.....##.++++++..
....##..++++++..
...##...++++++..
..##....++++++..
.##.....++++++..
##......++++++..
................
................""",
"tabs": """
................
.#####.+++++....
.#...#.+++++....
.#...###########
.#.............#
.#.##..........#
.#..##.........#
.#...##........#
.#..##.........#
.#.##...####...#
.#.............#
.#.............#
.#.............#
.###############
................
................""",
"list": """
................
.##.............
.###.##########.
.####..........#
.###.##########.
.##.............
................
.....++++++++++.
.....++++++++++.
................
.....++++++++++.
.....++++++++++.
................
.....++++++++++.
.....++++++++++.
................""",
"link": """
................
.######.........
.#....#.........
.#.##.#.........
.#.##.####......
.#....#..#......
.######..#......
.........#......
.........#......
......+++#+++...
......+..#..+...
......+.###.+...
......+..#..+...
......+.....+...
......+++++++...
................""",
"chip": """
....#..#..#.....
....#..#..#.....
..###########...
..#.........#...
###.+++++++.###.
..#.+++++++.#...
..#.++###++.#...
###.++###++.###.
..#.++###++.#...
..#.+++++++.#...
###.+++++++.###.
..#.........#...
..###########...
....#..#..#.....
....#..#..#.....
................""",
"enter": """
................
.##############.
.#............#.
.#.........##.#.
.#.........##.#.
.#...#.....##.#.
.#..##.....##.#.
.#.##########.#.
.#.##########.#.
.#..##........#.
.#...#........#.
.#............#.
.##############.
.++++++++++++++.
.++++++++++++++.
................""",
"logo": """
....#######.....
..##.......##...
.#...........#..
.#...#####....#.
#...#.....#...#.
#..#..###..#...#
#..#.#...#.#...#
#..#.#.#.#.#...#
#..#.#.###.#...#
#...#.....#....#
.#...#####....##
.#...........##.
..##.......##...
....#######..+.+
.............+.+
..............+.""",
}


def art(name):
    out = []
    for y, row in enumerate(ART[name].strip("\n").split("\n")):
        for m in re.finditer("#+", row):
            out.append(f"M{m.start()*2} {y*2}h{len(m[0])*2}v2h-{len(m[0])*2}z")
        for x, c in enumerate(row):
            if c == "+":
                out.append(f"M{x*2} {y*2}h1v1h-1zM{x*2+1} {y*2+1}h1v1h-1z")
    return f'<svg viewBox="0 0 32 32" shape-rendering="crispEdges" fill="currentColor" aria-hidden="true"><path d="{"".join(out)}"/></svg>'


def png(w, h, white):
    """A 1-bit picture; white(x, y) says which pixels are on."""
    raw = b"".join(b"\0" + bytes(sum(bool(white(x + i, y)) << (7 - i) for i in range(8)) for x in range(0, w, 8)) for y in range(h))
    chunk = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 1, 0, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")


def bayer(x, y):
    v = 0
    for bit in range(3):
        a, b = x >> bit & 1, y >> bit & 1
        v = v * 4 + (a ^ b) * 2 + b
    return v / 64


IMG = {"img/fade.png": png(16, 16, lambda x, y: bayer(x % 8, y % 8) < (y + .5) / 16)}


def load(name):
    src = (HERE / "pages" / f"{name}.html").read_text()
    meta = dict(re.findall(r"<!-- (\w+): (.*?) -->\n", src))
    body = re.sub(r"<!-- \w+: .*? -->\n", "", src).replace("{{install}}", INSTALL)
    body = re.sub(r"\{\{icon:(\w+)\}\}", lambda m: art(m[1]), body)
    if "head" in meta:
        h, p = (s.strip() for s in meta["head"].split(" | "))
        toc = "".join(f'<a href="#{i}">{t}</a>' for i, t in re.findall(r'<section id="([\w-]+)"><h2>(.*?)</h2>', body))
        body = (f'<div class="page black"><div class="in"><div><h1>{h}</h1><p>{p}</p></div><canvas class="shell" aria-hidden="true"></canvas></div></div>'
                f'<div class="fade"></div><div class="doc white"><div class="in"><div class="toc" role="navigation" aria-label="On this page">{toc}</div><div>{body}</div></div></div><div class="fade up"></div>')
    return meta, body


def header(cur):
    links = [("index.html#index-features", "Features", "")] + [(f"{p}.html", p.capitalize(), p) for p in PAGES[1:]] + [(GITHUB, "GitHub", "")]
    nav = "".join(f'<a href="{u}"{" aria-current=page" if k and k == cur else ""}>{t}</a>' for u, t, k in links)
    return f'<a class="skip" href="#main">Skip to content</a><header class="black"><div class="in"><a class="logo" href="index.html">{art("logo")}foreshell</a><nav aria-label="Main">{nav}</nav></div></header>'


FOOT = f'<footer class="black"><div class="in"><p>foreshell is open source under the MIT license.</p><a href="{GITHUB}">Source code</a><a href="{GITHUB}/issues">Report a problem</a><a href="privacy.html">Privacy</a></div></footer>'
CSS, JS = (HERE / "style.css").read_text(), (HERE / "site.js").read_text()


def build(out):
    (out / "img").mkdir(parents=True, exist_ok=True)
    shutil.copytree(HERE / "fonts", out / "fonts", dirs_exist_ok=True)
    for n, d in IMG.items():
        (out / n).write_bytes(d)
    (out / "img/logo.svg").write_text(art("logo").replace("<svg", '<svg xmlns="http://www.w3.org/2000/svg"').replace("><path", '><path fill="#fff" d="M0 0h32v32H0z"/><path', 1))
    (out / "style.css").write_text(CSS)
    (out / "site.js").write_text(JS)
    shutil.copy(HERE / "llms.txt", out)
    for n in PAGES:
        meta, body = load(n)
        e = lambda k: html.escape(meta[k])
        url = "https://foreshell.dev/" + ("" if n == "index" else f"{n}.html")
        (out / f"{n}.html").write_text(f'<!DOCTYPE html>\n<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>{e("title")}</title><meta name="description" content="{e("description")}"><link rel="canonical" href="{url}"><meta property="og:title" content="{e("title")}"><meta property="og:description" content="{e("description")}"><meta property="og:url" content="{url}"><link rel="icon" href="img/logo.svg"><link rel="stylesheet" href="style.css"></head>\n<body>{header(n)}<main id="main">\n{body}</main>{FOOT}<script src="site.js"></script></body></html>\n')


def review(out):
    css = re.sub(r"url\(((?:fonts|img)/[\w./-]+)\)", lambda m: "url(data:%s;base64,%s)" % (
        "font/woff2" if "fonts" in m[1] else "image/png", base64.b64encode(IMG[m[1]] if m[1] in IMG else (HERE / m[1]).read_bytes()).decode()), CSS)
    fix = lambda s: re.sub(r'href="(\w+)\.html(?:#([\w-]+))?"', lambda m: f'href="#{m[2] or m[1]}"', s)
    mains = "".join(f'<main data-page="{n}">\n{fix(load(n)[1])}</main>' for n in PAGES)
    route = """
{ const pages = [...document.querySelectorAll('main[data-page]')];
  const go = () => { const id = location.hash.slice(1), t = pages.find(m => m.dataset.page === id) || document.getElementById(id) || pages[0], p = t.closest('main') || pages[0];
    pages.forEach(m => m.hidden = m !== p);
    document.querySelectorAll('header nav a').forEach(a => a.toggleAttribute('aria-current', a.getAttribute('href') === '#' + p.dataset.page));
    t === p ? scrollTo(0, 0) : t.scrollIntoView(); };
  addEventListener('hashchange', go); go(); }"""
    out.write_text('<!DOCTYPE html>\n<html lang="en"><head><meta charset="utf-8"><title>foreshell website</title><meta name="claude:search" content="Draft of the foreshell.dev website for review: home, install, usage, privacy and help pages for a terminal tool that predicts your next command. Black and white with a pixel nautilus shell and a demo terminal you can play with. Also called landing page, docs site or mockup."><meta name="viewport" content="width=device-width,initial-scale=1">'
                   f'<style>{css}</style></head>\n<body>{fix(header(""))}{mains}{fix(FOOT)}<script>{JS}{route}</script></body></html>\n')


if __name__ == "__main__":
    review(Path(sys.argv[2])) if sys.argv[1] == "--review" else build(Path(sys.argv[1]))
