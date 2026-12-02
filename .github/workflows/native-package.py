# SPDX-License-Identifier: GPL-3.0-or-later
"""Build, test and smoke-test a native release candidate in an isolated directory."""

import errno
import hashlib
import os
from pathlib import Path
import platform
import shutil
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[2]
PRODUCTS = ("tig", "tig-pick")
RUST = "1.97.0"


def check(condition, message):
    if not condition:
        raise RuntimeError(message)


def output(*args):
    return subprocess.check_output(args, text=True).strip()


def products(root, windows):
    suffix = ".exe" if windows else ""
    return [root / "bin" / (name + suffix) for name in PRODUCTS]


def check_binary(path, target):
    arm = target.startswith("aarch64-")
    check(path.is_file(), f"Missing product: {path}")
    if target.endswith("-apple-darwin"):
        arch = output("lipo", "-archs", path)
        check(arch == ("arm64" if arm else "x86_64"), f"{path}: Mach-O {arch}")
    elif target.endswith("-unknown-linux-gnu"):
        with path.open("rb") as binary:
            header = binary.read(20)
        check(header.startswith(b"\x7fELF\x02\x01") and
              int.from_bytes(header[18:20], "little") == (183 if arm else 62),
              f"{path}: unexpected ELF header")
    else:
        with path.open("rb") as binary:
            header = binary.read(64)
            check(header.startswith(b"MZ"), f"{path}: missing DOS header")
            binary.seek(int.from_bytes(header[60:64], "little"))
            check(binary.read(4) == b"PE\0\0" and
                  int.from_bytes(binary.read(2), "little") == (0xAA64 if arm else 0x8664),
                  f"{path}: unexpected PE header")
    check(os.access(path, os.X_OK), f"{path}: missing executable permission")


def posix_smoke(binary, fixture, evidence, env, key):
    import pty
    import select
    import signal
    import termios
    import time

    transcript = evidence / f"{binary.name}.pty"
    picked = evidence / "tig-pick.stdout"
    pid, terminal = pty.fork()
    if pid == 0:
        try:
            termios.tcsetwinsize(0, (24, 100))
            os.chdir(fixture)
            if key == b"\r":
                with picked.open("wb") as result:
                    os.dup2(result.fileno(), 1)
            os.execve(binary, [binary], env)
        finally:
            os._exit(127)
    deadline = time.monotonic() + 20
    screen = bytearray()
    sent = False
    status = None
    try:
        with transcript.open("wb") as log:
            while time.monotonic() < deadline:
                if select.select([terminal], [], [], 0.1)[0]:
                    try:
                        chunk = os.read(terminal, 65536)
                    except OSError as error:
                        if error.errno != errno.EIO:
                            raise
                        chunk = b""
                    log.write(chunk)
                    screen.extend(chunk)
                    if not sent and b"release-smoke-commit" in screen:
                        os.write(terminal, key)
                        sent = True
                done, result = os.waitpid(pid, os.WNOHANG)
                if done:
                    status = result
                    break
        check(status is not None, f"{binary}: PTY timed out; see {transcript}")
        check(sent and os.waitstatus_to_exitcode(status) == 0,
              f"{binary}: PTY smoke failed; see {transcript}")
    finally:
        if status is None:
            try:
                os.killpg(pid, signal.SIGKILL)
            except ProcessLookupError:
                os.kill(pid, signal.SIGKILL)
            os.waitpid(pid, 0)
        os.close(terminal)


def smoke(unpacked, work, evidence, windows):
    fixture = work / "fixture"
    home = work / "home"
    fixture.mkdir()
    home.mkdir()
    env = {key: value for key, value in os.environ.items()
           if not key.upper().startswith(("GIT_", "TIG_"))}
    env.update(HOME=str(home), USERPROFILE=str(home), XDG_CONFIG_HOME=str(home),
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=str(home / ".gitconfig"),
               TERM="xterm-256color")

    def git(*args):
        return subprocess.check_output(["git", *args], cwd=fixture, env=env)

    git("init", "-q")
    git("-c", "user.name=Smoke", "-c", "user.email=smoke@example.invalid",
        "commit", "--allow-empty", "-qm", "release-smoke-commit")
    oid = git("rev-parse", "HEAD").strip()
    tig, pick = products(unpacked, windows)
    if windows:
        hook = ROOT / "tools/compat/native-conpty.ps1"
        check(hook.is_file(), f"Windows acceptance requires the ConPTY driver: {hook}")
        subprocess.run(["pwsh", "-NoProfile", "-NonInteractive", "-File", hook,
                        tig, pick, fixture, evidence], env=env, check=True, timeout=60)
        for name in PRODUCTS:
            transcript = evidence / f"{name}.pty"
            check(b"release-smoke-commit" in transcript.read_bytes(),
                  f"Missing commit in ConPTY transcript: {transcript}")
    else:
        posix_smoke(tig, fixture, evidence, env, b"q")
        posix_smoke(pick, fixture, evidence, env, b"\r")
    pick_stdout = (evidence / "tig-pick.stdout").read_bytes()
    endings = (b"\n", b"\r\n") if windows else (b"\n",)
    check(any(pick_stdout == oid + ending for ending in endings),
          "tig-pick must print exactly one selected commit line")


