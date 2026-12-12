"""Check experiment records or print their public lineage. See docs/experiment-records.md."""

import argparse
from contextlib import contextmanager, ExitStack
from datetime import date, datetime
from decimal import Decimal
import fcntl
from fractions import Fraction
from functools import cache
import hashlib
import importlib.util
import io
import json
import operator
import os
from pathlib import Path
import re
import shutil
import stat


KIB = 1024
MIB = 1024 * KIB
LIMITS = {
    "Registry": 64 * KIB, "Marker": 256, "Registration": 256 * KIB,
    "source.tar": 64 * MIB, "strategy.wasm": 16 * MIB, "Conclusion": 64 * KIB,
    "Result": 16 * MIB, "Public result": 256, "rules.json": 4 * MIB,
    "summary.json": 4 * MIB, "engine.log": MIB, "account.csv": 256 * MIB,
    "session.jsonl": 1024 * MIB,
}
FIELDS = {
    "Registry": {
        "schema_version": "Count", "registry_id": "RegistryID", "stages": "Stage[]",
        "headline_metric": "Name", "units": "Map<Name,Label>", "synthetic": "Boolean",
    },
    "Stage": {"name": "Name", "hidden": "Boolean"},
    "Marker": {"schema_version": "Count", "registry_id": "RegistryID"},
    "Registration": {
        "relation": "Enum", "parent": "ID?", "references": "ID[]", "hypothesis": "Text",
        "change": "Text", "rationale": "Text", "expected_effect": "Text",
        "targets": "Map<Name,Target>", "strategy_name": "Label",
        "parameters": "Map<Label,Map<Label,Value>>", "commit": "Commit",
        "source_sha256": "Digest", "module_sha256": "Digest", "scratch_runs": "Count",
        "registered_at": "Time", "origin": "Origin no",
    },
    "Target": {"metric": "Name", "basis": "Enum", "comparator": "Comparator", "threshold": "Decimal"},
    "Origin": {"client": "Label", "session_id": "Label"},
    "Result": {
        "registration_sha256": "Digest", "verdict": "Verdict", "reason": "Text on fail",
        "period": "Period", "started_at": "Time", "finished_at": "Time", "test_number": "Count hidden",
        "units": "Map<Name,Label>", "metrics": "Map<Name,Decimal>", "criteria": "Criterion[]",
        "target_outcomes": "Map<Name,Outcome>", "comparison": "Comparison?", "engine": "Engine",
        "settings": "Settings", "rules_sha256": "Digest?", "runs": "Run[]", "evaluator": "Opaque",
    },
    "Period": {"first_day": "Day", "last_day": "Day"},
    "Criterion": {
        "metric": "Name", "value": "Decimal", "comparator": "Comparator",
        "threshold": "Decimal", "outcome": "Verdict",
    },
    "Comparison": {
        "scope": "Pair[]", "differences": "Map<Name,Decimal>",
        "engine_changed": "Boolean", "rules_changed": "Boolean",
    },
    "Pair": {"child": "Name", "parent": "Name"},
    "Engine": {"commit": "Commit", "dirty": "Boolean", "sha256": "Digest"},
    "Settings": {
        "network": "Enum", "report_latency_ms": "Count", "maker_fee_bps": "Decimal",
        "min_notional": "Decimal", "fill_model": "Enum", "jump_share": "Decimal for l2_queue",
    },
    "Run": {
        "id": "Name", "coin": "Label", "day": "Day", "order_latency_ms": "Count",
        "recordings": "Recording[]", "exit_status": "Count on engine exit",
        "stop_reason": "Enum on evaluator stop", "diagnostic": "Text on failure",
        "metrics": "Map<Name,Decimal>", "account_interval_ms": "Count with account.csv",
    },
    "Recording": {"name": "FileName", "sha256": "Digest"},
    "Public result": {
        "verdict": "Verdict", "period": "Period", "finished_at": "Time", "test_number": "Count",
    },
    "Conclusion": {"conclusion": "Text", "next_steps": "Text", "references": "ID[]", "written_at": "Time"},
}
ENUMS = {
    "relation": ("new_direction", "improvement", "control"),
    "basis": ("value", "difference"), "network": ("mainnet", "testnet"),
    "fill_model": ("strict_trade_through", "l2_queue"),
    "stop_reason": ("time_limit", "memory_limit", "output_limit"),
    "Comparator": ("lt", "le", "eq", "ne", "ge", "gt"),
    "Verdict": ("pass", "fail"), "Outcome": ("met", "missed", "unmeasured"),
}
PATTERNS = {
    "Name": r"[a-z][a-z0-9_]{0,63}", "ID": r"E(?!0000)(?:[0-9]{4}|[1-9][0-9]{4,8})",
    "RegistryID": r"[0-9a-f]{32}", "Commit": r"[0-9a-f]{40}(?:[0-9a-f]{24})?",
    "Digest": r"[0-9a-f]{64}", "Day": r"[0-9]{4}-[0-9]{2}-[0-9]{2}",
    "Time": r"[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-5][0-9]:[0-5][0-9]Z",
    "Decimal": r"-?[0-9]+(?:\.[0-9]+)?", "FileName": r"[A-Za-z0-9][A-Za-z0-9._-]*\.hlrec\.zst",
}
LENGTHS = {"Decimal": 64, "FileName": 255, "Label": 256, "Text": 16 * KIB, "Value": 4 * KIB}
MAX_COUNT = 2**53 - 1


def _require(condition, message):
    if not condition:
        raise ValueError(message)


class _PrivateError(ValueError):
    def __init__(self):
        super().__init__("invalid private record")


@contextmanager
def _at(location):
    try:
        yield
    except OSError as error:
        raise ValueError(f"{location}: {error.strerror}") from None
    except _PrivateError as error:
        error.__context__ = None
        raise
    except (ValueError, TypeError, KeyError, RecursionError) as error:
        raise ValueError(f"{location}: {error}") from None


