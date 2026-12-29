#!/usr/bin/env python3
"""Writes the pages in docs/ from the texts in this folder. No dependencies.
python3 site/build.py           writes them
python3 site/build.py --check   fails if a page is old, a sentence is missing or the commands differ"""
import html, json, re, sys, tomllib
from pathlib import Path

HERE = Path(__file__).parent
OUT = HERE.parent / "docs"
SITE = "https://ghost0r10n.github.io/straylight/"
LANGS = {"en": "English", "it": "Italiano", "es": "Español"}
PAGES = {"home": "", "docs": "docs/"}


def inline(s):
    """`command`, **bold** and [link](address)."""
    kept = []
    def keep(m):
        kept.append(f"<code>{html.escape(m[1], quote=False)}</code>")
        return f"\0{len(kept) - 1}\0"
    s = html.escape(re.sub(r"`([^`]+)`", keep, s), quote=False)
    s = re.sub(r"\*\*(.+?)\*\*", r"<strong>\1</strong>", s)
    s = re.sub(r"\[([^\]]+)\]\(([^)\s]+)\)", r'<a href="\2">\1</a>', s)
    return re.sub(r"\0(\d+)\0", lambda m: kept[int(m[1])], s)


def command(line):
    text = html.escape(line, quote=False)
    if line.startswith("#"):
        return f"<i>{text}</i>"
    return re.sub(r"^stray (\w+)", r"stray <b>\1</b>", text)


def markdown(source):
    """The little Markdown the guide uses. Gives the page and its index."""
    out, index, opened = [], [], False
    for block in re.findall(r"```\n.*?\n```|(?:(?!```)[^\n]+(?:\n|$))+", source, re.S):
        lines = block.strip().split("\n")
        first = lines[0]
        if first == "```":
            out.append('<div class="box"><pre>' + "\n".join(map(command, lines[1:-1])) + "</pre></div>")
        elif m := re.fullmatch(r"## \{(\w+)\} (.+)", first):
            out.append("</section>" * opened + f'<section id="{m[1]}"><h2>{inline(m[2])}</h2>')
            index.append((m[1], m[2]))
            opened = True
        elif first.startswith("# "):
            out.append(f"<h1>{inline(first[2:])}</h1>")
        elif first.startswith("### "):
            out.append(f"<h3>{inline(first[4:])}</h3>")
            if lines[1:]:
                out.append(markdown("\n".join(lines[1:]))[0])
        elif first.startswith("> "):
            out.append(f'<p class="note">{inline(" ".join(l[2:] for l in lines))}</p>')
        elif first.startswith("- "):
            out.append("<ul>" + "".join(f"<li>{inline(l[2:])}</li>" for l in lines) + "</ul>")
        elif first.startswith("1. "):
            out.append("<ol>" + "".join(f"<li>{inline(l.split('. ', 1)[1])}</li>" for l in lines) + "</ol>")
        elif first.startswith("| "):
            rows = [[inline(c.strip()) for c in l.strip("|").split("|")] for l in lines]
            head = "".join(f'<th scope="col">{c}</th>' for c in rows[0])
            body = "".join("<tr>" + "".join(f"<td>{c}</td>" for c in r) + "</tr>" for r in rows[2:])
            out.append(f"<table><thead><tr>{head}</tr></thead><tbody>{body}</tbody></table>")
        else:
            out.append(f"<p>{inline(' '.join(lines))}</p>")
    return "\n".join(out) + "</section>" * opened, index


def fill(page, lang, texts):
    root = "../" * ((lang != "en") + PAGES[page].count("/"))
    where = lambda l: ("" if l == "en" else l + "/") + PAGES[page]
    special = {
        "lang": lang,
        "root": root,
        "home": "../" * PAGES[page].count("/") or "./",
        "base": (HERE / "base.css").read_text().strip().replace("{{root}}", root),
        "address": SITE + where(lang),
        "alternates": "\n".join(
            f'<link rel="alternate" hreflang="{l}" href="{SITE + where(l)}">' for l in LANGS
        ) + f'\n<link rel="alternate" hreflang="x-default" href="{SITE + where("en")}">',
        "languages": "".join(
            f'<a href="{root + where(l) or "./"}" hreflang="{l}" lang="{l}"{" aria-current=true" * (l == lang)}>{n}</a>'
            for l, n in LANGS.items()
        ),
    }
    if page == "docs":
        body, index = markdown((HERE / f"docs.{lang}.md").read_text())
        special["guide"] = body
        special["index"] = "".join(f'<li><a href="#{i}">{inline(t)}</a></li>' for i, t in index)

    def one(m):
        kind, key = m[1], m[2]
        if key in special:
            return special[key]
        text = texts[key].get(lang, "")
        used.add(key)
        return {"": inline, "@": html.escape, "js:": lambda t: json.dumps(t, ensure_ascii=False)}[kind](text)

    return re.sub(r"\{\{(@|js:|)(\w+)\}\}", one, (HERE / f"{page}.html").read_text())


def skeleton(lang):
    """What must be the same in every language: sections, commands, addresses."""
    s = (HERE / f"docs.{lang}.md").read_text()
    blocks = re.findall(r"```\n(.*?)\n```", s, re.S)
    return (
        re.findall(r"^## \{(\w+)\}", s, re.M),
        len(re.findall(r"^### ", s, re.M)),
        [l for b in blocks for l in b.split("\n") if not l.startswith("#")],
        re.findall(r"^\| (`[^|]+`) \|", s, re.M),
        re.findall(r"\]\(([^)]+)\)", s),
    )


def problems(texts):
    for key, t in texts.items():
        if set(t) != set(LANGS) or not all(t.values()):
            yield f"home.toml: “{key}” is not in every language"
        for mark in (r"`[^`]+`", r"\]\(([^)]+)\)", r"NAME"):
            if len({tuple(re.findall(mark, x)) for x in t.values()}) > 1:
                yield f"home.toml: “{key}” has different commands or links"
    for lang in LANGS:
        for what, a, b in zip(("sections", "problems", "commands", "table", "links"), skeleton("en"), skeleton(lang)):
            if a != b:
                yield f"docs.{lang}.md: {what} differ from English"
    for key in texts.keys() - used:
        yield f"home.toml: “{key}” is not used"


used = set()
texts = tomllib.loads((HERE / "home.toml").read_text())
wrong = []
for lang in LANGS:
    for page, folder in PAGES.items():
        file = OUT / ("" if lang == "en" else lang) / folder / "index.html"
        text = fill(page, lang, texts)
        if "--check" not in sys.argv:
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_text(text)
        elif not file.exists() or file.read_text() != text:
            wrong.append(f"{file.relative_to(OUT.parent)} is old: run python3 site/build.py")
wrong += problems(texts)
print("\n".join(wrong) or "ok")
sys.exit(bool(wrong))
