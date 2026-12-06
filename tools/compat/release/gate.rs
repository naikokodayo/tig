// SPDX-License-Identifier: GPL-2.0-or-later
use std::os::unix::{ffi::OsStrExt, net::UnixDatagram, process::CommandExt};

const PARENT: &str = "27c78f45d74a8dda5e4b3cdac03e02d06898fc5f";
const COLOR_TEST: &str = "test/diff/diff-highlight-color-test";
const COLOR_SCREEN: &str = "diff-highlight-with-custom-colors.screen";
const SEARCH_PRELOAD: &str = "test/main/search-preload-test";
const SEARCH_NORMAL: &str = "test/main/search-test";
const HISTORY_FILTER: &str = "test/main/filter-args-test";
const STATUS_FILTER: &str = "test/status/file-filter-test";
const TARGETS: &[&str] = &[SEARCH_PRELOAD, SEARCH_NORMAL, HISTORY_FILTER, STATUS_FILTER];
const SKIPS: &[(&str, &[u8])] = &[
    (
        COLOR_TEST,
        b"The test requires diff-highlight, usually found in share/git-core-contrib\n",
    ),
    (
        "test/graph/gh-490-heap-buffer-overflow-test",
        b"The test requires clang and is only run via `make test-address-sanitizer`\n",
    ),
];

fn check(ok: bool, message: impl std::fmt::Display) -> io::Result<()> {
    if ok {
        Ok(())
    } else {
        Err(io::Error::other(message.to_string()))
    }
}

fn log_status(cmd: &mut Command, path: &Path) -> io::Result<ExitStatus> {
    log_status_with_input(cmd, path, false)
}

fn output(cmd: &mut Command) -> io::Result<Vec<u8>> {
    let result = cmd.output()?;
    check(
        result.status.success(),
        format!("{cmd:?}: {}", String::from_utf8_lossy(&result.stderr)),
    )?;
    Ok(result.stdout)
}

fn git() -> Command {
    command("/usr/bin/git")
}

fn build(root: &Path, source: &str) -> io::Result<()> {
    let commit = output(git().args(["rev-parse", "--verify", &format!("{source}^{{commit}}")]))?;
    check(
        commit == format!("{source}\n").as_bytes(),
        "supply the full production commit SHA",
    )?;
    require(
        git()
            .args(["merge-base", "--is-ancestor", PARENT, source])
            .status()?,
        "production SHA must descend from the integrated K02 parent",
    )?;
    for (path, objects) in [
        (
            "tools/p01",
            &[
                "599b35459a8c04c94c396ef1ca62972898cd43d8",
                "e13004b6275bc4405f02af30b6cd1ebb8b65c7bc",
            ][..],
        ),
        (
            "tools/p03/history.rs",
            &["94787d7a2719009fd32f1f2f64d7c3bbbdf8e668"][..],
        ),
    ] {
        let actual = output(git().args(["rev-parse", &format!("{source}:{path}")]))?;
        check(
            objects
                .iter()
                .any(|object| actual == format!("{object}\n").as_bytes()),
            format!("unreviewed search driver input {path}"),
        )?;
    }
    fs::write(root.join("production-sha"), commit)?;
    let archive = root.join("production.tar");
    require(
        git()
            .args([
                "archive",
                source,
                "Cargo.toml",
                "Cargo.lock",
                "doc/NSH-LICENSE-APACHE",
                "src",
                "tigrc",
                "vendor/nsh-platform-tui",
                "tools/p01",
                "tools/p03/history.rs",
            ])
            .stdout(File::create(&archive)?)
            .status()?,
        "archive production source",
    )?;
    let product = root.join("production");
    extract(&archive, &product)?;

    let toolchain = format!("1.97.0-{}-apple-darwin", env::consts::ARCH);
    let rustup = |name| -> io::Result<PathBuf> {
        let path = output(Command::new("rustup").args(["which", "--toolchain", &toolchain, name]))?;
        executable(OsStr::new(
            std::str::from_utf8(&path)
                .map_err(io::Error::other)?
                .trim_end(),
        ))
    };
    let rustc = rustup("rustc")?;
    let cargo = rustup("cargo")?;
    // Preserve Cargo's dependency cache, but exclude caller build flags and wrappers.
    let home = env::var_os("HOME")
        .ok_or_else(|| io::Error::other("HOME is required for the Cargo cache"))?;
    let cache = root.join("cargo-home");
    fs::create_dir(&cache)?;
    let shared = env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(&home).join(".cargo"))
        .canonicalize()?;
    for name in ["registry", "git"] {
        if shared.join(name).is_dir() {
            symlink(shared.join(name), cache.join(name))?;
        }
    }
    for (name, manifest, bins) in [
        (
            "driver",
            "tools/p01/Cargo.toml",
            &["--bin", "tig-pty-baseline"][..],
        ),
        (
            "product",
            "Cargo.toml",
            &["--bin", "tig", "--bin", "test-graph"][..],
        ),
    ] {
        require(
            log_status(
                command(&cargo)
                    .env("HOME", &home)
                    .env("CARGO_HOME", &cache)
                    .env("RUSTC", &rustc)
                    .current_dir(&product)
                    .args([
                        "build",
                        "--locked",
                        "--offline",
                        "--release",
                        "--manifest-path",
                        manifest,
                        "--target-dir",
                    ])
                    .arg(root.join(name))
                    .args(bins),
                &root.join(format!("{name}-build.log")),
            )?,
            name,
        )?;
    }
    fs::copy(env::current_exe()?, root.join("k02"))?;
    Ok(())
}