@contextmanager
def _private():
    try:
        yield
    except Exception:
        raise _PrivateError() from None


def _encode(value):
    return (json.dumps(value, ensure_ascii=False, separators=(",", ":")) + "\n").encode()


def _unique(pairs):
    result = {}
    for key, value in pairs:
        _require(key not in result, f"duplicate key {key!r}")
        result[key] = value
    return result


def _reject_number(token):
    raise ValueError("expected an integer or decimal string")


DECODER = json.JSONDecoder(object_pairs_hook=_unique, parse_float=_reject_number,
                           parse_constant=_reject_number)


def _decode(data):
    obj = DECODER.decode(data.decode())
    _require(isinstance(obj, dict), "expected a JSON object")
    return obj


def _encoded_evaluator_size(data):
    # Only a large result needs a second pass. Count escapes and whitespace
    # within the evaluator object, regardless of top-level field order.
    text = data.decode()
    offset = text.index("{") + 1
    while True:
        key, end = DECODER.raw_decode(text, json.decoder.WHITESPACE.match(text, offset).end())
        start = json.decoder.WHITESPACE.match(text, text.index(":", end) + 1).end()
        _, end = DECODER.raw_decode(text, start)
        if key == "evaluator":
            return len(text[start:end].encode())
        offset = text.index(",", end) + 1


def _opaque(value, field, depth=0):
    if isinstance(value, (list, dict)):
        _require(depth < 16, f"{field} too deep")
        if isinstance(value, dict):
            for key, item in value.items():
                _require(isinstance(key, str), field)
                _opaque(key, field)
                _opaque(item, field, depth + 1)
        else:
            for item in value:
                _opaque(item, field, depth + 1)
    elif isinstance(value, str):
        _require("\0" not in value and len(value.encode()) <= 16 * KIB, field)
    else:
        _require(value is None or type(value) is bool or
                 (type(value) is int and abs(value) <= MAX_COUNT), field)


def _validate(kind, value, field, hidden=False):
    if kind.endswith("?"):
        if value is None:
            return None
        kind = kind[:-1]
    if kind.endswith("[]"):
        _require(isinstance(value, list), field)
        return [_validate(kind[:-2], item, f"{field}[{index}]") for index, item in enumerate(value)]
    if kind.startswith("Map<"):
        _require(isinstance(value, dict), field)
        key_type, item_type = kind[4:-1].split(",", 1)
        for key in value:
            _validate(key_type, key, field)
        return {key: _validate(item_type, value[key], f"{field}.{key}") for key in sorted(value)}
    if kind in FIELDS:
        _require(isinstance(value, dict), field)
        result = {}
        for name, spec in FIELDS[kind].items():
            member, _, condition = spec.partition(" ")
            path = f"{field}.{name}"
            if condition not in ("no", "with account.csv"):
                required = not condition or {
                    "hidden": hidden, "on fail": value.get("verdict") == "fail",
                    "for l2_queue": value.get("fill_model") == "l2_queue",
                    "on engine exit": "stop_reason" not in value,
                    "on evaluator stop": "exit_status" not in value,
                    "on failure": value.get("exit_status") != 0,
                }[condition]
                _require((name in value) == required, f"{path} {'missing' if required else 'unexpected'}")
            if name in value:
                result[name] = _validate(name if member == "Enum" else member, value[name], path)
        for name in value:
            _require(name in result, f"{field}.{name} unknown field")
        return result
    if kind == "Count":
        _require(type(value) is int and 0 <= value <= MAX_COUNT, field)
    elif kind == "Boolean":
        _require(type(value) is bool, field)
    elif kind == "Opaque":
        _require(isinstance(value, dict), field)
        _opaque(value, field)
        _require(len(_encode(value)) - 1 <= 64 * KIB, field)
    elif kind in ENUMS:
        _require(value in ENUMS[kind], field)
    else:
        _require(isinstance(value, str) and "\0" not in value, field)
        if kind in LENGTHS:
            with _at(field):
                _require(len(value.encode()) <= LENGTHS[kind], "too long")
        if kind in ("Label", "Text"):
            _require(value.strip(), field)
        if kind in PATTERNS:
            _require(re.fullmatch(PATTERNS[kind], value), field)
        if kind in ("Time", "Day"):
            with _at(field):
                (datetime if kind == "Time" else date).fromisoformat(value)
    return value


def _registry(definition):
    _require(definition["schema_version"] == 1, "schema_version")
    names = [stage["name"] for stage in definition["stages"]]
    _require(names and len(set(names)) == len(names), "stages")
    _require(definition["headline_metric"] in definition["units"], "headline_metric")


def _references(record, number):
    refs = record["references"]
    _require(len(set(refs)) == len(refs) and all(int(ref[1:]) < number for ref in refs), "references")


def _registration(record, number, units):
    _references(record, number)
    parent = record["parent"]
    _require((parent is None) == (record["relation"] == "new_direction"), "relation and parent")
    _require(parent is None or int(parent[1:]) < number, "parent")
    _require(record["parameters"], "parameters")
    for key, target in record["targets"].items():
        _require(target["metric"] in units, f"targets.{key}.metric")


def _conclusion(record, name, first):
    _references(record, int(name[1:]))
    _require(first and first["finished_at"] <= record["written_at"], "written_at")


def _settings(settings):
    for name, scale, low, high in (
        ("maker_fee_bps", 10**4, -10**8, 10**8),
        ("min_notional", 10**8, 0, 2**63 - 1),
        ("jump_share", 10**8, 0, 10**8),
    ):
        if name in settings:
            scaled = Fraction(settings[name]) * scale
            _require(scaled.denominator == 1 and low <= scaled <= high, f"settings.{name}")


def _run_key(run):
    return run["coin"], run["day"], run["order_latency_ms"]


def _failed(result):
    return any(run.get("exit_status") != 0 for run in result["runs"])


def _settings_key(result):
    return {key: Decimal(value) if key in ("maker_fee_bps", "min_notional", "jump_share") else value
            for key, value in result["settings"].items()}


