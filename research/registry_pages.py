"""Build registry page answers and export a synthetic registry for the demo."""

import argparse
from contextlib import contextmanager, ExitStack
from datetime import UTC, datetime
import fcntl
from functools import wraps
import hashlib
import importlib.util
import os
from pathlib import Path, PureWindowsPath
import stat
import tarfile
import tempfile


SPEC = importlib.util.spec_from_file_location("experiments", Path(__file__).with_name("experiments.py"))
records = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(records)

MAX_HEADERS = 2048
MAX_FILE = 8 * records.MIB
MAX_TOTAL = 16 * records.MIB
MAX_TEXT = 256 * records.KIB


class _Problem(Exception):
    pass


def _request(function):
    @wraps(function)
    def answer(*args, **kwargs):
        try:
            return function(*args, **kwargs)
        except _Problem as problem:
            code, message = problem.args
            return {"error": code, "message": message}
        except records._PrivateError:
            return {"error": "private", "message": "Check the private records, registry ID and owner permissions."}
        except (ValueError, OSError, KeyError, TypeError, RuntimeError, OverflowError, tarfile.TarError):
            return {"error": "invalid", "message": "Check the registry and owner files and try again."}
    return answer


def _now():
    return datetime.now(UTC).strftime("%Y-%m-%dT%H:%M:%SZ")


def _outside_git(path):
    path = Path(path).resolve()
    for folder in (path, *path.parents):
        marker = folder / ".git"
        if marker.is_file() or (marker / "HEAD").exists():
            raise _Problem("unsafe", "Keep real data outside a Git working tree.")


@contextmanager
def _open(root, private):
    with records._open(root, private=private, header_only=True) as book:
        if not book.definition["synthetic"]:
            _outside_git(root)
            if private is not None:
                _outside_git(private)
                _outside_git(Path(private).with_name(_owner_name(book)))
        yield book


def _owner_name(book):
    return "owner-" + book.definition["registry_id"]


@contextmanager
def _folder(parent, name, create=False):
    if parent is None or not records._exists(parent, name):
        if not create:
            yield None
            return
        try:
            os.mkdir(name, 0o700, dir_fd=parent)
        except FileExistsError:
            pass
        os.fsync(parent)
    with records._directory(parent, name) as folder:
        records._owner_only(folder)
        yield folder


def _require_private(book):
    if book.private is None:
        raise _Problem("private", "Open the matching private directory to use this action.")


@contextmanager
def _owner(book, write=False):
    if write:
        _require_private(book)
    if book.private is None:
        yield None
        return
    with _folder(book.private.parent, _owner_name(book), write) as folder:
        if folder is not None:
            for tree in (book.public, book.private):
                if records._identity(folder) in records._ancestors(tree.folder):
                    raise _Problem("unsafe", "Keep the owner directory separate from both record trees.")
            fcntl.flock(folder, fcntl.LOCK_EX if write else fcntl.LOCK_SH)
        yield folder


@contextmanager
def _owner_file(folder, name):
    info = os.stat(name, dir_fd=folder, follow_symlinks=False)
    records._require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and
                     info.st_uid == os.geteuid(), "owner file")
    flags = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK
    with os.fdopen(os.open(name, flags, dir_fd=folder), "rb") as source:
        records._require(os.path.samestat(info, os.fstat(source.fileno())), "file changed")
        yield source


def _read(folder, name):
    if folder is None or not records._exists(folder, name):
        return None
    with _owner_file(folder, name) as source:
        limit = 128 * records.KIB
        data = source.read(limit + 1)
        records._require(len(data) <= limit, "owner file too large")
        value = records._decode(data)
    records._validate("Time", value["time"], "time")
    return value


def _install(folder, name, value):
    work = ".pending"
    if records._exists(folder, work):
        os.unlink(work, dir_fd=folder)
    flags = os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW | os.O_WRONLY
    with os.fdopen(os.open(work, flags, 0o600, dir_fd=folder), "wb") as target:
        if name == "views.jsonl" and records._exists(folder, name):
            with _owner_file(folder, name) as source:
                while line := source.readline(1024):
                    records._require(line.endswith(b"\n"), "view")
                    target.write(line)
        target.write(records._encode(value))
        target.flush()
        os.fsync(target.fileno())
    os.replace(work, name, src_dir_fd=folder, dst_dir_fd=folder)
    os.fsync(folder)


def _validate_review(mark, note):
    if mark not in ("ok", "suspicious", "invalid"):
        raise _Problem("invalid", "Choose a review mark.")
    if not isinstance(note, str) or "\0" in note or len(note.encode()) > records.LENGTHS["Text"]:
        raise _Problem("invalid", "Use a text note of at most 16 KiB.")


