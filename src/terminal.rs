// SPDX-License-Identifier: GPL-3.0-or-later
mod blob;
mod browser;
mod cells;
mod diff;
mod highlight;
mod history;
mod pager;
mod script;
mod view;

use self::{
    browser::Browser,
    script::{Script, Step},
    view::Pane,
};
use crate::{
    cli::{Launch, StdinRoute, View},
    config::Config,
    git::Context,
};
use nsh_platform_tui::{AppOptions, AppView, ColorDepth, Root};
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
#[cfg(unix)]
use signal_hook::{consts::signal::*, flag, low_level};
use std::{
    cell::RefCell,
    io,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

#[cfg(windows)]
use crate::platform::windows::console::{Events, Screen};
#[cfg(unix)]
use ratatui::{
    backend::CrosstermBackend,
    crossterm::{
        cursor::{Hide, Show},
        execute,
        terminal::{EnterAlternateScreen, LeaveAlternateScreen},
    },
    Terminal,
};
#[cfg(unix)]
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::{fs::OpenOptionsExt, net::UnixStream},
    },
    path::PathBuf,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};

#[cfg(unix)]
struct Screen {
    terminal: Terminal<CrosstermBackend<File>>,
    fd: libc::c_int,
    saved: Option<libc::termios>,
    display: bool,
}

#[cfg(unix)]
impl Screen {
    fn enter(&mut self) -> io::Result<()> {
        let mut saved = std::mem::MaybeUninit::uninit();
        // SAFETY: the backend owns fd, and tcgetattr initializes saved on success.
        unsafe {
            if libc::tcgetattr(self.fd, saved.as_mut_ptr()) == -1 {
                return Err(io::Error::last_os_error());
            }
            let saved = saved.assume_init();
            let mut raw = saved;
            libc::cfmakeraw(&mut raw);
            if libc::tcsetattr(self.fd, libc::TCSANOW, &raw) == -1 {
                return Err(io::Error::last_os_error());
            }
            self.saved = Some(saved);
        }
        if self.display {
            execute!(self.terminal.backend_mut(), EnterAlternateScreen, Hide)?;
            let size = self.terminal.size()?;
            self.terminal
                .resize(ratatui::layout::Rect::new(0, 0, size.width, size.height))?;
        }
        Ok(())
    }