def _comparison(result, parent, units, new):
    comparison = result["comparison"]
    if not parent or _failed(parent) or _failed(result):
        _require(comparison is None, "comparison")
        return
    if comparison is None:
        _require(not new, "comparison required while parent is available")
        return
    previous = {_run_key(run): run for run in parent["runs"]}
    scope = []
    if _settings_key(result) == _settings_key(parent):
        for run in result["runs"]:
            match = previous.get(_run_key(run))
            if match and match["recordings"] == run["recordings"]:
                scope.append({"child": run["id"], "parent": match["id"]})
    _require(comparison["scope"] == scope, "comparison.scope")
    _require(comparison["engine_changed"] == (result["engine"]["sha256"] != parent["engine"]["sha256"]),
             "comparison.engine_changed")
    _require(comparison["rules_changed"] == (result["rules_sha256"] != parent["rules_sha256"]),
             "comparison.rules_changed")
    differences = comparison["differences"]
    left, right = units | result["units"], units | parent["units"]
    _require(scope or not differences, "comparison.differences")
    for key in differences:
        _require(key in left and left[key] == right.get(key), f"comparison.differences.{key}")
    if len(scope) == len(previous) == len(result["runs"]):
        common = result["metrics"].keys() & parent["metrics"].keys()
        _require(differences.keys() == {key for key in common if left[key] == right[key]},
                 "comparison.differences")


def _meets(value, test):
    compare = getattr(operator, test["comparator"])
    return compare(Decimal(value), Decimal(test["threshold"]))


def _measurements(result, registration, units):
    _require(not units.keys() & result["units"].keys(), "units")
    known = units | result["units"]
    metrics = result["metrics"]
    _require(metrics.keys() <= known.keys(), "metrics")
    if _failed(result):
        _require(result["verdict"] == "fail" and not metrics and not result["criteria"],
                 "failed run requires fail and empty metrics and criteria")
    for index, criterion in enumerate(result["criteria"]):
        key, value = criterion["metric"], criterion["value"]
        _require(key in known, f"criteria[{index}].metric")
        _require(Decimal(value) == Decimal(metrics.get(key, value)), f"criteria[{index}].value")
        _require(_meets(value, criterion) == (criterion["outcome"] == "pass"), f"criteria[{index}].outcome")
    differences = (result["comparison"] or {}).get("differences", {})
    outcomes = {}
    for key, target in registration["targets"].items():
        values = metrics if target["basis"] == "value" else differences
        value = values.get(target["metric"])
        outcomes[key] = "unmeasured" if value is None else "met" if _meets(value, target) else "missed"
    _require(outcomes == result["target_outcomes"], "target_outcomes")
    ids, keys = set(), set()
    period = result["period"]
    _require(result["runs"], "runs")
    for index, run in enumerate(result["runs"]):
        with _at(f"runs[{index}]"):
            _require(run["id"] not in ids, "id")
            _require(_run_key(run) not in keys, "duplicate coin, day and order_latency_ms")
            ids.add(run["id"])
            keys.add(_run_key(run))
            _require(run["coin"] in registration["parameters"], "coin")
            _require(period["first_day"] <= run["day"] <= period["last_day"], "day")
            latency = run["order_latency_ms"] + result["settings"]["report_latency_ms"]
            _require(latency * 1_000_000 < 2**63, "order_latency_ms and report_latency_ms")
            names = [item["name"] for item in run["recordings"]]
            _require(names and len(set(names)) == len(names), "recordings")
            _require(run.get("exit_status", 0) <= 3, "exit_status")
            _require(run["metrics"].keys() <= known.keys(), "metrics")
            if run.get("exit_status") != 0:
                _require(not run["metrics"] and "account_interval_ms" not in run,
                         "metrics and account_interval_ms on failed run")
            if "account_interval_ms" in run:
                interval = run["account_interval_ms"]
                _require(interval and 86_400_000 % interval == 0, "account_interval_ms")


def _exists(parent, name):
    try:
        os.stat(name, dir_fd=parent, follow_symlinks=False)
        return True
    except FileNotFoundError:
        return False


@contextmanager
def _directory(parent, name, create=False):
    if create and not _exists(parent, name):
        os.mkdir(name, dir_fd=parent)
    folder = os.open(name, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=parent)
    try:
        yield folder
    finally:
        os.close(folder)


def _exact(folder, expected):
    different = set(os.listdir(folder)) ^ set(expected)
    if different:
        name = min(different)
        raise ValueError(f"{name} {'missing' if name in expected else 'unexpected'}")


@contextmanager
def _file(folder, name, kind=None):
    with _at(name):
        info = os.stat(name, dir_fd=folder, follow_symlinks=False)
        _require(stat.S_ISREG(info.st_mode), "expected regular file")
        descriptor = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=folder)
        with os.fdopen(descriptor, "rb") as source:
            current = os.fstat(descriptor)
            _require(os.path.samestat(info, current), "file changed")
            _require(current.st_size <= LIMITS[kind or name], "file too large")
            yield source


def _read(folder, name, kind=None):
    limit = LIMITS[kind or name]
    with _file(folder, name, kind) as source:
        data = source.read(limit + 1)
        _require(len(data) <= limit, "file too large")
        return data


def _write(folder, name, data, kind=None):
    with _at(name):
        source = io.BytesIO(data) if isinstance(data, bytes) else data
        _require(hasattr(source, "read"), "expected bytes or a binary stream")
        remaining = LIMITS[kind or name]
        digest = hashlib.sha256()
        flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW
        with os.fdopen(os.open(name, flags, 0o644, dir_fd=folder), "wb") as target:
            while chunk := source.read(min(MIB, remaining + 1)):
                remaining -= len(chunk)
                _require(remaining >= 0, "file too large")
                target.write(chunk)
                digest.update(chunk)
            target.flush()
            os.fsync(target.fileno())
        return digest.hexdigest()


