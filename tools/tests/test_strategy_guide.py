"""Compare the strategy guide with public rustdoc and real backtest summaries.

Pass a guide path to check a draft or demonstrate a missing entry.
"""

import json
import re
import subprocess
import sys
import tempfile
from html.parser import HTMLParser
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
ENUMS = ("Event", "MarketEventKind", "OrderEventKind", "RejectReason", "CancelReason", "OrderState")


class PublicMembers(HTMLParser):
    """Rustdoc marks inherent methods and variants separately from trait implementations."""

    def __init__(self, kind):
        super().__init__()
        self.kind = kind
        self.names = set()

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if tag == "section" and attrs.get("class") == self.kind:
            prefix = self.kind + "."
            member = attrs["id"]
            if not member.startswith(prefix):
                raise ValueError(f"unexpected rustdoc {self.kind} anchor: {member}")
            self.names.add(member.removeprefix(prefix))


def interface_errors(guide, directory):
    target = directory / "public-docs"
    subprocess.run([
        "cargo", "doc", "--quiet", "--locked", "--no-deps", "-p", "hl-types",
        "-p", "hl-strategy", "--target-dir", target,
    ], cwd=ROOT, check=True)
    errors = []
    for name in (*ENUMS, "Actions", "Context"):
        if name in ENUMS:
            page, kind = f"hl_types/enum.{name}.html", "variant"
        else:
            page, kind = f"hl_strategy/struct.{name}.html", "method"
        public = PublicMembers(kind)
        public.feed((target / "doc" / page).read_text())
        if not public.names:
            raise ValueError(f"no public {kind} entries found on rustdoc page {page}")
        # Match first-column labels only in this type's reference table.
        table = re.search(rf"^\| `{name}`[^\n]*\n((?:\|[^\n]*(?:\n|$))+)", guide, re.M)
        labels = set(re.findall(r"^\| `(\w+)`", table[1], re.M)) if table else set()
        errors.extend(f"missing {name}::{member}" for member in sorted(public.names - labels))
        errors.extend(f"unknown {name}::{member}" for member in sorted(labels - public.names))
    return errors


def module_errors(guide):
    section = guide.partition("## Build and run a strategy module\n")[2].split("\n## ", 1)[0]
    sdk = (ROOT / "crates/hl-wasm-guest/src/lib.rs").read_text()
    exports = re.findall(r'extern "C" fn (aq_\w+)\(', sdk)
    if not exports:
        raise ValueError("SDK macro has no ABI exports")
    required = ["hl_wasm_guest::export_strategy!", "wasm32-unknown-unknown",
                "--strategy-module", "--session-out", "strategy failure", *exports]
    return [f"missing module interface {entry}" for entry in required if entry not in section]


def template_module():
    # The Cargo artifact message contains the actual path even with CARGO_TARGET_DIR.
    messages = subprocess.check_output([
        "cargo", "build", "--locked", "--release", "--target", "wasm32-unknown-unknown",
        "-p", "hl-wasm-guest", "--example", "touch_quote", "--message-format=json",
    ], cwd=ROOT, text=True)
    for message in map(json.loads, messages.splitlines()):
        if message.get("reason") == "compiler-artifact" and message["target"]["name"] == "touch_quote":
            return next(path for path in message["filenames"] if path.endswith(".wasm"))
    raise ValueError("Cargo produced no touch_quote module")


def summary_paths(value, path=""):
    # Parameter names belong to the strategy factory. The guide owns its container.
    if isinstance(value, dict) and value and path != "strategy":
        for key, child in value.items():
            yield from summary_paths(child, f"{path}.{key}" if path else key)
    elif isinstance(value, list) and any(isinstance(item, dict) for item in value):
        for item in value:
            yield from summary_paths(item, path)
    else:
        yield path


def summary_errors(guide, directory):
    recording = directory / "fixture.hlrec.zst"
    fixture = ROOT / "crates/hl-codec/tests/fixtures/hl_ws_pons_20261124.hlrec"
    subprocess.run(["zstd", "-q", fixture, "-o", recording], check=True)
    rules = directory / "rules.json"
    rules.write_text(json.dumps({"instruments": [{
        "network": "mainnet", "coin": "PONS",
        "versions": [{"effective_from": "0", "sz_decimals": 0, "asset_id": "0"}],
    }]}))
    common = [
        "--coin", "PONS", "--order-latency-ms", "400", "--report-latency-ms", "250",
        "--maker-fee-bps", "1.5", recording,
    ]
    cases = [
        ["-p", "hl-backtest", "--", "run", "--half-spread", "0.00002", "--qty", "500",
         "--fill-model", "l2_queue", "--rules-file", rules],
        ["-p", "hl-backtest", "--", "run", "--strategy-module", template_module(),
         "--param.qty_base", "500.00", "--rules-file", rules],
        ["-p", "hl-live", "--example", "pulse-run", "--", "run", "--strategy", "pulse",
         "--param.timer_id", "7"],
    ]
    paths = set()
    for args in cases:
        stdout = subprocess.check_output(
            ["cargo", "run", "--quiet", "--locked", *args, *common], cwd=ROOT, text=True,
        )
        paths.update(summary_paths(json.loads(stdout)))

    section = guide.split("## Read the backtest summary\n", 1)
    if len(section) != 2:
        return ["missing backtest summary reference"]
    tables = section[1].split("\n## ", 1)[0]
    fields = re.findall(r"^\| ([^|\n]+) \|", tables, re.M)
    labels = {key for field in fields for key in re.findall(r"`([\w.]+)`", field)}
    return [f"missing summary key {path}" for path in sorted(paths - labels)]


def check(guide):
    with tempfile.TemporaryDirectory() as temporary:
        directory = Path(temporary)
        errors = interface_errors(guide, directory) + module_errors(guide) + summary_errors(guide, directory)
    for error in errors:
        print(error, file=sys.stderr)
    return int(bool(errors))


if __name__ == "__main__":
    path = Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / "docs/strategy-guide.md"
    sys.exit(check(path.read_text()))
