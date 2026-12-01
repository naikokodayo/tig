# SPDX-License-Identifier: GPL-3.0-or-later
"""Run the installed picker, or the frozen wrapper with its tig first on PATH."""

import fcntl
import os
from pathlib import Path
import select
import signal
import struct
import subprocess
import sys
import termios
import time

picker = Path(sys.argv[1]).resolve()
root = Path(sys.argv[2]).resolve()
c_wrapper = len(sys.argv) == 4
root.mkdir()
home, repo, empty, xdg = [root / name for name in ("home", "repo", "empty", "xdg")]
for path in (home, repo, empty, xdg / "tig"):
    path.mkdir(parents=True)

env = {
    "PATH": (sys.argv[3] + ":" if c_wrapper else str(picker.parent) + ":") + os.environ["PATH"],
    "HOME": str(home),
    "XDG_CONFIG_HOME": str(xdg),
    "GIT_CONFIG_NOSYSTEM": "1",
    "GIT_AUTHOR_DATE": "2025-01-01T00:00:00+00:00",
    "GIT_COMMITTER_DATE": "2025-01-01T00:00:00+00:00",
    "TIGRC_SYSTEM": "",
    "TERM": "xterm-256color",
    "LC_ALL": "C",
}

def git(cwd, *args):
    return subprocess.check_output(
        ["git", "-c", "user.name=Tester", "-c", "user.email=t@example.org", *args],
        cwd=cwd, env=env,
    )

git(repo, "init", "-q", "-b", "main", "--object-format=sha1")
for subject in ("first-pick", "second-pick"):
    (repo / "path with spaces").write_text(subject)
    git(repo, "add", "--", "path with spaces")
    git(repo, "commit", "-qm", subject)
first, second = [git(repo, "rev-parse", rev) for rev in ("HEAD~1", "HEAD")]
(home / ".tigrc").write_text("bind main <Enter> quit\n")
(xdg / "tig" / "config").write_text("bind main q move-down\n")
worktree = root / "work tree"
git(repo, "worktree", "add", "-q", "--detach", str(worktree), "HEAD")
superproject = root / "super"
superproject.mkdir()
git(superproject, "init", "-q")
git(superproject, "-c", "protocol.file.allow=always", "submodule", "add", "-q", str(repo), "sub dir")
raw = git(repo, "log", "--pretty=raw", "-1")
script = root / "select-script"
script.write_text("<Enter>\n")
custom = root / "custom-tigrc"
custom.write_text("bind main x quit\n")

def run(name, cwd, expected, args=(), marker=None, key=b"\r", stdin=None, extra=None,
        executable=picker, pick=True, diagnostic=None, followup=()):
    evidence = root / name
    evidence.mkdir()
    master, slave = os.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 100, 0, 0))
    before = termios.tcgetattr(slave)
    supervisor = os.fork()
    if supervisor == 0:
        os.close(master)
        os.setsid()
        fcntl.ioctl(slave, termios.TIOCSCTTY, 0)
        child = os.fork()
        if child == 0:
            os.chdir(cwd)
            if stdin is None:
                os.dup2(slave, 0)
            else:
                read_fd, write_fd = os.pipe()
                os.write(write_fd, stdin)
                os.close(write_fd)
                os.dup2(read_fd, 0)
                os.close(read_fd)
            os.dup2(os.open(evidence / "stdout", os.O_WRONLY | os.O_CREAT, 0o600), 1)
            err = os.open(evidence / "stderr", os.O_WRONLY | os.O_CREAT, 0o600)
            # With a tty on stdin the C wrapper sends curses traffic to its stderr.
            os.dup2(slave if c_wrapper and marker and stdin is None else err, 2)
            os.execve(executable, [executable, *args], dict(env, **(extra or {})))
        _, status = os.waitpid(child, 0)
        (evidence / "wait").write_text(f"{status}\n")
        after = termios.tcgetattr(slave)
        (evidence / "termios").write_text(f"{before!r}\n{after!r}\n")
        os._exit(0)

    screen = bytearray()
    actions = [(marker, key), *followup] if marker else []
    offset = 0
    os.set_blocking(master, False)
    deadline = time.monotonic() + 10
    while True:
        if select.select([master], [], [], 0.05)[0]:
            try:
                screen.extend(os.read(master, 65536))
            except BlockingIOError:
                pass
        if actions:
            target, input_bytes = actions[0]
            at = screen.find(target, offset)
            if at >= 0:
                offset = at + len(target)
                if input_bytes:
                    os.write(master, input_bytes)
                actions.pop(0)
        if os.waitpid(supervisor, os.WNOHANG)[0]:
            break
        if time.monotonic() > deadline:
            os.killpg(supervisor, signal.SIGKILL)
            os.waitpid(supervisor, 0)
            (evidence / "tty").write_bytes(screen)
            raise AssertionError(f"{name}: timed out")
    try:
        while chunk := os.read(master, 65536):
            screen.extend(chunk)
    except OSError:
        pass
    (evidence / "tty").write_bytes(screen)
    os.close(master)
    os.close(slave)
    out = (evidence / "stdout").read_bytes()
    err = (evidence / "stderr").read_bytes()
    status = int((evidence / "wait").read_text())
    restored = len(set((evidence / "termios").read_text().splitlines())) == 1
    assert restored and out == expected, (name, restored, out)
    assert status == (256 if pick and not expected else 0), (name, status, err)
    if diagnostic is not None:
        assert err == diagnostic, (name, err)
    if marker:
        assert not actions and b"\x1b[?1049l" in screen, name
    if expected:
        assert expected.rstrip() not in err, (name, err)
    print(f"{name}: wait={status} stdout={len(out)} stderr={len(err)} tty={len(screen)} termios=restored")

