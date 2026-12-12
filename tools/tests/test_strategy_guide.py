"""Compare the guide with rustdoc, the SDK, the runtime and the shipped backtester.

Pass a guide path to check a draft or demonstrate a missing entry.
"""

import json
import math
import re
import subprocess
import sys
import tempfile
import tomllib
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


def section(guide, title):
    heading = f"## {title}\n"
    return guide.partition(heading)[2].split("\n## ", 1)[0]


def module_errors(guide):
    sdk = (ROOT / "crates/hl-wasm-guest/src/lib.rs").read_text()
    exports = re.findall(r'extern "C" fn (aq_\w+)\(', sdk)
    macro = re.search(r"macro_rules! (\w+)", sdk)
    if not exports or not macro:
        raise ValueError("missing SDK macro or ABI exports")
    build = section(guide, "Build the module")
    required = [f"hl_wasm_guest::{macro[1]}!", "wasm32-unknown-unknown", "`memory`", *exports]
    errors = [f"missing module interface {entry}" for entry in required if entry not in build]

    # Check each allowance on its own row: the same number can serve two limits.
    runtime = (ROOT / "crates/hl-wasm-host/src/runtime.rs").read_text()
    wire = (ROOT / "crates/hl-wasm-wire/src/lib.rs").read_text()
    allowance = (ROOT / "crates/hl-wasm-host/src/allowance.rs").read_text()

    def constant(source, key):
        value = re.search(rf"const {key}: \w+ = ([0-9_* ]+);", source)
        if not value:
            raise ValueError(f"cannot read {key} from the runtime")
        return math.prod(int(factor) for factor in value[1].split("*"))

    stack_bytes = int(re.search(r"max_wasm_stack\(([0-9_]+)\)", runtime)[1])
    limits = {
        "Module file": [f"{constant(runtime, 'MODULE_BYTES') // 2**20} MiB"],
        "Linear memory": [f"{constant(runtime, 'MEMORY_BYTES') // 2**20} MiB"],
        "Table elements": [f"{constant(runtime, 'TABLE_ELEMENTS'):,}"],
        "Wasm stack": [f"{stack_bytes:,} bytes"],
        "Input or output frame": [f"{constant(wire, 'MAX_FRAME'):,} bytes"],
        "Orders and timers returned together": [f"{constant(wire, 'MAX_REQUESTS'):,}"],
        "Fuel per fresh instance": [f"{constant(runtime, 'BUILD_FUEL'):,}"],
        "Fuel per event": [f"{constant(runtime, 'EVENT_FUEL'):,}"],
        "Order-report and timer callbacks": [
            f"{constant(allowance, 'CAPACITY'):,}", f"{constant(allowance, 'CREDITS_PER_SECOND'):,}",
        ],
    }
    for label, expected in limits.items():
        row = re.search(rf"^\| {label} \| (.+?) \|$", build, re.M)
        if not row or not all(re.search(rf"(?<!\d)(?<!\d,){re.escape(value)}(?!\d|,\d)", row[1])
                              for value in expected):
            errors.append(f"missing or incorrect limit for {label}: {expected}")

    with (ROOT / "templates/strategy/paper.toml").open("rb") as config:
        settings = tomllib.load(config)
    paper = section(guide, "Run on paper")
    for key, value in settings.items():
        labels = [f"[{key}]", *value] if isinstance(value, dict) else [key]
        errors.extend(f"missing paper setting {name}" for name in labels if f"`{name}`" not in paper)
    return errors


def artifact(command, target, suffix):
    # Cargo supplies absolute artifact paths even with a custom CARGO_TARGET_DIR.
    messages = subprocess.check_output(
        ["cargo", "build", "--quiet", "--locked", "--message-format=json", *command],
        cwd=ROOT, text=True,
    )
    for message in map(json.loads, messages.splitlines()):
        if message.get("reason") == "compiler-artifact" and message["target"]["name"] == target:
            return next(path for path in message["filenames"] if path.endswith(suffix))
    raise ValueError(f"Cargo produced no {target} artifact")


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
    backtest = artifact(["-p", "hl-backtest", "--bin", "hl-backtest"], "hl-backtest", "/hl-backtest")
    module = artifact(
        ["--release", "--target", "wasm32-unknown-unknown", "-p", "hl-wasm-guest",
         "--example", "touch_quote"], "touch_quote", ".wasm",
    )

    def run(*args):
        return subprocess.run([backtest, "run", *args], capture_output=True, text=True)

    usage = run()
    # Read the help printed by the shipped parser, including aliases and --param.KEY.
    flags = set(re.findall(r"--[a-z][a-z-]*(?:\.KEY)?", usage.stderr))
    guide_flags = set(re.findall(r"--[a-z][a-z-]*(?:\.KEY)?", guide))
    if not flags:
        raise ValueError(f"no options in backtest usage: {usage.stderr}")
    errors = [f"missing backtest option {flag}" for flag in sorted(flags - guide_flags)]

    paths = set()
    starts = []
    cases = [
        ["--half-spread", "0.00002", "--qty", "500", "--fill-model", "l2_queue"],
        ["--strategy-module", module, "--param.qty_base", "500.00"],
    ]
    for index, flags in enumerate(cases):
        session = directory / f"session-{index}.jsonl"
        result = run(*flags, "--rules-file", rules, "--session-out", session, *common)
        result.check_returncode()
        paths.update(summary_paths(json.loads(result.stdout)))
        with session.open() as rows:
            starts.append(json.loads(next(rows)))
    identity = (starts[1].keys() - starts[0].keys()) | {"commit", "dirty"}
    if starts[1]["schema_version"] != 5 or "module_sha256" not in identity:
        raise ValueError("missing v5 module identity in start row")
    session_guide = section(guide, "Read and check the session")
    errors.extend(f"missing v5 identity field {key}" for key in sorted(identity)
                  if f"`{key}`" not in session_guide)

    # Match actual exit codes to the named failures in the author's troubleshooting table.
    (directory / "invalid.wasm").write_bytes(b"not a module")
    statuses = [
        (result, "Backtest completed"),
        (run("--check-session", directory / "absent.jsonl"), "File IO"),
        (usage, "Command syntax"),
        (run("--strategy-module", directory / "invalid.wasm", *common), "`strategy failure`"),
    ]
    failures = section(guide, "Diagnose a failure")
    for process, meaning in statuses:
        if f"| {process.returncode} | {meaning}" not in failures:
            errors.append(f"missing documented exit {process.returncode} for {meaning}")
    if "strategy failure" not in statuses[-1][0].stderr:
        errors.append("missing strategy failure diagnostic for invalid module")

    tables = section(guide, "Read the backtest summary")
    fields = re.findall(r"^\| ([^|\n]+) \|", tables, re.M)
    labels = {key for field in fields for key in re.findall(r"`([\w.]+)`", field)}
    errors.extend(f"missing summary key {path}" for path in sorted(paths - labels))
    return errors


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
