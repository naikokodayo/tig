// SPDX-License-Identifier: GPL-2.0-or-later
use super::*;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Default)]
pub(super) struct Metric {
    pub(super) total: u64,
    pub(super) failed: Option<u64>,
    pub(super) n: u64,
    pub(super) value: Option<u64>,
}

fn invalid(row: &str) -> io::Error {
    io::Error::other(format!("invalid or duplicate summary row: {row}"))
}

pub(super) fn write(path: &Path, out: impl Write) -> io::Result<()> {
    gate(&fs::read_to_string(path)?, out)
}

pub(super) type Metrics<'a> = BTreeMap<(&'a str, &'a str, &'a str, &'a str), Metric>;

pub(super) fn metrics(summary: &str) -> io::Result<Metrics<'_>> {
    let mut lines = summary.lines();
    if lines.next()
        != Some("phase\tscenario\timplementation\ttotal\tfailed\tmetric\tn\tp50\tp95\tmax")
    {
        return Err(invalid("header"));
    }
    let mut metrics = BTreeMap::new();
    for row in lines {
        let fields: Vec<_> = row.split('\t').collect();
        let [phase, scenario, implementation, total, failed, metric, n, _, p95, max] =
            fields.as_slice()
        else {
            return Err(invalid(row));
        };
        if !["first", "warm"].contains(phase)
            || !p03::SCENARIOS.contains(scenario)
            || !p03::IMPLEMENTATIONS.contains(implementation)
        {
            return Err(invalid(row));
        }
        let parse = |value: &str| value.parse::<u64>().map_err(|_| invalid(row));
        let total = parse(total)?;
        let failed = parse(failed)?;
        let n = parse(n)?;
        let value = if matches!(*metric, "peak_rss_bytes" | "idle_tty_bytes") {
            max
        } else {
            p95
        };
        let value = if value.is_empty() {
            None
        } else {
            Some(parse(value)?)
        };
        if failed > total
            || n > total - failed
            || (n == 0) != value.is_none()
            || metrics
                .insert(
                    (*phase, *scenario, *implementation, *metric),
                    Metric {
                        total,
                        failed: Some(failed),
                        n,
                        value,
                    },
                )
                .is_some()
        {
            return Err(invalid(row));
        }
    }

    Ok(metrics)
}

fn gate(summary: &str, mut out: impl Write) -> io::Result<()> {
    let metrics = metrics(summary)?;
    writeln!(out, "scenario\tmetric\tc\tnsh\tbudget\tdecision")?;
    for scenario in p03::SCENARIOS {
        let lookup = |phase, metric| {
            ["c", "nsh"].map(|implementation| {
                metrics
                    .get(&(phase, scenario, implementation, metric))
                    .copied()
                    .unwrap_or_default()
            })
        };
        let failures = |out: &mut dyn Write, label, phase, rounds| -> io::Result<()> {
            let [c, nsh] = lookup(phase, "first_us");
            let pass = [c, nsh]
                .iter()
                .all(|m| m.total == rounds && m.failed == Some(0));
            writeln!(
                out,
                "{scenario}\t{label}\t{}\t{}\t0\t{}",
                field(c.failed),
                field(nsh.failed),
                decision(pass)
            )
        };
        failures(&mut out, "first_observation_failures", "first", 1)?;
        let pipe = matches!(scenario, "pipe" | "raw" | "rev");
        for metric in [
            Some("first_us"),
            (!pipe && scenario != "merge").then_some("response_us"),
            pipe.then_some("recovery_us"),
            matches!(scenario, "split" | "large-split").then_some("focus_diff_us"),
            Some("peak_rss_bytes"),
            Some("idle_tty_bytes"),
            Some("idle_cpu_ppm"),
            Some("git_total_us"),
            Some("startup_sampled_rss_bytes"),
            Some("action_sampled_rss_bytes"),
            Some("idle_sampled_rss_bytes"),
        ]
        .into_iter()
        .flatten()
        {
            let [c, nsh] = lookup("warm", metric);
            let budget = budget_quarters(metric, c.value.unwrap_or_default());
            let result = if c.n != 30 || nsh.n != 30 {
                "incomplete"
            } else if let Some(budget) = budget {
                decision(u128::from(nsh.value.unwrap_or_default()) * 4 <= budget)
            } else {
                "recorded"
            };
            writeln!(
                out,
                "{scenario}\t{metric}\t{}\t{}\t{}\t{result}",
                field(c.value),
                field(nsh.value),
                budget.map(format_quarters).unwrap_or_default()
            )?;
        }
        failures(&mut out, "functional_failures", "warm", 30)?;
    }
    Ok(())
}

fn field(value: Option<u64>) -> String {
    value.map(|n| n.to_string()).unwrap_or_default()
}

fn decision(pass: bool) -> &'static str {
    if pass {
        "pass"
    } else {
        "fail"
    }
}

pub(super) fn budget_quarters(metric: &str, c: u64) -> Option<u128> {
    let c = u128::from(c);
    match metric {
        "first_us" => Some((c * 5).max((c + 50_000) * 4)),
        "response_us" | "focus_diff_us" | "recovery_us" => Some((c + 16_000).min(50_000) * 4),
        "peak_rss_bytes" => Some((c * 2).max(c + 32 * 1024 * 1024) * 4),
        _ => None,
    }
}

pub(super) fn format_quarters(value: u128) -> String {
    if value % 4 == 0 {
        (value / 4).to_string()
    } else {
        // Keep AWK display precision while comparing against the exact budget.
        summary::awk_fraction(value as f64 / 4.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_duplicate_keys_and_distinguishes_missing_measurements() {
        let header = "phase\tscenario\timplementation\ttotal\tfailed\tmetric\tn\tp50\tp95\tmax\n";
        let missing = "warm\tsmall\tc\t30\t0\tfirst_us\t0\t\t\t\n";
        assert!(gate(&format!("{header}{missing}{missing}"), io::sink()).is_err());
        let mut out = Vec::new();
        gate(&format!("{header}{missing}"), &mut out).unwrap();
        assert!(String::from_utf8(out)
            .unwrap()
            .contains("small\tfirst_us\t\t\t50000\tincomplete"));
        let mut out = Vec::new();
        let c = "warm\tsmall\tc\t30\t0\tfirst_us\t30\t1\t490350\t490350\n";
        let nsh = "warm\tsmall\tnsh\t30\t0\tfirst_us\t30\t1\t612938\t612938\n";
        gate(&format!("{header}{c}{nsh}"), &mut out).unwrap();
        assert!(String::from_utf8(out)
            .unwrap()
            .contains("small\tfirst_us\t490350\t612938\t612938\tfail"));
    }
}