fn fixture(source: &Path, script: &str) -> PathBuf {
    source
        .join("test/tmp")
        .join(script.strip_prefix("test/").unwrap())
}

fn markers(dir: &Path) -> io::Result<Vec<String>> {
    let data = read_optional(&dir.join(".test-result"))?.unwrap_or_default();
    Ok(String::from_utf8_lossy(&data)
        .lines()
        .filter_map(|line| {
            let line = line.trim_start();
            (line.starts_with("[OK] ") || line.starts_with("[FAIL] ")).then(|| line.to_owned())
        })
        .collect())
}

fn exact(path: &Path, expected: &[u8]) -> io::Result<()> {
    check(
        fs::read(path)? == expected,
        format!("unexpected evidence in {}", path.display()),
    )
}

fn same(a: &Path, b: &Path) -> io::Result<()> {
    exact(a, &fs::read(b)?)
}

fn screen(c: &Path, rust: &Path, name: &str, log: &Path) -> io::Result<()> {
    // Preserve the full screen including the selected commit in the footer.
    for (side, actual) in [("c", c), ("rust", rust)] {
        let status = log_status(
            git()
                .args([
                    "-c",
                    "core.autocrlf=false",
                    "diff",
                    "--no-index",
                    "-w",
                    "--",
                ])
                .arg(c.join("expected").join(name))
                .arg(actual.join(name)),
            &log.join(format!("{side}-{name}.diff")),
        )?;
        require(status, &format!("{side} {name} (including selection)"))?;
    }
    Ok(())
}

fn targeted(
    root: &Path,
    source: &Path,
    home: &str,
    bin_dir: Option<&Path>,
    scripts: &[&str],
    socket: Option<&Path>,
) -> io::Result<ExitStatus> {
    fs::create_dir(root.join(home))?;
    let mut cmd = command("/usr/bin/script");
    cmd.args([
        "-q",
        "/dev/null",
        "/usr/bin/make",
        "-k",
        "V=1",
        "CC=/usr/bin/clang",
    ])
    .arg(format!("TEST_SHELL={}", root.join("k02").display()))
    .args(scripts)
    .current_dir(source)
    .env("HOME", root.join(home))
    .env("K02_TEST_SHELL", "1")
    .env("TEST_OPTS", "verbose")
    .env("GIT_CEILING_DIRECTORIES", root);
    if let Some(bin) = bin_dir {
        cmd.env("PATH", format!("{}:{}", bin.display(), acceptance_path()))
            .args(["SYSTEM_TIG=1", "-o", "test/tools/test-graph"]);
    }
    if let Some(socket) = socket {
        cmd.env("K02_ARGV_SOCKET", socket);
    }
    log_status_with_input(&mut cmd, &root.join(format!("{home}.log")), true)
}

fn expected_start(script: &str) -> (&'static [&'static str], &'static [&'static str]) {
    match script {
        HISTORY_FILTER => (
            &["rev-parse.trace", "log.trace", "filtered.screen"],
            &["filtered.screen"],
        ),
        STATUS_FILTER => (
            &[
                "status-path-filter.screen",
                "status-path-filter.stderr",
                "rev-parse.trace",
                "diff-index.trace",
                "diff-files.trace",
                "ls-files.trace",
            ],
            &["status-path-filter.screen", "status-path-filter.stderr"],
        ),
        _ => unreachable!(),
    }
}

fn ok_marks(names: &[&str]) -> Vec<String> {
    names
        .iter()
        .map(|name| format!("[OK] {name} assertion"))
        .collect()
}

fn trace_assertions(c: &Path, rust: &Path, result: &Outcome, script: &str) -> io::Result<()> {
    let (all, user) = expected_start(script);
    check(
        markers(c)? == ok_marks(all),
        format!("{script}: frozen trace assertions incomplete"),
    )?;
    let raw = markers(rust)?;
    let wanted = if script == HISTORY_FILTER {
        let mut lines: Vec<_> = ["rev-parse.trace", "log.trace"]
            .map(|name| format!("[FAIL] {name} != expected/{name}"))
            .into();
        lines.extend(ok_marks(user));
        check(
            result.code == Some(0),
            format!("{script}: unexpected shell exit"),
        )?;
        lines
    } else {
        check(
            result.code == Some(1),
            format!("{script}: expected early grep exit 1"),
        )?;
        ok_marks(user)
    };
    check(
        raw == wanted && result.skip.is_none() && result.skipped_cases.is_empty(),
        format!("{script}: unexpected raw assertion records {raw:?}"),
    )
}