def _parse(data, kind, hidden=False):
    _require(data.endswith(b"\n"), "missing final LF")
    value = _validate(kind, _decode(data), kind, hidden)
    if kind == "Public result":
        _require(_encode(value) == data, "expected canonical public result")
    if kind == "Result" and len(data) > 64 * KIB:
        _require(_encoded_evaluator_size(data) <= 64 * KIB, "evaluator too large")
    return value


def _identity(folder):
    info = os.fstat(folder)
    return info.st_dev, info.st_ino


def _ancestors(folder):
    current = os.dup(folder)
    try:
        while True:
            identity = _identity(current)
            yield identity
            parent = os.open("..", os.O_DIRECTORY | os.O_PATH, dir_fd=current)
            os.close(current)
            current = parent
            if _identity(current) == identity:
                return
    finally:
        os.close(current)


def _owner_only(folder):
    info = os.fstat(folder)
    _require(info.st_uid == os.geteuid() and not info.st_mode & 0o077, "expected owner-only directory")


class _Root:
    def __init__(self, stack, path):
        path = Path.cwd() / path
        self.name = path.name
        _require(self.name and self.name != "..", "expected a registry directory")
        self.parent = None
        for part in path.parent.parts:
            self.parent = stack.enter_context(_directory(self.parent, part))
        self.work = ".aqueduct-" + hashlib.sha256(os.fsencode(self.name)).hexdigest() + ".work"
        self.stack = stack
        self.folder = None

    def open(self):
        self.folder = self.stack.enter_context(_directory(self.parent, self.name))
        return self.folder

    def recover(self):
        if not _exists(self.parent, self.work):
            return
        # A surviving rename may have lost either parent sync. Only these
        # directories can receive a publication below an installed root.
        if self.folder is not None:
            for name in os.listdir(self.folder):
                if re.fullmatch(PATTERNS["ID"], name):
                    with _directory(self.folder, name) as experiment:
                        if "stages" in os.listdir(experiment):
                            with _directory(experiment, "stages") as stages:
                                os.fsync(stages)
                        os.fsync(experiment)
            os.fsync(self.folder)
        os.fsync(self.parent)
        with _directory(self.parent, self.work) as work:
            _owner_only(work)
            _require(set(os.listdir(work)) <= {"entry"}, "unexpected work files")
            os.fsync(work)
        shutil.rmtree(self.work, dir_fd=self.parent)
        os.fsync(self.parent)

    @contextmanager
    def install(self, parent, name, *, single=False, private=False):
        os.mkdir(self.work, 0o700, dir_fd=self.parent)
        try:
            os.fsync(self.parent)
            with _directory(self.parent, self.work) as work:
                if single:
                    yield work
                else:
                    os.mkdir("entry", 0o700 if private else 0o755, dir_fd=work)
                    with _directory(work, "entry") as entry:
                        yield entry
                        os.fsync(entry)
                os.fsync(work)
                _require(not _exists(parent, name), f"{name} already exists")
                os.rename("entry", name, src_dir_fd=work, dst_dir_fd=parent)
                os.fsync(parent)
                os.fsync(work)
        except Exception:
            self.recover()
            raise
        os.rmdir(self.work, dir_fd=self.parent)
        os.fsync(self.parent)


def _separate(public, private):
    _require((_identity(public.parent), public.name) != (_identity(private.parent), private.name),
             "same root")
    for first, other in ((public, private), (private, public)):
        if first.folder is not None:
            _require(_identity(first.folder) not in _ancestors(other.parent), "nested roots")
        if _exists(first.parent, first.work):
            with _directory(first.parent, first.work) as work:
                _require(_identity(work) not in _ancestors(other.parent), "nested work directory")
        if _identity(first.parent) == _identity(other.parent):
            _require(first.work != other.name, "work directory collision")
    if public.folder is not None and private.folder is not None:
        _require(_identity(public.folder) != _identity(private.folder), "same root")


def _marker(definition):
    return {key: definition[key] for key in FIELDS["Marker"]}


def create_registry(root, definition, *, private=None):
    """Install a definition and, for hidden stages, its private marker first."""
    with _at("registry.json"), ExitStack() as stack:
        definition = _validate("Registry", {"schema_version": 1, **definition}, "Registry")
        _registry(definition)
        public = _Root(stack, root)
        fcntl.flock(public.parent, fcntl.LOCK_EX)
        _require(not _exists(public.parent, public.name), "registry already exists")
        if private is not None or any(stage["hidden"] for stage in definition["stages"]):
            with _private():
                secret = _Root(stack, private)
                if _exists(secret.parent, secret.name):
                    _owner_only(secret.open())
                _separate(public, secret)
                if secret.folder is not None:
                    _exact(secret.folder, {"registry.json"})
                    marker = _parse(_read(secret.folder, "registry.json", "Marker"), "Marker")
                    _require(marker == _marker(definition), "marker")
                secret.recover()
                if secret.folder is None:
                    with secret.install(secret.parent, secret.name, private=True) as folder:
                        _write(folder, "registry.json", _encode(_marker(definition)), "Marker")
        public.recover()
        with public.install(public.parent, public.name) as folder:
            # Keep the newly visible root locked until the creator removes its work directory.
            fcntl.flock(stack.enter_context(_directory(folder, ".")), fcntl.LOCK_EX)
            _write(folder, "registry.json", _encode(definition), "Registry")
    return definition["registry_id"]


def _rules(data):
    rules = _decode(data)
    _require(rules.keys() == {"instruments"} and isinstance(rules["instruments"], list), "instruments")
    histories = {}
    for instrument in rules["instruments"]:
        _require(isinstance(instrument, dict) and
                 instrument.keys() == {"network", "coin", "versions"}, "instrument")
        key = instrument["network"], instrument["coin"]
        _require(key[0] in ENUMS["network"] and isinstance(key[1], str) and key not in histories,
                 "network and coin")
        versions = instrument["versions"]
        _require(isinstance(versions, list) and versions, "versions")
        previous = -(2**63) - 1
        for rule in versions:
            _require(isinstance(rule, dict) and
                     rule.keys() == {"effective_from", "sz_decimals", "asset_id"}, "versions")
            start, places, asset = rule["effective_from"], rule["sz_decimals"], rule["asset_id"]
            _require(str(int(start)) == start and previous < int(start) < 2**63, "effective_from")
            _require(str(int(asset)) == asset and 0 <= int(asset) < 2**64, "asset_id")
            _require(type(places) is int and 0 <= places <= 6, "sz_decimals")
            previous = int(start)
        histories[key] = versions
    return histories