def _reviews(owner, name, add=None, *, latest_only=False):
    create = add is not None
    with _folder(owner, "reviews", create) as reviews, _folder(reviews, name, create) as folder:
        if folder is None:
            return []
        result = []
        count = len(set(os.listdir(folder)) - {".pending"})
        first = count if latest_only and count else 1
        for number in range(first, count + 1):
            item = _read(folder, f"{number:04d}.json")
            records._require(item and item.keys() == {"time", "mark", "note"}, "review")
            _validate_review(item["mark"], item["note"])
            result.append(item)
        if add is not None:
            _install(folder, f"{count + 1:04d}.json", add)
            result.append(add)
        return result


def _check_id(book, name):
    records._validate("ID", name, "experiment")
    if not records._exists(book.public.folder, name):
        raise _Problem("missing", "Experiment not found. Choose one from the registry.")


@_request
def review(root, experiment_id, mark, note, *, private=None):
    with _open(root, private) as book:
        _require_private(book)
        _check_id(book, experiment_id)
        book.entry(experiment_id)
        _validate_review(mark, note)
        with _owner(book, write=True) as owner:
            return _reviews(owner, experiment_id, {"mark": mark, "note": note, "time": _now()})


def _status(owner):
    evaluator = _read(owner, "status.json")
    if evaluator is not None:
        records._require(evaluator.keys() == {"time", "state", "experiment", "finished", "total"}, "status")
        records._require(evaluator["state"] in ("idle", "running", "paused", "failed"), "state")
        records._validate("ID?", evaluator["experiment"], "experiment")
        for key in ("finished", "total"):
            records._validate("Count", evaluator[key], key)
        records._require(evaluator["finished"] <= evaluator["total"], "finished")
    paused = _read(owner, "pause.json")
    if paused is not None:
        records._require(paused.keys() == {"time"}, "pause")
    return {"evaluator": evaluator, "paused": paused and paused["time"]}


@_request
def status(root, *, private=None):
    with _open(root, private) as book, _owner(book) as owner:
        return _status(owner)


@_request
def pause(root, *, private=None):
    with _open(root, private) as book, _owner(book, write=True) as owner:
        result = _status(owner)
        if result["paused"] is None:
            result["paused"] = _now()
            _install(owner, "pause.json", {"time": result["paused"]})
        return result


@_request
def resume(root, *, private=None):
    with _open(root, private) as book, _owner(book, write=True) as owner:
        result = _status(owner)
        if result["paused"] is not None:
            os.unlink("pause.json", dir_fd=owner)
            os.fsync(owner)
            result["paused"] = None
        return result


def _index(book, owner, demo=False):
    for name, entry in book.entries.items():
        reviews = _reviews(owner, name, latest_only=True) if owner is not None else []
        entry.update(children=[], review=reviews[-1]["mark"] if reviews else None)
        parent = entry["registration"]["parent"]
        if parent:
            book.entries[parent]["children"].append(name)
    return {"registry": book.definition, "private": book.private is not None and not demo,
            "demo": demo, "experiments": list(book.entries.values())}


@_request
def registry(root, *, private=None):
    with _open(root, private) as book:
        book.scan(False)
        with _owner(book) as owner:
            return _index(book, owner)


def _stage(stage, public, opened=None):
    return {**stage, "public": public, "full": opened if stage["hidden"] else public,
            "opened": opened is not None}


@_request
def open_stage(root, experiment_id, stage, *, private=None):
    with _open(root, private) as book:
        _require_private(book)
        _check_id(book, experiment_id)
        if not book.stages.get(stage) or not (public := book.installed(experiment_id, stage)):
            raise _Problem("missing", "Choose a published hidden stage.")
        with records._private():
            full = book.evidence(experiment_id, stage, public)
            book.validate_publication(experiment_id, stage, full, new=False)
        if not book.definition["synthetic"]:
            with _owner(book, write=True) as owner:
                _install(owner, "views.jsonl", {"experiment": experiment_id, "stage": stage, "time": _now()})
        return _stage({"name": stage, "hidden": True}, public, full)


def _pax_path(data):
    """Accept Git archive metadata without allowing size or sparse overrides."""
    path = None
    while data:
        length, separator, _ = data[:6].partition(b" ")
        records._require(separator and length.isdigit(), "PAX length")
        end = int(length)
        records._require(len(length) + 3 < end <= len(data) and data[end - 1] == 10, "PAX record")
        key, equals, value = data[len(length) + 1:end - 1].partition(b"=")
        records._require(equals and key in (b"comment", b"mtime", b"path"), "PAX field")
        if key == b"path":
            records._require(path is None, "duplicate path")
            path = value.decode()
        data = data[end:]
    return path


