# SPDX-License-Identifier: GPL-3.0-or-later
import errno
import fcntl
import os
from pathlib import Path
import pty
import select
import struct
import subprocess
import sys
import termios
import time

binary = Path(sys.argv[1]).resolve()
root = Path(sys.argv[2]).resolve()
root.mkdir()
repo = root / "repo"
repo.mkdir()
home = root / "home"
home.mkdir()
env = dict(os.environ, HOME=str(home), GIT_CONFIG_NOSYSTEM="1", TIG_NO_DISPLAY="", TIGRC_SYSTEM="", TERM="xterm-256color", LINES="16", COLUMNS="80")
for key in ["TIG_SCRIPT", "TIGRC_USER", "XDG_CONFIG_HOME"]:
    env.pop(key, None)
def git(*args):
    return subprocess.check_output(["git", "-C", repo, *args], env=env, text=True).strip()

git("init", "-q", "-b", "main")
git("config", "user.email", "test@example.invalid")
git("config", "user.name", "Test")
for subject in ["old alpha", "middle Beta", "new gamma"]:
    git("commit", "--allow-empty", "-qm", subject)
middle = git("rev-parse", "HEAD^")

def run(steps, config=None, stdin_script=False, redirected_input=None):
    vars = env.copy()
    conf = home / "test.tigrc"
    if config is not None:
        conf.write_text(config)
        vars["TIGRC_USER"] = str(conf)
    script = root / "steps"
    script.write_text(steps)
    vars["TIG_SCRIPT"] = "" if stdin_script else str(script)
    pid, fd = pty.fork()
    if not pid:
        try:
            fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", 16, 80, 0, 0))
            if stdin_script or redirected_input is not None:
                if stdin_script:
                    file = script
                else:
                    file = root / "input"
                    file.write_bytes(redirected_input)
                inp = os.open(file, os.O_RDONLY)
                os.dup2(inp, 0)
                os.close(inp)
            os.chdir(repo)
            os.execve(binary, [str(binary)], vars)
        except BaseException as error:
            print(error, file=sys.stderr)
            os._exit(127)
    output = b""
    deadline = time.monotonic() + 5
    while True:
        wait = deadline - time.monotonic()
        if wait <= 0 or not select.select([fd], [], [], wait)[0]:
            os.kill(pid, 9)
            os.waitpid(pid, 0)
            raise AssertionError(f"timed out reading {steps!r}: {output!r}")
        try:
            data = os.read(fd, 4096)
        except OSError as error:
            if error.errno != errno.EIO:
                raise
            break
        if not data:
            break
        output += data
    os.close(fd)
    _, status = os.waitpid(pid, 0)
    assert os.waitstatus_to_exitcode(status) == 0, output
    assert not output, output

def save(name, view=False):
    return f":save-{'view' if view else 'display'} {root / name}\n"

run("<Enter>\n" + save("yes", True) + ":quit\n")
assert (root / "yes").read_text().startswith("View: diff\n")
run("<Enter>\n" + save("no", True) + ":quit\n", "set focus-child = no\n")
assert (root / "no").read_text().startswith("View: main\n")
run(":set ignore-case = smart-case\n/beta<Enter>\n" + save("found") + ":find-prev\n" + save("previous") + ":quit\n", stdin_script=True)
for name in ["found", "previous"]:
    assert middle in (root / name).read_text()
run(save("pager") + ":quit\n", redirected_input=b"pager input\n")
assert (root / "pager").read_text().startswith("pager input\n")
run(":!/bin/echo %(repo:head) %(repo:head-id) %(repo:is-inside-work-tree)\n" + save("repo-vars") + ":quit\n")
assert (root / "repo-vars").read_text().startswith("main " + git("rev-parse", "HEAD") + " true\n")
write = root / "confirmed"
steps = f':exec ?/usr/bin/touch "{write}"\nn\n:quit\n'
run(steps)
assert not write.exists()
run(steps.replace("\nn\n", "\ny\n"))
assert write.is_file()
A, B = root / "a.config", root / "b.config"
run(f":save-options {A}\n:quit\n", "set tab-size = 9\n")
run(f":save-options {B}\n:quit\n", A.read_text())
assert A.read_bytes() == B.read_bytes()
for name, location in [("legacy", home / ".tigrc"), ("xdg", home / ".config/tig/config")]:
    location.parent.mkdir(parents=True, exist_ok=True)
    marker = root / name
    location.write_text(f'bind generic <F1> @/usr/bin/touch "{marker}"\n')
    run("<F1>\n:quit\n")
    assert marker.is_file()

print("focus yes/no, smart-case search, stdin script priority, separate pager, repository variables, confirmation, options round-trip, and user config precedence passed")