const DISCOVER: &str = "rev-parse --is-bare-repository --is-inside-work-tree --absolute-git-dir";
const TOPLEVEL: &str = "rev-parse --show-toplevel";
const CONFIG: &str = "config --null --list";
const TRACKING: &str = "rev-parse --symbolic-full-name @{upstream}";
const LOG: &str = "log --no-color --topo-order --use-mailmap --parents --format=%H%x00%P%x00%m%x00%ai%x00%aN%x00%x00%x00%x00%s --exclude=refs/remotes/origin/* --exclude=refs/heads/master --all -- common tracer";
const STATUS: &str =
    "status --porcelain=v2 -z --branch --ahead-behind --renames --untracked-files=all --";

fn queries(script: &str) -> Vec<String> {
    let mut queries = [CONFIG, DISCOVER, TOPLEVEL].map(str::to_owned).to_vec();
    let paths = if script == HISTORY_FILTER {
        queries.extend(
            [
                "show-ref --head --dereference",
                "symbolic-ref -q HEAD",
                TRACKING,
                LOG,
            ]
            .map(str::to_owned),
        );
        "common tracer"
    } else {
        queries.push("rev-parse --no-revs --no-flags subdir".into());
        "subdir"
    };
    queries.push(format!("{STATUS} {paths}"));
    queries
}

fn full_trace(path: &Path, script: &str) -> io::Result<()> {
    let data = fs::read_to_string(path)?;
    check(data.ends_with('\n'), "unterminated Git trace")?;
    let mut actual: Vec<_> = data.split_terminator('\n').map(str::to_owned).collect();
    let mut wanted: Vec<_> = queries(script)
        .iter()
        .map(|query| format!("git {query} "))
        .collect();
    if script == HISTORY_FILTER {
        wanted.push("fatal: no upstream configured for branch 'feature/x'".into());
    }
    actual.sort();
    wanted.sort();
    check(
        actual == wanted,
        format!(
            "{script}: unrecognized actual Git trace in {}",
            path.display()
        ),
    )
}

fn git_probe(socket: &OsStr, args: &[OsString]) -> io::Result<u8> {
    // Fixture setup also invokes Git. GIT_PAGER=cat is set by Tig's Git launcher.
    if env::var_os("TIG_TRACE").is_some()
        && env::var_os("GIT_PAGER").as_deref() == Some(OsStr::new("cat"))
    {
        let mut record = Vec::new();
        for name in [
            "GIT_OPTIONAL_LOCKS",
            "GIT_NO_LAZY_FETCH",
            "GIT_CONFIG_COUNT",
            "GIT_CONFIG_KEY_0",
            "GIT_CONFIG_VALUE_0",
        ] {
            record.extend_from_slice(env::var_os(name).unwrap_or_default().as_bytes());
            record.push(0);
        }
        let denied = fs::OpenOptions::new()
            .write(true)
            .open(".git/index")
            .err()
            .is_some_and(|err| err.kind() == io::ErrorKind::PermissionDenied);
        record.extend_from_slice(if denied { b"denied\0" } else { b"not-denied\0" });
        for arg in args {
            record.extend_from_slice(arg.as_bytes());
            record.push(0);
        }
        UnixDatagram::unbound()?.send_to(&record, socket)?;
    }
    Err(Command::new("/usr/bin/git").args(args).exec())
}

fn real_queries(socket: &UnixDatagram, root: &Path, script: &str) -> io::Result<()> {
    let mut wanted = queries(script);
    let mut raw = File::create(root.join("git-argv.bin"))?;
    let mut buf = [0; 4096];
    loop {
        let len = match socket.recv(&mut buf) {
            Ok(len) => len,
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
            Err(err) => return Err(err),
        };
        raw.write_all(&(len as u32).to_be_bytes())?;
        raw.write_all(&buf[..len])?;
        let fields: Vec<_> = buf[..len].split(|byte| *byte == 0).collect();
        check(
            fields.len() >= 8 && fields.last() == Some(&&b""[..]),
            "short Git argv record",
        )?;
        let argv = &fields[6..fields.len() - 1];
        let pos = wanted
            .iter()
            .position(|query| query.split(' ').map(str::as_bytes).eq(argv.iter().copied()))
            .ok_or_else(|| {
                io::Error::other(format!("{script}: unexpected real Git argv {argv:?}"))
            })?;
        let query = wanted.swap_remove(pos);
        if query.starts_with(STATUS) || query == "rev-parse --no-revs --no-flags subdir" {
            check(
                fields[..6]
                    == [
                        b"0".as_slice(),
                        b"1",
                        b"1",
                        b"core.fsmonitor",
                        b"false",
                        b"denied",
                    ],
                format!("{script}: Git read guards absent for {query}"),
            )?;
        }
    }
    check(
        wanted.is_empty(),
        format!("{script}: missing real Git argv {wanted:?}"),
    )
}

