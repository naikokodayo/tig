// SPDX-License-Identifier: GPL-2.0-or-later
use std::{
    collections::{BTreeMap, BTreeSet},
    convert::TryFrom,
    fs, io,
    io::Write,
    path::Path,
    str::FromStr,
};

#[repr(C)]
struct Timebase {
    numer: u32,
    denom: u32,
}

extern "C" {
    fn mach_timebase_info(info: *mut Timebase) -> i32;
}

fn read<T: FromStr>(path: &Path) -> Option<T> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

// Git Trace2's exit records have a numeric t_abs in seconds.
pub(crate) fn git_times(trace: &str) -> (usize, Vec<u64>) {
    let starts = trace
        .lines()
        .filter(|line| line.starts_with(r#"{"event":"start","#))
        .count();
    let times = trace
        .lines()
        .filter(|line| line.starts_with(r#"{"event":"exit","#))
        .filter_map(|line| {
            line.split_once(r#""t_abs":"#)?
                .1
                .split(',')
                .next()?
                .parse::<f64>()
                .ok()
        })
        .map(|seconds| (seconds * 1_000_000.0).round() as u64)
        .collect();
    (starts, times)
}

const METRICS: [&str; 12] = [
    "first_us",
    "response_us",
    "focus_diff_us",
    "peak_rss_bytes",
    "startup_sampled_rss_bytes",
    "action_sampled_rss_bytes",
    "idle_sampled_rss_bytes",
    "idle_cpu_ppm",
    "idle_tty_bytes",
    "git_total_us",
    "recovery_us",
    "tty_bytes",
];

#[derive(Default)]
struct Group {
    total: usize,
    passed: usize,
    values: [Vec<u64>; METRICS.len()],
}

fn percentile(sorted: &[u64], rank: usize) -> u64 {
    sorted[(sorted.len() * rank).div_ceil(100) - 1]
}

#[allow(dead_code)]
fn main() -> io::Result<()> {
    assert_eq!(
        git_times(concat!(
            "{\"event\":\"start\",\"argv\":[]}\n",
            "{\"event\":\"exit\",\"t_abs\":0.001234,\"code\":0}\n",
            "{\"event\":\"atexit\",\"t_abs\":0.001250,\"code\":0}\n",
        )),
        (1, vec![1234])
    );
    assert_eq!(percentile(&[1, 2, 3, 4], 50), 2);
    assert_eq!(percentile(&[1, 2, 3, 4], 95), 4);

    let dir = std::env::args_os().nth(1).expect("usage: summary RUN-DIR");
    if dir == "--timebase" {
        return timebase(io::stdout().lock());
    }
    write(Path::new(&dir), io::stdout().lock())
}

pub(crate) fn timebase(mut out: impl Write) -> io::Result<()> {
    let mut info = Timebase { numer: 0, denom: 0 };
    if unsafe { mach_timebase_info(&mut info) } != 0 || info.numer == 0 || info.denom == 0 {
        return Err(io::Error::other("mach_timebase_info failed"));
    }
    writeln!(out, "{}\t{}", info.numer, info.denom)
}

pub(crate) fn write(dir: &Path, mut out: impl Write) -> io::Result<()> {
    let raw_timebase = fs::read_to_string(dir.join("mach-timebase.tsv"))?;
    let timebase: Vec<u128> = raw_timebase
        .split_whitespace()
        .map(|n| n.parse::<u32>().map(u128::from))
        .collect::<Result<_, _>>()
        .map_err(io::Error::other)?;
    let [numer, denom] = timebase.as_slice() else {
        return Err(io::Error::other(
            "expected Mach timebase numerator and denominator",
        ));
    };
    if *numer == 0 || *denom == 0 {
        return Err(io::Error::other("invalid Mach timebase"));
    }
    let raw = fs::read_to_string(dir.join("samples.tsv"))?;
    let mut groups = BTreeMap::<_, Group>::new();
    let mut extra = format!(
        "round\tscenario\timplementation\t{}\tgit_starts\tgit_exits\n",
        METRICS[2..11].join("\t")
    );
    let mut rows = raw.lines();
    if rows.next()
        != Some(concat!(
            "round\tscenario\timplementation\tfirst_us\tresponse_us\ttotal_us\texit\tsignal",
            "\tkilled\ttermios_restored\ttty_bytes\tpassed\tcursor_visible\tdriver_exit",
        ))
    {
        return Err(io::Error::other("invalid samples.tsv header"));
    }
    let mut keys = BTreeSet::new();
    for row in rows {
        let fields: Vec<_> = row.split('\t').collect();
        let [round, scenario, implementation, first, response, _, _, _, _, _, tty, passed, _, driver_exit] =
            fields.as_slice()
        else {
            return Err(io::Error::other(format!("malformed row: {row}")));
        };
        let parsed_round = round.parse::<u64>().map_err(io::Error::other)?;
        if parsed_round.to_string() != *round
            || ![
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
            ]
            .contains(scenario)
            || !["c", "legacy", "nsh"].contains(implementation)
            || !keys.insert((parsed_round, *scenario, *implementation))
            || !matches!(*passed, "true" | "false")
        {
            return Err(io::Error::other(format!(
                "invalid or duplicate sample key or result: {row}"
            )));
        }
        let driver_ok = driver_exit.parse::<i32>().map_err(io::Error::other)? == 0;
        let sample = dir
            .join("samples")
            .join(format!("{round}-{scenario}-{implementation}"));
        let phases = fs::read_to_string(sample.join("phases.tsv")).unwrap_or_default();
        let phase: Vec<Option<u64>> = phases
            .trim_end_matches('\n')
            .split('\t')
            .map(|field| field.parse().ok())
            .collect();
        let idle = match phase.as_slice() {
            [_, _, _, Some(cpu), Some(window), _] if *window > 0 => {
                u64::try_from(u128::from(*cpu) * numer * 1_000_000 / (u128::from(*window) * denom))
                    .ok()
            }
            _ => None,
        };
        let sampled_rss = fs::read_to_string(sample.join("phase-peak-rss.tsv")).unwrap_or_default();
        let sampled: Vec<_> = sampled_rss
            .split_whitespace()
            .map(|n| n.parse::<u64>().ok().filter(|n| *n > 0))
            .collect();
        let trace = fs::read_to_string(sample.join("git.jsonl")).unwrap_or_default();
        let (starts, times) = git_times(&trace);
        let values = [
            first.parse().ok(),
            response.parse().ok(),
            read(&sample.join("focus-diff-us")),
            read(&sample.join("peak-rss-bytes")),
            sampled.first().copied().flatten(),
            sampled.get(1).copied().flatten(),
            sampled.get(2).copied().flatten(),
            idle,
            phase.get(5).copied().flatten(),
            (starts == times.len()).then(|| times.iter().sum()),
            read(&sample.join("recovery-us")),
            tty.parse().ok(),
        ];
        extra.push_str(&format!("{round}\t{scenario}\t{implementation}"));
        for value in &values[2..11] {
            extra.push('\t');
            if let Some(value) = value {
                extra.push_str(&value.to_string());
            }
        }
        extra.push_str(&format!("\t{starts}\t{}\n", times.len()));

        let phase = if *round == "0" { "first" } else { "warm" };
        let group = groups
            .entry((phase, *scenario, *implementation))
            .or_default();
        group.total += 1;
        if *passed == "true" && driver_ok {
            group.passed += 1;
            for (samples, value) in group.values.iter_mut().zip(values) {
                samples.extend(value);
            }
        }
    }
    fs::write(dir.join("resources.tsv"), extra)?;
    writeln!(
        out,
        "phase\tscenario\timplementation\ttotal\tfailed\tmetric\tn\tp50\tp95\tmax"
    )?;
    for ((phase, scenario, implementation), group) in &mut groups {
        for (metric, values) in METRICS.iter().zip(&mut group.values) {
            let prefix = format!(
                "{phase}\t{scenario}\t{implementation}\t{}\t{}\t{metric}\t{}",
                group.total,
                group.total - group.passed,
                values.len()
            );
            if values.is_empty() {
                writeln!(out, "{prefix}\t\t\t")?;
            } else {
                values.sort_unstable();
                writeln!(
                    out,
                    "{prefix}\t{}\t{}\t{}",
                    percentile(values, 50),
                    percentile(values, 95),
                    values[values.len() - 1]
                )?;
            }
        }
    }
    Ok(())
}
