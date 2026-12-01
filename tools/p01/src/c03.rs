// SPDX-License-Identifier: GPL-2.0-or-later
use super::{sized_pty, spawn_session, termios, tty_restored};
use std::{
    fs::{self, File},
    io,
    net::Shutdown,
    os::{fd::AsRawFd, unix::net::UnixStream},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

enum Input {
    Terminal,
    Script,
    Pager,
}

struct Fixture {
    binary: PathBuf,
    root: PathBuf,
}

impl Fixture {
    fn command(&self, executable: &Path) -> Command {
        let mut command = Command::new(executable);
        command
            .current_dir(self.root.join("repo"))
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.root.join("home"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null");
        command
    }

    fn git(&self, args: &[&str]) -> io::Result<String> {
        let output = self.command(Path::new("git")).args(args).output()?;
        require(output.status.success(), || {
            format!("git {args:?}: {}", String::from_utf8_lossy(&output.stderr))
        })?;
        Ok(String::from_utf8_lossy(&output.stdout).trim_end().into())
    }

    fn case(&self, name: &str, steps: &str, config: Option<&str>, input: Input) -> io::Result<()> {
        let case = self.root.join(name);
        fs::create_dir(&case)?;
        let script = case.join("steps");
        fs::write(&script, format!("{steps}:quit\n"))?;
        let (master, slave) = sized_pty(16, 80)?;
        let before = termios(&slave)?;
        let (control, peer) = UnixStream::pair()?;
        control.set_nonblocking(true)?;
        let mut cmd = self.command(&std::env::current_exe()?);
        cmd.arg("--supervise")
            .arg(peer.as_raw_fd().to_string())
            .arg(&self.binary)
            .env("TIGRC_SYSTEM", "")
            .env("TIG_NO_DISPLAY", "")
            .env("TERM", "xterm-256color")
            .env("LINES", "16")
            .env("COLUMNS", "80");
        if let Some(config) = config {
            let path = case.join("tigrc");
            fs::write(&path, config)?;
            cmd.env("TIGRC_USER", path);
        }
        let stdin = match input {
            Input::Terminal => slave.try_clone()?,
            Input::Script => File::open(&script)?,
            Input::Pager => {
                let path = case.join("stdin");
                fs::write(&path, b"pager input\n")?;
                File::open(path)?
            }
        };
        cmd.env(
            "TIG_SCRIPT",
            if matches!(input, Input::Script) {
                Path::new("")
            } else {
                &script
            },
        )
        .stdin(stdin)
        .stdout(slave.try_clone()?)
        .stderr(slave.try_clone()?);
        let (mut session, _) =
            spawn_session(cmd, master, control, peer, Duration::from_secs(5), false)?;
        let exit = session.finish(false)?;
        fs::write(case.join("tty.bin"), &session.transcript)?;
        let restored = tty_restored(&before, &termios(&slave)?);
        require(
            exit.is_some_and(|status| status.success())
                && session.transcript.is_empty()
                && restored,
            || {
                format!(
                    "{name}: exit {exit:?}, tty restored {restored}, output {:?}",
                    String::from_utf8_lossy(&session.transcript)
                )
            },
        )?;
        session.control.shutdown(Shutdown::Write)?;
        require(session.child.wait()?.success(), || {
            format!("{name}: supervisor failed")
        })
    }

    fn read(&self, name: &str) -> io::Result<String> {
        fs::read_to_string(self.root.join(name))
    }

    fn starts_with(&self, name: &str, prefix: &str) -> io::Result<()> {
        let actual = self.read(name)?;
        require(actual.starts_with(prefix), || {
            format!("{name}: expected prefix {prefix:?}, got {actual:?}")
        })
    }
}

fn require(condition: bool, message: impl FnOnce() -> String) -> io::Result<()> {
    if condition {
        Ok(())
    } else {
        Err(io::Error::other(message()))
    }
}

pub(super) fn run(binary: &Path, root: &Path) -> io::Result<()> {
    let binary = binary.canonicalize()?;
    fs::create_dir(root)?;
    let fixture = Fixture {
        binary,
        root: root.canonicalize()?,
    };
    let root = &fixture.root;
    let home = root.join("home");
    fs::create_dir(&home)?;
    fs::create_dir(root.join("repo"))?;
    fixture.git(&["init", "-q", "-b", "main"])?;
    fixture.git(&["config", "user.email", "test@example.invalid"])?;
    fixture.git(&["config", "user.name", "Test"])?;
    for subject in ["old alpha", "middle Beta", "new gamma"] {
        fixture.git(&["commit", "--allow-empty", "-qm", subject])?;
    }
    use Input::{Pager, Script, Terminal};
    fixture.case(
        "focus-default",
        "<Enter>\n:save-view ../yes\n",
        None,
        Terminal,
    )?;
    fixture.starts_with("yes", "View: diff\n")?;
    fixture.case(
        "focus-parent",
        "<Enter>\n:save-view ../no\n",
        Some("set focus-child = no\n"),
        Terminal,
    )?;
    fixture.starts_with("no", "View: main\n")?;

    fixture.case(
        "stdin-script",
        ":set ignore-case = smart-case\n/beta<Enter>\n:save-display ../found\n:find-prev\n:save-display ../previous\n",
        None,
        Script,
    )?;
    let middle = fixture.git(&["rev-parse", "HEAD^"])?;
    for name in ["found", "previous"] {
        let display = fixture.read(name)?;
        require(display.contains(&middle), || {
            format!("{name}: no match for {middle} in {display:?}")
        })?;
    }
    fixture.case("stdin-pager", ":save-display ../pager\n", None, Pager)?;
    fixture.starts_with("pager", "pager input\n")?;

    fixture.case("repository-variables", ":!/bin/echo %(repo:head) %(repo:head-id) %(repo:is-inside-work-tree)\n:save-display ../repo-vars\n", None, Terminal)?;
    fixture.starts_with(
        "repo-vars",
        &format!("main {} true\n", fixture.git(&["rev-parse", "HEAD"])?),
    )?;
    fixture.case(
        "deny",
        ":exec ?/usr/bin/touch ../confirmed\nn\n",
        None,
        Terminal,
    )?;
    require(!root.join("confirmed").try_exists()?, || {
        "denied command executed".into()
    })?;
    fixture.case(
        "accept",
        ":exec ?/usr/bin/touch ../confirmed\ny\n",
        None,
        Terminal,
    )?;
    require(root.join("confirmed").is_file(), || {
        "confirmed command did not execute".into()
    })?;

    fixture.case(
        "options-save",
        ":save-options ../a.config\n",
        Some("set tab-size = 9\n"),
        Terminal,
    )?;
    fixture.case(
        "options-reload",
        ":save-options ../b.config\n",
        Some(&fixture.read("a.config")?),
        Terminal,
    )?;
    require(
        fs::read(root.join("a.config"))? == fs::read(root.join("b.config"))?,
        || "saved options changed on reload".into(),
    )?;
    for (name, path) in [("legacy", ".tigrc"), ("xdg", ".config/tig/config")] {
        let path = home.join(path);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(
            path,
            format!("bind generic <F1> @/usr/bin/touch ../{name}\n"),
        )?;
        fixture.case(&format!("user-{name}"), "<F1>\n", None, Terminal)?;
        require(root.join(name).is_file(), || {
            format!("{name} user config was not applied")
        })?;
    }
    println!("C03 passed: focus, search, stdin routing, zero output, repository variables, confirmation, exports, and user config");
    Ok(())
}