fn etx_probe(root: &Path, c: &Path, candidate: &Path) -> io::Result<()> {
    let repo = root.join("notes-repo");
    require(
        command("/bin/cp")
            .arg("-R")
            .arg(candidate.join("work-dir"))
            .arg(&repo)
            .status()?,
        "copy notes fixture",
    )?;
    let new_git = || {
        let mut cmd = git();
        cmd.current_dir(&repo).env("HOME", candidate);
        cmd
    };
    let actual = || output(new_git().args(LOG.split(' ')));
    let before = actual()?;
    let frozen = fs::read_to_string(c.join("expected/log.trace"))?;
    let (before_format, format) = frozen
        .trim_end()
        .split_once(" --pretty=format:")
        .ok_or_else(|| io::Error::other("missing frozen C history format"))?;
    let format = format
        .strip_suffix(" -- common tracer")
        .filter(|s| s.ends_with("%N%x03"))
        .ok_or_else(|| io::Error::other("missing frozen C notes/ETX premise"))?;
    let raw = || {
        output(
            new_git()
                .args(
                    before_format
                        .strip_prefix("git ")
                        .unwrap_or_default()
                        .split(' '),
                )
                .arg(format!("--pretty=format:{format}"))
                .args(["--", "common", "tracer"]),
        )
    };
    let records = before.strip_suffix(b"\n").unwrap_or(&before);
    check(
        records.split(|byte| *byte == b'\n').count() == 25
            && records
                .split(|byte| *byte == b'\n')
                .all(|line| line.iter().filter(|byte| **byte == 0).count() == 8),
        "expected 25 NUL-framed commits",
    )?;
    let c_before = raw()?;
    require(
        new_git()
            .args([
                "-c",
                "user.name=K02",
                "-c",
                "user.email=k02@example.invalid",
                "notes",
                "add",
                "-m",
                "\x03",
                "HEAD",
            ])
            .status()?,
        "add ETX note to isolated fixture",
    )?;
    let c_raw = raw()?;
    fs::write(root.join("c-before-notes.bin"), &c_before)?;
    let after = actual()?;
    fs::write(root.join("c-notes-etx.bin"), &c_raw)?;
    fs::write(root.join("rust-before-notes.bin"), &before)?;
    fs::write(root.join("rust-after-notes.bin"), &after)?;
    check(
        c_before.iter().filter(|byte| **byte == 3).count() == 25
            && c_raw.iter().filter(|byte| **byte == 3).count() == 26
            && before == after,
        "notes ETX changes the projected history bytes or C evidence is absent",
    )
}

fn trace_proof(root: &Path, pair: &Path, script: &str) -> io::Result<()> {
    let c = fixture(&pair.join("c"), script);
    let rust = fixture(&pair.join("candidate"), script);
    let result = outcome(&pair.join("candidate"), script)?;
    let name = if script == HISTORY_FILTER {
        "history"
    } else {
        "status"
    };
    let proof = root.join(name);
    fs::create_dir(&proof)?;
    let (_, user) = expected_start(script);
    for file in user {
        screen(&c, &rust, file, &proof)?;
        same(&rust.join(file), &c.join(file))?;
        same(
            &rust.join("expected").join(file),
            &c.join("expected").join(file),
        )?;
    }
    let stdout = if script == HISTORY_FILTER {
        "stdout"
    } else {
        "status-path-filter.stdout"
    };
    exact(&c.join(stdout), b"")?;
    exact(&rust.join(stdout), b"")?;
    if script == HISTORY_FILTER {
        for trace in ["rev-parse.trace", "log.trace"] {
            same(
                &rust.join("expected").join(trace),
                &c.join("expected").join(trace),
            )?;
        }
        exact(&c.join("stderr"), b"")?;
        exact(&rust.join("stderr"), b"")?;
    }
    full_trace(&rust.join("trace"), script)?;
    trace_assertions(&c, &rust, &result, script)?;

    let source = proof.join("source");
    extract_frozen(&pair.join("upstream.tar"), &source)?;
    let bin = proof.join("bin");
    fs::create_dir(&bin)?;
    symlink(root.join("product/release/tig"), bin.join("tig"))?;
    symlink(root.join("k02"), bin.join("git"))?;
    let sock = proof.join("git.sock");
    let listener = UnixDatagram::bind(&sock)?;
    listener.set_nonblocking(true)?;
    let replay = targeted(
        root,
        &source,
        &format!("{name}-home"),
        Some(&bin),
        &[script],
        Some(&sock),
    );
    fs::remove_file(&sock)?;
    let expected_make = if script == HISTORY_FILTER { 0 } else { 2 };
    check(
        replay?.code() == Some(expected_make),
        format!("{script}: unexpected instrumented make status"),
    )?;
    let observed = fixture(&source, script);
    let rerun = outcome(&source, script)?;
    check(
        rerun == result && markers(&rust)? == markers(&observed)?,
        "instrumented original outcome differs",
    )?;
    for file in user {
        same(&rust.join(file), &observed.join(file))?;
    }
    exact(&observed.join(stdout), b"")?;
    if script == HISTORY_FILTER {
        exact(&observed.join("stderr"), b"")?;
    }
    full_trace(&observed.join("trace"), script)?;
    real_queries(&listener, &proof, script)?;
    if script == HISTORY_FILTER {
        etx_probe(&proof, &c, &observed)?;
    }
    Ok(())
}

