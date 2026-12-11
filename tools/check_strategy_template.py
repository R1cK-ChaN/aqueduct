"""Exercise RFC 0012 D6 through a copy of the outside strategy project."""

import json
import shutil
import subprocess
import tempfile
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "crates/hl-codec/tests/fixtures/hl_ws_pons_20261124.hlrec"


def backtest(binary, recording, session, timer_id):
    result = subprocess.run(
        [
            binary, "run", "--strategy", "touch_quote", "--param.qty_base", "500.00",
            "--coin", "PONS", "--order-latency-ms", "400", "--report-latency-ms", "250",
            "--maker-fee-bps", "1.5", "--session-out", session, recording,
        ],
        check=True, stdout=subprocess.PIPE, text=True,
    )
    rows = [json.loads(line) for line in session.read_text().splitlines()]
    start = rows[0]
    if start["kind"] != "start" or start["schema_version"] != 4:
        raise ValueError("expected an external v4 session")
    for output in (start, json.loads(result.stdout)):
        if output["strategy_name"] != "touch_quote" or output["strategy"] != {
            "qty_base": "500", "position_limit_base": "500",
        }:
            raise ValueError("unexpected strategy name or canonical parameters")
    timers = [
        (row["kind"], row["timer_id"])
        for row in rows if row["kind"] in ("timer_set", "timer_fired")
    ]
    if timers != [("timer_set", timer_id), ("timer_fired", timer_id)]:
        raise ValueError(f"expected registration and firing for timer {timer_id}, got {timers}")
    print(f"touch_quote: qty_base=500, position_limit_base=500, timer {timer_id} set and fired")
    return sum(row["kind"] != "diagnostic" for row in rows)


def check_session(binary, session, row_count):
    message = subprocess.check_output([binary, "run", "--check-session", session], text=True)
    if message != f"session matches ({row_count} rows)\n":
        raise ValueError(f"unexpected session check output: {message!r}")
    print(message.rstrip())


def check_template(directory):
    # Cargo resolves the copied project's sibling path dependencies to this checkout.
    (directory / "aqueduct").symlink_to(ROOT, target_is_directory=True)
    project = directory / "strategy"
    shutil.copytree(ROOT / "templates/strategy", project)
    target = project / "target"
    build = ["cargo", "build", "--release", "--locked", "--target-dir", target]
    subprocess.run(build, cwd=project, check=True)
    subprocess.run(
        ["cargo", "test", "--workspace", "--release", "--locked", "--target-dir", target],
        cwd=project, check=True,
    )
    binary = target / "release/quote-run"
    original = directory / "original-quote-run"
    shutil.copy2(binary, original)
    recording = directory / "sample.hlrec.zst"
    subprocess.run(["zstd", "-q", FIXTURE, "-o", recording], check=True)

    session = directory / "session.jsonl"
    row_count = backtest(original, recording, session, "1")
    check_session(original, session, row_count)

    source = project / "quoter/src/lib.rs"
    before = "const START_QUOTING: TimerId = TimerId(1);"
    after = "const START_QUOTING: TimerId = TimerId(2);"
    code = source.read_text()
    if code.count(before) != 1:
        raise ValueError("expected one start-quoting timer declaration in the template")
    source.write_text(code.replace(before, after))
    subprocess.run(build, cwd=project, check=True)
    backtest(binary, recording, directory / "changed.jsonl", "2")
    mismatch = subprocess.run(
        [binary, "run", "--check-session", session], capture_output=True, text=True,
    )
    if mismatch.returncode != 1 or "start.binary_sha256 mismatch" not in mismatch.stderr:
        raise ValueError(f"expected start.binary_sha256 mismatch, got {mismatch}")
    print("changed executable: exit 1 at start.binary_sha256")
    check_session(original, session, row_count)
    check_config = [original, "check", "--config", "paper.toml"]
    subprocess.run(check_config, cwd=project, check=True)
    # A copied project must load its BTC rules even during offline validation.
    (project / "btc-rules.json").unlink()
    missing = subprocess.run(check_config, cwd=project, capture_output=True, text=True)
    if missing.returncode != 1 or "btc-rules.json" not in missing.stderr:
        raise ValueError(f"expected the missing BTC rules file to fail validation, got {missing}")
    print("missing btc-rules.json: paper config check exited 1")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="aqueduct-template-") as temporary:
        check_template(Path(temporary))
