// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use std::collections::BTreeSet;
use std::os::unix::ffi::OsStringExt;

const TOOLCHAIN: &str = "1.97.0";
const TARGET: &str = "aarch64-apple-darwin";
const PROTOTYPE: &str = "build/aarch64-apple-darwin/release/tig-nsh-prototype";

fn rustup_tool(tool: &str) -> Result<OsString> {
    let output = Command::new("rustup")
        .args(["which", "--toolchain", TOOLCHAIN, tool])
        .stderr(Stdio::inherit())
        .output()?;
    checked("rustup", output.status)?;
    Ok(OsString::from_vec(
        output
            .stdout
            .strip_suffix(b"\n")
            .unwrap_or(&output.stdout)
            .to_vec(),
    ))
}

fn validate_packages(packages: &BTreeSet<&str>, features: &str) -> io::Result<()> {
    let nsh: Vec<_> = packages
        .iter()
        .filter(|line| line.starts_with("nsh-"))
        .collect();
    let ratatui = packages
        .iter()
        .filter(|line| line.starts_with("ratatui-core "))
        .count();
    if nsh.len() != 6
        || nsh
            .iter()
            .any(|line| line.split_whitespace().nth(1) != Some("v0.7.2"))
        || ratatui != 1
        || !packages.contains("ratatui-core v0.1.2")
    {
        return Err(io::Error::other("unexpected NSH/Ratatui lock graph"));
    }
    for line in features.lines() {
        let lower = line.to_ascii_lowercase();
        if lower.contains("quickjs")
            || lower.contains("nsh-engine feature \"js\"")
            || ["js", "dev", "websocket", "net", "updater", "svg"]
                .iter()
                .any(|feature| lower.contains(&format!("nsh-platform-tui feature \"{feature}\"")))
        {
            return Err(io::Error::other(format!(
                "unexpected NSH release feature: {line}"
            )));
        }
    }
    Ok(())
}