fn search_proof(root: &Path, pair: &Path) -> io::Result<()> {
    let c = pair.join("c");
    let rust = pair.join("candidate");
    let result = outcome(&rust, SEARCH_PRELOAD)?;
    let pre = fixture(&c, SEARCH_PRELOAD);
    check(
        result.code == Some(0)
            && result.ok == 0
            && result.fail == 0
            && result.skipped_cases.is_empty()
            && result.skip.as_deref() == Some(b"The test requires a tig compiled with readline\n"),
        "unexpected search preload skip",
    )?;
    check(
        outcome(&c, SEARCH_PRELOAD)?.state() == "passed"
            && markers(&pre)? == ok_marks(&["main.screen", "stderr"]),
        "missing frozen C preload assertions",
    )?;
    let c_binary = c.join("src/tig");
    let rust_binary = root.join("product/release/tig");
    let c_version = output(command(&c_binary).arg("--version"))?;
    let rust_version = output(command(&rust_binary).arg("--version"))?;
    fs::write(root.join("c.version"), &c_version)?;
    fs::write(root.join("rust.version"), &rust_version)?;
    check(
        c_version.windows(16).any(|s| s == b"readline version")
            && !rust_version.windows(8).any(|s| s == b"readline"),
        "Readline build premise differs",
    )?;
    let replay = |label: &str, c: &Path, rust: &Path| {
        log_status(
            command(root.join("driver/release/tig-pty-baseline"))
                .args(["--search-history"])
                .arg(c)
                .arg(rust)
                .arg(pre.parent().unwrap())
                .arg(root.join(label)),
            &root.join(format!("{label}.log")),
        )
    };
    for (name, c, rust) in [
        (
            "search-negative-c",
            Path::new("/usr/bin/true"),
            c_binary.as_path(),
        ),
        (
            "search-negative-rust",
            c_binary.as_path(),
            Path::new("/usr/bin/true"),
        ),
    ] {
        check(
            !replay(name, c, rust)?.success(),
            format!("{name}: missing screen was accepted"),
        )?;
        let log = fs::read_to_string(root.join(format!("{name}.log")))?;
        check(
            log.contains("missing screen or expectation main.screen"),
            format!("{name}: wrong failure"),
        )?;
    }
    require(
        replay("search-pty", &c_binary, &rust_binary)?,
        "frozen search PTY evidence",
    )
}

fn color_pass(result: &Outcome, marks: &[String]) -> bool {
    result.code == Some(0)
        && result.ok == 1
        && result.fail == 0
        && result.skip.is_none()
        && result.skipped_cases.is_empty()
        && marks == ok_marks(&[COLOR_SCREEN])
}

fn frozen_totals(passed: usize, assertions: usize, color_passed: bool) -> io::Result<()> {
    let extra = usize::from(color_passed);
    check(
        (passed, assertions) == (156 + extra, 591 + extra),
        format!(
            "expected frozen C {} passes / {} assertions, got {passed} / {assertions}",
            156 + extra,
            591 + extra
        ),
    )
}

fn classify(root: &Path, pair: &Path, scripts: &[&str], complete: bool) -> io::Result<bool> {
    let mut report = File::create(root.join("release.tsv"))?;
    writeln!(
        report,
        "script\tverdict\tfailed_or_unreached_original_assertions\tevidence"
    )?;
    let mut acceptable = true;
    let mut passed_c = 0;
    let mut asserts_c = 0;
    let mut color_passed = false;
    for &script in scripts {
        let c = pair.join("c");
        let rust = pair.join("candidate");
        let c_result = outcome(&c, script)?;
        let r_result = outcome(&rust, script)?;
        passed_c += usize::from(c_result.state() == "passed");
        asserts_c += c_result.ok;
        let known_skip = SKIPS.iter().find(|(path, _)| *path == script);
        let color = script == COLOR_TEST && color_pass(&c_result, &markers(&fixture(&c, script))?);
        let c_ok = color
            || (c_result.code == Some(0)
                && c_result.fail == 0
                && c_result.skipped_cases.is_empty()
                && match known_skip {
                    Some((_, why)) => c_result.ok == 0 && c_result.skip.as_deref() == Some(*why),
                    None => c_result.ok > 0 && c_result.skip.is_none(),
                });
        let mut detail = "-";
        let verdict = if !c_ok {
            Err(io::Error::other(format!(
                "unexpected frozen C outcome {c_result:?}"
            )))
        } else if ![SEARCH_PRELOAD, HISTORY_FILTER, STATUS_FILTER].contains(&script)
            && r_result.matches(&c_result)
            && markers(&fixture(&c, script))? == markers(&fixture(&rust, script))?
        {
            Ok(if c_result.skip.is_some() {
                "same-original-skip"
            } else {
                "original-pass"
            })
        } else {
            match script {
                SEARCH_PRELOAD => {
                    detail = "readline skip: main.screen, stderr";
                    search_proof(root, pair).map(|()| "supplemental-pty")
                }
                HISTORY_FILTER => {
                    detail = "failed: rev-parse.trace, log.trace";
                    trace_proof(root, pair, script).map(|()| "internal-query-expression")
                }
                STATUS_FILTER => {
                    detail = "unreached: rev-parse.trace, diff-index.trace, diff-files.trace, ls-files.trace";
                    trace_proof(root, pair, script).map(|()| "internal-query-expression")
                }
                _ => Err(io::Error::other(format!(
                    "unexpected candidate outcome {r_result:?}"
                ))),
            }
        };
        match verdict {
            Ok(verdict) => {
                color_passed |= color;
                let evidence = match (verdict, script) {
                    ("supplemental-pty", _) => "search-pty/",
                    ("internal-query-expression", HISTORY_FILTER) => "history/",
                    ("internal-query-expression", STATUS_FILTER) => "status/",
                    _ => "pair/{c,candidate}/test/tmp/",
                };
                writeln!(report, "{script}\t{verdict}\t{detail}\t{evidence}")?;
            }
            Err(err) => {
                acceptable = false;
                eprintln!("{script}: {err}");
                let err = err.to_string().replace(['\t', '\n'], " ");
                writeln!(report, "{script}\trejected\t{detail}\t{err}")?;
            }
        }
    }
    if complete {
        frozen_totals(passed_c, asserts_c, color_passed)?;
    }
    Ok(acceptable)
}