    fn leave(&mut self) -> io::Result<()> {
        let Some(saved) = self.saved else {
            return Ok(());
        };
        let screen = if self.display {
            execute!(self.terminal.backend_mut(), LeaveAlternateScreen, Show)
        } else {
            Ok(())
        };
        self.restore_modes(&saved)?;
        if screen.is_ok() {
            self.saved = None;
        }
        screen
    }
    fn restore_modes(&self, saved: &libc::termios) -> io::Result<()> {
        // SAFETY: the backend still owns fd, and saved came from tcgetattr on it.
        if unsafe { libc::tcsetattr(self.fd, libc::TCSAFLUSH, saved) } == -1 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

#[cfg(unix)]
impl Drop for Screen {
    fn drop(&mut self) {
        let _ = self.leave();
    }
}

#[cfg(target_os = "linux")]
fn controlling_tty() -> io::Result<PathBuf> {
    Ok(PathBuf::from("/dev/tty"))
}

#[cfg(target_os = "macos")]
fn controlling_tty() -> io::Result<PathBuf> {
    use std::{
        ffi::{CStr, OsStr},
        os::unix::ffi::OsStrExt,
        path::Path,
    };

    // Darwin poll/kqueue reject the /dev/tty alias. Open its backing device.
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: libproc receives an appropriately sized output buffer for this flavor.
    unsafe {
        if libc::proc_pidinfo(
            libc::getpid(),
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        ) != size
        {
            return Err(io::Error::last_os_error());
        }
        let name = libc::devname(info.assume_init().e_tdev as libc::dev_t, libc::S_IFCHR);
        if name.is_null() {
            return Err(io::Error::other("no controlling terminal"));
        }
        Ok(Path::new("/dev").join(OsStr::from_bytes(CStr::from_ptr(name).to_bytes())))
    }
}

#[cfg(unix)]
fn require_foreground(fd: libc::c_int) -> io::Result<()> {
    // SAFETY: fd is the open control terminal.
    if unsafe { libc::tcgetpgrp(fd) == libc::getpgrp() } {
        Ok(())
    } else {
        Err(io::Error::other(
            "controlling terminal is not in the foreground",
        ))
    }
}

pub(crate) fn run(launch: Launch, context: Context) -> io::Result<Option<String>> {
    let pick = launch.pick;
    let config = Config::load(&context, pick)?;
    let mut script = Script::load(&context.cwd)?;
    let display = std::env::var_os("TIG_NO_DISPLAY").is_none();
    #[cfg(windows)]
    let console_events = Events::new()?;
    #[cfg(windows)]
    let mut screen = Screen::open(display).map_err(|error| {
        if pick {
            io::Error::other("Failed to open tty for input")
        } else {
            error
        }
    })?;
    #[cfg(unix)]
    let (path, tty) = controlling_tty()
        .and_then(|path| {
            let tty = OpenOptions::new()
                .read(true)
                .write(true)
                .open(&path)
                .map_err(|error| {
                    io::Error::other(format!("could not open controlling terminal: {error}"))
                })?;
            Ok((path, tty))
        })
        .map_err(|error| {
            if pick {
                io::Error::other("Failed to open tty for input")
            } else {
                error
            }
        })?;
    if pick && launch.stdin != StdinRoute::Pager && context.discover()?.is_none() {
        return Err(io::Error::other(
            if launch.view == View::Main
                && matches!(launch.stdin, StdinRoute::Raw | StdinRoute::Git)
            {
                "No revisions match the given arguments."
            } else {
                "Not a git repository"
            },
        ));
    }
    #[cfg(unix)]
    let fd = tty.as_raw_fd();
    #[cfg(unix)]
    let (mut reader, wake, interrupted, stop, handed_off) = {
        require_foreground(fd)?;
        let (reader, writer) = UnixStream::pair()?;
        reader.set_nonblocking(true)?;
        writer.set_nonblocking(true)?;
        let interrupted = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicUsize::new(0));
        for signal in [SIGHUP, SIGQUIT, SIGTERM] {
            flag::register_usize(signal, Arc::clone(&interrupted), signal as usize)?;
            low_level::pipe::register(signal, writer.try_clone()?)?;
        }
        let handed_off = Arc::new(AtomicBool::new(false));
        // The child shares Tig's foreground group. A terminal interrupt belongs to it while handed off.
        unsafe {
            let handed_off = Arc::clone(&handed_off);
            let interrupted = Arc::clone(&interrupted);
            low_level::register(SIGINT, move || {
                if !handed_off.load(Ordering::Relaxed) {
                    interrupted.store(SIGINT as usize, Ordering::Relaxed);
                }
            })?;
        }
        low_level::pipe::register(SIGINT, writer.try_clone()?)?;
        // During foreground execution the terminal is cooked, so normal shell job control applies.
        unsafe {
            let handed_off = Arc::clone(&handed_off);
            let stop = Arc::clone(&stop);
            low_level::register(SIGTSTP, move || {
                if handed_off.load(Ordering::Relaxed) {
                    libc::kill(libc::getpid(), libc::SIGSTOP);
                } else {
                    stop.store(1, Ordering::Relaxed);
                }
            })?;
        }
        for signal in [SIGTSTP, SIGWINCH] {
            low_level::pipe::register(signal, writer.try_clone()?)?;
        }

        let writer = Arc::new(writer);
        let wake = {
            let writer = Arc::clone(&writer);
            Arc::new(move || {
                let _ = (&*writer).write(&[0]);
            })
        };
        (
            reader,
            wake as Arc<dyn Fn() + Send + Sync>,
            interrupted,
            stop,
            handed_off,
        )
    };
    #[cfg(windows)]
    let wake = console_events.callback();
    let context_path = context.cwd.clone();
    #[cfg(unix)]
    let colors = if display { cells::color_count(fd) } else { 0 };
    #[cfg(windows)]
    let colors = if display && std::env::var_os("NO_COLOR").is_none_or(|value| value.is_empty()) {
        256
    } else {
        0
    };
    #[cfg(unix)]
    let mut screen = Screen {
        terminal: Terminal::new(CrosstermBackend::new(tty))?,
        fd,
        saved: None,
        display,
    };
    let size_for = |screen: &Screen| -> io::Result<ratatui::layout::Size> {
        let mut size = screen.terminal.size()?;
        if !display {
            size.width = screen_dimension("COLUMNS", size.width, 80);
            size.height = screen_dimension("LINES", size.height, 24);
        }
        Ok(size)
    };
    let mut size = size_for(&screen)?;
    let viewport =
        |size: ratatui::layout::Size| ratatui::layout::Rect::new(0, 0, size.width, size.height);
    let mut app = Browser::new(launch, context, Arc::clone(&wake), config, viewport(size))?;

    #[cfg(unix)]
    {
        // Crossterm reads keyboard events from the controlling terminal.
        let input = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path)?;
        // SAFETY: input is open, and this process has finished using the original stdin.
        if unsafe { libc::dup2(input.as_raw_fd(), libc::STDIN_FILENO) } == -1 {
            return Err(io::Error::last_os_error());
        }
        drop(input);
    }
    let error = Rc::new(RefCell::new(None));
    let mut views = std::array::from_fn(|_| {
        let mut options = AppOptions::default();
        #[cfg(windows)]
        {
            options.cache = nsh_platform_tui::CacheOptions::off();
        }
        options.capabilities.colors = match colors {
            0 => ColorDepth::Monochrome,
            1..=16 => ColorDepth::Ansi16,
            _ if std::env::var_os("COLORTERM")
                .is_some_and(|value| value == "truecolor" || value == "24bit") =>
            {
                ColorDepth::TrueColor
            }
            _ => ColorDepth::Ansi256,
        };
        AppView::new(options)
    });
    for view in &mut views {
        view.set_wake_callback(Some(Arc::clone(&wake)));
        let error = Rc::clone(&error);
        view.on_error(move |message| *error.borrow_mut() = Some(message.to_owned()));
        view.load(Root::of::<Pane>())?;
    }

