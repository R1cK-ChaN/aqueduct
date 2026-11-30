"""Exercise the Markdown link checker through its isolated command line."""

import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


SCRIPT = Path(__file__).resolve().parents[1] / "check_links.py"


class CheckLinksTest(unittest.TestCase):
    def setUp(self):
        build = SCRIPT.parents[1] / "target"
        build.mkdir(exist_ok=True)
        tree = tempfile.TemporaryDirectory(dir=build)
        self.addCleanup(tree.cleanup)
        self.root = Path(tree.name)
        # Keep the fixture's index and configuration local when called from a Git hook.
        self.env = {name: value for name, value in os.environ.items() if not name.startswith("GIT_")}
        self.env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
        subprocess.run(["git", "init", "--quiet"], cwd=self.root, env=self.env, check=True)
        self.script = self.root / "tools" / SCRIPT.name
        self.script.parent.mkdir()
        shutil.copyfile(SCRIPT, self.script)

    def write(self, name, content, *, tracked=True):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content, encoding="utf-8")
        if tracked:
            subprocess.run(["git", "add", "--", name], cwd=self.root, env=self.env, check=True)

    def check(self, *args, cwd=None, locale="C"):
        return subprocess.run(
            [sys.executable, "-I", "-B", self.script, *args], cwd=cwd or self.root,
            env={**self.env, "LC_ALL": locale}, capture_output=True, encoding="utf-8",
        )

    def assert_links(self, result, *locations):
        self.assertEqual(result.returncode, 1 if locations else 0, result.stdout + result.stderr)
        lines = result.stdout.splitlines()
        self.assertEqual(len(lines), len(locations), result.stdout)
        for line, location in zip(lines, locations):
            self.assertRegex(line, rf"^{re.escape(location)}: \S")

    def test_heading_slugs_and_explicit_anchors(self):
        self.write(
            "guide.md",
            "## Repeat\n## Repeat\n## Repeat\n## Read _`Flag_A`_, now!\n## 状态，编号\n"
            "<span id=\"Mixed-ID\"></span> <a name='entry'></a>\n",
        )
        anchors = ["repeat", "repeat-1", "repeat-2", "read-flag_a-now", "状态编号", "Mixed-ID", "entry"]
        self.write("index.md", "".join(f"[section](guide.md#{anchor})\n" for anchor in anchors))
        self.assert_links(self.check())

        missing = ["repeat-3", "read-flag-a-now", "状态-编号", "mixed-id", "Entry"]
        self.write("index.md", "".join(f"[section](guide.md#{anchor})\n" for anchor in missing))
        locations = [f"index.md:{n}: guide.md#{anchor}" for n, anchor in enumerate(missing, 1)]
        self.assert_links(self.check(), *locations)

    def test_paths_images_and_tracking(self):
        self.write("images/figure.svg", "<svg/>\n")
        self.write("lib.rs", "//! [Sample](unknown.md)\n")
        self.write("draft/note.md", "[unpublished](unknown.md)\n", tracked=False)
        self.write(
            "docs/index.md",
            "[![figure](../images/figure.svg)](../images/)\n[file](../lib.rs) [line](../lib.rs#L1)\n"
            "[remote](https://192.0.2.1/unknown.md#gone) [mail](mailto:?subject=guide)\n",
        )
        self.assert_links(self.check())

        self.write(
            "docs/index.md",
            "[draft](../draft/note.md)\n[untracked directory](../draft/)\n"
            "[![missing image](../images/gone.svg)](../images/)\n"
            "[![figure](../images/figure.svg)](../gone.md)\n",
        )
        self.assert_links(
            self.check(), "docs/index.md:1: ../draft/note.md", "docs/index.md:2: ../draft/",
            "docs/index.md:3: ../images/gone.svg", "docs/index.md:4: ../gone.md",
        )

    def test_reference_links_and_images_report_each_use(self):
        self.write("guide.md", "# Setup\n")
        self.write(
            "docs/index.md",
            "[full][Guide]\n[guide][]\n[GUIDE]\n![figure][guide]\n\n[guide]: ../guide.md#setup \"Chapter\"\n",
        )
        self.assert_links(self.check())
        self.write("guide.md", "# Start\n")
        self.assert_links(self.check(), *(f"docs/index.md:{n}: ../guide.md#setup" for n in range(1, 5)))

    def test_code_spans_and_fences(self):
        examples = (
            "## Start\n`[sample](missing.md)` and `` ` ![image](gone.svg) ` ``\n"
            "````md\n```\n> ````\n[example](missing.md)\n# Hidden\n````\n"
            "~~~text\n<a id='example'></a>\n[ref]: missing.md\n~~~\n"
            "[local](#start) and [ref]\n"
        )
        self.write("guide.md", examples)
        self.assert_links(self.check())
        self.write("guide.md", examples + "`example` [outside](#hidden)\n[anchor](#example)\n")
        self.assert_links(self.check(), "guide.md:14: #hidden", "guide.md:15: #example")

    def test_deleting_a_heading_reports_the_link_line(self):
        self.write("docs/guide.md", "# Guide\n\n## Setup\n")
        self.write("docs/index.md", "# Contents\n\n[Set up](guide.md#setup)\n")
        self.assert_links(self.check())
        (self.root / "docs/guide.md").write_text("# Guide\n", encoding="utf-8")
        self.assert_links(self.check(), "docs/index.md:3: guide.md#setup")

    def test_sorted_diagnostics_across_directories_locales_and_creation_orders(self):
        pages = {
            "索引.md": "[section](#章节)\n",
            "a.md": "\n[bad](b.md)\n" + "\n" * 7 + "[bad](c.md)\n",
        }
        for name in pages:
            self.write(name, pages[name])
        first = self.check()
        self.assert_links(first, "a.md:2: b.md", "a.md:10: c.md", "索引.md:1: #章节")

        for name in pages:
            (self.root / name).unlink()
        for name in reversed(pages):
            self.write(name, pages[name])
        second = self.check(cwd=SCRIPT.parent, locale="C.UTF-8")
        self.assertEqual(second.returncode, first.returncode, second.stderr)
        self.assertEqual(second.stdout, first.stdout)

    def test_usage_error(self):
        self.assertEqual(self.check("--unknown-option").returncode, 2)


if __name__ == "__main__":
    unittest.main()
