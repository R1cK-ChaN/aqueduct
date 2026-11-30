"""Exercise translation checks through the isolated command line."""

import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


SCRIPT = Path(__file__).resolve().parents[1] / "check_learn_zh.py"
ENGLISH = """# A quote

[中文](zh/README.md)

## Orders

### One side

Pay 4.50 on each of two fills, then −0.02.
Use `qty` twice: `qty`. See [one](./order.md) and [two](order.md).

| Event | Amount |
| --- | ---: |
| A\\|B | 4.50 |
| `side` | 6 |

[Rule](../docs/rule.md#price) and [guide](../docs/guide.md?view=short#fees).

````bash
sample --coin SYNTH
```
````

~~~text
sample output
~~~
"""
CHINESE = """# 报价

[English](../README.md)

## 订单

### 单边

两笔成交各付 4.50，再计入 −0.02。两处都用 `qty`，即 `qty`。[乙](order.md)和[甲](./order.md)。

| 事件 | 金额 |
| --- | ---: |
| 甲\\|乙 | 4.50 |
| `side` | 6 |

[规则](../../docs/rule.md#price)和[指南](../../docs/./guide.md?view=short#fees)。

````bash
sample --coin SYNTH
```
````

~~~text
sample output
~~~
"""


class LearnTranslationTest(unittest.TestCase):
    def setUp(self):
        build = SCRIPT.parents[1] / "target"
        build.mkdir(exist_ok=True)
        tree = tempfile.TemporaryDirectory(dir=build)
        self.addCleanup(tree.cleanup)
        root = Path(tree.name)
        self.script = root / "tools" / SCRIPT.name
        self.script.parent.mkdir()
        shutil.copyfile(SCRIPT, self.script)
        self.learn = root / "learn"
        self.chinese = self.learn / "zh" / "README.md"
        self.chinese.parent.mkdir(parents=True)
        for directory, text in ((self.learn, ENGLISH), (self.chinese.parent, CHINESE)):
            (directory / "README.md").write_text(text, encoding="utf-8")
            (directory / "order.md").write_text("# SYNTH\n", encoding="utf-8")

    def check(self, *args):
        return subprocess.run(
            [sys.executable, "-I", "-B", self.script, *args],
            capture_output=True, encoding="utf-8",
        )

    def assert_drift(self, before, after, reason):
        self.assertIn(before, CHINESE)
        self.chinese.write_bytes(CHINESE.replace(before, after, 1).encode("utf-8"))
        result = self.check()
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn(reason, result.stdout)
        self.assertTrue(all(line.startswith("learn/zh/README.md:") for line in result.stdout.splitlines()))

    def test_matching_pair(self):
        result = self.check()
        self.assertEqual((result.returncode, result.stdout), (0, ""), result.stderr)

    def test_missing_and_extra_filenames(self):
        self.chinese.with_name("order.md").rename(self.chinese.with_name("extra.md"))
        result = self.check()
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertEqual(len(result.stdout.splitlines()), 2)
        self.assertIn("extra.md", result.stdout)
        self.assertIn("order.md", result.stdout)

    def test_heading_count_and_level_order(self):
        self.assert_drift("## 订单\n", "", "heading")
        self.assert_drift("## 订单\n\n### 单边", "### 订单\n\n## 单边", "heading")

    def test_underlined_and_prefixed_headings(self):
        source = self.learn / "README.md"
        source.write_text(ENGLISH.replace("## Orders", "Orders\n------"), encoding="utf-8")
        result = self.check()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assert_drift("## 订单", "订单\n====", "heading")

    def test_table_count_rows_and_columns(self):
        self.assert_drift("| --- | ---: |", "", "table")
        self.assert_drift("| 甲\\|乙 | 4.50 |", "", "table")
        self.assert_drift("| 甲\\|乙 |", "| 甲 | 乙 |", "table")

    def test_every_fence_is_compared_byte_for_byte(self):
        for before, after in (
            ("sample --coin SYNTH", "sample --coin OTHER"),
            ("sample output", "sample  output"),
            ("~~~text", "~~~json"),
            ("```\n````", "```\r\n````"),
        ):
            with self.subTest(before=before):
                self.assert_drift(before, after, "fenced block")

    def test_fence_order_and_count(self):
        blocks = CHINESE[CHINESE.index("````bash"):].rstrip("\n").split("\n\n")
        self.assert_drift("\n\n".join(blocks), "\n\n".join(reversed(blocks)), "fenced block")
        self.assert_drift(blocks[1] + "\n", "", "fenced block")

    def test_link_and_number_inside_a_fence_only_affect_the_block(self):
        self.chinese.write_text(CHINESE.replace("sample output", "[example](order.md) 12"), encoding="utf-8")
        result = self.check()
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertEqual(len(result.stdout.splitlines()), 1)
        self.assertIn("fenced block", result.stdout)

    def test_link_counts_language_depth_and_fragments(self):
        for before, after in (
            ("[甲](./order.md)", "甲"),
            ("(./order.md)", "(../order.md)"),
            ("../../docs/rule", "../docs/rule"),
            ("#price", "#size"),
            ("view=short", "view=full"),
            ("(../README.md)", "(README.md)"),
        ):
            with self.subTest(after=after):
                self.assert_drift(before, after, "link")

    def test_signed_numbers_precision_and_multiplicity(self):
        self.assert_drift("−0.02", "0.02", "number")
        self.assert_drift("4.50 |", "4.5 |", "number")
        self.assert_drift("4.50 |", " |", "number")

    def test_code_span_content_and_multiplicity(self):
        self.assert_drift("`qty`", "`size`", "code span")
        self.assert_drift("`qty`", "qty", "code span")
        self.assert_drift("`side`", "`size`", "code span")

    def test_wrapped_chinese_paragraph(self):
        self.assert_drift("再计入", "\n再计入", "one source line")

    def test_usage_error(self):
        self.assertEqual(self.check("--unknown-option").returncode, 2)

    def test_only_the_requested_pair_is_checked(self):
        self.chinese.unlink()
        result = self.check("--lesson", "order.md")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(self.check("--lesson", "README.md").returncode, 1)


class RepositoryTranslationTest(unittest.TestCase):
    def test_repository_lessons(self):
        result = subprocess.run(
            [sys.executable, "-I", "-B", SCRIPT], cwd=SCRIPT.parent,
            capture_output=True, encoding="utf-8",
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)


if __name__ == "__main__":
    unittest.main()
