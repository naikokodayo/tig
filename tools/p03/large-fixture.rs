// SPDX-License-Identifier: GPL-2.0-or-later

use std::io::{self, BufWriter, Write};
use std::process::ExitCode;

const DEFAULT_COMMITS: u32 = 100_000;
const SEED: u64 = 0x6a09_e667_f3bc_c909;
const EPOCH: u64 = 1_700_000_000;
const DIFF_LINES: usize = 4096;

fn generate(out: &mut impl Write, count: u32) -> io::Result<()> {
    let mut state = SEED;
    let mut main = 0;
    writeln!(out, "feature done")?;
    for mark in 1..=count {
        // A side commit starts at the first main commit of each complete group.
        let side = mark % 1000 == 3 && mark < count;
        let merge = mark % 1000 == 4;
        let branch = if side { "side" } else { "main" };
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let content = format!("{mark:08} {state:016x}\n");
        if side {
            let blob = u64::from(count) + u64::from(mark);
            writeln!(out, "blob\nmark :{blob}\ndata {}\n{content}", content.len())?;
        }
        let timestamp = EPOCH + u64::from(mark - 1);
        let message = format!("Fixture commit {mark}");
        writeln!(out, "commit refs/heads/{branch}\nmark :{mark}")?;
        writeln!(
            out,
            "committer Fixture <fixture@example.invalid> {timestamp} +0000"
        )?;
        writeln!(out, "data {}\n{message}", message.len())?;
        if side {
            writeln!(out, "from :{}", mark - 2)?;
        } else if main != 0 {
            writeln!(out, "from :{main}")?;
        }
        if merge {
            writeln!(out, "merge :{}", mark - 1)?;
        }
        if side {
            writeln!(
                out,
                "M 100644 :{} side.txt",
                u64::from(count) + u64::from(mark)
            )?;
        } else {
            writeln!(
                out,
                "M 100644 inline main.txt\ndata {}\n{content}",
                content.len()
            )?;
        }
        if merge {
            writeln!(
                out,
                "M 100644 :{} side.txt",
                u64::from(count) + u64::from(mark - 1)
            )?;
        }
        if mark == count {
            writeln!(out, "M 100644 inline long-diff.txt\ndata <<END")?;
            for line in 1..=DIFF_LINES {
                writeln!(out, "line {line:04} {state:016x} end")?;
            }
            writeln!(out, "END")?;
        }
        writeln!(out)?;
        if !side {
            main = mark;
        }
    }
    writeln!(out, "done")?;
    out.flush()
}

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let count = match args.next() {
        None => Some(DEFAULT_COMMITS),
        Some(arg) => arg.to_str().and_then(|value| value.parse::<u32>().ok()),
    };
    let Some(count) = count.filter(|&count| count >= 4 && args.next().is_none()) else {
        eprintln!("usage: large-fixture [commits >= 4] > fixture.fi");
        return ExitCode::FAILURE;
    };
    match generate(&mut BufWriter::new(io::stdout().lock()), count) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("large-fixture: {error}");
            ExitCode::FAILURE
        }
    }
}
