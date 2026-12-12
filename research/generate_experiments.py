"""Build the synthetic example in a fresh directory with Python 3.12."""

import argparse
import base64
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import re
import tarfile


HERE = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location("experiments", HERE / "experiments.py")
records = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(records)
REFERENCE = (HERE.parent / "docs/experiment-records.md").read_text()
MODULE = base64.b64decode(re.search(r"```text\n(AGFz.*?)```", REFERENCE, re.S)[1])
SUMMARY = re.search(r"### `summary.json`.*?```json\n(.*?)```", REFERENCE, re.S)[1]
STAGES = ("amber", "indigo", "jade")
REGISTRY_ID = "0123456789abcdef0123456789abcdef"
DEFINITION = {
    "registry_id": REGISTRY_ID, "stages": [{"name": name, "hidden": name == "jade"} for name in STAGES],
    "headline_metric": "net", "units": {"net": "credits", "fills": "count"}, "synthetic": True,
}

# Parent, toy change, prediction, motivation, and invented net credits at each stage.
TRIALS = [
    (0, "Quote once per bell", "One quote per bell will earn two credits.",
     "The toy tape repeats the same price between bells.", [4, 2, 1]),
    (1, "Skip alternate bells", "Skipping every other bell will save one credit.",
     "The second bell often repeats the first.", [6, 3, -2]),
    (2, "Listen for pairs", "Two matching bells will add one credit.",
     "Some pairs ring just before the price returns.", [7, 5, 4]),
    (3, "Wait one beat after a pair", "A pause will earn one more credit on reversals.",
     "The first print after a pair often changes direction.", [8, 0]),
    (3, "Forget a pair after three beats", "An expiry will improve net by one credit.",
     "Old pairs keep the toy active during quiet stretches.", [9, 6]),
    (5, "Reset on a rest", "Clearing the counter on silence will save a credit.",
     "A rest sometimes separates unrelated pairs.", [8]),
    (6, "Keep the first bell across a rest", "Remembering one bell will recover a credit.",
     "A short rest can split a genuine pair.", []),
    (1, "Mute the bell", "An idle toy will finish at zero.",
     "A silent control checks whether the tape alone creates a profit.", [0]),
    (0, "Follow the painted arrow", "Quoting on green arrows will earn two credits.",
     "Green arrows mark the start of a short sequence in the toy tape.", [5, 4, 3]),
    (9, "Reverse the arrow", "Reversing the cue will cost at least one credit.",
     "The direction might have no effect if only the timing matters.", [-4]),
    (9, "Ignore faded arrows", "Fresh paint will add one credit.",
     "The last arrow in a sequence is often faded.", [3, 2, 0]),
    (9, "Count arrows in a ring", "Waiting for a full ring will add one credit.",
     "The toy repeats the arrow pattern every four prints.", [None]),
    (9, "Wait for a bell as well", "A second cue will save at least one credit.",
     "Matching bells may help the arrow toy ignore stray prints.", [7, 5, 5]),
    (13, "Accept a bell one beat late", "A wider window will add one credit.",
     "Some arrows disappear before their bell rings.", [7, 4]),
    (0, "Trade the first marble", "The first marble of each round will earn two credits.",
     "Most of the movement on this tape happens at the opening draw.", [2, -3]),
    (15, "Wait for a second marble", "A second draw will earn one more credit.",
     "The opening draw can be an isolated print.", [4]),
    (15, "Draw from the other end", "Changing the draw order will cost one credit.",
     "This checks how much the toy depends on the opening print.", []),
]
CONTROLS = {8, 10, 17}
NOTES = {
    1: ("The slow quote still earned a credit in indigo.", "Try skipping repeated bells."),
    2: ("Fewer quotes helped in amber and indigo. Jade failed.", "Separate repeated bells from pairs."),
    4: ("The pause erased the gain in indigo.", "Keep the pair and shorten its lifetime."),
    8: ("With no bell the toy stayed flat.", "Keep this run as the idle control."),
    10: ("Reversing the arrow turned five credits into a loss of four.", "Keep the original direction."),
    12: ("The counter read past the last slot.", "Wrap the index before reading the ring."),
    15: ("The opening draw lost three credits in indigo.", "Try a second draw."),
}


def digest(data):
    return hashlib.sha256(data).hexdigest()


def artifacts(change):
    text = (change + "\n").encode()
    commit = digest(text)[:40]
    source = io.BytesIO()
    with tarfile.open(fileobj=source, mode="w", pax_headers={"comment": commit}) as archive:
        info = tarfile.TarInfo("toy.txt")
        info.size = len(text)
        archive.addfile(info, io.BytesIO(text))
    section = b"\x03toy" + text
    return commit, source.getvalue(), MODULE + bytes([0, len(section)]) + section


def run_files(tag, index, latency, net):
    summary = json.loads(SUMMARY)
    del summary["rules"]
    stamp = (946684800 + 86400 * index) * 1000 + 1
    summary.update(strategy={"tag": tag}, order_latency_ms=latency,
                   first_ts_local_ms=stamp, last_ts_local_ms=stamp + 5000)
    summary["events"].update(bbo=12, trades_live=6)
    if tag != "muted":
        summary["actions"]["place"] = 2
        summary["reports"].update(accepted=2, filled=2)
        summary["fills"].update(count=2, bought_qty="1", sold_qty="1")
        summary["pnl"].update(gross=str(net), net=str(net), max_abs_position="1",
                              min_net=str(min(net, 0)), min_net_ts_exch_ms=stamp + 4000 if net < 0 else None)
    summary["pnl"]["mark_ts_exch_ms"] = stamp + 5000
    return {"summary.json": (json.dumps(summary, separators=(",", ":")) + "\n").encode(),
            "engine.log": b"read_decode_ms=1 replay_ms=2 callbacks=18\n"}


