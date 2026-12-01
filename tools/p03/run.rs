// SPDX-License-Identifier: GPL-2.0-or-later
use super::*;

pub(super) const SCENARIOS: [&str; 12] = [
    "small",
    "merge",
    "history",
    "split",
    "diff",
    "large-history",
    "large-split",
    "large-diff",
    "pipe",
    "raw",
    "rev",
    "resize",
];
pub(super) const IMPLEMENTATIONS: [&str; 3] = ["c", "legacy", "nsh"];

pub(super) fn run(path: &Path, binaries: [&Path; 3]) -> Result<()> {
    arm64_only();
    let rounds = env::var_os("TIG_P03_ROUNDS")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "30".into());
    let count: u64 = rounds
        .to_str()
        .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| usage());
    let source = source()?;
    let mut run = create_run(path)?;
    run.environment.extend([
        ("TIG_P03_ROUNDS", rounds),
        ("TIG_PTY_TIMEOUT_MS", "5000".into()),
    ]);
    for (name, binary) in IMPLEMENTATIONS.into_iter().zip(binaries) {
        fs::copy(binary, run.root.join(name))?;
    }
    fs::write(
        run.root.join("tigrc"),
        TIGRC.replace("bind main", "set focus-child = no\nbind main"),
    )?;
    let mut log = run.log_file("environment.txt")?;
    for (tool, args) in [
        ("date", &["-u"][..]),
        ("uname", &["-mrs"][..]),
        ("sw_vers", &[][..]),
        (
            "sysctl",
            &[
                "hw.model",
                "hw.memsize",
                "hw.ncpu",
                "machdep.cpu.brand_string",
            ][..],
        ),
        ("pmset", &["-g", "batt"][..]),
        ("git", &["--version"][..]),
        ("rustc", &["-vV"][..]),
    ] {
        run.logged(&mut log, "", tool, args)?;
    }
    run.log_environment(&mut log)?;
    writeln!(
        log,
        "{}",
        String::from_utf8_lossy(&run.output(
            "",
            "git",
            &[
                OsStr::new("-C"),
                source.as_os_str(),
                OsStr::new("rev-parse"),
                OsStr::new("HEAD"),
            ]
        )?)
        .trim_end()
    )?;
    let mut hashes: Vec<OsString> = ["-a", "256", "c", "legacy", "nsh", "tigrc"]
        .map(Into::into)
        .into();
    hashes.extend(
        [
            "p01/Cargo.lock",
            "p01/Cargo.toml",
            "p01/src/main.rs",
            "p01/src/resources.rs",
            "p01/src/bin/p01-run.rs",
            "p03/run.rs",
            "p03/large-fixture.rs",
            "p03/summary.rs",
            "p03/gate.rs",
        ]
        .map(|file| source.join("tools").join(file).into_os_string()),
    );
    run.logged(&mut log, "", "shasum", &hashes)?;
    run.logged(&mut log, "", "file", &IMPLEMENTATIONS)?;
    run.logged(&mut log, "", "otool", &["-L", "c", "legacy", "nsh"])?;

    let mut log = run.log_file("build.log")?;
    let manifest = source.join("tools/p01/Cargo.toml");
    for (action, flags) in [("test", &[][..]), ("build", &["--release"][..])] {
        run_logged(
            &mut log,
            run.command("", "cargo", &[action])
                .args(flags)
                .args(["--locked", "--manifest-path"])
                .arg(&manifest)
                .args(["--target-dir", "build"]),
        )?;
    }
    let driver = Path::new("build/release/tig-pty-baseline");
    run_logged(
        &mut log,
        run.command("", "rustc", &["-D", "warnings", "-O"])
            .arg(source.join("tools/p03/large-fixture.rs"))
            .args(["-o", "fixture"]),
    )?;
    run.fixtures("fixture-p01.log")?;
    let mut evidence = run.log_file("fixtures.txt")?;
    evidence.write_all(&run.output(
        "",
        "./fixture",
        &[OsStr::new("--repo"), run.root.join("large100k").as_os_str()],
    )?)?;
    run.logged(
        &mut run.log_file("fsck.log")?,
        "",
        "git",
        &["-C", "large100k", "fsck", "--full"],
    )?;
    for repo in REPOS.into_iter().chain(["large100k"]) {
        evidence.write_all(&run.output(repo, "git", &["rev-parse", "HEAD"])?)?;
        for (name, args) in [
            ("parents", &["rev-list", "--all", "--parents"][..]),
            ("tree.tar", &["archive", "HEAD"][..]),
        ] {
            let status = run
                .command(repo, "git", args)
                .stdout(run.log_file(name)?)
                .status()?;
            checked("git", status)?;
            evidence.write_all(&run.output("", "shasum", &["-a", "256", name])?)?;
        }
        let status = run.output(repo, "git", &["status", "--porcelain"])?;
        fs::write(run.root.join("status"), &status)?;
        if !status.is_empty() {
            return Err(io::Error::other(format!("{repo}: dirty fixture")).into());
        }
    }
    evidence.write_all(&run.output(
        "",
        "shasum",
        &[
            OsStr::new("-a"),
            OsStr::new("256"),
            OsStr::new("raw.in"),
            run.root.join(driver).as_os_str(),
            OsStr::new("fixture"),
        ],
    )?)?;

    fs::create_dir(run.root.join("samples"))?;
    let mut samples = run.log_file("samples.tsv")?;
    writeln!(samples, "round\tscenario\timplementation\t{SAMPLE_FIELDS}")?;
    run.environment.push(("TIG_P03_RESOURCES", "1".into()));
    for round in 0..=count {
        for scenario in SCENARIOS {
            let repo = run.root.join(match scenario {
                "large-history" | "large-split" | "large-diff" => "large100k",
                "history" | "split" | "diff" | "resize" => "large",
                "merge" => "merge",
                _ => "small",
            });
            for offset in 0..3 {
                let implementation = IMPLEMENTATIONS[((round % 3) as usize + offset) % 3];
                let sample = format!("samples/{round}-{scenario}-{implementation}");
                let (row, status) = run.sample(
                    driver,
                    &run.root.join(implementation),
                    &repo,
                    &sample,
                    scenario,
                )?;
                write_sample(&mut samples, round, scenario, implementation, &row, status)?;
            }
        }
    }
    Ok(())
}
