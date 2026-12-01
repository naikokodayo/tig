// SPDX-License-Identifier: GPL-2.0-or-later

use std::collections::HashMap;
use std::io::{self, Write};

#[derive(Default)]
struct Group<'a> {
    count: usize,
    failed: usize,
    first: Vec<&'a str>,
    response: Vec<&'a str>,
}

fn number(value: &str) -> f64 {
    value.parse().unwrap_or(0.0)
}

fn percentile<'a>(sorted: &[&'a str], q: usize) -> &'a str {
    if sorted.is_empty() {
        return "";
    }
    sorted[(sorted.len() * q).div_ceil(100) - 1]
}

// The AWK baseline prints fractional rates with six significant digits (%g).
fn rate(failed: usize, count: usize) -> String {
    let value = failed as f64 / count as f64;
    if failed == 0 || failed == count {
        return value.to_string();
    }
    awk_fraction(value)
}

pub fn awk_fraction(value: f64) -> String {
    let scientific = format!("{value:.5e}");
    let (mantissa, exponent) = scientific.split_once('e').unwrap();
    let exponent: i32 = exponent.parse().unwrap();
    if !(-4..6).contains(&exponent) {
        return format!(
            "{}e{exponent:+03}",
            mantissa.trim_end_matches('0').trim_end_matches('.')
        );
    }
    let fixed = format!("{value:.precision$}", precision = (5 - exponent) as usize);
    if fixed.contains('.') {
        fixed.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        fixed
    }
}

pub fn write(input: &str, mut out: impl Write) -> io::Result<()> {
    writeln!(out, "scenario\timplementation\twarm_n\tfailed_n\tfailure_rate\tfirst_n\tfirst_p50_us\tfirst_p95_us\tresponse_n\tresponse_p50_us\tresponse_p95_us")?;
    let mut indices = HashMap::new();
    let mut groups = Vec::new();
    for row in input.split('\n').skip(1) {
        let mut fields = row.split('\t');
        let [round, scenario, implementation, first, response, _, _, _, _, _, _, passed, _, driver_exit] =
            std::array::from_fn(|_| fields.next().unwrap_or_default());
        if number(round) <= 0.0 {
            continue;
        }
        let key = (scenario, implementation);
        let index = *indices.entry(key).or_insert_with(|| {
            groups.push((key, Group::default()));
            groups.len() - 1
        });
        let group = &mut groups[index].1;
        group.count += 1;
        if passed != "true" || number(driver_exit) != 0.0 {
            group.failed += 1;
            continue;
        }
        if !first.is_empty() {
            group.first.push(first);
        }
        if !response.is_empty() {
            group.response.push(response);
        }
    }

    for ((scenario, implementation), mut group) in groups {
        for values in [&mut group.first, &mut group.response] {
            values.sort_by(|a, b| number(a).total_cmp(&number(b)));
        }
        writeln!(
            out,
            "{scenario}\t{implementation}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            group.count,
            group.failed,
            rate(group.failed, group.count),
            group.first.len(),
            percentile(&group.first, 50),
            percentile(&group.first, 95),
            group.response.len(),
            percentile(&group.response, 50),
            percentile(&group.response, 95),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warm_passing_rows_and_driver_exit_determine_percentiles() {
        let input = "header\n0\tdiff\tc\t1\t1\t0\t0\t\tfalse\ttrue\t1\ttrue\ttrue\t0\n\
            1\tdiff\tc\t10\t\t0\t0\t\tfalse\ttrue\t1\ttrue\ttrue\t0\n\
            1\tdiff\trust\t5\t4\t0\t0\t\tfalse\ttrue\t1\ttrue\ttrue\t1\n\
            2\tdiff\tc\t20\t3\t0\t0\t\tfalse\ttrue\t1\ttrue\ttrue\t0\n\
            3\tdiff\tc\t200\t300\t0\t1\t\tfalse\tfalse\t1\tfalse\ttrue\t0\n";
        let mut out = Vec::new();
        write(input, &mut out).unwrap();
        let output = String::from_utf8(out).unwrap();
        assert_eq!(
            output.lines().skip(1).collect::<Vec<_>>(),
            [
                "diff\tc\t3\t1\t0.333333\t2\t10\t20\t1\t3\t3",
                "diff\trust\t1\t1\t1\t0\t\t\t0\t\t",
            ],
        );
        assert_eq!(rate(1, 100_000), "1e-05");
        assert_eq!(rate(999_999_999, 1_000_000_000), "1");
    }
}