def main():
    target = os.environ["TIG_TARGET"]
    windows = target.endswith("-pc-windows-msvc")
    system, arch = {
        "apple-darwin": ("Darwin", {"arm64": "ARM64", "x86_64": "X64"}),
        "unknown-linux-gnu": ("Linux", {"aarch64": "ARM64", "x86_64": "X64"}),
        "pc-windows-msvc": ("Windows", {"ARM64": "ARM64", "AMD64": "X64"}),
    }[target.split("-", 1)[1]]
    expected = "ARM64" if target.startswith("aarch64-") else "X64"
    check(platform.system() == system and arch.get(platform.machine()) == expected
          and os.environ["RUNNER_ARCH"] == expected,
          f"{target}: unexpected {platform.system()} {platform.machine()} runner")
    if system == "Darwin":
        translated = subprocess.run(["sysctl", "-n", "sysctl.proc_translated"],
                                    text=True, capture_output=True, check=False)
        check(translated.stdout.strip() != "1", "Rosetta cannot pass native acceptance")

    os.chdir(ROOT)
    temp = Path(os.environ["RUNNER_TEMP"]).resolve()
    evidence = temp / "tig-native-evidence"
    evidence.mkdir(exist_ok=True)
    toolchain = f"{RUST}-{target}"
    subprocess.run(["rustup", "toolchain", "install", toolchain, "--profile", "minimal"], check=True)
    os.environ["RUSTC"] = output("rustup", "which", "--toolchain", toolchain, "rustc")
    os.environ["RUSTDOC"] = output("rustup", "which", "--toolchain", toolchain, "rustdoc")
    compiler = output(os.environ["RUSTC"], "-vV")
    check(f"host: {target}" in compiler.splitlines(), f"Wrong Rust host:\n{compiler}")
    (evidence / "native.txt").write_text(
        f"{platform.platform()}\nrunner={expected}\ntarget={target}\n"
        f"commit={output('git', 'rev-parse', 'HEAD')}\n{compiler}\n", encoding="utf-8")

    with tempfile.TemporaryDirectory(prefix="tig-native-", dir=temp) as directory:
        work = Path(directory)
        install = work / "install"
        cargo = [output("rustup", "which", "--toolchain", toolchain, "cargo")]
        subprocess.run([*cargo, "fetch", "--locked", "--target", target], check=True)
        subprocess.run([*cargo, "test", "--locked", "--offline", "--release",
                        "--target", target], check=True)
        subprocess.run([*cargo, "install", "--locked", "--offline", "--path", ".",
                        "--bin", "tig", "--bin", "tig-pick", "--target", target,
                        "--root", install], check=True)

        package = work / "package"
        (package / "bin").mkdir(parents=True)
        for binary in products(install, windows):
            check_binary(binary, target)
            shutil.copy2(binary, package / "bin")
        for name in ("COPYING", "COPYING.GPL-3.0", "tigrc"):
            shutil.copy2(ROOT / name, package)
        shutil.copytree(ROOT / "doc", package / "doc")

        version = output(products(install, windows)[0], "--version")
        prefix = "tig version "
        check(version.startswith(prefix), f"Unexpected version: {version}")
        # The Cargo package version is embedded in the executable and controls the archive name.
        number = version.removeprefix(prefix)
        check(number and all(char.isascii() and (char.isalnum() or char in ".-+") for char in number),
              f"Unsafe archive version: {number}")
        archive = Path(shutil.make_archive(str(work / f"tig-{number}-{target}"),
                                          "zip" if windows else "gztar", package))
        unpacked = work / "unpacked"
        shutil.unpack_archive(archive, unpacked)
        for binary in products(unpacked, windows):
            check_binary(binary, target)
        check(output(products(unpacked, windows)[0], "--version") == version,
              "Installed and unpacked Tig versions differ")
        smoke(unpacked, work, evidence, windows)

        subprocess.run([*cargo, "uninstall", "--root", install,
                        "--bin", "tig", "--bin", "tig-pick", "tig"], check=True)
        check(not any(binary.exists() for binary in products(install, windows)),
              "Cargo left installed products behind")
        with archive.open("rb") as contents:
            digest = hashlib.file_digest(contents, "sha256").hexdigest()
        dist = temp / "tig-native-dist"
        dist.mkdir()
        (dist / f"{archive.name}.sha256").write_text(
            f"{digest}  {archive.name}\n", encoding="ascii", newline="\n")
        shutil.move(archive, dist)


if __name__ == "__main__":
    main()