run("select", repo, second, marker=b"second-pick", diagnostic=b"")
run("cancel", repo, b"", marker=b"second-pick", key=b"q",
    diagnostic=None if c_wrapper else b"\n")
run("no-repo", empty, b"", diagnostic=b"tig: Not a git repository\n")
run("bad-revision", repo, b"", ("absent-revision",),
    diagnostic=b"tig: No revisions match the given arguments.\n")
run("bad-directory", repo, b"", ("-C", "missing"),
    diagnostic=b"tig: Failed to change directory to missing\n")
run("git-args", empty, first, ("-C", str(repo), "HEAD~1", "--max-count=1", "--", "path with spaces"),
    marker=b"first-pick")
run("initial-line", repo, first, ("+2",), marker=b"first-pick")
run("worktree", worktree, second, marker=b"second-pick")
run("submodule", superproject, second, ("-C", "sub dir"), marker=b"second-pick")
run("raw", repo, second, ("--pretty=raw",), marker=b"second-pick", stdin=raw)
run("git-stdin", repo, first, ("--stdin",), marker=b"first-pick", stdin=b"HEAD~1\n")
run("scripted", repo, b"", extra={"TIG_SCRIPT": str(script), "TIG_NO_DISPLAY": ""}, diagnostic=b"\n")
run("custom-config", repo, b"", marker=b"second-pick", key=b"x", extra={"TIGRC_USER": str(custom)})
run("picker-pager", empty, b"", marker=b"pager-input", key=b"q", stdin=b"pager-input\n",
    diagnostic=b"\n")
run("git-binding", repo, b"", marker=b"second-pick", extra={
    "GIT_CONFIG_COUNT": "1", "GIT_CONFIG_KEY_0": "tig.bind.main", "GIT_CONFIG_VALUE_0": "<Enter> quit",
})
if not c_wrapper:
    run("compatibility", repo, second, marker=b"second-pick",
        executable=Path(__file__).resolve().parents[2] / "contrib/tig-pick")
    run("ordinary", repo, b"", marker=b"second-pick", key=b"q", pick=False,
        executable=picker.with_name("tig"), diagnostic=b"", extra={"TIGRC_USER": ""})
    run("ordinary-pager", empty, b"", marker=b"pager-input", key=b"q", stdin=b"pager-input\n",
        executable=picker.with_name("tig"), diagnostic=b"", pick=False)
    editor = root / "editor"
    editor.write_text("#!/bin/sh\ntest -t 0 && test -t 1 && test -t 2 || exit 2\n"
                      "printf 'editor-tty-ready\\n'\n")
    editor.chmod(0o700)
    run("ordinary-editor", repo, b"", ("grep", "second-pick"), marker=b"second-pick",
        key=b"e", followup=((b"editor-tty-ready", b""), (b"\x1b[?1049h", b"q")), pick=False,
        executable=picker.with_name("tig"), diagnostic=b"",
        extra={"TIGRC_USER": "", "TIG_EDITOR": str(editor)})
(repo / "untracked").touch()
run("local-changes", repo, b"0" * 40 + b"\n", marker=b"Untracked")