fn inputs(root: &Path, pair: &Path) -> [PathBuf; 7] {
    [
        pair.join("upstream.tar"),
        root.join("production.tar"),
        pair.join("c/src/tig"),
        root.join("product/release/tig"),
        root.join("product/release/test-graph"),
        root.join("driver/release/tig-pty-baseline"),
        root.join("k02"),
    ]
}

fn manifest(paths: &[PathBuf]) -> io::Result<String> {
    let mut rows = String::new();
    for path in paths {
        rows.push_str(&format!("{}  {}\n", digest(path)?, path.display()));
    }
    Ok(rows)
}

fn verify_manifest(paths: &[PathBuf], expected: &str) -> io::Result<()> {
    check(manifest(paths)? == expected, "bound artifact changed")
}

fn execute(args: &[OsString]) -> io::Result<u8> {
    let (source, dir, smoke) = match args {
        [source, dir] => (source, dir, false),
        [option, source, dir] if option == "--smoke" => (source, dir, true),
        _ => {
            return Err(io::Error::other(
                "usage: k02-release [--smoke] FULL-PRODUCTION-SHA NEW-RUN-DIR",
            ))
        }
    };
    check(
        cfg!(all(
            target_os = "macos",
            any(target_arch = "aarch64", target_arch = "x86_64")
        )),
        "requires arm64 or Intel macOS",
    )?;
    let source = source
        .to_str()
        .ok_or_else(|| io::Error::other("invalid production SHA"))?;
    check(
        source.len() == 40 && source.bytes().all(|v| v.is_ascii_hexdigit()),
        "expected full production commit SHA",
    )?;
    let parent = Path::new(dir)
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let root = parent.canonicalize()?.join(
        Path::new(dir)
            .file_name()
            .ok_or_else(|| io::Error::other("expected new directory"))?,
    );
    check(
        safe_path(&root),
        "expected an ASCII run path without spaces",
    )?;
    fs::create_dir(&root)?;
    build(&root, source)?;
    replay(&root, source, smoke)
}