    screen.enter()?;
    size = size_for(&screen)?;
    app.update(&mut views, viewport(size))?;
    let mut dirty = !app.loading();
    let mut frame_due = None;
    let mut next_history_frame = Instant::now();
    let mut periodic = None;
    let mut input_ready = false;
    loop {
        #[cfg(windows)]
        if console_events.interrupted() {
            screen.leave()?;
            return Err(io::ErrorKind::Interrupted.into());
        }
        #[cfg(unix)]
        {
            let signal = interrupted.load(Ordering::Relaxed) as libc::c_int;
            if signal != 0 {
                screen.leave()?;
                drop(app);
                if pick && matches!(signal, SIGHUP | SIGTERM) {
                    return Ok(None);
                }
                if signal == SIGTERM {
                    // The upstream terminal exits with status 1 after SIGTERM.
                    std::process::exit(libc::EXIT_FAILURE);
                }
                return low_level::emulate_default_handler(signal).map(|()| None);
            }
            if stop.swap(0, Ordering::Relaxed) != 0 {
                screen.leave()?;
                // SIGTSTP is ignored in an orphan PTY group, even with its default action.
                low_level::emulate_default_handler(SIGSTOP)?;
                if interrupted.load(Ordering::Relaxed) != 0 {
                    continue;
                }
                require_foreground(fd)?;
                screen.enter()?;
                dirty = true;
            }
        }

        if pick && app.finish_pick() {
            screen.leave()?;
            return Ok(app.picked.take());
        }

        let new_size = size_for(&screen)?;
        if size != new_size {
            size = new_size;
            app.update(&mut views, viewport(size))?;
            dirty = true;
        }

        if frame_due.is_some_and(|due| due <= Instant::now()) {
            app.update(&mut views, viewport(size))?;
            frame_due = None;
            dirty = true;
            next_history_frame = Instant::now() + Duration::from_millis(33);
        }

        if let Some(mut external) = app.external.take() {
            let foreground = script.is_none() && !external.silent && !external.echo;
            let saved = screen.saved;
            #[cfg(windows)]
            if foreground {
                screen.leave()?;
                screen.foreground(&mut external.command)?;
                console_events.handoff(true);
            }
            #[cfg(unix)]
            if foreground {
                screen.leave()?;
                let tty = || {
                    OpenOptions::new()
                        .read(true)
                        .write(true)
                        .open(controlling_tty()?)
                };
                external.command.stdin(tty()?).stdout(tty()?).stderr(tty()?);
                handed_off.store(true, Ordering::Relaxed);
            }
            let mut result = external.run(script.is_some());
            #[cfg(windows)]
            if foreground {
                console_events.handoff(false);
                if let Some(saved) = &saved {
                    screen.restore_modes(saved)?;
                }
                if console_events.interrupted() {
                    continue;
                }
                if !matches!(&result, Ok(None)) || (!external.exit && !external.quick) {
                    let message = match &result {
                        Ok(message) => message.clone(),
                        Err(error) => Some(error.to_string()),
                    };
                    screen.prompt(message.as_deref())?;
                }
                if !external.exit && !console_events.interrupted() {
                    screen.enter()?;
                }
            }
            #[cfg(unix)]
            if foreground {
                require_foreground(fd)?;
                // Reset the tty before prompting, even if the child left raw mode enabled.
                if let Some(saved) = &saved {
                    screen.restore_modes(saved)?;
                }
                let failed = !matches!(&result, Ok(None));
                if interrupted.load(Ordering::Relaxed) == 0
                    && (failed || (!external.exit && !external.quick))
                {
                    let mut tty = OpenOptions::new()
                        .read(true)
                        .write(true)
                        .open(controlling_tty()?)?;
                    match &result {
                        Ok(Some(message)) => writeln!(tty, "{message}")?,
                        Err(error) => writeln!(tty, "{error}")?,
                        _ => {}
                    }
                    write!(tty, "Press Enter to continue")?;
                    for byte in (&mut tty).bytes() {
                        if byte? == b'\n' {
                            break;
                        }
                    }
                    if let Some(saved) = &saved {
                        screen.restore_modes(saved)?;
                    }
                }
                handed_off.store(false, Ordering::Relaxed);
                if interrupted.load(Ordering::Relaxed) != 0 {
                    continue;
                }
                if !external.exit {
                    screen.enter()?;
                }
            }
            if external.exit {
                screen.leave()?;
                return Ok(None);
            }
            if external.editor && !matches!(&result, Ok(None)) {
                app.disable_editor_line_number();
            }
            if !external.echo
                && let Err(error) = app.refresh_after_command()
                && matches!(&result, Ok(None))
            {
                result = Err(error);
            }
            app.report(result.unwrap_or_else(|error| Some(error.to_string())));
            app.update(&mut views, viewport(size))?;
            dirty = true;
        }

        if let Some(interval) = app.refresh_interval() {
            let now = Instant::now();
            let due = periodic.get_or_insert(now + interval);
            if *due <= now {
                *due = now + interval;
                app.refresh_periodic()?;
            }
        } else {
            periodic = None;
        }

        if let Some(path) = app.requested_script.take() {
            if script.is_some() {
                app.report(Some("Scripts cannot be run from scripts".into()));
            } else {
                match Script::open(&path, &context_path) {
                    Ok(input) => script = Some(input),
                    Err(error) => app.report(Some(error.to_string())),
                }
            }
            app.update(&mut views, viewport(size))?;
            dirty = true;
        }

        if !app.loading()
            && let Some(input) = &mut script
        {
            match input.next()? {
                Some(step) => {
                    let quit = match step {
                        Step::Key(key) => app.dispatch_key(key, viewport(size))?,
                        Step::Command(line) => app.command_line(&line, viewport(size))?,
                    };
                    if quit {
                        screen.leave()?;
                        return Ok(None);
                    }
                    app.update(&mut views, viewport(size))?;
                    dirty = true;
                    continue;
                }
                None => script = None,
            }
        }

        let deadline = views
            .iter()
            .zip(app.areas(viewport(size)))
            .filter(|(_, area)| !area.is_empty())
            .filter_map(|(view, _)| view.next_frame_deadline())
            .min()
            .filter(|_| display);
        if dirty || deadline.is_some_and(|due| due <= Instant::now()) {
            if display {
                screen
                    .terminal
                    .draw(|frame| app.render(&mut views, frame, colors))?;
            }
            if let Some(message) = error.borrow_mut().take() {
                return Err(io::Error::other(message));
            }
            dirty = false;
            continue;
        }

        // Crossterm's poll backend needs a nonzero timeout to drain pending events.
        input_ready = input_ready && event::poll(Duration::from_millis(2))?;
        if input_ready {
            if let Event::Key(key) = event::read()? {
                let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
                if key.kind != KeyEventKind::Release {
                    #[cfg(unix)]
                    if ctrl && key.code == KeyCode::Char('z') {
                        stop.store(1, Ordering::Relaxed);
                        continue;
                    }
                    #[cfg(windows)]
                    if ctrl && key.code == KeyCode::Char('c') && !app.has_prompt() {
                        screen.leave()?;
                        return Err(io::ErrorKind::Interrupted.into());
                    }
                    if app.dispatch_key(key, viewport(size))? {
                        screen.leave()?;
                        return Ok(app.picked.take());
                    } else {
                        app.update(&mut views, viewport(size))?;
                        dirty = true;
                    }
                }
            }
            continue;
        }

        let timeout = deadline
            .into_iter()
            .chain(frame_due)
            .chain(periodic)
            .min()
            .map_or(-1, |due| {
                let ms = due.saturating_duration_since(Instant::now()).as_millis();
                ms.saturating_add(1).min(i32::MAX as u128) as i32
            });
        #[cfg(unix)]
        let input = {
            let mut fds = [
                libc::pollfd {
                    fd,
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: reader.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: app.input_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            // SAFETY: nonnegative entries refer to open descriptors for the duration of poll.
            if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) } == -1 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(error);
            }
            input_ready = fds[0].revents & libc::POLLIN != 0;
            if fds[0].revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
                return Err(io::Error::other("terminal disconnected"));
            }
            if fds[1].revents & libc::POLLIN != 0 {
                let mut bytes = [0; 4096];
                match reader.read(&mut bytes) {
                    Ok(_) => {}
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                    Err(error) => return Err(error),
                }
            }
            fds[2].revents != 0
        };
        #[cfg(windows)]
        let input = {
            let (key, input) = console_events.wait(&screen, app.input(), timeout)?;
            input_ready = key;
            input
        };
        if app.receive(input)? {
            let now = Instant::now();
            frame_due = Some(if app.loading() {
                now.max(next_history_frame)
            } else {
                now
            });
        }
    }
}

fn screen_dimension(name: &str, measured: u16, default: u16) -> u16 {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse::<u16>().ok())
        .filter(|&value| value > 0)
        .unwrap_or(if measured == 0 { default } else { measured })
}
