"""Exercise the landing-page checks against a small, independent site."""

import runpy
import tempfile
import unittest
from pathlib import Path


check_site = runpy.run_path(str(Path(__file__).resolve().parents[1] / "check_site.py"))["check_site"]
REPOSITORY = "https://github.com/R1cK-ChaN/aqueduct"
README = """# Aqueduct

## Try it

```bash
sample pack
```

```bash
sample replay \\
  --coin SYNTH
```

```bash
sample verify
```
"""


def page(language, prefix, translation, outer_sections=("about", "documentation")):
    return f"""<!doctype html>
<html lang="{language}">
<head>
  <meta charset="utf-8">
  <title>Aqueduct</title>
  <link rel="stylesheet" href="{prefix}assets/site.css">
</head>
<body>
  <nav><a href="{translation}">Translation</a> <a href="#try-it">Commands</a></nav>
  <main>
    <section id="{outer_sections[0]}">
      <h1>Aqueduct</h1>
      <img src="{prefix}assets/mark.svg" srcset="{prefix}assets/mark.svg 1x, {prefix}assets/mark.svg?large 2x" alt="Aqueduct">
      <svg role="img"><title>Three arches</title></svg>
    </section>
    <section id="try-it">
      <h2>Try it</h2>
      <pre><code>sample  pack</code></pre>
      <pre><code>sample replay \\
        --coin SYNTH</code></pre>
      <pre><code>sample verify</code></pre>
    </section>
    <section id="{outer_sections[1]}">
      <h2>Documentation</h2>
      <a href="{REPOSITORY}/blob/main/docs/usage.md#example">Usage</a>
      <a href="{prefix}viewer/">Viewer</a>
    </section>
  </main>
</body>
</html>
"""


class SiteChecksTest(unittest.TestCase):
    def setUp(self):
        tree = tempfile.TemporaryDirectory()
        self.addCleanup(tree.cleanup)
        self.root = Path(tree.name)
        self.english = self.root / "site/index.html"
        self.chinese = self.root / "site/zh/index.html"
        self.css = self.root / "site/assets/site.css"
        usage = self.root / "docs/usage.md"
        for path in (self.chinese, self.css, usage):
            path.parent.mkdir(parents=True)
        (self.root / "README.md").write_text(README, encoding="utf-8")
        usage.write_text("# Usage\n\n## Example\n", encoding="utf-8")
        self.css.write_text("body { color: inherit }", encoding="utf-8")
        self.css.with_name("mark.svg").write_text(
            '<svg xmlns="http://www.w3.org/2000/svg"><title>Aqueduct</title></svg>',
            encoding="utf-8",
        )
        self.english.write_text(page("en", "", "zh/index.html"), encoding="utf-8")
        self.chinese.write_text(page("zh-CN", "../", "../index.html"), encoding="utf-8")

    def assert_edit_rejected(self, path, original, replacement):
        source = path.read_text(encoding="utf-8")
        self.assertIn(original, source)
        path.write_text(source.replace(original, replacement, 1), encoding="utf-8")
        try:
            self.assertTrue(check_site(self.root), f"accepted {replacement!r} in {path.name}")
        finally:
            path.write_text(source, encoding="utf-8")

    def test_passing_tree_with_normalized_commands_and_viewer_links(self):
        self.assertEqual(check_site(self.root), [])

    def test_command_drift_in_either_language(self):
        for path in (self.english, self.chinese):
            with self.subTest(page=path.relative_to(self.root)):
                self.assert_edit_rejected(path, "sample verify", "sample inspect")

    def test_readme_is_the_command_source(self):
        readme = self.root / "README.md"
        readme.write_text(README.replace("## Try it", "## Quickstart"), encoding="utf-8")
        self.assertEqual(check_site(self.root), [])
        self.assert_edit_rejected(readme, "sample pack", "sample prepare")

    def test_missing_command(self):
        self.assert_edit_rejected(self.english, "<pre><code>sample verify</code></pre>", "")

    def test_section_ids_in_different_order(self):
        swapped = page("zh-CN", "../", "../index.html", outer_sections=("documentation", "about"))
        self.chinese.write_text(swapped, encoding="utf-8")
        self.assertTrue(check_site(self.root))

    def test_relative_link_must_resolve_inside_site(self):
        for target in ("missing.html", "../README.md", "assets/mark.svg/", "viewer/missing.html"):
            with self.subTest(target=target):
                self.assert_edit_rejected(self.english, 'href="zh/index.html"', f'href="{target}"')

    def test_missing_local_asset(self):
        self.assert_edit_rejected(self.chinese, "../assets/mark.svg", "../assets/missing.svg")

    def test_missing_github_document(self):
        self.assert_edit_rejected(self.chinese, "/docs/usage.md#example", "/docs/missing.md")

    def test_external_html_resources(self):
        for element in (
            f'<img alt="Aqueduct" src="{REPOSITORY}">',
            f'<img alt="Aqueduct" srcset="assets/mark.svg 1x, {REPOSITORY} 2x">',
            f'<link rel="preload" as="image" imagesrcset="assets/mark.svg 1x, {REPOSITORY} 2x">',
            f'<object data="{REPOSITORY}">Aqueduct</object>',
            f'<link rel="stylesheet" href="{REPOSITORY}">',
            f'<script src="{REPOSITORY.replace("https:", "http:")}"></script>',
            f'<script>fetch("{REPOSITORY}")</script>',
            f'<style>main {{ background: url({REPOSITORY}) }}</style>',
            f'<p style="background: url({REPOSITORY})">Aqueduct</p>',
        ):
            with self.subTest(element=element):
                self.assert_edit_rejected(self.english, "</body>", element + "</body>")

    def test_external_css_resources(self):
        for rule in (f'@import "{REPOSITORY}";', f'body {{ background: url("{REPOSITORY}") }}'):
            with self.subTest(rule=rule):
                self.assert_edit_rejected(self.css, "body { color: inherit }", rule)

    def test_imported_stylesheet_resolves_its_own_urls(self):
        nested = self.css.parent / "layout" / "print.css"
        nested.parent.mkdir()
        nested.write_text('body { background: url("../mark.svg") }', encoding="utf-8")
        self.css.write_text('@import url("layout/print.css");', encoding="utf-8")
        self.assertEqual(check_site(self.root), [])
        self.assert_edit_rejected(nested, "../mark.svg", REPOSITORY)

    def test_external_url_in_local_script(self):
        script = self.css.with_name("site.js")
        script.write_text(f'fetch("{REPOSITORY}")', encoding="utf-8")
        self.assert_edit_rejected(self.english, "</body>", '<script src="assets/site.js"></script></body>')

    def test_exactly_one_h1(self):
        for replacement in ("", "<h1>Aqueduct</h1><h1>Commands</h1>"):
            with self.subTest(replacement=replacement):
                self.assert_edit_rejected(self.english, "<h1>Aqueduct</h1>", replacement)

    def test_skipped_heading_level(self):
        self.assert_edit_rejected(self.chinese, "<h2>Try it</h2>", "<h3>Try it</h3>")

    def test_duplicate_id_outside_section(self):
        self.assert_edit_rejected(self.english, "<main>", '<main id="about">')

    def test_image_without_text_alternative(self):
        self.assert_edit_rejected(self.english, ' alt="Aqueduct"', "")

    def test_inline_svg_without_text_alternative(self):
        self.assert_edit_rejected(self.chinese, "<title>Three arches</title>", "")


if __name__ == "__main__":
    unittest.main()