fn replay(root: &Path, source: &str, smoke: bool) -> io::Result<u8> {
    let pair = root.join("pair");
    let tig = root.join("product/release/tig");
    let graph = root.join("product/release/test-graph");
    let binaries = [
        tig.clone(),
        graph.clone(),
        root.join("driver/release/tig-pty-baseline"),
        root.join("k02"),
    ];
    let before = manifest(&binaries)?;
    let production_archive = digest(&root.join("production.tar"))?;
    if smoke {
        fs::create_dir(&pair)?;
        let archive = pair.join("upstream.tar");
        frozen_archive(&archive)?;
        let c = pair.join("c");
        extract_frozen(&archive, &c)?;
        require(
            targeted(root, &c, "smoke-c", None, TARGETS, None)?,
            "targeted original C",
        )?;
        let rust = pair.join("candidate");
        extract_frozen(&archive, &rust)?;
        let bin = root.join("smoke-bin");
        fs::create_dir(&bin)?;
        symlink(&tig, bin.join("tig"))?;
        let status = targeted(root, &rust, "smoke-rust", Some(&bin), TARGETS, None)?;
        fs::write(root.join("smoke-make-exit"), format!("{status}\n"))?;
        check(
            status.code() == Some(2),
            "unexpected targeted Rust make status",
        )?;
    } else {
        let status = log_status(
            command(root.join("k02"))
                .arg("--strict-clean-pty")
                .args([&pair, &tig, &graph]),
            &root.join("strict.log"),
        )?;
        fs::write(root.join("strict-exit"), format!("{status}\n"))?;
        check(
            matches!(status.code(), Some(0 | 1)),
            format!("strict runner error {status}"),
        )?;
        for log in ["c.log", "candidate.log", "results.tsv", "inventory.txt"] {
            check(
                fs::metadata(pair.join(log))?.len() > 0,
                format!("missing strict {log}"),
            )?;
        }
        check(
            fs::read_to_string(pair.join("c.log"))?.ends_with("\nexit: exit status: 0\n"),
            "frozen C make failed",
        )?;
        let log = fs::read_to_string(pair.join("candidate.log"))?;
        let expected = if outcome(&pair.join("candidate"), STATUS_FILTER)?.code == Some(1) {
            2
        } else {
            0
        };
        check(
            log.ends_with(&format!("\nexit: exit status: {expected}\n")),
            "unexpected candidate make exit",
        )?;
        let raw = fs::read_to_string(pair.join("results.tsv"))?;
        check(
            raw.lines().count() == 317
                && (status.success() != raw.lines().any(|l| l.ends_with("\tfalse"))),
            "strict exit/TSV mismatch or missing candidate rows",
        )?;
    }
    let paths = inputs(root, &pair);
    check(
        production_archive == digest(&root.join("production.tar"))?,
        "production archive changed",
    )?;
    let link_dir = pair.join("candidate-bin");
    if !smoke {
        check(
            link_dir.join("tig").canonicalize()? == tig
                && link_dir.join("test-graph").canonicalize()? == graph,
            "strict runner did not use the bound production binaries",
        )?;
    }
    verify_frozen_archive(&paths[0])?;
    check(
        before == manifest(&binaries)?,
        "build products changed during strict replay",
    )?;
    let initial = manifest(&paths)?;
    let relative = initial.replace(&format!("{}/", root.display()), "");
    fs::write(root.join("inputs.sha256"), relative)?;
    let inventory = if smoke {
        TARGETS.join("\n")
    } else {
        fs::read_to_string(pair.join("inventory.txt"))?
    };
    let scripts: Vec<_> = inventory.lines().collect();
    check(
        smoke || scripts.len() == 158,
        "incomplete original inventory",
    )?;
    let accepted = classify(root, &pair, &scripts, !smoke)?;
    verify_manifest(&paths, &initial)?;
    if smoke {
        eprintln!("targeted diagnostics only; no release verdict");
    } else if accepted {
        fs::write(root.join("release-passed.tmp"), format!("{source}\n"))?;
        fs::rename(root.join("release-passed.tmp"), root.join("release-passed"))?;
    }
    Ok(u8::from(!accepted))
}

pub(super) fn entry() -> std::process::ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let name = env::args_os().next().unwrap_or_default();
    let result = if Path::new(&name).file_name() == Some(OsStr::new("git")) {
        env::var_os("K02_ARGV_SOCKET")
            .ok_or_else(|| io::Error::other("missing Git argv socket"))
            .and_then(|socket| git_probe(&socket, &args))
    } else if env::var_os("K02_TEST_SHELL").is_some() && args.len() == 1 {
        test_shell(&args[0])
    } else if args
        .first()
        .is_some_and(|option| option == "--strict-clean-pty")
    {
        run_with_input(&args[1..], true)
    } else {
        execute(&args)
    };
    match result {
        Ok(code) => code.into(),
        Err(err) => {
            eprintln!("k02-release: {err}");
            2.into()
        }
    }
}

#[cfg(test)]
mod release_tests {
    use super::*;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let root = env::temp_dir().join(format!("k02-{}-{name}", std::process::id()));
            fs::create_dir(&root).unwrap();
            Self(root)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn color_requires_exact_paired_original_outcomes() -> io::Result<()> {
        let root = Scratch::new("color");
        let screen = "  [OK] diff-highlight-with-custom-colors.screen assertion\n";
        let skip = "The test requires diff-highlight, usually found in share/git-core-contrib\n";
        let pass = ("0", screen, "");
        let extra = format!("{screen}{screen}");
        let skipped = ("0", "", skip);
        for (c, rust, expected) in [
            (pass, pass, Some("original-pass")),
            (skipped, skipped, Some("same-original-skip")),
            (pass, skipped, None),
            (skipped, pass, None),
            (pass, ("1", screen, ""), None),
            (pass, ("0", "[FAIL] screen mismatch\n", ""), None),
            (pass, ("0", "", ""), None),
            (("0", "", ""), pass, None),
            (pass, ("0", screen, skip), None),
            (("0", &extra, ""), ("0", &extra, ""), None),
            (skipped, ("0", "", "different reason\n"), None),
            (
                ("0", "  [OK] wrong assertion\n", ""),
                ("0", "  [OK] wrong assertion\n", ""),
                None,
            ),
        ] {
            for (side, (exit, marks, reason)) in [("c", c), ("candidate", rust)] {
                let dir = fixture(&root.0.join(side), COLOR_TEST);
                fs::create_dir_all(&dir)?;
                fs::write(dir.join(".k02-exit"), exit)?;
                fs::write(dir.join(".test-result"), marks)?;
                let path = dir.join(".test-skipped");
                if reason.is_empty() {
                    if path.exists() {
                        fs::remove_file(path)?;
                    }
                } else {
                    fs::write(path, reason)?;
                }
            }
            assert_eq!(
                classify(&root.0, &root.0, &[COLOR_TEST], false)?,
                expected.is_some()
            );
            let report = fs::read_to_string(root.0.join("release.tsv"))?;
            assert!(report.contains(&format!(
                "{COLOR_TEST}\t{}\t",
                expected.unwrap_or("rejected")
            )));
        }
        for color in [false, true] {
            let extra = usize::from(color);
            frozen_totals(156 + extra, 591 + extra, color)?;
            for (passed, assertions) in [
                (155 + extra, 591 + extra),
                (157 + extra, 591 + extra),
                (156 + extra, 590 + extra),
                (156 + extra, 592 + extra),
            ] {
                assert!(frozen_totals(passed, assertions, color).is_err());
            }
        }
        Ok(())
    }

