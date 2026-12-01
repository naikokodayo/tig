// SPDX-License-Identifier: GPL-2.0-or-later
use super::*;

const SCENARIO: &str = "large-split";
const PAIR: [&str; 2] = ["c", "nsh"];
const HEAD: &str = "ccd66125f4ab62ca27320d1422ad0ed6754dc1b7";
const WARM: u64 = 30;

fn rounds() -> io::Result<u64> {
    env::var("TIG_P03_ROUNDS")
        .unwrap_or_else(|_| WARM.to_string())
        .parse::<u64>()
        .ok()
        .filter(|rounds| (1..=WARM).contains(rounds))
        .ok_or_else(|| io::Error::other("TIG_P03_ROUNDS must be 1 through 30"))
}

pub(super) fn run(path: &Path, fixed: &Path, binaries: [&Path; 2]) -> Result<()> {
    arm64_only();
    let rounds = rounds()?;
    let fixed = fixed.canonicalize()?;
    let repo = fixed.join("large100k");
    let run_source = source()?;
    let mut run = create_run(path)?;
    let driver = env::current_exe()?.with_file_name("tig-pty-baseline");
    let driver_name = Path::new("tig-pty-baseline");
    fs::copy(driver, run.root.join(driver_name))?;
    for (name, binary) in PAIR.into_iter().zip(binaries) {
        fs::copy(binary, run.root.join(name))?;
    }
    let config = fs::read(fixed.join("tigrc"))?;
    if config
        != TIGRC
            .replace("bind main", "set focus-child = no\nbind main")
            .as_bytes()
    {
        return Err(io::Error::other("expected the fixed P04 tigrc").into());
    }
    fs::write(run.root.join("tigrc"), config)?;
    let fixture_path = repo.as_os_str();
    let git = |args: &[&str]| {
        let prefix = [
            OsStr::new("--no-optional-locks"),
            OsStr::new("-C"),
            fixture_path,
        ];
        let args: Vec<_> = prefix
            .into_iter()
            .chain(args.iter().map(OsStr::new))
            .collect();
        run.output("", "git", &args)
    };
    if git(&["rev-parse", "HEAD"])? != format!("{HEAD}\n").as_bytes()
        || git(&["rev-list", "--count", "HEAD"])? != b"100000\n"
        || !git(&["status", "--porcelain"])?.is_empty()
    {
        return Err(io::Error::other("expected the clean, fixed P04 large100k fixture").into());
    }

    run.environment.extend([
        ("TIG_PTY_TIMEOUT_MS", "5000".into()),
        ("TIG_P03_RESOURCES", "1".into()),
        ("TIG_P03_ROUNDS", rounds.to_string().into()),
    ]);
    let mut log = run.log_file("environment.txt")?;
    for (tool, args) in [
        ("date", &["-u"][..]),
        ("uname", &["-mrs"][..]),
        ("sw_vers", &[][..]),
        ("sysctl", &["hw.model", "hw.memsize", "hw.ncpu"][..]),
        ("pmset", &["-g", "batt"][..]),
        ("git", &["--version"][..]),
        ("rustc", &["-vV"][..]),
    ] {
        run.logged(&mut log, "", tool, args)?;
    }
    run.log_environment(&mut log)?;
    writeln!(
        log,
        "fixture={repo:?}\nHEAD={HEAD}\ncount={}",
        history::ROWS
    )?;
    run.logged(
        &mut log,
        "",
        "git",
        &[
            OsStr::new("-C"),
            run_source.as_os_str(),
            OsStr::new("rev-parse"),
            OsStr::new("HEAD"),
        ],
    )?;
    let mut hashes: Vec<OsString> = ["-a", "256", "c", "nsh", "tigrc", "tig-pty-baseline"]
        .map(Into::into)
        .into();
    hashes.push(env::current_exe()?.into_os_string());
    run.logged(&mut run.log_file("inputs.sha256")?, "", "shasum", &hashes)?;

    let mut samples = run.log_file("samples.tsv")?;
    writeln!(samples, "round\tscenario\timplementation\t{SAMPLE_FIELDS}")?;
    fs::create_dir(run.root.join("samples"))?;
    for round in 0..=rounds {
        for offset in 0..2 {
            let implementation = PAIR[(round as usize + offset) % 2];
            run.environment
                .push(("TIG_L01_IDLE", implementation.into()));
            let sample = format!("samples/{round}-{SCENARIO}-{implementation}");
            let (row, status) = run.sample(
                driver_name,
                &run.root.join(implementation),
                &repo,
                &sample,
                SCENARIO,
            )?;
            run.environment.pop();
            write_sample(&mut samples, round, SCENARIO, implementation, &row, status)?;
        }
    }
    run.logged(&mut run.log_file("end.txt")?, "", "date", &["-u"])?;
    run.logged(
        &mut run.log_file("power-end.txt")?,
        "",
        "pmset",
        &["-g", "batt"],
    )?;
    p03_summary::timebase(run.log_file("mach-timebase.tsv")?)?;
    run.sample_hashes()?;
    validate(&run.root, rounds)?;
    Ok(())
}