def _files(data):
    files, seen = [], set()
    offset = total = 0
    extended = None
    block = tarfile.BLOCKSIZE
    for _ in range(MAX_HEADERS + 1):
        header = data[offset:offset + block]
        if header == bytes(block):
            records._require(extended is None and not any(memoryview(data)[offset:]), "end of archive")
            return files
        member = tarfile.TarInfo.frombuf(header, "utf-8", "strict")
        size = member.size
        start = offset + block
        offset = start + (size + block - 1) // block * block
        records._require(0 <= size <= MAX_FILE and offset <= len(data), "member size")
        if member.type in (tarfile.XGLTYPE, tarfile.XHDTYPE):
            records._require(extended is None and size <= 16 * records.KIB, "PAX header")
            extended = _pax_path(data[start:start + size])
            records._require(member.type != tarfile.XGLTYPE or extended is None, "global path")
            continue
        name = member.name if extended is None else extended
        extended = None
        if member.isdir():
            name = name.removesuffix("/")
        records._require(not PureWindowsPath(name).drive and "\\" not in name and "\0" not in name
                         and all(part not in ("", ".", "..") for part in name.split("/"))
                         and name not in seen, "source path")
        seen.add(name)
        if member.isdir() and size == 0:
            continue
        records._require(member.type in (tarfile.REGTYPE, tarfile.AREGTYPE), "source file")
        total += size
        records._require(total <= MAX_TOTAL, "source total")
        text = None
        if size <= MAX_TEXT:
            content = data[start:start + size]
            if b"\0" not in content:
                try:
                    text = content.decode()
                except UnicodeDecodeError:
                    pass
        files.append({"path": name, "size": size, "text": text})
    raise ValueError("too many source files")


def _source(book, name):
    if name is None:
        return []
    with records._directory(book.public.folder, name) as folder:
        data = records._read(folder, "source.tar")
    expected = book.entries[name]["registration"]["source_sha256"]
    records._require(hashlib.sha256(data).hexdigest() == expected, "source digest")
    return _files(data)


def _detail(book, entry, reviews, demo=False):
    name = entry["id"]
    stages = []
    for stage in book.definition["stages"]:
        public = entry["stages"].get(stage["name"])
        opened = book.hidden.get((name, stage["name"])) if demo and public else None
        stages.append(_stage(stage, public, opened))
    return {"entry": entry, "stages": stages, "source": _source(book, name),
            "parent_source": _source(book, entry["registration"]["parent"]), "reviews": reviews}


@_request
def experiment(root, experiment_id, *, private=None):
    with _open(root, private) as book:
        _check_id(book, experiment_id)
        book.line(experiment_id)
        parent = book.entries[experiment_id]["registration"]["parent"]
        if parent:
            with records._stages(book.public, experiment_id) as stages:
                present = set(os.listdir(stages)) if stages is not None else set()
            for stage, hidden in book.stages.items():
                if not hidden and stage in present:
                    book.entries[parent]["stages"][stage] = book.installed(parent, stage)
        with records._directory(book.public.folder, experiment_id) as folder:
            entry = book.experiment(folder, experiment_id, False)
        later = list(book.ids())[int(experiment_id[1:]):]
        children = [name for name in later if book.entry(name)["registration"]["parent"] == experiment_id]
        with _owner(book) as owner:
            reviews = _reviews(owner, experiment_id) if private is not None else None
        entry.update(children=children, review=reviews[-1]["mark"] if reviews else None)
        return _detail(book, entry, reviews)


@_request
def _export(root, private, output):
    with _open(root, private) as book, ExitStack() as stack:
        if not book.definition["synthetic"]:
            raise _Problem("unsafe", "Only synthetic registries can be exported.")
        destination = records._Root(stack, output)
        records._separate(book.public, destination)
        if book.private is not None:
            records._separate(book.private, destination)
        records._require(not records._exists(destination.parent, destination.name), "new directory")
        book.scan(True)
        if book.private is not None:
            with records._private():
                book.scan_private()
        index = _index(book, None, demo=True)
        with tempfile.TemporaryDirectory(dir=output.parent) as directory:
            target = Path(directory)
            (target / "experiment").mkdir()
            for entry in index["experiments"]:
                detail = _detail(book, entry, None, demo=True)
                (target / "experiment" / (entry["id"] + ".json")).write_bytes(records._encode(detail))
            (target / "registry.json").write_bytes(records._encode(index))
            (target / "status.json").write_bytes(records._encode(_status(None)))
            target.rename(output)


class _Parser(argparse.ArgumentParser):
    def error(self, message):
        self.exit(2, "Check the export arguments with --help.\n")


def main():
    parser = _Parser(prog="registry_pages.py", description=__doc__)
    parser.add_argument("registry", type=Path)
    parser.add_argument("--private", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    result = _export(args.registry, args.private, args.out)
    if result:
        parser.exit(1, result["message"] + "\n")


if __name__ == "__main__":
    main()
