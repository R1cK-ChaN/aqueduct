"""Compare the Simplified Chinese lessons with the English originals."""

import argparse
from collections import Counter
from dataclasses import dataclass
from itertools import zip_longest
from pathlib import Path
import posixpath
import re
import sys


FENCE = re.compile(r"^ {0,3}(`{3,}|~{3,})([^\r\n]*)")
HEADING = re.compile(r"^ {0,3}(#{1,6})(?:[ \t]|$)")
SETEXT = re.compile(r" {0,3}(=+|-+)[ \t]*")
LIST_ITEM = re.compile(r"^ {0,3}(?:[-*+]|\d+[.)])[ \t]")
PIPE = re.compile(r"(?<!\\)\|")
SEPARATOR = re.compile(r"\s*:?-+:?\s*")
CODE = re.compile(r"(?<!`)(`+)(?!`).*?(?<!`)\1(?!`)", re.DOTALL)
NUMBER = re.compile(r"[+−-]?(?:[0-9]+(?:,[0-9]{3})*(?:\.[0-9]+)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?%?")
DEST = r"<[^>\n]*>|(?:\\.|[^()\\\s]|\([^()\s]*\))+"
TITLE = r'''(?:"[^"]*"|'[^']*'|\([^()]*\))'''
LINK_END = re.compile(rf"\]\(\s*({DEST}|)(?:\s+{TITLE})?\s*\)")
DEFINITION = re.compile(rf"^ {{0,3}}\[([^\]\n]+)\]:[ \t]*({DEST})(?:[ \t]+{TITLE})?[ \t]*$", re.M)
REFERENCE = re.compile(r"\[([^\[\]\n]*)\](?!\0)(?:\[([^\[\]\n]*)\])?")
AUTOLINK = re.compile(r"<([a-zA-Z][a-zA-Z0-9+.-]*:[^\s<>]+)>")
EXTERNAL = re.compile(r"^(?:[a-zA-Z][a-zA-Z0-9+.-]*:|//)")


def split_fences(text):
    blocks = []
    prose = []
    lines = iter(text.splitlines(keepends=True))
    for line in lines:
        opening = FENCE.match(line)
        if not opening or (opening[1][0] == "`" and "`" in opening[2]):
            prose.append(line)
            continue
        block = [line]
        for body in lines:
            block.append(body)
            closing = FENCE.match(body)
            if closing and closing[1].startswith(opening[1]) and not closing[2].strip():
                break
        blocks.append("".join(block))
        prose.extend(["\n"] * len(block))
    return blocks, prose


def cells(line):
    parts = PIPE.split(line.strip())
    if len(parts) == 1:
        return []
    start = 0 if parts[0] else 1
    end = len(parts) if parts[-1] else len(parts) - 1
    return parts[start:end]


def prose_layout(lines):
    headings = []
    tables = []
    wraps = []
    index = 0
    in_paragraph = False
    while index < len(lines):
        line = lines[index]
        row = cells(line)
        divider = cells(lines[index + 1]) if index + 1 < len(lines) and row else []
        if divider and all(SEPARATOR.fullmatch(cell) for cell in divider):
            shape = [len(row), len(divider)]
            index += 2
            while index < len(lines) and (row := cells(lines[index])):
                shape.append(len(row))
                index += 1
            tables.append(shape)
            in_paragraph = False
            continue
        heading = HEADING.match(line)
        underline = SETEXT.fullmatch(line.rstrip("\r\n"))
        if heading:
            headings.append(len(heading[1]))
            in_paragraph = False
        elif in_paragraph and underline:
            headings.append(1 if underline[1][0] == "=" else 2)
            in_paragraph = False
        elif not line.strip() or DEFINITION.fullmatch(line.rstrip()):
            in_paragraph = False
        else:
            if in_paragraph and not LIST_ITEM.match(line):
                wraps.append(index + 1)
            in_paragraph = True
        index += 1
    return headings, tables, wraps


def link_key(target, directory, name, lesson_names):
    if EXTERNAL.match(target):
        return target
    location, suffix = re.fullmatch(r"([^?#]*)(.*)", target).groups()
    path = posixpath.normpath(posixpath.join(directory, location or name)).lstrip("/")
    other_index = "learn/zh/README.md" if directory == "learn" else "learn/README.md"
    if name == "README.md" and path == other_index and not suffix:
        return "language switch"
    parent, filename = posixpath.split(path)
    if parent == directory and filename in lesson_names:
        return f"lesson:{filename}{suffix}"
    return f"/{path}{suffix}"


@dataclass
class Lesson:
    headings: list
    tables: list
    blocks: list
    links: Counter
    numbers: Counter
    spans: Counter
    wraps: list


def read_lesson(path, directory, lesson_names):
    blocks, lines = split_fences(path.read_bytes().decode("utf-8"))
    headings, tables, wraps = prose_layout(lines)
    text = "".join(lines).replace("\r\n", "\n")
    spans = Counter(match[0] for match in CODE.finditer(text))
    text = CODE.sub(" ", text)
    links = Counter()

    def record(target):
        links[link_key(target.strip("<>"), directory, path.name, lesson_names)] += 1

    definitions = {match[1].casefold(): match[2] for match in DEFINITION.finditer(text)}
    text = DEFINITION.sub("", text)

    def inline_link(match):
        record(match[1])
        return "]\0"

    def reference_link(match):
        key = (match[2] or match[1]).casefold()
        if key in definitions:
            record(definitions[key])
            return match[1]
        return match[0]

    def autolink(match):
        record(match[1])
        return ""

    text = REFERENCE.sub(reference_link, LINK_END.sub(inline_link, text))
    text = AUTOLINK.sub(autolink, text)
    return Lesson(headings, tables, blocks, links, Counter(NUMBER.findall(text)), spans, wraps)


def differences(source, translation):
    for label, expected, actual in (
        ("heading level", source.headings, translation.headings),
        ("table shape", source.tables, translation.tables),
        ("fenced block", source.blocks, translation.blocks),
    ):
        for index, (original, translated) in enumerate(zip_longest(expected, actual), 1):
            if original != translated:
                yield f"{label} {index} differs"
    for label, expected, actual in (
        ("link", source.links, translation.links),
        ("number", source.numbers, translation.numbers),
        ("code span", source.spans, translation.spans),
    ):
        for token in sorted(expected.keys() | actual.keys()):
            if expected[token] != actual[token]:
                yield f"{label} {token!r}: expected {expected[token]}, found {actual[token]}"
    for line in translation.wraps:
        yield f"line {line}: keep the paragraph on one source line"


def check(learn, lesson=None):
    chinese = learn / "zh"
    originals = {path.name for path in learn.iterdir() if path.is_file()}
    translations = {path.name for path in chinese.iterdir() if path.is_file()} if chinese.is_dir() else set()
    for name in sorted({lesson} if lesson else originals | translations):
        label = f"learn/zh/{name}"
        if name not in originals:
            yield f"{label}: no English original"
        elif name not in translations:
            yield f"{label}: missing translation"
        else:
            source = read_lesson(learn / name, "learn", originals)
            translation = read_lesson(chinese / name, "learn/zh", originals)
            for error in differences(source, translation):
                yield f"{label}: {error}"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lesson", metavar="NAME", help="check one lesson pair by filename")
    args = parser.parse_args()
    learn = Path(__file__).resolve().parents[1] / "learn"
    try:
        errors = list(check(learn, args.lesson))
    except (OSError, UnicodeError) as error:
        parser.exit(2, f"{parser.prog}: {error}\n")
    for error in errors:
        print(error)
    return int(bool(errors))


if __name__ == "__main__":
    sys.exit(main())