pub(super) fn check(path: &Path) -> Result<()> {
    validate(path, rounds()?)?;
    Ok(())
}

const BUDGETS: [&str; 4] = ["first_us", "response_us", "focus_diff_us", "peak_rss_bytes"];

fn validate(root: &Path, rounds: u64) -> io::Result<()> {
    p03_summary::write(root, File::create(root.join("summary.tsv"))?)?;
    let current = fs::read_to_string(root.join("summary.tsv"))?;
    let current = gate::metrics(&current)?;
    let frozen = gate::metrics(include_str!("../../docs/evidence/p03-arm64/summary.tsv"))?;
    let mut checks = File::create(root.join("checks.tsv"))?;
    let mut budgets = File::create(root.join("budgets.tsv"))?;
    let run_id = root.file_name().unwrap_or_default().to_string_lossy();
    writeln!(checks, "run_id\tround\tscenario\timplementation\taction_passed\thistory_natural_exit_and_reaped\ttrace_complete\trestored_and_reaped\tidle_cpu_ticks\tidle_window_ns\tidle_tty_bytes")?;
    let mut keys = std::collections::BTreeSet::new();
    let mut pass = true;
    let mut zero = [[0; 2]; 2];
    for row in fs::read_to_string(root.join("samples.tsv"))?
        .lines()
        .skip(1)
    {
        let row = Sample::parse(row)?;
        let index = PAIR
            .iter()
            .position(|name| *name == row.implementation)
            .filter(|_| row.scenario == SCENARIO && row.round <= rounds)
            .ok_or_else(|| io::Error::other("unexpected paired sample key"))?;
        keys.insert((row.round, index));
        let dir = row.directory(root);
        let trace = read_evidence(&dir, "git.jsonl")?;
        let screen = read_evidence(&dir, "after-load.screen")?;
        let reaped = read_evidence(&dir, "history-reaped.txt")?;
        let saved_exit = read_evidence(&dir, "history-exit.json")?;
        let completed = history::load_proof(&trace, &screen, index == 1, |pid| {
            reaped.trim_end() == format!("{pid}\ttrue")
        })
        .is_some_and(|(_, exit)| exit == saved_exit.trim_end());
        let (starts, exits) = p03_summary::git_times(&trace);
        let sessions = |event| {
            trace
                .lines()
                .filter_map(|line| history::sid(line, event))
                .collect::<std::collections::BTreeSet<_>>()
        };
        let start_ids = sessions("start");
        let trace_complete = starts > 0
            && starts == exits.len()
            && starts == start_ids.len()
            && start_ids == sessions("exit");
        let actions = row.timed_actions
            && read_evidence(&dir, "focus-diff-us")?
                .trim_end()
                .parse::<u64>()
                .is_ok();
        let restored = row.restored(&dir)?;
        let phases = read_evidence(&dir, "phases.tsv")?;
        let phase: Vec<_> = phases.trim_end_matches('\n').split('\t').collect();
        let (cpu, window, tty) = match phase.as_slice() {
            [_, _, _, cpu, window, tty] => (*cpu, *window, *tty),
            _ => ("", "", ""),
        };
        let valid_window = valid_idle(cpu, window, tty);
        if row.round != 0 {
            zero[index][0] += u64::from(cpu == "0");
            zero[index][1] += u64::from(tty == "0");
        }
        pass &= row.passed
            && actions
            && completed
            && trace_complete
            && restored
            && valid_window
            && (index == 0 || tty == "0");
        writeln!(checks, "{run_id}\t{}\t{SCENARIO}\t{}\t{actions}\t{completed}\t{trace_complete}\t{restored}\t{cpu}\t{window}\t{tty}",
            row.round, row.implementation)?;
    }
    pass &= keys.len() as u64 == 2 * (rounds + 1);
    writeln!(budgets, "metric\tfrozen_c\tpaired_c\tnsh\tfrozen_budget\tpaired_budget\tfrozen_decision\tpaired_decision")?;
    for metric in BUDGETS {
        let value = |summary: &gate::Metrics<'_>, implementation, count| {
            let row = summary.get(&("warm", SCENARIO, implementation, metric))?;
            (row.total == count && row.failed == Some(0) && row.n == count)
                .then_some(row.value)
                .flatten()
        };
        let frozen_c = value(&frozen, "c", WARM);
        let paired_c = value(&current, "c", rounds);
        let nsh = value(&current, "nsh", rounds);
        pass &= frozen_c.is_some() && paired_c.is_some() && nsh.is_some();
        let decision = |c: Option<u64>| {
            let budget = c.and_then(|c| gate::budget_quarters(metric, c));
            let verdict = match (nsh, budget) {
                (Some(nsh), Some(budget)) if u128::from(nsh) * 4 > budget => "fail",
                (Some(_), Some(_)) if rounds == WARM => "pass",
                _ => "incomplete",
            };
            (
                budget.map(gate::format_quarters).unwrap_or_default(),
                verdict,
            )
        };
        let (fixed_budget, fixed_decision) = decision(frozen_c);
        let (paired_budget, paired_decision) = decision(paired_c);
        pass &= fixed_decision != "fail" && paired_decision != "fail";
        let field = |value: Option<u64>| value.map(|n| n.to_string()).unwrap_or_default();
        writeln!(budgets, "{metric}\t{}\t{}\t{}\t{fixed_budget}\t{paired_budget}\t{fixed_decision}\t{paired_decision}",
            field(frozen_c), field(paired_c), field(nsh))?;
    }
    for (implementation, [cpu, tty]) in PAIR.into_iter().zip(zero) {
        println!("{implementation} warm_zero_cpu={cpu}/{rounds} warm_zero_tty={tty}/{rounds}");
    }
    if !pass {
        return Err(io::Error::other(
            "paired checks failed or samples are missing; see checks.tsv and budgets.tsv",
        ));
    }
    println!(
        "{}",
        if rounds == WARM {
            "paired idle: pass"
        } else {
            "paired idle: smoke only; formal gate incomplete"
        }
    );
    Ok(())
}

