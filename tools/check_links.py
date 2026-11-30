"""Check local file and heading links in tracked Markdown documents."""

import argparse
import html
import os
import posixpath
import re
import stat
import string
import subprocess
import sys
import unicodedata
from html.parser import HTMLParser
from pathlib import Path, PurePosixPath
from urllib.parse import unquote


FENCE = re.compile(r"^ {0,3}(`{3,}|~{3,})(.*)$")
HEADING = re.compile(r"^ {0,3}#{1,6}(?:[ \t]+(.*)|$)")
SETEXT = re.compile(r" {0,3}(?:=+|-+)[ \t]*")
QUOTE = re.compile(r"^(?: {0,3}>[ \t]?)+")
LIST_ITEM = re.compile(r"^ {0,3}(?:[-+*]|\d{1,9}[.)])[ \t]+")


def blocks(text):
    """Yield the first line, content and heading flag of each prose block."""
    paragraph = []
    fence = None
    fence_depth = 0
    for number, line in enumerate([*text.splitlines(), ""], 1):
        quote = QUOTE.match(line)
        depth = quote[0].count(">") if quote else 0
        if quote:
            line = line[quote.end():]
        if fence and depth >= fence_depth:
            closing = FENCE.match(line)
            if (depth == fence_depth and closing and closing[1].startswith(fence)
                    and not closing[2].strip(" \t")):
                fence = None
            continue
        fence = None

        item = LIST_ITEM.match(line)
        if item:
            line = line[item.end():]
        opening = FENCE.match(line)
        if opening and opening[1][0] == "`" and "`" in opening[2]:
            opening = None
        heading = HEADING.match(line)
        underline = SETEXT.fullmatch(line)
        if paragraph and (item or opening or heading or underline or not line.strip()):
            yield number - len(paragraph), "\n".join(paragraph), bool(underline)
            paragraph = []
        if opening:
            fence = opening[1]
            fence_depth = depth
        elif heading:
            title = re.sub(r"(?:^|[ \t]+)#+[ \t]*$", "", heading[1] or "")
            yield number, title, True
        elif not underline and line.strip():
            if paragraph or not line.startswith(("    ", "\t")):
                paragraph.append(line)


ESCAPE = re.compile(r"\\(?P<escape>[" + re.escape(string.punctuation) + r"])")
LABEL = re.compile(r"\[((?:\\.|[^\[\]\\])*)\]")
ANGLE = re.compile(r"<((?:\\.|[^<>\n\\])*)>")
TITLE = r'''(?:"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|\((?:\\.|[^()\\])*\))'''
DEFINITION = re.compile(
    r" {0,3}" + LABEL.pattern + r":[ \t]*(?:\n[ \t]*)?(?:" + ANGLE.pattern + r"|(\S+))"
    r"(?:[ \t\n]+" + TITLE + r")?[ \t]*(?:\n|$)"
)
INLINE_END = re.compile(r"(?:\s+" + TITLE + r")?\s*\)")
SPACE = re.compile(r"\s*")


def unescape(text):
    return html.unescape(ESCAPE.sub(r"\1", text))


def label_key(label):
    return " ".join(label.split()).casefold()


def inline_destination(text, start):
    """Read a parenthesized destination, including an optional link title."""
    start = SPACE.match(text, start + 1).end()
    if text.startswith("<", start):
        angle = ANGLE.match(text, start)
        if not angle:
            return None
        target, end = angle[1], angle.end()
    else:
        end = start
        depth = 0
        while end < len(text) and not text[end].isspace():
            char = text[end]
            if char == "\\" and end + 1 < len(text) and text[end + 1] in string.punctuation:
                end += 2
                continue
            if char == "(":
                depth += 1
            elif char == ")":
                if not depth:
                    break
                depth -= 1
            end += 1
        if depth:
            return None
        target = text[start:end]
    closing = INLINE_END.match(text, end)
    if closing:
        return unescape(target), closing.end()
    return None


def link_after_label(text, pos, label, references):
    if text.startswith("(", pos):
        link = inline_destination(text, pos)
        if link:
            return link
    reference = LABEL.match(text, pos)
    if reference:
        label = reference[1] or label
        pos = reference.end()
    target = references.get(label_key(label))
    if target is not None:
        return target, pos
    return None


class HtmlAnchors(HTMLParser):
    def __init__(self):
        super().__init__()
        self.anchors = set()

    def handle_starttag(self, tag, attrs):
        self.anchors.update(value for name, value in attrs if name in {"id", "name"} and value)


# Match an entire code span or HTML tag before looking for brackets inside it.
TOKEN = re.compile(
    ESCAPE.pattern
    + r"|(?P<ticks>`+)(?!`)(?P<code>.*?)(?<!`)(?P=ticks)(?!`)|`+"
    + r"""|(?P<html><!--.*?-->|</?[a-zA-Z][\w-]*(?=[\s/>])(?:[^"'<>]|"[^"]*"|'[^']*')*>)"""
    + r"|!?\[|\]",
    re.DOTALL,
)
EMPHASIS = re.compile(r"(?<!\w)(_+)(?!\s)(.+?)(?<!\s)\1(?!\w)", re.DOTALL)


