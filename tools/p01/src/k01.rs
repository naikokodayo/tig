// SPDX-License-Identifier: GPL-2.0-or-later
use super::{pipe_input, sized_pty, spawn_session, termios, tty_restored};
use std::{
    fs,
    io::{self, Write},
    net::Shutdown,
    os::{fd::AsRawFd, unix::net::UnixStream},
    path::Path,
    process::Command,
    time::Duration,
};
use vt100::Color;

const ROWS: u16 = 8;
const NARROW: u16 = 8;
const INPUT: &str = "K01-color\n界e\u{301}🚑\tX\na👩‍💻b\ncontrol\x1b[2J\x07end\nK01-tail\n";

pub(super) fn run(baseline: &Path, candidate: &Path, root: &Path) -> io::Result<()> {
    fs::create_dir(root)?;
    let root = root.canonicalize()?;
    fs::write(root.join("stdin"), INPUT)?;
    for (side, binary) in [("c", baseline), ("rust", candidate)] {
        let binary = binary.canonicalize()?;
        for (name, term, cols, no_color) in [
            ("colors256", "xterm-256color", 24, false),
            ("colors8", "xterm", 24, false),
            ("no-color", "xterm-256color", 24, true),
            ("narrow", "xterm-256color", NARROW, false),
        ] {
            let dir = root.join(format!("{side}-{name}"));
            fs::create_dir(&dir)?;
            probe(&binary, &dir, term, cols, no_color, side == "rust")?;
        }
    }
    Ok(())
}

fn probe(
    binary: &Path,
    dir: &Path,
    term: &str,
    cols: u16,
    no_color: bool,
    candidate: bool,
) -> io::Result<()> {
    let tigrc = dir.join("tigrc");
    fs::write(
        &tigrc,
        "set tab-size = 8\nset wrap-lines = yes\ncolor cursor color196 default\n",
    )?;
    let (master, slave) = sized_pty(ROWS, cols)?;
    let before = termios(&slave)?;
    let (control, peer) = UnixStream::pair()?;
    control.set_nonblocking(true)?;
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.arg("--supervise")
        .arg(peer.as_raw_fd().to_string())
        .arg(binary)
        .current_dir(dir)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", dir)
        .env("GIT_CEILING_DIRECTORIES", dir)
        .env("LANG", "en_US.UTF-8")
        .env("TERM", term)
        .env("LINES", ROWS.to_string())
        .env("COLUMNS", cols.to_string())
        .env("TIGRC_SYSTEM", "")
        .env("TIGRC_USER", tigrc)
        .stdin(pipe_input(INPUT.as_bytes())?)
        .stdout(slave.try_clone()?)
        .stderr(slave.try_clone()?);
    if no_color {
        cmd.env("NO_COLOR", "1");
    }
    fs::write(dir.join("command.txt"), format!("{cmd:?}\n"))?;
    let (mut session, start) =
        spawn_session(cmd, master, control, peer, Duration::from_secs(5), false)?;
    session.screen.set_size(ROWS, cols);
    let ready = session.anchor(start, if cols == NARROW { "K01" } else { "K01-tail" })?;
    let first = session.screen.screen().contents();
    let screen = session.screen.screen();
    let color = line_color(screen, cols, "K01-color");
    let hidden = screen.hide_cursor();
    let cursor = screen.cursor_position();
    let mut navigated = true;
    if cols == NARROW {
        session.master.write_all(b"jjjjjjjjjjjj")?;
        let started = std::time::Instant::now();
        navigated = false;
        while started.elapsed() < session.limit {
            session.read(10)?;
            let color = line_color(session.screen.screen(), cols, "K01-tail");
            if color.is_some() && (!candidate || color == Some(Color::Idx(196))) {
                navigated = true;
                break;
            }
        }
    }
    fs::write(dir.join("first.screen"), &first)?;
    let last = session.screen.screen();
    let last_cursor = last.cursor_position();
    let last_hidden = last.hide_cursor();
    let tail_color = line_color(last, cols, "K01-tail");
    fs::write(dir.join("last.screen"), last.contents())?;
    let exit = session.finish(true)?;
    fs::write(dir.join("tty.bin"), &session.transcript)?;
    let restored = tty_restored(&before, &termios(&slave)?);
    let reaped = if exit.is_some() {
        session.control.shutdown(Shutdown::Write)?;
        session.child.wait()?.success()
    } else {
        false
    };
    let result = format!(
        "ready={ready:?}\nfg={color:?}\ncursor={cursor:?} hidden={hidden}\nlast_cursor={last_cursor:?} hidden={last_hidden} tail_fg={tail_color:?}\nnavigated={navigated}\nexit={exit:?}\nrestored={restored} reaped={reaped}\n"
    );
    fs::write(dir.join("result.txt"), &result)?;
    let compatible = !candidate
        || if cols == NARROW {
            hidden
                && navigated
                && last_hidden
                && last_cursor.0 < ROWS
                && last_cursor.1 <= cols
                && tail_color == Some(Color::Idx(196))
        } else {
            let expected = if term == "xterm-256color" && !no_color {
                Color::Idx(196)
            } else {
                Color::Default
            };
            color == Some(expected)
                && first.contains("界e\u{301}🚑      X")
                && first.contains("control [2J end")
                && session
                    .transcript
                    .windows(11)
                    .any(|bytes| bytes == "👩‍💻".as_bytes())
        };
    if ready.is_some()
        && navigated
        && restored
        && reaped
        && exit.is_some_and(|status| status.success())
        && compatible
    {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "{}\n{result}{first}",
            dir.display()
        )))
    }
}

fn line_color(screen: &vt100::Screen, cols: u16, prefix: &str) -> Option<Color> {
    (0..ROWS).find_map(|row| {
        screen
            .contents_between(row, 0, row, cols)
            .starts_with(prefix)
            .then(|| screen.cell(row, 0).unwrap().fgcolor())
    })
}