pub(super) fn check(path: &Path) -> Result<()> {
    arm64_only();
    let source = source()?;
    let mut run = create_run(path)?;
    fs::create_dir(run.root.join("samples"))?;
    fs::write(run.root.join("tigrc"), TIGRC)?;
    let rustc = rustup_tool("rustc")?;
    let rustdoc = rustup_tool("rustdoc")?;
    let cargo = |action| {
        let mut cmd = Command::new("rustup");
        cmd.current_dir(&run.root)
            .env("RUSTC", &rustc)
            .env("RUSTDOC", &rustdoc)
            .args(["run", TOOLCHAIN, "cargo", action]);
        cmd
    };

    let mut log = run.log_file("environment.txt")?;
    for (tool, args) in [
        ("date", &["-u", "+%Y-%m-%dT%H:%M:%SZ"][..]),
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
        ("xcrun", &["--show-sdk-version"][..]),
    ] {
        run_logged(&mut log, Command::new(tool).args(args))?;
    }
    run.logged(&mut log, "", "git", &["--version"])?;
    run.log_environment(&mut log)?;
    run_logged(&mut log, Command::new(&rustc).arg("-vV"))?;
    run_logged(&mut log, cargo("-V").current_dir(&run.root))?;
    run_logged(
        &mut log,
        Command::new("git")
            .current_dir(&source)
            .args(["rev-parse", "HEAD"]),
    )?;
    let status = Command::new("shasum")
        .current_dir(&source)
        .args([
            "-a",
            "256",
            "tools/p01/Cargo.toml",
            "tools/p01/Cargo.lock",
            "tools/p01/src/main.rs",
            "tools/p01/src/resources.rs",
            "tools/p01/src/bin/p01-run.rs",
            "tools/p02/Cargo.toml",
            "tools/p02/Cargo.lock",
            "tools/p02/check.rs",
            "tools/p02/src/main.rs",
            "tools/p02/src/terminal.rs",
        ])
        .stdout(run.log_file("source.sha256")?)
        .status()?;
    checked("shasum", status)?;

    let manifest = source.join("tools/p02/Cargo.toml");
    let prototype = |action| {
        let mut cmd = cargo(action);
        cmd.args(["--locked", "--target", TARGET, "--manifest-path"])
            .arg(&manifest);
        cmd
    };
    run_logged(
        &mut run.log_file("build.log")?,
        prototype("build").args(["--release", "--target-dir", "build"]),
    )?;
    let features = prototype("tree")
        .args(["-e", "features"])
        .stderr(run.log_file("features-command.log")?)
        .output()?;
    fs::write(run.root.join("features.txt"), &features.stdout)?;
    checked("cargo tree", features.status)?;
    let packages = prototype("tree")
        .args(["--prefix", "none", "--format", "{p}"])
        .stderr(Stdio::inherit())
        .output()?;
    checked("cargo tree", packages.status)?;
    let packages = String::from_utf8(packages.stdout).map_err(io::Error::other)?;
    let packages: BTreeSet<_> = packages
        .lines()
        .map(|line| line.strip_suffix(" (*)").unwrap_or(line))
        .collect();
    let mut package_log = run.log_file("packages.txt")?;
    for package in &packages {
        writeln!(package_log, "{package}")?;
    }
    validate_packages(
        &packages,
        &String::from_utf8(features.stdout).map_err(io::Error::other)?,
    )?;

    let mut log = run.log_file("driver-build.log")?;
    let manifest = source.join("tools/p01/Cargo.toml");
    for (action, flags) in [("test", &[][..]), ("build", &["--release"][..])] {
        run_logged(
            &mut log,
            cargo(action)
                .args(flags)
                .args(["--locked", "--manifest-path"])
                .arg(&manifest)
                .args(["--target-dir", "driver"]),
        )?;
    }
    fs::write(
        run.root.join("binaries.sha256"),
        run.output("", "shasum", &["-a", "256", PROTOTYPE, DRIVER])?,
    )?;
    let mut log = run.log_file("binaries.txt")?;
    run.logged(&mut log, "", "file", &[PROTOTYPE, DRIVER])?;
    run.logged(&mut log, "", "otool", &["-L", PROTOTYPE, DRIVER])?;
    run.logged(&mut log, "", "xcrun", &["vtool", "-show-build", PROTOTYPE])?;
    run.fixtures("fixtures.log")?;
    run.fixture_hashes()?;

    run.environment.push(("TIG_PTY_TIMEOUT_MS", "5000".into()));
    let mut checks = run.log_file("checks.tsv")?;
    writeln!(checks, "scenario\t{SAMPLE_FIELDS}")?;
    let mut failed = false;
    for scenario in [
        "small",
        "merge",
        "history",
        "diff",
        "pipe",
        "raw",
        "rev",
        "resize",
        "focus",
        "pager-scroll",
        "signal",
        "suspend",
        "startup-error",
        "runtime-error",
        "no-tty",
    ] {
        let repo = run.root.join(match scenario {
            "history" | "diff" | "resize" | "focus" | "signal" | "suspend" => "large",
            "merge" => "merge",
            _ => "small",
        });
        let (row, status) = run.sample(
            Path::new(DRIVER),
            &run.root.join(PROTOTYPE),
            &repo,
            &format!("samples/{scenario}"),
            scenario,
        )?;
        failed |= status != 0;
        writeln!(checks, "{scenario}\t{}\t{status}", sample_fields(&row))?;
    }
    run.sample_hashes()?;
    io::stdout().write_all(&fs::read(run.root.join("checks.tsv"))?)?;
    println!("\nPrototype binary: {}", run.root.join(PROTOTYPE).display());
    if failed {
        return Err(Error::Tool("P02 checks".into(), 1));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_release_lock_graph_and_features() {
        let mut packages = BTreeSet::from([
            "nsh-a v0.7.2",
            "nsh-b v0.7.2",
            "nsh-c v0.7.2",
            "nsh-d v0.7.2",
            "nsh-e v0.7.2",
            "nsh-f v0.7.2",
            "ratatui-core v0.1.2",
        ]);
        assert!(validate_packages(&packages, "").is_ok());
        assert!(validate_packages(&packages, "│ └── nsh-platform-tui feature \"dev\"").is_err());
        packages.insert("ratatui-core v0.1.3");
        assert!(validate_packages(&packages, "").is_err());
    }
}