def inline_content(text, first_line, references, html_anchors, links):
    """Record links at their opening bracket and return the visible heading text."""
    rendered = []
    open_labels = []
    pos = 0
    while token := TOKEN.search(text, pos):
        rendered.append(text[pos:token.start()])
        pos = token.end()
        if token["escape"] is not None:
            rendered.append(f"&#{ord(token['escape'])};")
        elif token["code"] is not None:
            code = token["code"].replace("\n", " ")
            if code.startswith(" ") and code.endswith(" ") and code.strip(" "):
                code = code[1:-1]
            # Literal underscores survive emphasis removal, including inside nested markup.
            rendered.append(html.escape(code).replace("_", "&#95;"))
        elif token["html"]:
            html_anchors.feed(token[0])
        elif token[0].endswith("["):
            open_labels.append((token, len(rendered)))
        elif token[0] == "]" and open_labels:
            opening, rendered_start = open_labels.pop()
            label = text[opening.end():token.start()]
            link = link_after_label(text, pos, label, references)
            if link:
                target, pos = link
                number = first_line + text.count("\n", 0, opening.start())
                links.append((number, target))
                if opening[0] == "![":
                    del rendered[rendered_start:]
    rendered.append(text[pos:])
    return html.unescape(EMPHASIS.sub(r"\2", "".join(rendered)))


def heading_slug(text, occurrences):
    base = "".join(
        char for char in text.strip().lower().replace(" ", "-")
        if char in "-_" or unicodedata.category(char)[0] in "LMN"
    )
    slug = base
    while slug in occurrences:
        occurrences[base] += 1
        slug = f"{base}-{occurrences[base]}"
    occurrences[slug] = 0
    return slug


def scan_markdown(text):
    references = {}
    prose = []
    for number, body, heading in blocks(text):
        # Definitions can follow their uses. The first definition of a label wins.
        while not heading and (definition := DEFINITION.match(body)):
            target = definition[2] if definition[2] is not None else definition[3]
            references.setdefault(label_key(definition[1]), unescape(target))
            number += definition[0].count("\n")
            body = body[definition.end():]
        if body or heading:
            prose.append((number, body, heading))

    html_anchors = HtmlAnchors()
    occurrences = {}
    links = []
    for number, body, heading in prose:
        rendered = inline_content(body, number, references, html_anchors, links)
        if heading:
            heading_slug(rendered, occurrences)
    return set(occurrences) | html_anchors.anchors, links


EXTERNAL = re.compile(r"^(?:[a-zA-Z][a-zA-Z0-9+.-]*:|//)")


def target_error(source, target, files, directories, anchors):
    if EXTERNAL.match(target):
        return None

    location, _, fragment = target.partition("#")
    path = unquote(location.partition("?")[0])
    destination = source
    if path:
        base = "" if path.startswith("/") else posixpath.dirname(source)
        destination = posixpath.normpath(posixpath.join(base, path.lstrip("/")))

    if destination in directories:
        return None
    if destination not in files or (path and posixpath.basename(path) in {"", ".", ".."}):
        return "tracked file or directory not found"
    if fragment and destination.endswith(".md") and unquote(fragment) not in anchors.get(destination, ()):
        return f"anchor not found in {destination}"
    return None


def check_links(root):
    listing = subprocess.check_output(["git", "ls-files", "-z"], cwd=root)
    files = set()
    directories = {"."}
    anchors = {}
    links = []
    for entry in listing.split(b"\0"):
        if not entry:
            continue
        # Preserve the original filename bytes for I/O under any filesystem locale.
        name = entry.decode("utf-8", errors="surrogateescape")
        path = root / os.fsdecode(entry)
        try:
            mode = path.lstat().st_mode
        except (FileNotFoundError, NotADirectoryError):
            continue
        directories.update(parent.as_posix() for parent in PurePosixPath(name).parents)
        if stat.S_ISDIR(mode):
            directories.add(name)
        else:
            files.add(name)
        if stat.S_ISREG(mode) and name.endswith(".md"):
            anchors[name], uses = scan_markdown(path.read_text(encoding="utf-8"))
            links.extend((name, line, target) for line, target in uses)

    errors = []
    for source, line, target in links:
        reason = target_error(source, target, files, directories, anchors)
        if reason:
            errors.append((source, line, target, reason))
    return sorted(errors)


def main():
    argparse.ArgumentParser(description=__doc__).parse_args()
    root = Path(__file__).resolve().parents[1]
    errors = check_links(root)
    sys.stdout.reconfigure(encoding="utf-8", errors="backslashreplace")
    for source, line, target, reason in errors:
        print(f"{source}:{line}: {target}: {reason}")
    return int(bool(errors))


if __name__ == "__main__":
    sys.exit(main())
