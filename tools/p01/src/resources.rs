// SPDX-License-Identifier: GPL-2.0-or-later
use std::{fs, io, mem, path::Path, time::Duration};

pub fn reap(pid: u32, evidence: &Path) -> io::Result<i32> {
    let mut status = 0;
    let mut usage: libc::rusage = unsafe { mem::zeroed() };
    loop {
        if unsafe { libc::wait4(pid as i32, &mut status, 0, &mut usage) } != -1 {
            break;
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
    fs::write(
        evidence.join("peak-rss-bytes"),
        format!("{}\n", usage.ru_maxrss),
    )?;
    Ok(status)
}

pub fn snapshot(pid: i32) -> Option<(u64, u64)> {
    let mut info: libc::proc_taskinfo = unsafe { mem::zeroed() };
    let size = mem::size_of_val(&info) as i32;
    let read = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTASKINFO,
            0,
            (&mut info as *mut libc::proc_taskinfo).cast(),
            size,
        )
    };
    (read == size).then_some((
        info.pti_resident_size,
        info.pti_total_user + info.pti_total_system,
    ))
}

pub fn record(
    evidence: &Path,
    first: Option<(u64, u64)>,
    before_idle: Option<(u64, u64)>,
    after_idle: Option<(u64, u64)>,
    idle: Duration,
    bytes: usize,
) -> io::Result<()> {
    let rss =
        |sample: Option<(u64, u64)>| sample.map(|pair| pair.0.to_string()).unwrap_or_default();
    let cpu = before_idle
        .zip(after_idle)
        .and_then(|(before, after)| after.1.checked_sub(before.1))
        .map(|ns| ns.to_string())
        .unwrap_or_default();
    fs::write(
        evidence.join("phases.tsv"),
        format!(
            "{}\t{}\t{}\t{cpu}\t{}\t{bytes}\n",
            rss(first),
            rss(before_idle),
            rss(after_idle),
            idle.as_nanos(),
        ),
    )
}