    #[test]
    fn rejects_changed_frozen_fixture_before_execution() -> io::Result<()> {
        let root = Scratch::new("frozen");
        let archive = root.0.join("upstream.tar");
        frozen_archive(&archive)?;
        let derived = root.0.join("derived");
        extract_frozen(&archive, &derived)?;
        let script = derived.join(HISTORY_FILTER);
        let mut bytes = fs::read(&script)?;
        bytes.extend_from_slice(b"\n# changed frozen assertion input\n");
        fs::write(&script, bytes)?;
        let err = verify_frozen_fixture(&archive, &derived).unwrap_err();
        assert!(err
            .to_string()
            .contains("derived fixture test tree differs"));
        fs::OpenOptions::new()
            .append(true)
            .open(&archive)?
            .write_all(b"changed")?;
        assert!(verify_frozen_archive(&archive).is_err());
        Ok(())
    }

    #[test]
    fn rejects_missing_candidate_changed_assertion_and_skip_reason() -> io::Result<()> {
        let root = Scratch::new("outcomes");
        let path = "test/script/default-test";
        let (skipped, reason) = SKIPS[0];
        let c = root.0.join("c");
        let rust = root.0.join("candidate");
        for dir in [&c, &rust] {
            for script in [path, skipped] {
                let dir = fixture(dir, script);
                fs::create_dir_all(&dir)?;
                fs::write(dir.join(".k02-exit"), "0\n")?;
                if script == skipped {
                    fs::write(dir.join(".test-skipped"), reason)?;
                } else {
                    fs::write(dir.join(".test-result"), "  [OK] one assertion\n")?;
                }
            }
        }
        let classify = |script| classify(&root.0, &root.0, &[script], false);
        assert!(classify(path)?);
        assert!(classify(skipped)?);
        let result = fixture(&rust, path).join(".test-result");
        fs::write(&result, "  [OK] a different assertion\n")?;
        assert!(!classify(path)?);
        fs::remove_file(fixture(&rust, path).join(".k02-exit"))?;
        assert!(!classify(path)?);
        fs::write(
            fixture(&rust, skipped).join(".test-skipped"),
            "other reason\n",
        )?;
        assert!(!classify(skipped)?);
        Ok(())
    }

    #[test]
    fn rejects_tampered_trace_and_unbound_artifact() -> io::Result<()> {
        let root = Scratch::new("trace");
        let path = root.0.join("trace");
        let good = queries(STATUS_FILTER)
            .iter()
            .map(|q| format!("git {q} \n"))
            .collect::<String>();
        fs::write(&path, &good)?;
        full_trace(&path, STATUS_FILTER)?;
        let inputs = [path.clone()];
        let bound = manifest(&inputs)?;
        verify_manifest(&inputs, &bound)?;

        fs::write(&path, format!("{good}git update-index --refresh \n"))?;
        assert!(full_trace(&path, STATUS_FILTER).is_err());
        assert!(verify_manifest(&inputs, &bound).is_err());
        fs::write(&path, good.replace("-- subdir", "-- other"))?;
        assert!(full_trace(&path, STATUS_FILTER).is_err());
        fs::remove_file(&path)?;
        assert!(verify_manifest(&inputs, &bound).is_err());
        Ok(())
    }

    #[test]
    fn rejects_changed_selection_even_with_the_same_commit_rows() -> io::Result<()> {
        let root = Scratch::new("screen");
        let c = root.0.join("c");
        let rust = root.0.join("rust");
        let name = "filtered.screen";
        fs::create_dir_all(c.join("expected"))?;
        fs::create_dir(&rust)?;
        let expected = b"commit rows\n[main] commit 1 of 25\n";
        fs::write(c.join("expected").join(name), expected)?;
        fs::write(c.join(name), expected)?;
        fs::write(rust.join(name), b"commit rows\n[main] commit 15 of 25\n")?;
        assert!(screen(&c, &rust, name, &root.0).is_err());
        Ok(())
    }
}