def evaluate(root, number, tag, index, net, target, parent):
    day = f"2000-01-0{index + 1}"
    name = f"tape-{day}.hlrec.zst"
    runs, files = [], {}
    for latency in (0, 5):
        run_id = f"delay_{latency}"
        run = {"id": run_id, "coin": "SYNTH", "day": day, "order_latency_ms": latency,
               "recordings": [{"name": name, "sha256": digest(name.encode())}]}
        if net is None and latency:
            message = 'strategy failure "toy" event: index 4 outside a ring of 4 slots'
            run.update(exit_status=3, diagnostic=message, metrics={})
            outputs = {"engine.log": (message + "\n").encode()}
        else:
            credits = 0 if net is None else net // 2 if latency else net - net // 2
            run.update(exit_status=0, metrics={"net": str(credits), "fills": "0" if tag == "muted" else "2"})
            outputs = run_files(tag, index, latency, credits)
        runs.append(run)
        files.update({f"runs/{run_id}/{key}": data for key, data in outputs.items()})
    passed = net is not None and net > 0
    clock = f"2000-02-{number:02d}T1{index}"
    result = {
        "registration_sha256": digest((root / f"E{number:04d}/registration.json").read_bytes()),
        "verdict": "pass" if passed else "fail", "period": {"first_day": day, "last_day": day},
        "started_at": clock + ":01:00Z", "finished_at": clock + ":02:00Z",
        "units": {}, "metrics": {}, "criteria": [], "comparison": None,
        "engine": {"commit": "2" * 40, "dirty": False, "sha256": "a" * 64},
        "settings": {"network": "testnet", "report_latency_ms": 0, "maker_fee_bps": "0",
                     "min_notional": "10.00", "fill_model": "strict_trade_through"},
        "rules_sha256": None, "runs": runs, "evaluator": {"tape": index + 1},
    }
    if not passed:
        result["reason"] = "The ring counter stopped in delay_5." if net is None else "No net gain."
    gain = None
    if net is not None:
        fills = 0 if tag == "muted" else 4
        result["metrics"] = {"net": str(net), "fills": str(fills)}
        result["criteria"] = [{"metric": "net", "value": str(net), "threshold": "0",
                               "comparator": "gt", "outcome": result["verdict"]}]
        prior = TRIALS[parent - 1][-1] if parent else []
        if index < len(prior):
            gain = net - prior[index]
            result["comparison"] = {
                "scope": [{"child": run["id"], "parent": run["id"]} for run in runs],
                "differences": {"net": str(gain), "fills": str(fills - 4)},
                "engine_changed": False, "rules_changed": False,
            }
    measured = gain if parent and target else net
    outcome = "unmeasured"
    if measured is not None:
        met = measured == 0 if target == 0 else measured <= target if target < 0 else measured >= target
        outcome = "met" if met else "missed"
    result["target_outcomes"] = {"prediction": outcome}
    return result, files


def generate(directory):
    directory.mkdir(parents=True)
    root, private = directory / "registry", directory / "private"
    records.create_registry(root, DEFINITION, private=private)
    for number, (parent, change, hypothesis, rationale, scores) in enumerate(TRIALS, 1):
        control = number in CONTROLS
        target = 0 if number == 8 else -1 if control else 1 if parent else 2
        tag = "muted" if not target else f"toy_{number}"
        refs = ["E0003"] if number == 13 else []
        clock = f"2000-02-{number:02d}"
        commit, source, module = artifacts(change)
        registration = {
            "relation": "control" if control else "improvement" if parent else "new_direction",
            "parent": f"E{parent:04d}" if parent else None, "references": refs,
            "hypothesis": hypothesis, "change": change, "rationale": rationale,
            "expected_effect": "Finish flat." if not target else
                "Lose ground to the parent." if control else
                "Earn more than the parent on shared runs." if parent else "Earn a positive net total.",
            "targets": {"prediction": {"metric": "net", "threshold": str(target),
                                       "basis": "difference" if parent and target else "value",
                                       "comparator": "eq" if not target else "le" if control else "ge"}},
            "strategy_name": "toy", "parameters": {"SYNTH": {"tag": tag}},
            "commit": commit, "scratch_runs": number % 4, "registered_at": clock + "T09:00:00Z",
        }
        if number < 15:
            registration["origin"] = {"client": "toy notebook",
                                      "session_id": "bells" if number < 9 else "arrows"}
        experiment = records.register_experiment(root, registration, source, module)
        for index, net in enumerate(scores):
            result, files = evaluate(root, number, tag, index, net, target, parent)
            records.publish_stage(root, REGISTRY_ID, experiment, STAGES[index], result, files,
                                  private=private if STAGES[index] == "jade" else None)
        if number in NOTES:
            conclusion, next_steps = NOTES[number]
            records.write_conclusion(root, experiment, {
                "conclusion": conclusion, "next_steps": next_steps, "references": [],
                "written_at": clock + "T13:00:00Z",
            })
    records.check(root, private=private)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    generate(parser.parse_args().directory)
