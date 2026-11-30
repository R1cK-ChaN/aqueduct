"""Check the landing pages, their quickstart commands and their file references offline."""

import re
import sys
from html.parser import HTMLParser
from os.path import normpath
from pathlib import Path
from urllib.parse import unquote, urlsplit
from xml.etree.ElementTree import Element, SubElement


VOID = set("area base br col embed hr img input link meta param source track wbr".split())
TRY_IT = re.compile(r"^## Try it[ \t]*\n(.*?)(?=^## |\Z)", re.MULTILINE | re.DOTALL)
BASH = re.compile(r"^(`{3,}|~{3,})bash[ \t]*\n(.*?)^\1[ \t]*$", re.MULTILINE | re.DOTALL)
CSS_URL = re.compile(
    r"""(@import\b\s*(?:url\(\s*)?|\burl\(\s*)("[^"]*"|'[^']*'|[^\s)'";]+)""", re.I
)
SCRIPT_URL = re.compile(r"""(?:https?:|(?<=["'`]))//[^\s"'`<>)]*""", re.I)
REPO_BLOB = "/R1cK-ChaN/aqueduct/blob/main/"


class Page(HTMLParser):
    """Keep element order and text, including text split across inline markup."""

    def __init__(self, source):
        super().__init__()
        self.root = Element("document")
        self.stack = [self.root]
        self.feed(source)
        self.close()

    def handle_starttag(self, tag, attrs):
        node = SubElement(self.stack[-1], tag, {k: v or "" for k, v in attrs})
        if tag not in VOID:
            self.stack.append(node)

    def handle_endtag(self, tag):
        for depth in range(len(self.stack) - 1, 0, -1):
            if self.stack[depth].tag == tag:
                del self.stack[depth:]
                break

    def handle_data(self, data):
        parent = self.stack[-1]
        if len(parent):
            child = parent[-1]
            child.tail = (child.tail or "") + data
        else:
            parent.text = (parent.text or "") + data


def text_content(node):
    return "".join(node.itertext()).strip()


def has_alternative(node, ids):
    role = node.get("role")
    if node.get("aria-hidden") == "true" or role in ("presentation", "none"):
        return True
    if node.get("aria-label", "").strip():
        return True
    if any(key in ids and text_content(ids[key]) for key in node.get("aria-labelledby", "").split()):
        return True
    if node.tag == "img":
        alt = node.get("alt")
        return alt is not None and (bool(alt.strip()) or (alt == "" and role != "img"))
    return bool(node.findtext("title", "").strip())


def structure_errors(page, ids):
    seen = set()
    headings = []
    for node in page.iter():
        if "id" in node.attrib:
            key = node.get("id")
            if not key or key in seen:
                yield f"empty or duplicate id {key!r}"
            seen.add(key)
        if re.fullmatch(r"h[1-6]", node.tag):
            level = int(node.tag[1])
            previous = headings[-1] if headings else 0
            if level > previous + 1:
                yield f"skipped a heading level before <{node.tag}>"
            headings.append(level)
        if node.tag in ("img", "svg") and not has_alternative(node, ids):
            yield f"<{node.tag}> needs a text alternative"
    if headings.count(1) != 1:
        yield f"expected one h1, found {headings.count(1)}"


def css_links(style):
    style = re.sub(r"/\*.*?\*/", "", style, flags=re.DOTALL)
    for prefix, value in CSS_URL.findall(style):
        kind = "style" if prefix.startswith("@") else "asset"
        yield kind, value.strip("\"'")


def script_links(script):
    for match in SCRIPT_URL.finditer(script):
        yield "asset", match[0]


def srcset_links(value):
    # A candidate URL can contain commas. Its descriptor ends at the next comma.
    value = value.lstrip(" \t\n\r\f,")
    while value:
        fields = value.split(maxsplit=1)
        url = fields[0]
        yield "asset", url.rstrip(",")
        rest = fields[1] if len(fields) > 1 else ""
        if not url.endswith(","):
            rest = rest.partition(",")[2]
        value = rest.lstrip(" \t\n\r\f,")