struct Sample<'a> {
    round: u64,
    scenario: &'a str,
    implementation: &'a str,
    passed: bool,
    timed_actions: bool,
    clean_exit: bool,
}

impl<'a> Sample<'a> {
    fn parse(row: &'a str) -> io::Result<Self> {
        let fields: Vec<_> = row.split('\t').collect();
        let [round, scenario, implementation, first, response, _, exit, signal, killed, termios, _, passed, cursor, driver] =
            fields.as_slice()
        else {
            return Err(io::Error::other("invalid sample row"));
        };
        Ok(Self {
            round: round.parse().map_err(io::Error::other)?,
            scenario,
            implementation,
            passed: *passed == "true" && *driver == "0",
            timed_actions: first.parse::<u64>().is_ok() && response.parse::<u64>().is_ok(),
            clean_exit: (*exit, *signal, *killed, *termios, *cursor)
                == ("0", "", "false", "true", "true"),
        })
    }

    fn directory(&self, root: &Path) -> PathBuf {
        root.join("samples").join(format!(
            "{}-{}-{}",
            self.round, self.scenario, self.implementation
        ))
    }

    fn restored(&self, dir: &Path) -> io::Result<bool> {
        Ok(self.clean_exit && read_evidence(dir, "reaped.txt")?.trim_end() == "true")
    }
}

fn read_evidence(dir: &Path, file: &str) -> io::Result<String> {
    match fs::read_to_string(dir.join(file)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        result => result,
    }
}

fn valid_idle(cpu: &str, window: &str, tty: &str) -> bool {
    cpu.parse::<u64>().is_ok()
        && window.parse::<u64>().is_ok_and(|ns| ns >= 250_000_000)
        && tty.parse::<u64>().is_ok()
}

pub(super) fn original(path: &Path) -> Result<()> {
    println!("round\tscenario\timplementation\tstatus\tgit_starts\tgit_exits\trows_before_quit\toriginal_idle_window");
    for row in fs::read_to_string(path.join("samples.tsv"))?
        .lines()
        .skip(1)
    {
        let row = Sample::parse(row)?;
        if row.scenario != SCENARIO {
            continue;
        }
        if !p03::IMPLEMENTATIONS.contains(&row.implementation) {
            return Err(io::Error::other("unexpected original implementation").into());
        }
        let dir = row.directory(path);
        let trace = read_evidence(&dir, "git.jsonl")?;
        let (starts, exits) = p03_summary::git_times(&trace);
        let screen = read_evidence(&dir, "last.screen")?;
        let rows = history::main_rows(&screen);
        let phases = read_evidence(&dir, "phases.tsv")?;
        let phase: Vec<_> = phases.trim_end_matches('\n').split('\t').collect();
        let idle = match phase.as_slice() {
            [_, _, _, cpu, window, tty] if valid_idle(cpu, window, tty) => {
                if row.implementation == "nsh" && rows.is_some_and(|n| n < history::ROWS) {
                    "while-loading"
                } else {
                    "recorded"
                }
            }
            _ => "incomplete",
        };
        let status = if row.implementation == "legacy"
            && !row.passed
            && row.restored(&dir)?
            && screen.lines().last().is_some_and(|line| {
                line.contains("b7baaa2981d8bea6")
                    && line.contains("[diff]")
                    && line.trim_end().ends_with(" 0%")
            }) {
            "legacy-focus-mismatch"
        } else if row.implementation == "nsh"
            && row.passed
            && row.restored(&dir)?
            && screen.contains("+line 4096")
            && rows.is_some_and(|n| n < history::ROWS)
            && starts == exits.len() + 1
            && history::history(&trace).is_some_and(|(_, exit)| exit.is_none())
        {
            "consistent-with-history-cancellation"
        } else if starts == 0 || starts != exits.len() || !row.passed || !row.restored(&dir)? {
            "original-incomplete"
        } else {
            "original-trace-covered"
        };
        println!(
            "{}\t{SCENARIO}\t{}\t{status}\t{starts}\t{}\t{}\t{idle}",
            row.round,
            row.implementation,
            exits.len(),
            rows.map(|n| n.to_string()).unwrap_or_default()
        );
    }
    Ok(())
}
