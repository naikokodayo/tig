// SPDX-License-Identifier: GPL-3.0-or-later
use crate::{forward, Browser, Pane};
use nsh_platform_tui::{AppOptions, AppView, Root};
use ratatui::{
    backend::CrosstermBackend,
    crossterm::{
        cursor::{Hide, Show},
        event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
        execute,
        terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
    },
    Terminal,
};
use signal_hook::{consts::signal::*, flag, low_level};
use std::{
    cell::RefCell,
    ffi::{CStr, OsStr},
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{ffi::OsStrExt, fs::OpenOptionsExt, net::UnixStream},
    },
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

struct Screen {
    terminal: Terminal<CrosstermBackend<File>>,
    active: bool,
}

impl Screen {
    fn enter(&mut self) -> io::Result<()> {
        enable_raw_mode()?;
        self.active = true;
        execute!(self.terminal.backend_mut(), EnterAlternateScreen, Hide)?;
        let size = self.terminal.size()?;
        self.terminal
            .resize(ratatui::layout::Rect::new(0, 0, size.width, size.height))
    }

    fn leave(&mut self) -> io::Result<()> {
        if !self.active {
            return Ok(());
        }
        let modes = disable_raw_mode();
        let screen = execute!(self.terminal.backend_mut(), LeaveAlternateScreen, Show);
        self.active = modes.is_err() || screen.is_err();
        modes.and(screen)
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = self.leave();
    }
}

fn controlling_tty() -> io::Result<PathBuf> {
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

pub(crate) fn run() -> io::Result<()> {
    let path = controlling_tty()?;
    let tty = OpenOptions::new().read(true).write(true).open(&path)?;
    let fd = tty.as_raw_fd();
    require_foreground(fd)?;
    let (mut app, load_history) = Browser::new()?;
    let (mut reader, writer) = UnixStream::pair()?;
    reader.set_nonblocking(true)?;
    writer.set_nonblocking(true)?;
    let interrupted = Arc::new(AtomicUsize::new(0));
    let stop = Arc::new(AtomicUsize::new(0));
    for signal in [SIGHUP, SIGINT, SIGQUIT, SIGTERM] {
        flag::register_usize(signal, Arc::clone(&interrupted), signal as usize)?;
        low_level::pipe::register(signal, writer.try_clone()?)?;
    }
    flag::register_usize(SIGTSTP, Arc::clone(&stop), 1)?;
    for signal in [SIGTSTP, SIGWINCH] {
        low_level::pipe::register(signal, writer.try_clone()?)?;
    }

    if load_history {
        app.load = Some(crate::HistoryLoad::start()?);
    }

    // The pipe has been drained (or handed to Git). Crossterm now reads from
    // the real controlling terminal, even when all three stdio streams differed.
    let input = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    // SAFETY: input is open, and this process has finished using the original stdin.
    if unsafe { libc::dup2(input.as_raw_fd(), libc::STDIN_FILENO) } == -1 {
        return Err(io::Error::last_os_error());
    }
    drop(input);
    let error = Rc::new(RefCell::new(None));
    let writer = Arc::new(writer);
    let mut views = [
        AppView::new(AppOptions::default()),
        AppView::new(AppOptions::default()),
    ];
    for view in &mut views {
        let writer = Arc::clone(&writer);
        view.set_wake_callback(Some(Arc::new(move || {
            let _ = (&*writer).write(&[0]);
        })));
        let error = Rc::clone(&error);
        view.on_error(move |message| *error.borrow_mut() = Some(message.to_owned()));
        view.load(Root::of::<Pane>())?;
    }

    let mut screen = Screen {
        terminal: Terminal::new(CrosstermBackend::new(tty))?,
        active: false,
    };
    screen.enter()?;
    let mut size = screen.terminal.size()?;
    let mut rows = usize::from(size.height.saturating_sub(1));
    app.update(&mut views, rows)?;
    let mut dirty = app.load.is_none();
    let mut frame_due = None;
    let mut next_history_frame = Instant::now();
    loop {
        let signal = interrupted.load(Ordering::Relaxed) as libc::c_int;
        if signal != 0 {
            screen.leave()?;
            drop(app);
            return low_level::emulate_default_handler(signal);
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

        let new_size = screen.terminal.size()?;
        if size != new_size {
            size = new_size;
            rows = usize::from(size.height.saturating_sub(1));
            app.update(&mut views, rows)?;
            dirty = true;
        }

        if frame_due.is_some_and(|due| due <= Instant::now()) {
            app.update(&mut views, rows)?;
            frame_due = None;
            dirty = true;
            next_history_frame = Instant::now() + Duration::from_millis(33);
        }

        let deadline = views
            .iter()
            .enumerate()
            .filter(|(idx, _)| {
                if *idx == 0 {
                    app.history.is_some()
                } else {
                    app.detail.is_some()
                }
            })
            .filter_map(|(_, view)| view.next_frame_deadline())
            .min();
        if dirty || deadline.is_some_and(|due| due <= Instant::now()) {
            screen
                .terminal
                .draw(|frame| app.render(&mut views, frame))?;
            if let Some(message) = error.borrow_mut().take() {
                return Err(io::Error::other(message));
            }
            dirty = false;
            continue;
        }

        if event::poll(Duration::ZERO)? {
            if let Event::Key(key) = event::read()? {
                let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
                let host_key = !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER);
                if key.kind != KeyEventKind::Release && ctrl && key.code == KeyCode::Char('z') {
                    stop.store(1, Ordering::Relaxed);
                } else if key.kind != KeyEventKind::Release
                    && ((ctrl && key.code == KeyCode::Char('c'))
                        || (host_key && matches!(key.code, KeyCode::Char('q' | 'Q'))))
                {
                    return screen.leave();
                } else if key.kind != KeyEventKind::Release
                    && host_key
                    && app.key(key.code, rows)?
                {
                    app.update(&mut views, rows)?;
                    dirty = true;
                } else {
                    forward(&mut views[usize::from(app.detail_focused)], key);
                }
            }
            continue;
        }

        let history_fds = app.load.as_ref().map_or(
            [libc::pollfd {
                fd: -1,
                events: 0,
                revents: 0,
            }; 2],
            |load| load.poll_fds(),
        );
        // A child can close both pipes just before waitpid observes its exit.
        let child_due = (app.load.is_some() && history_fds.iter().all(|fd| fd.fd == -1))
            .then(|| Instant::now() + Duration::from_millis(10));
        let timeout = deadline
            .into_iter()
            .chain(frame_due)
            .chain(child_due)
            .min()
            .map_or(-1, |due| {
                let ms = due.saturating_duration_since(Instant::now()).as_millis();
                ms.saturating_add(1).min(i32::MAX as u128) as i32
            });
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
            history_fds[0],
            history_fds[1],
        ];
        // SAFETY: nonnegative entries refer to open descriptors for the duration of poll.
        if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) } == -1 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error);
        }
        if fds[0].revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
            return Err(io::Error::other("terminal disconnected"));
        }
        let [stdout, stderr] = [fds[2].revents != 0, fds[3].revents != 0];
        if (stdout || stderr || child_due.is_some()) && app.read_history(stdout, stderr)? {
            let now = Instant::now();
            frame_due = Some(if app.load.is_none() {
                now
            } else {
                now.max(next_history_frame)
            });
        }
        if fds[1].revents & libc::POLLIN != 0 {
            let mut bytes = [0; 4096];
            match reader.read(&mut bytes) {
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error),
            }
        }
    }
}
