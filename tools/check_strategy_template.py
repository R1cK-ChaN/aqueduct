"""Copy the author project, replay a fixture and verify the module identity."""

import hashlib
import json
import shutil
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "crates/hl-codec/tests/fixtures/hl_ws_pons_20261124.hlrec"


def backtest(engine, module, recording, session, timer_id):
    stdout = subprocess.check_output([
        engine, "run", "--strategy-module", module, "--param.qty_base", "500.00",
        "--coin", "PONS", "--order-latency-ms", "400", "--report-latency-ms", "250",
        "--maker-fee-bps", "1.5", "--session-out", session, recording,
    ])
    rows = [json.loads(line) for line in session.read_text().splitlines()]
    start = rows[0]
    digest = hashlib.sha256(module.read_bytes()).hexdigest()
    if (start["kind"], start["schema_version"], start["module_sha256"]) != ("start", 5, digest):
        raise ValueError("expected a v5 session identifying the built module")
    for output in (start, json.loads(stdout)):
        if output["strategy_name"] != "touch_quote" or output["strategy"] != {
            "qty_base": "500", "position_limit_base": "500",
        }:
            raise ValueError("unexpected strategy name or canonical parameters")
    timers = [
        (row["kind"], row["timer_id"])
        for row in rows if row["kind"] in ("timer_set", "timer_fired")
    ]
    if timers != [("timer_set", timer_id), ("timer_fired", timer_id)]:
        raise ValueError(f"unexpected timer registration or firing: {timers}")
    return len(rows)


def check_template(directory):
    (directory / "aqueduct").symlink_to(ROOT, target_is_directory=True)
    project = directory / "strategy"
    shutil.copytree(ROOT / "templates/strategy", project)
    target = project / "target"
    subprocess.run(["cargo", "test", "--locked", "--target-dir", target], cwd=project, check=True)
    build = [
        "cargo", "build", "--locked", "--release", "--target", "wasm32-unknown-unknown",
        "--target-dir", target,
    ]
    subprocess.run(build, cwd=project, check=True)
    module = target / "wasm32-unknown-unknown/release/touch_quote.wasm"

    subprocess.run(["cargo", "build", "--locked", "-p", "hl-backtest", "-p", "hl-live"],
                   cwd=ROOT, check=True)
    metadata = subprocess.check_output(
        ["cargo", "metadata", "--no-deps", "--format-version", "1"], cwd=ROOT,
    )
    binaries = Path(json.loads(metadata)["target_directory"]) / "debug"
    engine = binaries / "hl-backtest"
    recording = directory / "sample.hlrec.zst"
    subprocess.run(["zstd", "-q", FIXTURE, "-o", recording], check=True)
    session = directory / "session.jsonl"
    rows = backtest(engine, module, recording, session, "1")
    check = [engine, "run", "--check-session", session, "--strategy-module", module]
    expected = f"session matches ({rows} rows)\n"
    if (message := subprocess.check_output(check, text=True)) != expected:
        raise ValueError(f"unexpected replay result: {message!r}")
    print(message.rstrip())

    config = [binaries / "hl-live", "check", "--config", project / "paper.toml"]
    subprocess.run(config, cwd=directory, check=True)
    (project / "btc-rules.json").unlink()
    missing = subprocess.run(config, cwd=directory, capture_output=True, text=True)
    if missing.returncode != 1 or "btc-rules.json" not in missing.stderr:
        raise ValueError(f"expected a missing rules file error, got {missing}")

    source = project / "src/lib.rs"
    before = "actions.set_timer(ctx.now(), START_QUOTING);"
    after = "actions.set_timer(ctx.now(), TimerId(2));"
    code = source.read_text()
    if code.count(before) != 1:
        raise ValueError("expected one start timer in the callback")
    source.write_text(code.replace(before, after))
    subprocess.run(build, cwd=project, check=True)
    backtest(engine, module, recording, directory / "changed.jsonl", "2")
    mismatch = subprocess.run(check, capture_output=True, text=True)
    if mismatch.returncode != 1 or "start.module_sha256 mismatch" not in mismatch.stderr:
        raise ValueError(f"expected a module digest mismatch, got {mismatch}")
    print("changed callback: exit 1 at start.module_sha256")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="aqueduct-template-") as temporary:
        check_template(Path(temporary))
