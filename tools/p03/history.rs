// SPDX-License-Identifier: GPL-2.0-or-later

pub(crate) const ROWS: u32 = 100_000;

pub(crate) fn sid<'a>(line: &'a str, event: &str) -> Option<&'a str> {
    let (kind, tail) = line.strip_prefix(r#"{"event":""#)?.split_once('"')?;
    if kind != event {
        return None;
    }
    tail.strip_prefix(r#","sid":""#)?
        .split_once('"')
        .map(|(id, _)| id)
}

pub(crate) fn main_rows(screen: &str) -> Option<u32> {
    screen.lines().find_map(|line| {
        let title = line.strip_prefix("[main ] line ")?;
        let (line, total) = title.split_once(" of ")?;
        if line != "1" {
            return None;
        }
        total.split_whitespace().next()?.parse().ok()
    })
}

// Trace2 identifies the built-in command even when Git receives global options.
pub(crate) fn history(trace: &str) -> Option<(i32, Option<&str>)> {
    let mut logs = trace.lines().filter_map(|line| {
        line.ends_with(r#""name":"log","hierarchy":"log"}"#)
            .then(|| sid(line, "cmd_name"))
            .flatten()
    });
    let id = logs.next()?;
    if logs.next().is_some() || !trace.lines().any(|line| sid(line, "start") == Some(id)) {
        return None;
    }
    let pid = i32::from_str_radix(id.rsplit_once("-P")?.1, 16).ok()?;
    if pid <= 1 {
        return None;
    }
    let mut exits = trace.lines().filter(|line| sid(line, "exit") == Some(id));
    let exit = exits.next();
    if exits.next().is_some() {
        return None;
    }
    Some((pid, exit))
}

pub(crate) fn load_proof<'a>(
    trace: &'a str,
    screen: &str,
    candidate: bool,
    reaped: impl FnOnce(i32) -> bool,
) -> Option<(i32, &'a str)> {
    let (pid, exit) = history(trace)?;
    let exit = exit?;
    exit.strip_suffix(r#","code":0}"#)?;
    if (candidate && main_rows(screen) != Some(ROWS)) || !reaped(pid) {
        return None;
    }
    Some((pid, exit))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn needs_a_matching_natural_exit_reaped_pid_and_full_candidate_title() {
        let start = concat!(
            "{\"event\":\"start\",\"sid\":\"session-P0000002a\"}\n",
            "{\"event\":\"cmd_name\",\"sid\":\"session-P0000002a\",\"name\":\"log\",\"hierarchy\":\"log\"}\n"
        );
        let exit = r#"{"event":"exit","sid":"session-P0000002a","t_abs":0.75,"code":0}"#;
        let trace = format!("{start}{exit}\n");
        let screen = "[main ] line 1 of 100000    [diff*] line 4100 of 4122";
        assert_eq!(
            load_proof(&trace, screen, true, |pid| pid == 42),
            Some((42, exit))
        );
        assert!(load_proof(start, screen, true, |_| true).is_none());
        assert!(load_proof(
            &trace.replace("0.75,\"code\":0", "0.75,\"code\":1"),
            screen,
            true,
            |_| true
        )
        .is_none());
        assert!(load_proof(
            &trace.replace("0000002a\",\"t_abs", "0000002b\",\"t_abs"),
            screen,
            true,
            |_| true
        )
        .is_none());
        assert!(load_proof(&trace, screen, true, |_| false).is_none());
        assert!(load_proof(&trace, "[main ] line 1 of 95616", true, |_| true).is_none());
        assert!(load_proof(&trace, "[main ] line 1 of 1000000", true, |_| true).is_none());
        assert_eq!(
            load_proof(&trace, "[main] Fixture", false, |_| true),
            Some((42, exit))
        );
    }
}
