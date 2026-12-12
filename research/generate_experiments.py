"""Build the synthetic example in a fresh directory with Python 3.12."""

import argparse
import base64
from decimal import Decimal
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
STAGES = ("screen", "validation", "holdout")
REGISTRY_ID = "0123456789abcdef0123456789abcdef"
DEFINITION = {
    "registry_id": REGISTRY_ID, "stages": [{"name": name, "hidden": name == "holdout"} for name in STAGES],
    "headline_metric": "net", "units": {"net": "credits", "fills": "count"}, "synthetic": True,
}

# Each stage pairs net credits and fill counts at 0 ms and 5 ms of order latency.
TRIALS = [
    (0, "Widen both quotes by one tick after a trade of 10 SYNTH or more",
     "Wider quotes after a large trade will avoid fills just before the price moves against us.",
     "A large trade can take several price levels at once.",
     [(("2.46", 44), ("1.75", 36)), (("1.09", 38), ("0.27", 32)), (("0.58", 42), ("0.27", 40))]),
    (1, "Require two large trades in the last three before widening",
     "Waiting for a second large trade will keep more profitable fills during quiet markets.",
     "One isolated trade can briefly widen the spread without moving the midpoint.",
     [(("2.71", 56), ("2.28", 52)), (("1.24", 48), ("0.80", 42)), (("0.12", 52), ("-0.97", 50))]),
    (2, "Keep quotes wide for three seconds after the second large trade",
     "Waiting three seconds before narrowing will cut losses during a burst of trades.",
     "Small trades between large ones can bring the quotes back too early.",
     [(("3.68", 40), ("2.64", 34)), (("1.97", 34), ("1.02", 28)), (("1.41", 36), ("0.39", 34))]),
    (3, "Widen each quote by two ticks instead of one",
     "One extra tick of spread will pay for the fills we lose.",
     "The midpoint sometimes moves two ticks before we can cancel.",
     [(("3.94", 26), ("2.95", 24)), (("0.13", 18), ("-0.59", 16))]),
    (3, "Narrow early when the market spread returns to one tick",
     "Returning to the inside market sooner will capture more spread after a short burst.",
     "A fixed three-second wait can outlast the move.",
     [(("3.52", 50), ("2.57", 42)), (("2.18", 46), ("1.76", 38))]),
    (5, "Widen only the ask after large buys and only the bid after large sells",
     "Leaving the opposite quote in place will earn more on the first reversal.",
     "Most of the buying or selling in a burst hits just one side.",
     [(("4.02", 62), ("3.13", 54))]),
    (6, "Restore both quotes after two small trades in a row",
     "Two small trades will signal the end of a burst sooner than the spread does.",
     "A wide market spread can persist after trade sizes fall.", []),
    (1, "Widen at random times for the same total duration",
     "Random widening will miss profitable fills without avoiding the largest price moves.",
     "This control separates timing from time spent away from the best price.",
     [(("-0.28", 48), ("-0.89", 40))]),
    (0, "Pause both quotes for three seconds after a fill",
     "A short pause will prevent repeated fills on the same side during a price move.",
     "A second fill can double the position before the first one can be unwound.",
     [(("2.11", 32), ("1.64", 30)), (("1.52", 28), ("0.82", 26)), (("0.97", 36), ("0.52", 30))]),
    (9, "Pause for three seconds at random times instead of after fills",
     "Random pauses will leave us exposed to more consecutive losses than pauses after fills.",
     "Match the number and length of pauses to isolate the effect of the trigger.",
     [(("-0.45", 34), ("-1.35", 30))]),
    (9, "Pause only the side that just filled",
     "Keeping the other side open will let us close a position sooner.",
     "Pausing both sides can miss a chance to sell back an immediate purchase.",
     [(("2.93", 46), ("2.34", 40)), (("1.17", 42), ("0.47", 36)), (("0.41", 50), ("-0.65", 44))]),
    (9, "Add one second to the pause for each fill in the last ten seconds",
     "Longer pauses during clusters of fills will limit losses without reducing quiet-market fills.",
     "Several fills close together can signal a fast move.",
     [(("1.57", 28), (None, 0))]),
    (9, "Extend the pause to five seconds after two large trades",
     "A longer pause after a burst of large trades will reduce losses on the next fill.",
     "E0003 suggests that trade size can identify when the price is still moving.",
     [(("2.74", 30), ("1.96", 22)), (("1.88", 24), ("1.11", 20)), (("1.56", 28), ("0.78", 24))]),
    (13, "Resume quoting once the midpoint stays flat for one second",
     "Resuming as soon as the price settles will recover some of the missed spread.",
     "The full five-second pause sometimes extends into a quiet market.",
     [(("3.28", 42), ("2.02", 36)), (("1.65", 38), ("1.26", 32))]),
    (0, "Lower both quotes one tick when long at least 2 SYNTH",
     "A lower ask will sell inventory sooner and reduce losses when prices fall.",
     "A lower bid also makes another purchase less likely.",
     [(("0.92", 64), ("0.27", 58)), (("-0.32", 60), ("-0.91", 54))]),
    (15, "Lower quotes as soon as the position reaches 1 SYNTH",
     "Adjusting after the first purchase will prevent a second buy during a decline.",
     "By the second fill the midpoint may already have moved down.",
     [(("1.23", 58), ("0.64", 54))]),
    (15, "Lower only the ask when long at least 2 SYNTH",
     "Leaving the bid unchanged will earn more when the price rebounds quickly.",
     "Moving both quotes can rule out a profitable purchase at the original bid.", []),
]
CONTROLS = {8, 10}
NOTES = {
    1: ("Both latencies earned a profit in validation. The holdout passed.",
        "Test whether a second large trade is a better trigger."),
    2: ("Waiting for two trades added 0.68 credits in validation. The holdout failed.",
        "Keep quotes wide through brief gaps between trades."),
    4: ("Two ticks cut validation fills from 62 to 34 and lost 0.46 credits.",
        "Return to one tick and vary how long quotes stay wide."),
    8: ("Random widening lost money at both latencies.", "Keep the large trade as the trigger."),
    10: ("Random pauses lost 1.80 credits. Pausing after fills earned 3.75.",
         "Test whether the unfilled side should stay open."),
    12: ("The 5 ms run stopped on the fifth fill in ten seconds.",
         "Fix the fill history limit before comparing the pauses."),
    15: ("The inventory adjustment earned 1.19 credits on screen and lost 1.23 in validation.",
         "Try adjusting after the first fill."),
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


def run_files(tag, index, latency, net, fills):
    summary = json.loads(SUMMARY)
    del summary["rules"]
    stamp = (946684800 + 86400 * index) * 1000 + 1
    summary.update(strategy={"tag": tag}, order_latency_ms=latency,
                   first_ts_local_ms=stamp, last_ts_local_ms=stamp + 3600000)
    summary["events"].update(bbo=7200, trades_live=1320)
    summary["actions"].update(place=3 * fills, cancel=2 * fills)
    summary["reports"].update(accepted=3 * fills, canceled=2 * fills, filled=fills)
    quantity = str(fills // 2)
    summary["fills"].update(count=fills, bought_qty=quantity, sold_qty=quantity)
    for kind, count in (("action", 5 * fills), ("fill", fills)):
        summary["report_wait_ns"][kind].update(count=count, p50=0, p90=0, p99=0, max=0)
    low = min(Decimal(net), Decimal("-0.01") * fills)
    summary["pnl"].update(gross=net, net=net, notional=str(99 * fills), max_abs_position="3",
                          min_net=str(low), min_net_ts_exch_ms=stamp + 2700000,
                          mark_ts_exch_ms=stamp + 3600000)
    return {"summary.json": (json.dumps(summary, separators=(",", ":")) + "\n").encode(),
            "engine.log": f"read_decode_ms=3 replay_ms=12 callbacks={8520 + 6 * fills}\n".encode()}


def totals(scores):
    return sum(Decimal(net) for net, fills in scores), sum(fills for net, fills in scores)


def evaluate(root, number, tag, index, scores, target, parent):
    day = f"2000-01-0{index + 1}"
    name = f"tape-{day}.hlrec.zst"
    runs, files = [], {}
    for latency, (credits, fills) in zip((0, 5), scores, strict=True):
        run_id = f"delay_{latency}"
        run = {"id": run_id, "coin": "SYNTH", "day": day, "order_latency_ms": latency,
               "recordings": [{"name": name, "sha256": digest(name.encode())}]}
        if credits is None:
            message = 'strategy failure "toy" event: fifth fill exceeds the four-entry fill history'
            run.update(exit_status=3, diagnostic=message, metrics={})
            outputs = {"engine.log": (message + "\n").encode()}
        else:
            run.update(exit_status=0, metrics={"net": credits, "fills": str(fills)})
            outputs = run_files(tag, index, latency, credits, fills)
        runs.append(run)
        files.update({f"runs/{run_id}/{key}": data for key, data in outputs.items()})
    failed = any(run["exit_status"] for run in runs)
    net, fills = (None, None) if failed else totals(scores)
    passed = not failed and net > 0
    clock = f"2000-02-{number:02d}T1{index}"
    result = {
        "registration_sha256": digest((root / f"E{number:04d}/registration.json").read_bytes()),
        "verdict": "pass" if passed else "fail", "period": {"first_day": day, "last_day": day},
        "started_at": clock + ":01:00Z", "finished_at": clock + ":02:00Z",
        "units": {}, "metrics": {}, "criteria": [], "comparison": None,
        "engine": {"commit": "2" * 40, "dirty": False, "sha256": "a" * 64},
        "settings": {"network": "testnet", "report_latency_ms": 0, "maker_fee_bps": "0",
                     "min_notional": "10.00", "fill_model": "strict_trade_through"},
        "rules_sha256": None, "runs": runs, "evaluator": {},
    }
    if not passed:
        result["reason"] = "The 5 ms run exceeded the fill history limit." if failed else "Net profit was negative."
    gain = None
    if not failed:
        result["metrics"] = {"net": str(net), "fills": str(fills)}
        result["criteria"] = [{"metric": "net", "value": str(net), "threshold": "0",
                               "comparator": "gt", "outcome": result["verdict"]}]
        prior = TRIALS[parent - 1][-1] if parent else []
        if index < len(prior):
            parent_net, parent_fills = totals(prior[index])
            gain = net - parent_net
            result["comparison"] = {
                "scope": [{"child": run["id"], "parent": run["id"]} for run in runs],
                "differences": {"net": str(gain), "fills": str(fills - parent_fills)},
                "engine_changed": False, "rules_changed": False,
            }
    measured = gain if parent else net
    outcome = "unmeasured"
    if measured is not None:
        met = measured <= target if target < 0 else measured >= target
        outcome = "met" if met else "missed"
    result["target_outcomes"] = {"prediction": outcome}
    return result, files


def generate(directory):
    directory.mkdir(parents=True)
    root, private = directory / "registry", directory / "private"
    records.create_registry(root, DEFINITION, private=private)
    for number, (parent, change, hypothesis, rationale, scores) in enumerate(TRIALS, 1):
        control = number in CONTROLS
        target = Decimal("-0.50" if control else "0.50" if parent else "1.00")
        tag = f"toy_{number}"
        refs = ["E0003"] if number == 13 else []
        clock = f"2000-02-{number:02d}"
        commit, source, module = artifacts(change)
        registration = {
            "relation": "control" if control else "improvement" if parent else "new_direction",
            "parent": f"E{parent:04d}" if parent else None, "references": refs,
            "hypothesis": hypothesis, "change": change, "rationale": rationale,
            "expected_effect": "Earn at least 0.50 credits less than the parent." if control else
                "Earn at least 0.50 credits more than the parent." if parent else "Earn at least 1.00 credit.",
            "targets": {"prediction": {"metric": "net", "threshold": str(target),
                                       "basis": "difference" if parent else "value",
                                       "comparator": "le" if control else "ge"}},
            "strategy_name": "toy", "parameters": {"SYNTH": {"tag": tag}},
            "commit": commit, "scratch_runs": number % 4, "registered_at": clock + "T09:00:00Z",
        }
        if number < 15:
            registration["origin"] = {"client": "toy notebook",
                                      "session_id": "large-trades" if number < 9 else "fill-pauses"}
        experiment = records.register_experiment(root, registration, source, module)
        for index, stage_scores in enumerate(scores):
            result, files = evaluate(root, number, tag, index, stage_scores, target, parent)
            records.publish_stage(root, REGISTRY_ID, experiment, STAGES[index], result, files,
                                  private=private if STAGES[index] == "holdout" else None)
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
