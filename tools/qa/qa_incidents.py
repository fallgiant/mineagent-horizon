"""Opt-in private retention of the native recorder's files from disposable QA games."""
from contextlib import ExitStack
import os
from pathlib import Path
import secrets
import shutil
import stat
import sys

FILES = {"README.md", "incident.json", "level.dat", "timeline.jsonl", "timeline.jsonl.gz"}
DIRECTORY = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW


def _open(stack, name, flags, parent=None):
    fd = os.open(name, flags, 0o600, dir_fd=parent)
    stack.callback(os.close, fd)
    return fd


def _directory(stack, path, create=False):
    # O_NOFOLLOW on the last component alone would trust symlinked parents.
    if path.anchor != "/" or ".." in path.parts:
        raise ValueError("Absolute incident path without traversal required")
    fd = _open(stack, "/", DIRECTORY)
    for part in path.parts[1:]:
        if create:
            try:
                os.mkdir(part, mode=0o700, dir_fd=fd)
            except FileExistsError:
                pass
        fd = _open(stack, part, DIRECTORY, fd)
    return fd


def _copy(source, target, name):
    with ExitStack() as stack:
        before = os.stat(name, dir_fd=source, follow_symlinks=False)
        if not stat.S_ISREG(before.st_mode):
            raise ValueError("Expected regular incident file")
        fd = _open(stack, name, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW, source)
        actual = os.fstat(fd)
        if (not os.path.samestat(before, actual) or actual.st_uid != os.getuid()
                or actual.st_nlink != 1):
            raise ValueError("Changed, linked or foreign incident file")
        out = _open(stack, name, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, target)
        with os.fdopen(fd, "rb", closefd=False) as src, os.fdopen(out, "wb", closefd=False) as dst:
            shutil.copyfileobj(src, dst)


def retain(game):
    """After shutdown, copy recorder files to a new run directory. Never move or delete originals."""
    setting = os.environ.get("MINEAGENT_QA_INCIDENTS")
    if not setting:
        return None
    root = Path(setting)
    if root == game or game in root.parents:
        raise ValueError("Incident destination inside disposable game")
    with ExitStack() as stack:
        try:
            incidents = _directory(stack, game / "mineagent" / "incidents")
        except FileNotFoundError:
            return None
        folders = os.listdir(incidents)
        if not folders:
            return None
        parent = _directory(stack, root, create=True)
        info = os.fstat(parent)
        if info.st_uid != os.getuid() or info.st_mode & 0o077:
            raise ValueError("Expected a private incident destination owned by this user")
        run = "qa-" + secrets.token_hex(12)
        os.mkdir(run, mode=0o700, dir_fd=parent)
        dest = _open(stack, run, DIRECTORY, parent)
        for folder in folders:
            with ExitStack() as sub:
                source = _open(sub, folder, DIRECTORY, incidents)
                names = FILES.intersection(os.listdir(source))
                if not names:
                    continue
                os.mkdir(folder, mode=0o700, dir_fd=dest)
                target = _open(sub, folder, DIRECTORY, dest)
                for name in names:
                    _copy(source, target, name)
        print(f"Retained QA incidents in {root/run}", file=sys.stderr, flush=True)
        return root / run
