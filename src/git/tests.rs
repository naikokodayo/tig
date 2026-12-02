// SPDX-License-Identifier: GPL-2.0-or-later
use super::*;
use crate::cli;
use std::{
    fs,
    io::Write,
    os::unix::ffi::OsStrExt,
    sync::{mpsc, Arc},
    time::Duration,
};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let output = Command::new("mktemp")
            .args(["-d", "/tmp/tig-c01.XXXXXXXX"])
            .output()
            .unwrap();
        Self(
            as_path(checked(output).unwrap())
                .unwrap()
                .canonicalize()
                .unwrap(),
        )
    }

    fn git(&self, args: &[&str]) -> Vec<u8> {
        checked(
            Context::new(self.0.clone())
                .command(args, false)
                .output()
                .unwrap(),
        )
        .unwrap()
    }

    fn init(&self) {
        self.git(&["init", "-q"]);
        self.git(&[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "initial",
            "--allow-empty",
        ]);
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn discovery_and_alias_preserve_cwd_and_worktree() {
    let base = Fixture::new();
    assert_eq!(Repo::discover(&base.0).unwrap(), None);
    base.init();
    let name = OsStr::from_bytes(b"linked\nname");
    let linked = base.0.join(name);
    checked(
        Context::new(base.0.clone())
            .command(
                [
                    OsStr::new("worktree"),
                    OsStr::new("add"),
                    OsStr::new("--detach"),
                    linked.as_os_str(),
                ],
                false,
            )
            .output()
            .unwrap(),
    )
    .unwrap();
    let linked = linked.canonicalize().unwrap();
    let nested = linked.join("nested");
    fs::create_dir(&nested).unwrap();

    let result = Repo::discover(&nested).unwrap().unwrap();
    assert_eq!(result.work_tree, Some(linked.clone()));
    assert!(result.git_dir.starts_with(base.0.join(".git/worktrees")));
    assert!(!result.bare);

    let launch = cli::parse(["-C", "missing"].map(OsString::from), true).unwrap();
    assert!(launch.context(&base.0).is_err());
    let launch = cli::parse(
        [
            OsString::from("-C"),
            name.to_owned(),
            "-C".into(),
            "nested".into(),
        ],
        true,
    )
    .unwrap();
    assert_eq!(launch.context(&base.0).unwrap().cwd, nested);

    let alias = Context::from_invocation(linked.clone(), Some(OsStr::new("nested/"))).unwrap();
    let mut cmd = alias.command(["rev-parse", "--show-prefix"], false);
    cmd.env("GIT_DIR", &result.git_dir);
    assert_eq!(cmd.get_current_dir(), Some(nested.as_path()));
    assert_eq!(checked(cmd.output().unwrap()).unwrap(), b"nested/\n");
    let expected = base.git(&["show-ref", "--head", "--dereference"]);
    let refs = Context::new(base.0.clone()).refs().unwrap();
    let serialized: Vec<_> = refs
        .iter()
        .flat_map(|r| [&r.oid[..], b" ", r.name.as_bytes(), b"\n"].concat())
        .collect();
    assert_eq!(serialized, expected);
}

#[test]
fn bare_and_submodule_discovery() {
    let base = Fixture::new();
    base.init();
    base.git(&["init", "--bare", "bare"]);
    let bare_dir = base.0.join("bare");
    let bare = Repo::discover(&bare_dir).unwrap().unwrap();
    assert_eq!(
        bare,
        Repo {
            git_dir: bare_dir,
            work_tree: None,
            bare: true
        }
    );
    let source = Fixture::new();
    source.init();
    checked(
        Context::new(base.0.clone())
            .command(
                [
                    OsStr::new("-c"),
                    OsStr::new("protocol.file.allow=always"),
                    OsStr::new("submodule"),
                    OsStr::new("add"),
                    source.0.as_os_str(),
                    OsStr::new("sub"),
                ],
                false,
            )
            .output()
            .unwrap(),
    )
    .unwrap();
    let sub = Repo::discover(&base.0.join("sub")).unwrap().unwrap();
    assert_eq!(sub.work_tree, Some(base.0.join("sub")));
    assert_eq!(sub.git_dir, base.0.join(".git/modules/sub"));
}

#[test]
fn literal_paths_and_nul_frames_are_byte_exact() {
    let fixture = Fixture::new();
    fixture.git(&["init", "-q"]);
    let context = Context::new(fixture.0.clone());
    let path = OsStr::from_bytes(b":(glob)-*\xff\n");
    let dash = OsStr::new("--all");
    for name in [dash, OsStr::new("other")] {
        fs::write(fixture.0.join(name), b"").unwrap();
    }
    fixture.git(&["add", "--", "."]);
    // APFS rejects invalid UTF-8 filenames. The Git index can still contain them.
    let oid = fixture.git(&["hash-object", "-w", "/dev/null"]);
    let oid = oid.strip_suffix(b"\n").unwrap();
    let mut index = context
        .command(["update-index", "-z", "--index-info"], false)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = index.stdin.take().unwrap();
    for part in [b"100644 ", oid, b"\t", path.as_bytes(), b"\0"] {
        input.write_all(part).unwrap();
    }
    drop(input);
    assert!(index.wait().unwrap().success());
    let output = checked(
        context
            .literal_path_command(["ls-files", "-z"], [path, dash])
            .output()
            .unwrap(),
    )
    .unwrap();
    let mut records = Vec::new();
    let mut frames = NulFrames::default();
    for chunk in output.chunks(2) {
        frames.push(chunk, |record| records.push(record.to_vec()));
    }
    frames.finish().unwrap();
    assert_eq!(records, [dash.as_bytes(), path.as_bytes()]);
    let mut truncated = NulFrames::default();
    truncated.push(b"partial", |_| panic!("premature frame"));
    assert_eq!(
        truncated.finish().unwrap_err().kind(),
        io::ErrorKind::UnexpectedEof
    );
}

#[test]
fn read_events_keep_output_status_and_request_identity() {
    let (send, receive) = mpsc::sync_channel(2);
    let (wake, woken) = mpsc::channel();
    let mut command = Command::new("sh");
    command.args(["-c", "printf '\\377data'; printf '\\376error' >&2; exit 47"]);
    let _process = ReadProcess::spawn(
        42,
        command,
        send,
        Arc::new(move || {
            wake.send(()).unwrap();
        }),
    )
    .unwrap();
    let mut output = Vec::new();
    let mut events = 0;
    loop {
        let event = receive.recv_timeout(Duration::from_secs(5)).unwrap();
        events += 1;
        assert_eq!(event.request_id, 42);
        match event.kind {
            ReadEventKind::Batch(bytes) => output.extend(bytes),
            ReadEventKind::Finished(result) => {
                assert_eq!(result.status.code(), Some(47));
                assert_eq!(result.stderr, b"\xfeerror");
                break;
            }
            ReadEventKind::Error(error) => panic!("{error}"),
        }
    }
    assert_eq!(output, b"\xffdata");
    for _ in 0..events {
        woken.recv_timeout(Duration::from_secs(5)).unwrap();
    }
}

#[test]
fn cancel_reaps_git_with_an_undrained_channel() {
    let fixture = Fixture::new();
    fixture.init();
    let (send, receive) = mpsc::sync_channel(1);
    let (wake, woken) = mpsc::channel();
    let mut command = Command::new("sh");
    command.current_dir(&fixture.0).args([
        "-c",
        concat!(
            "printf '%s\\n' $$; while [ ! -e start ]; do sleep 0.01; done; ",
            "exec git -c 'alias.stream=!git log --format=%B; ",
            "while :; do printf row; done' stream"
        ),
    ]);
    let mut process = ReadProcess::spawn(
        7,
        command,
        send,
        Arc::new(move || {
            wake.send(()).unwrap();
        }),
    )
    .unwrap();
    let ReadEventKind::Batch(first) = receive.recv_timeout(Duration::from_secs(5)).unwrap().kind
    else {
        panic!("expected PID batch")
    };
    let pid: libc::pid_t = std::str::from_utf8(&first).unwrap().trim().parse().unwrap();
    woken.recv_timeout(Duration::from_secs(5)).unwrap();
    fs::write(fixture.0.join("start"), []).unwrap();
    woken.recv_timeout(Duration::from_secs(5)).unwrap();
    // The sole queue slot is occupied, and the alias continues generating output.
    process.cancel();
    // SAFETY: signal zero only tests the PID.
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
    assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
    assert!(matches!(
        receive.try_recv().unwrap().kind,
        ReadEventKind::Batch(_)
    ));
    assert!(matches!(
        receive.try_recv(),
        Err(mpsc::TryRecvError::Disconnected)
    ));
}

#[test]
fn drop_cancels_before_the_first_output_byte() {
    let fixture = Fixture::new();
    let (send, receive) = mpsc::sync_channel(1);
    let mut command = Command::new("sh");
    command.current_dir(&fixture.0).args([
        "-c",
        "printf '%s\\n' $$ > pid.tmp; mv pid.tmp pid; exec sleep 30",
    ]);
    let process = ReadProcess::spawn(8, command, send, Arc::new(|| {})).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let pid: libc::pid_t = loop {
        match fs::read_to_string(fixture.0.join("pid")) {
            Ok(pid) => break pid.trim().parse().unwrap(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                assert!(
                    std::time::Instant::now() < deadline,
                    "child failed to start"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("{error}"),
        }
    };
    drop(process);
    // SAFETY: signal zero only tests the PID.
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
    assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
    assert!(matches!(
        receive.try_recv(),
        Err(mpsc::TryRecvError::Disconnected)
    ));
}

#[test]
fn filtered_read_cancels_both_groups() {
    let (send, receive) = mpsc::sync_channel(1);
    let mut producer = Command::new("/bin/sh");
    producer.args(["-c", "echo $$; exec /bin/sleep 30"]);
    let mut filter = Command::new("/bin/sh");
    filter.args(["-c", "read producer; echo $producer $$; exec /bin/sleep 30"]);
    let process =
        ReadProcess::spawn_filtered(9, Some(producer), filter, send, Arc::new(|| {})).unwrap();
    let ReadEventKind::Batch(bytes) = receive.recv_timeout(Duration::from_secs(5)).unwrap().kind
    else {
        panic!("expected producer and filter PIDs");
    };
    let pids: Vec<libc::pid_t> = std::str::from_utf8(&bytes)
        .unwrap()
        .split_whitespace()
        .map(|pid| pid.parse().unwrap())
        .collect();
    assert_eq!(pids.len(), 2);
    for &pid in &pids {
        // Each child leads a group; the filter additionally owns a separate session.
        assert_eq!(unsafe { libc::getpgid(pid) }, pid);
    }
    assert_eq!(unsafe { libc::getsid(pids[1]) }, pids[1]);
    drop(process);
    for pid in pids {
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
        assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn completed_read_stops_leftover_group_members() {
    let (send, receive) = mpsc::sync_channel(4);
    let mut command = Command::new("/bin/sh");
    command.args(["-c", "sleep 30 </dev/null >/dev/null 2>&1 & echo $!"]);
    let _process = ReadProcess::spawn(10, command, send, Arc::new(|| {})).unwrap();
    let mut bytes = Vec::new();
    loop {
        match receive.recv_timeout(Duration::from_secs(5)).unwrap().kind {
            ReadEventKind::Batch(batch) => bytes.extend(batch),
            ReadEventKind::Finished(result) => {
                assert!(result.status.success());
                break;
            }
            ReadEventKind::Error(error) => panic!("{error}"),
        }
    }
    let pid = std::str::from_utf8(&bytes)
        .unwrap()
        .trim()
        .parse::<u32>()
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        match fs::read_to_string(format!("/proc/{pid}/stat")) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => break,
            Ok(stat) if stat.rsplit_once(')').unwrap().1.starts_with(" Z ") => break,
            _ => assert!(
                std::time::Instant::now() < deadline,
                "live descendant {pid}"
            ),
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn status_read_blocks_writes_from_git_filters() {
    let base = Fixture::new();
    base.init();
    fs::write(base.0.join(".gitattributes"), b"tracked filter=r05\n").unwrap();
    fs::write(base.0.join("tracked"), b"initial\n").unwrap();
    base.git(&["add", "tracked"]);
    fs::write(base.0.join("tracked"), b"changed and longer\n").unwrap();
    base.git(&[
        "config",
        "filter.r05.clean",
        "echo attempted >&2; echo unexpected > .git/write-probe; cat",
    ]);
    let ctx = Context::new(base.0.clone());
    let index = fs::read(base.0.join(".git/index")).unwrap();
    let output = ctx
        .read_only_command(["diff", "--", "tracked"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("attempted") && stderr.contains("write-probe"),
        "{stderr}"
    );
    assert!(!base.0.join(".git/write-probe").exists());
    assert_eq!(fs::read(base.0.join(".git/index")).unwrap(), index);
    assert!(String::from_utf8_lossy(&output.stdout).contains("+changed and longer"));
}

#[cfg(target_os = "linux")]
#[test]
fn read_only_preview_preserves_repository_snapshot() {
    use std::os::unix::fs::PermissionsExt;

    fn snapshot(root: &Path) -> Vec<(PathBuf, u32, std::time::SystemTime, Vec<u8>)> {
        let mut entries = Vec::new();
        for entry in fs::read_dir(root).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let metadata = entry.metadata().unwrap();
            let bytes = if metadata.is_dir() {
                entries.extend(snapshot(&path));
                Vec::new()
            } else {
                fs::read(&path).unwrap()
            };
            entries.push((
                path,
                metadata.permissions().mode(),
                metadata.modified().unwrap(),
                bytes,
            ));
        }
        entries.sort_unstable_by(|left, right| left.0.cmp(&right.0));
        entries
    }

    let base = Fixture::new();
    base.init();
    fs::write(base.0.join(".gitattributes"), b"tracked filter=preview\n").unwrap();
    fs::write(base.0.join("tracked"), b"initial\n").unwrap();
    base.git(&["add", ".gitattributes", "tracked"]);
    fs::write(base.0.join("tracked"), b"changed and longer\n").unwrap();
    base.git(&[
        "config",
        "filter.preview.clean",
        concat!(
            "printf 'filter ran\n' >&2; ",
            "printf unexpected > .git/write-probe; ",
            "printf unexpected > .git/HEAD; ",
            "printf unexpected >> tracked; ",
            "truncate -s 0 .git/index; ",
            "chmod 000 tracked; touch -t 200001010000 tracked; ",
            "ln tracked hardlink; ln -s tracked link; ",
            "mv tracked moved; rm -f .git/HEAD; mkdir new-dir; ",
            "cat"
        ),
    ]);
    let before = snapshot(&base.0);
    let context = Context::new(base.0.clone());
    for args in [&["status", "--porcelain"][..], &["diff", "--", "tracked"]] {
        let output = context.read_only_command(args).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(snapshot(&base.0), before);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains("tracked"));
        if args[0] == "diff" {
            let stderr = String::from_utf8_lossy(&output.stderr);
            for marker in ["filter ran", "write-probe", "chmod", "truncate", "mkdir"] {
                assert!(stderr.contains(marker), "{stderr}");
            }
            assert!(stdout.contains("+changed and longer"));
        }
    }
}

#[test]
fn only_revision_failures_get_the_unknown_revision_diagnostic() {
    let fixture = Fixture::new();
    let context = Context::new(fixture.0.clone());
    let check = || {
        let error = context
            .implicit_path_start(&[OsString::from("absent-ref")])
            .unwrap_err();
        error
            .get_ref()
            .and_then(|cause| cause.downcast_ref::<OutputStatus>())
            .unwrap()
            .unknown_revision()
    };
    assert!(!check()); // Outside a repository, Git also exits 128.
    fixture.init();
    assert!(check());
}