def _canonical(value):
    number = Decimal(value)
    text = format(number, "f") if number else "0"
    return text.rstrip("0").rstrip(".") if "." in text else text


def _matches(actual, expected):
    for key, value in expected.items():
        _require(key in actual and type(actual[key]) is type(value) and actual[key] == value, key)


@cache
def _session_reader():
    path = Path(__file__).with_name("session_tables.py")
    spec = importlib.util.spec_from_file_location("session_tables", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module.scan_session


def _outputs(folder, run, result, registration, rules):
    settings = result["settings"]
    common = {"coin": run["coin"], "network": settings["network"],
              "strategy_name": registration["strategy_name"]}
    queue = {}
    if "jump_share" in settings:
        queue = {"jump_share": _canonical(settings["jump_share"]), "cancel_placement": "back"}
    data = _read(folder, "summary.json")
    with _at("summary.json"):
        _require(data.endswith(b"\n") and data.count(b"\n") == 1, "expected one line")
        summary = _decode(data)
        _matches(summary, common | settings | queue | {"files": len(run["recordings"]),
                                                       "order_latency_ms": run["order_latency_ms"]})
        _require(("rules" in summary) == bool(rules) and summary.get("rules", []) == rules, "rules")
        for key in ("jump_share", "cancel_placement"):
            _require((key in summary) == bool(queue), key)
        strategy = summary.get("strategy")
        _require(isinstance(strategy, dict) and all(key and isinstance(value, str)
                                                   for key, value in strategy.items()), "strategy")
    if _exists(folder, "session.jsonl"):
        with _file(folder, "session.jsonl") as source:
            start, end = _session_reader()(source)
            _matches(start, common | {
                "schema_version": 5, "driver": "backtest", "source": None, "process_start_wall_ns": None,
                "module_sha256": registration["module_sha256"], "commit": result["engine"]["commit"],
                "dirty": result["engine"]["dirty"], "strategy": strategy, "rules": rules,
                "sim": {
                    "model": settings["fill_model"],
                    "order_latency_ns": str(run["order_latency_ms"] * 1_000_000),
                    "report_latency_ns": str(settings["report_latency_ms"] * 1_000_000),
                    "maker_fee_bps": _canonical(settings["maker_fee_bps"]),
                    "min_order_notional_usd": _canonical(settings["min_notional"]), **queue,
                },
            })
            # The manifest is in replay order. Never resolve a session path.
            manifest = [(item["path"].split("/")[-1], item["sha256"]) for item in end["manifest"]]
            expected = [(item["name"], item["sha256"]) for item in run["recordings"]]
            _require(sorted(manifest) == sorted(expected), "manifest")
    if "account_interval_ms" in run:
        with _file(folder, "account.csv") as source:
            header = ("interval_start_ms,marks,fills,bought_qty,sold_qty,mark_px,position,"
                      "low_position,high_position,cash,fees,net,low_net,high_net")
            _require(source.readline().decode().rstrip("\n") == header, "columns")
            previous = None
            for line in source:
                fields = line.decode().rstrip("\n").split(",")
                _require(len(fields) == 14, "columns")
                start = int(fields[0])
                _require(start % run["account_interval_ms"] == 0 and
                         (previous is None or start > previous), "interval_start_ms")
                previous = start


def _stage_files(folder, result, registration, files=None):
    writing = files is not None
    expected = {"result.json"}
    supplied = set(files) if writing else set()
    histories = {}
    if result["rules_sha256"] is not None:
        expected.add("rules.json")
        if writing:
            _write(folder, "rules.json", files["rules.json"])
            supplied.remove("rules.json")
        data = _read(folder, "rules.json")
        with _at("rules.json"):
            _require(hashlib.sha256(data).hexdigest() == result["rules_sha256"], "rules_sha256")
            histories = _rules(data)
            for run in result["runs"]:
                _require((result["settings"]["network"], run["coin"]) in histories, "network and coin")
    runs = [run for run in result["runs"] if "exit_status" in run]
    if runs:
        expected.add("runs")
        with _at("runs"), _directory(folder, "runs", writing) as directory:
            for run in runs:
                name = run["id"]
                with _at(name), _directory(directory, name, writing) as child:
                    names = ["engine.log"]
                    if run["exit_status"] == 0:
                        names.append("summary.json")
                        if "account_interval_ms" in run:
                            names.append("account.csv")
                        if (f"runs/{name}/session.jsonl" in files if writing else
                                "session.jsonl" in os.listdir(child)):
                            names.append("session.jsonl")
                    if writing:
                        for filename in names:
                            path = f"runs/{name}/{filename}"
                            _write(child, filename, files[path])
                            supplied.remove(path)
                        os.fsync(child)
                    _exact(child, names)
                    data = _read(child, "engine.log")
                    with _at("engine.log"):
                        log = data.decode()
                        if run["exit_status"]:
                            _require(run["diagnostic"] in log, "diagnostic absent from log")
                    if run["exit_status"] == 0:
                        rules = histories.get((result["settings"]["network"], run["coin"]), [])
                        _outputs(child, run, result, registration, rules)
            _exact(directory, {run["id"] for run in runs})
            if writing:
                os.fsync(directory)
    if writing:
        _require(not supplied, f"unexpected files {sorted(supplied)}")
    else:
        _exact(folder, expected)


def _projection(result):
    return {key: result[key] for key in FIELDS["Public result"]}


def _result(folder, hidden, private=False):
    kind = "Public result" if hidden and not private else "Result"
    data = _read(folder, "result.json", kind)
    with _at("result.json"):
        return _parse(data, kind, hidden=private)


def _group(entry, result):
    period = result["period"]
    return entry["root"], period["first_day"], period["last_day"]


class _Registry:
    def __init__(self, public):
        self.public = public
        self.private = None
        with _at("registry.json"):
            self.definition = _parse(_read(public.folder, "registry.json", "Registry"), "Registry")
            _registry(self.definition)
        self.stages = {stage["name"]: stage["hidden"] for stage in self.definition["stages"]}
        self.previous = dict(zip(self.stages, [None, *self.stages]))
        self.entries = {}
        self.digests = {}
        self.numbers = {}
        self.hidden = {}
        self.projections = {}

    def validate_stage(self, entry, name, result, *, new=False):
        published = entry["stages"]
        registration = entry["registration"]
        if self.previous[name]:
            previous = published.get(self.previous[name])
            _require(previous and previous["verdict"] == "pass", "previous stage must pass")
            earliest = previous["finished_at"]
        else:
            earliest = registration["registered_at"]
        _require(result["period"]["first_day"] <= result["period"]["last_day"], "period.last_day")
        _require(result["finished_at"] >= earliest, "finished_at")
        if self.stages[name]:
            _require(result["test_number"] > 0, "test_number")
        if "runs" in result:
            _require(earliest <= result["started_at"] <= result["finished_at"], "started_at or finished_at")
            _require(result["registration_sha256"] == self.digests[entry["id"]], "registration_sha256")
            _settings(result["settings"])
            parent = registration["parent"]
            prior = None
            if parent and (result["comparison"] is not None or (new and not _failed(result))):
                prior = self.installed(parent, name)
                if prior and self.stages[name]:
                    prior = self.evidence(parent, name, prior)
            _comparison(result, prior, self.definition["units"], new)
            _measurements(result, registration, self.definition["units"])

    def ids(self):
        root = self.public.folder
        ids = set(os.listdir(root)) - {"registry.json"}
        for number in range(1, len(ids) + 1):
            name = f"E{number:04d}"
            if name not in ids:
                raise ValueError(f"expected {name}, found {min(ids)}")
            ids.remove(name)
            _require(stat.S_ISDIR(os.stat(name, dir_fd=root, follow_symlinks=False).st_mode),
                     f"{name} expected directory")
            yield name

    def scan(self, full):
        for name in self.ids():
            self.read_experiment(name, full=full)
        for group in self.numbers.values():
            if max(group) != len(group):
                raise ValueError(f"{group[max(group)]} nonconsecutive test_number")
        if full and self.private is not None:
            with _private():
                return self.scan_private()
        return []

    def registration(self, folder, name):
        data = _read(folder, "registration.json", "Registration")
        self.digests[name] = hashlib.sha256(data).hexdigest()
        with _at("registration.json"):
            registration = _parse(data, "Registration")
            _registration(registration, int(name[1:]), self.definition["units"])
        return registration

    def read_experiment(self, name, *, full=False, state_only=False):
        _validate("ID", name, "id")
        with _at(name), _directory(self.public.folder, name) as folder:
            self.entries[name] = self.experiment(folder, name, full, state_only)
        return self.entries[name]

    def experiment(self, folder, name, full, state_only):
        registration = self.registration(folder, name)
        parent = registration["parent"]
        entry = {
            "id": name, "root": self.line(parent) if parent and not state_only else name,
            "registration": registration, "stages": {}, "conclusion": None,
            "state": "registered", "headline_stage": None, "headline": None, "difference": None,
        }
        if full:
            for filename, field in (("source.tar", "source_sha256"), ("strategy.wasm", "module_sha256")):
                with _file(folder, filename) as source:
                    _require(hashlib.file_digest(source, "sha256").hexdigest() == registration[field], field)
        names = set(os.listdir(folder))
        if "stages" in names:
            with _at("stages"), _directory(folder, "stages") as stages:
                present = set(os.listdir(stages))
                for stage, hidden in self.stages.items():
                    if stage not in present:
                        continue
                    with _at(stage), _directory(stages, stage) as child:
                        result = _result(child, hidden)
                        with _at("result.json"):
                            self.validate_stage(entry, stage, result)
                        if hidden:
                            numbers = self.numbers.setdefault(_group(entry, result), {})
                            _require(result["test_number"] not in numbers, "result.json duplicate test_number")
                            numbers[result["test_number"]] = f"{name}/stages/{stage}/result.json"
                            if full:
                                _exact(child, {"result.json"})
                        else:
                            if full:
                                _stage_files(child, result, registration)
                            metric = self.definition["headline_metric"]
                            entry["headline_stage"] = stage
                            entry["headline"] = result["metrics"].get(metric)
                            comparison = result["comparison"] or {}
                            entry["difference"] = comparison.get("differences", {}).get(metric)
                        entry["stages"][stage] = result
                _exact(stages, entry["stages"])
        if entry["stages"]:
            last = next(reversed(entry["stages"]))
            if entry["stages"][last]["verdict"] == "fail":
                entry["state"] = f"{last}_failed"
            elif len(entry["stages"]) == len(self.stages):
                entry["state"] = "confirmed"
            else:
                entry["state"] = f"{last}_passed"
        if "conclusion.json" in names and not state_only:
            data = _read(folder, "conclusion.json", "Conclusion")
            with _at("conclusion.json"):
                entry["conclusion"] = _parse(data, "Conclusion")
                _conclusion(entry["conclusion"], name, next(iter(entry["stages"].values()), None))
        if full:
            _exact(folder, {"registration.json", "source.tar", "strategy.wasm"} |
                   (names & {"stages", "conclusion.json"}))
        return entry

    def scan_private(self):
        published, pending = self.hidden_index()
        if pending:
            published.append(pending)
        for name, stage in published:
            entry = self.entries[name]
            with self.stage_directory(name, private=True) as stages, _directory(stages, stage) as child:
                result = _result(child, True, private=True)
                self.validate_stage(entry, stage, result)
                _stage_files(child, result, entry["registration"])
            self.hidden[name, stage] = result
            if (name, stage) == pending:
                number = len(self.numbers.get(_group(entry, result), {})) + 1
                _require(result["test_number"] == number, "ordinal")
            else:
                _require(_projection(result) == entry["stages"][stage], "projection")
        return [pending] if pending else []

    def entry(self, name):
        if name not in self.entries:
            with _at(name), _directory(self.public.folder, name) as folder:
                registration = self.registration(folder, name)
            self.entries[name] = {"id": name, "registration": registration, "stages": {}}
        return self.entries[name]

    def line(self, name):
        path = []
        entry = self.entry(name)
        while "root" not in entry:
            path.append(entry)
            parent = entry["registration"]["parent"]
            if not parent:
                break
            entry = self.entry(parent)
        root = entry.get("root", entry["id"])
        for item in path:
            item["root"] = root
        return root

    @contextmanager
    def stage_directory(self, name, *, private=False):
        root = self.private if private else self.public
        with _directory(root.folder, name) as folder:
            if private:
                entries = os.listdir(folder)
                _require(not entries or entries == ["stages"], "unexpected private entry")
                present = bool(entries)
            else:
                present = _exists(folder, "stages")
            if present:
                with _directory(folder, "stages") as stages:
                    yield stages
            else:
                yield None

    def installed(self, name, stage, *, private=False):
        if not private and name in self.entries and stage in self.entries[name]["stages"]:
            return self.entries[name]["stages"][stage]
        known = self.hidden if private else self.projections
        if (name, stage) in known:
            return known[name, stage]
        with _at(f"{name}/stages/{stage}"), self.stage_directory(name, private=private) as stages:
            if stages is None or not _exists(stages, stage):
                return None
            with _directory(stages, stage) as child:
                result = _result(child, self.stages[stage], private)
                if self.stages[stage] and not private:
                    self.projections[name, stage] = result
                return result

    def evidence(self, name, stage, projection):
        result = self.installed(name, stage, private=True)
        _require(result and _projection(result) == projection, "projection")
        return result

    def validate_publication(self, name, stage, result, *, new=True):
        entry = self.entry(name)
        previous = self.previous[stage]
        if previous:
            entry["stages"][previous] = self.installed(name, previous)
        self.validate_stage(entry, stage, result, new=new)
        return entry

    def read_stage(self, name, stage):
        _validate("ID", name, "id")
        private = self.stages[stage] and self.private is not None
        result = self.installed(name, stage)
        with _private() if private else _at(f"{name}/stages/{stage}/result.json"):
            if private:
                result = (self.evidence(name, stage, result) if result is not None
                          else self.installed(name, stage, private=True))
            _require(result is not None, "missing stage")
            self.validate_publication(name, stage, result, new=False)
            return result

    def hidden_stages(self, name, *, private=False):
        with self.stage_directory(name, private=private) as stages:
            present = set(os.listdir(stages)) if stages is not None else set()
            hidden = {stage for stage in present if self.stages[stage]}
            if private:
                _require(present == hidden, "unexpected private stage")
            else:
                _require(present == set(list(self.stages)[:len(present)]), "stage order")
            for stage in hidden:
                with _directory(stages, stage) as child:
                    info = os.stat("result.json", dir_fd=child, follow_symlinks=False)
                    _require(stat.S_ISREG(info.st_mode), "expected result")
            return hidden

    def hidden_index(self):
        private = set(os.listdir(self.private.folder)) - {"registry.json"}
        published = []
        pending = None
        for name in self.ids():
            public = self.hidden_stages(name)
            stored = set()
            if name in private:
                private.remove(name)
                stored = self.hidden_stages(name, private=True)
            _require(public <= stored, "missing private stage")
            for stage in stored - public:
                _require(pending is None, "pending")
                pending = name, stage
            published.extend((name, stage) for stage in public)
        _require(not private, "private experiment")
        return published, pending

    def ordinal(self, name, result, published):
        root = self.line(name)
        numbers = set()
        for number, stage in published:
            if self.line(number) != root:
                continue
            public = self.installed(number, stage)
            if public["period"] == result["period"]:
                ordinal = public["test_number"]
                _require(ordinal > 0 and ordinal not in numbers, "test_number")
                numbers.add(ordinal)
        _require(not numbers or max(numbers) == len(numbers), "test_number")
        return len(numbers) + 1


@contextmanager
def _open(root, *, private=None, write=False):
    with ExitStack() as stack, _at("registry"):
        public = _Root(stack, root)
        fcntl.flock(public.open(), fcntl.LOCK_EX if write else fcntl.LOCK_SH)
        registry = _Registry(public)
        if private is not None:
            with _private():
                registry.private = _Root(stack, private)
                folder = registry.private.open()
                _owner_only(folder)
                _separate(public, registry.private)
                marker = _parse(_read(folder, "registry.json", "Marker"), "Marker")
                _require(marker == _marker(registry.definition), "marker")
                if write:
                    registry.private.recover()
        if write:
            public.recover()
        yield registry


def check(root, *, private=None):
    """Validate every available record and file. Return pending publication keys."""
    with _open(root, private=private) as registry:
        return registry.scan(True)


def pending_publication(root, *, private):
    """Return the private stage awaiting publication as (experiment_id, stage), or None."""
    with _open(root, private=private) as registry, _private():
        published, pending = registry.hidden_index()
        if pending:
            result = registry.read_stage(*pending)
            _require(result["test_number"] <= len(published) + 1, "test_number")
        return pending


def lineage(root):
    with _open(root) as registry:
        registry.scan(False)
        return {"registry": registry.definition, "experiments": list(registry.entries.values())}


def read_registry(root):
    with _open(root) as registry:
        return registry.definition


def read_experiment(root, experiment_id):
    with _open(root) as registry:
        return registry.read_experiment(experiment_id)


def state(root, experiment_id):
    with _open(root) as registry:
        return registry.read_experiment(experiment_id, state_only=True)["state"]


def read_stage(root, experiment_id, stage, *, private=None):
    with _open(root, private=private) as registry:
        return registry.read_stage(experiment_id, stage)


def read_run(root, experiment_id, stage, run_id, *, private=None):
    result = read_stage(root, experiment_id, stage, private=private)
    for run in result.get("runs", []):
        if run["id"] == run_id:
            return run
    raise ValueError("invalid private record" if private is not None else "no such public run")


def register_experiment(root, registration, source, module):
    """Freeze an experiment and return the ID allocated under the registry lock."""
    with _open(root, write=True) as registry:
        number = len(list(registry.ids())) + 1
        name = _validate("ID", f"E{number:04d}", "id")
        public = registry.public
        with public.install(public.folder, name) as folder:
            _require("source_sha256" not in registration and "module_sha256" not in registration,
                     "registration.json artifact digests are assigned by the library")
            record = {
                **registration, "source_sha256": _write(folder, "source.tar", source),
                "module_sha256": _write(folder, "strategy.wasm", module),
            }
            with _at("registration.json"):
                record = _validate("Registration", record, "Registration")
                _registration(record, number, registry.definition["units"])
            _write(folder, "registration.json", _encode(record), "Registration")
            os.mkdir("stages", dir_fd=folder)
            with _directory(folder, "stages") as stages:
                os.fsync(stages)
        return name


def write_conclusion(root, experiment_id, conclusion):
    with _open(root, write=True) as registry:
        _validate("ID", experiment_id, "id")
        public = registry.public
        with _at("conclusion.json"), _directory(public.folder, experiment_id) as folder:
            _require(not _exists(folder, "conclusion.json"), "already written")
            record = _validate("Conclusion", conclusion, "Conclusion")
            first = registry.installed(experiment_id, next(iter(registry.stages)))
            _conclusion(record, experiment_id, first)
            with public.install(folder, "conclusion.json", single=True) as work:
                _write(work, "entry", _encode(record), "Conclusion")


def _install_stage(root, entry, name, result, files=None):
    with _directory(root.folder, entry["id"], create=True) as folder:
        os.fsync(root.folder)
        with _directory(folder, "stages", create=True) as stages:
            os.fsync(stages)
            os.fsync(folder)
            with root.install(stages, name) as child:
                if files is not None:
                    _stage_files(child, result, entry["registration"], files)
                kind = "Result" if files is not None else "Public result"
                _write(child, "result.json", _encode(result), kind)


def _publish_hidden(registry, experiment_id, stage, result, files):
    published, pending = registry.hidden_index()
    if pending:
        number, name = pending
        stored = registry.installed(number, name, private=True)
        entry = registry.validate_publication(number, name, stored, new=False)
        _require(stored["test_number"] == registry.ordinal(number, stored, published), "test_number")
        projection = _projection(stored)
        _install_stage(registry.public, entry, name, projection)
        if pending == (experiment_id, stage):
            return "recovered", projection
        published.append(pending)
    _require("test_number" not in result, "test_number")
    result = {**result, "test_number": registry.ordinal(experiment_id, result, published)}
    result = _validate("Result", result, "Result", hidden=True)
    entry = registry.validate_publication(experiment_id, stage, result)
    _install_stage(registry.private, entry, stage, result, files)
    projection = _projection(result)
    _install_stage(registry.public, entry, stage, projection)
    return "new", projection


def publish_stage(root, registry_id, experiment_id, stage, result=None, files=None, *, private=None):
    """Publish once by key, returning the status and only the public result."""
    with _open(root, write=True, private=private) as registry:
        _require(registry_id == registry.definition["registry_id"], "registry_id")
        _validate("ID", experiment_id, "id")
        hidden = registry.stages[stage]
        if hidden and private is None:
            raise _PrivateError()
        existing = registry.installed(experiment_id, stage)
        if existing:
            if hidden:
                with _private():
                    registry.evidence(experiment_id, stage, existing)
            return "already_public", existing
        if files is None:
            files = {}
        if hidden:
            with _private():
                return _publish_hidden(registry, experiment_id, stage, result, files)
        with _at(f"{experiment_id}/stages/{stage}/result.json"):
            result = _validate("Result", result, "Result")
            entry = registry.validate_publication(experiment_id, stage, result)
        _install_stage(registry.public, entry, stage, result, files)
        return "new", result


def _escape(text):
    return re.sub(r"[\x00-\x1f\x7f-\x9f\u061c\u200e\u200f\u2028-\u202e\u2066-\u2069\ud800-\udfff]",
                  lambda match: ascii(match[0])[1:-1], text)


class _Parser(argparse.ArgumentParser):
    def error(self, message):
        super().error(_escape(message))


def main():
    parser = _Parser(prog="experiments.py", description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("check", help="validate all public files").add_argument("directory", metavar="DIR")
    tree = commands.add_parser("tree", help="show public lineage")
    tree.add_argument("directory", metavar="DIR")
    tree.add_argument("--json", action="store_true", help="include all public records as JSON")
    args = parser.parse_args()
    try:
        if args.command == "check":
            check(args.directory)
            print("ok")
            return
        result = lineage(args.directory)
        if args.json:
            print(json.dumps(result, separators=(",", ":")))
            return
        metric = result["registry"]["headline_metric"]
        row = "{:<6}  {:<6}  {:<17}  {:>8}  {:>10}  {}"
        print(row.format("ID", "Parent", "State", metric, "Difference", "Change"))
        for entry in result["experiments"]:
            registration = entry["registration"]
            print(row.format(entry["id"], registration["parent"] or "-", entry["state"],
                             entry["headline"] or "n/a", entry["difference"] or "n/a",
                             _escape(registration["change"])))
    except ValueError as error:
        parser.exit(1, _escape(str(error)) + "\n")


if __name__ == "__main__":
    main()