def page_links(page):
    for node in page.iter():
        for attr in ("href", "xlink:href", "src", "poster"):
            if attr not in node.attrib:
                continue
            kind = "asset"
            if node.tag == "a" and attr in ("href", "xlink:href"):
                kind = "anchor"
            elif node.tag == "link" and "stylesheet" in node.get("rel", "").lower().split():
                kind = "style"
            elif node.tag == "script":
                kind = "script"
            yield kind, node.get(attr)
        if node.tag == "object" and "data" in node.attrib:
            yield "asset", node.get("data")
        for attr in ("srcset", "imagesrcset"):
            yield from srcset_links(node.get(attr, ""))
        yield from css_links(node.get("style", ""))
        if node.tag == "style":
            yield from css_links(text_content(node))
        if node.tag == "script":
            yield from script_links(text_content(node))


def contained_path(directory, value, boundary):
    if value.startswith("/") or "\x00" in value:
        return None
    target = Path(normpath(directory / value))
    if target.is_relative_to(boundary):
        target = target.resolve()
        if target.is_relative_to(boundary):
            return target
    return None


def check_links(root, pages, ids):
    site = root / "site"
    pending = [(path, page_links(page)) for path, page in pages.items()]
    scanned = set()
    while pending:
        source, links = pending.pop()
        name = source.relative_to(root)
        for kind, link in links:
            try:
                url = urlsplit(link.strip())
            except ValueError:
                yield f"{name}: invalid URL {link!r}"
                continue
            path = unquote(url.path)
            if url.netloc or url.scheme:
                if kind != "anchor":
                    if url.scheme != "data":
                        yield f"{name}: external resource {link!r}"
                elif url.hostname == "github.com" and "/blob/main/" in path:
                    if path.startswith(REPO_BLOB):
                        target = contained_path(root, path.removeprefix(REPO_BLOB), root)
                        if target and target.is_file():
                            continue
                    yield f"{name}: unknown repository file {link!r}"
                continue

            target = contained_path(source.parent, path, site) if path else source
            if target is None:
                yield f"{name}: reference outside the site {link!r}"
                continue
            if kind == "anchor" and path.endswith("/") and target == site / "viewer":
                continue
            if target.is_dir():
                target = (target / "index.html").resolve()
            if not target.is_relative_to(site) or not target.is_file():
                yield f"{name}: missing site file {link!r}"
                continue
            if kind == "anchor" and target in ids and url.fragment:
                if unquote(url.fragment) not in ids[target]:
                    yield f"{name}: unknown page fragment {link!r}"
            if kind in ("style", "script") and (kind, target) not in scanned:
                scanned.add((kind, target))
                content = target.read_text(encoding="utf-8")
                nested = css_links(content) if kind == "style" else script_links(content)
                pending.append((target, nested))


def check_site(root):
    root = Path(root).resolve()
    section = TRY_IT.search((root / "README.md").read_text(encoding="utf-8"))
    expected = [" ".join(body.split()) for _, body in BASH.findall(section[1] if section else "")]
    errors = []
    if len(expected) != 3:
        errors.append("README.md: expected three fenced bash commands under Try it")

    pages = {}
    ids = {}
    sections = []
    for name in ("site/index.html", "site/zh/index.html"):
        path = root / name
        if not path.is_file():
            errors.append(f"{name}: missing landing page")
            continue
        page = Page(path.read_text(encoding="utf-8")).root
        pages[path] = page
        ids[path] = {node.get("id"): node for node in page.iter() if "id" in node.attrib}
        errors.extend(f"{name}: {message}" for message in structure_errors(page, ids[path]))

        order = [node.get("id") for node in page.iter("section")]
        if not order or not all(order):
            errors.append(f"{name}: expected sections with ids")
        sections.append(order)

        quickstart = ids[path].get("try-it", page)
        commands = [" ".join(text_content(node).split()) for node in quickstart.iter("pre")]
        if commands != expected:
            errors.append(f"{name}: quickstart commands differ from README.md")

    if len(sections) == 2 and sections[0] != sections[1]:
        errors.append("site/zh/index.html: section ids differ from site/index.html in name or order")
    errors.extend(check_links(root, pages, ids))
    return errors


if __name__ == "__main__":
    errors = check_site(Path(__file__).resolve().parents[1])
    for error in errors:
        print(error, file=sys.stderr)
    sys.exit(1 if errors else 0)
