// SPDX-License-Identifier: GPL-3.0-or-later
use ratatui::{backend::CrosstermBackend, Terminal};
use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    process::Command,
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        Arc, OnceLock,
    },
};
use windows_sys::Win32::{
    Foundation::{ERROR_BROKEN_PIPE, ERROR_NO_DATA, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT},
    Storage::FileSystem::{GetFileType, FILE_TYPE_PIPE},
    System::{
        Console::{
            GetConsoleCursorInfo, GetConsoleMode, GetConsoleOutputCP, SetConsoleCtrlHandler,
            SetConsoleCursorInfo, SetConsoleMode, SetConsoleOutputCP, CONSOLE_CURSOR_INFO,
            CTRL_BREAK_EVENT, CTRL_CLOSE_EVENT, CTRL_C_EVENT, CTRL_LOGOFF_EVENT,
            CTRL_SHUTDOWN_EVENT, ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT, ENABLE_PROCESSED_INPUT,
            ENABLE_PROCESSED_OUTPUT, ENABLE_VIRTUAL_TERMINAL_INPUT,
            ENABLE_VIRTUAL_TERMINAL_PROCESSING, ENABLE_WINDOW_INPUT,
        },
        Pipes::PeekNamedPipe,
        Threading::{
            CreateEventW, ResetEvent, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
            INFINITE,
        },
    },
};

pub(crate) fn pipe_ready(pipe: &impl AsRawHandle) -> io::Result<bool> {
    let handle = pipe.as_raw_handle();
    // SAFETY: the borrowed handle and byte-count output remain live.
    unsafe {
        if GetFileType(handle) != FILE_TYPE_PIPE {
            return Ok(true);
        }
        let mut available = 0;
        if PeekNamedPipe(
            handle,
            null_mut(),
            0,
            null_mut(),
            &mut available,
            null_mut(),
        ) != 0
        {
            return Ok(available != 0);
        }
        let error = io::Error::last_os_error();
        if matches!(error.raw_os_error(), Some(code) if code == ERROR_BROKEN_PIPE as i32 || code == ERROR_NO_DATA as i32)
        {
            return Ok(true);
        }
        Err(error)
    }
}

fn device(name: &str) -> io::Result<File> {
    OpenOptions::new().read(true).write(true).open(name)
}

fn check(success: i32) -> io::Result<()> {
    if success == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Modes {
    input: u32,
    output: u32,
    codepage: u32,
    cursor: CONSOLE_CURSOR_INFO,
}

pub(crate) struct Screen {
    pub(crate) terminal: Terminal<CrosstermBackend<File>>,
    pub(crate) saved: Option<Modes>,
    input: File,
    output: File,
    display: bool,
    alternate: bool,
}

impl Screen {
    pub(crate) fn open(display: bool) -> io::Result<Self> {
        let input = device("CONIN$")?;
        let output = device("CONOUT$")?;
        Ok(Self {
            terminal: Terminal::new(CrosstermBackend::new(output.try_clone()?))?,
            input,
            output,
            saved: None,
            display,
            alternate: false,
        })
    }

    pub(crate) fn enter(&mut self) -> io::Result<()> {
        let mut modes = Modes {
            input: 0,
            output: 0,
            codepage: 0,
            cursor: CONSOLE_CURSOR_INFO::default(),
        };
        let input = self.input.as_raw_handle();
        let output = self.output.as_raw_handle();
        // SAFETY: both files own live console handles and output fields are writable.
        unsafe {
            check(GetConsoleMode(input, &mut modes.input))?;
            check(GetConsoleMode(output, &mut modes.output))?;
            check(GetConsoleCursorInfo(output, &mut modes.cursor))?;
            modes.codepage = GetConsoleOutputCP();
            if modes.codepage == 0 {
                return Err(io::Error::last_os_error());
            }
            self.saved = Some(modes);
            check(SetConsoleMode(
                input,
                (modes.input
                    & !(ENABLE_LINE_INPUT
                        | ENABLE_ECHO_INPUT
                        | ENABLE_PROCESSED_INPUT
                        | ENABLE_VIRTUAL_TERMINAL_INPUT))
                    | ENABLE_WINDOW_INPUT,
            ))?;
            if self.display {
                check(SetConsoleMode(
                    output,
                    modes.output | ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING,
                ))?;
                check(SetConsoleOutputCP(65001))?;
            }
        }
        if self.display {
            self.alternate = true;
            self.output.write_all(b"\x1b[?1049h\x1b[?25l")?;
            let size = self.terminal.size()?;
            self.terminal
                .resize(ratatui::layout::Rect::new(0, 0, size.width, size.height))?;
        }
        Ok(())
    }

    pub(crate) fn restore_modes(&self, modes: &Modes) -> io::Result<()> {
        // SAFETY: the console handles are open and all values were captured in enter.
        unsafe {
            let input = check(SetConsoleMode(self.input.as_raw_handle(), modes.input));
            let output = check(SetConsoleMode(self.output.as_raw_handle(), modes.output));
            let codepage = check(SetConsoleOutputCP(modes.codepage));
            let cursor = check(SetConsoleCursorInfo(
                self.output.as_raw_handle(),
                &modes.cursor,
            ));
            input.and(output).and(codepage).and(cursor)
        }
    }

    pub(crate) fn leave(&mut self) -> io::Result<()> {
        let Some(modes) = self.saved else {
            return Ok(());
        };
        let screen = if self.alternate {
            self.output.write_all(b"\x1b[?1049l")
        } else {
            Ok(())
        };
        if screen.is_ok() {
            self.alternate = false;
        }
        let result = screen.and(self.restore_modes(&modes));
        if result.is_ok() {
            self.saved = None;
        }
        result
    }

    pub(crate) fn foreground(&self, command: &mut Command) -> io::Result<()> {
        command
            .stdin(self.input.try_clone()?)
            .stdout(self.output.try_clone()?)
            .stderr(self.output.try_clone()?);
        Ok(())
    }

    pub(crate) fn prompt(&self, message: Option<&str>) -> io::Result<()> {
        let mut out = &self.output;
        if let Some(message) = message {
            writeln!(out, "{message}")?;
        }
        write!(out, "Press Enter to continue")?;
        loop {
            if INTERRUPTED.load(Ordering::Relaxed) != 0 {
                return Ok(());
            }
            use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind};
            if event::poll(std::time::Duration::from_millis(50))?
                && matches!(event::read()?, Event::Key(key) if key.code == KeyCode::Enter && key.kind != KeyEventKind::Release)
            {
                return Ok(());
            }
        }
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = self.leave();
    }
}

static WAKE: OnceLock<OwnedHandle> = OnceLock::new();
static CLEANED: OnceLock<OwnedHandle> = OnceLock::new();
static HANDED_OFF: AtomicBool = AtomicBool::new(false);
static INTERRUPTED: AtomicU32 = AtomicU32::new(0);

fn event(manual_reset: bool) -> io::Result<OwnedHandle> {
    // SAFETY: no input buffers, unnamed and initially nonsignaled.
    let raw = unsafe { CreateEventW(null(), i32::from(manual_reset), 0, null()) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreateEventW returned a new handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}

fn wake() {
    if let Some(handle) = WAKE.get() {
        // SAFETY: the event lives for the lifetime of the process.
        unsafe {
            SetEvent(handle.as_raw_handle());
        }
    }
}

unsafe extern "system" fn control(kind: u32) -> i32 {
    match kind {
        CTRL_C_EVENT | CTRL_BREAK_EVENT if HANDED_OFF.load(Ordering::Relaxed) => return 1,
        CTRL_C_EVENT | CTRL_BREAK_EVENT | CTRL_CLOSE_EVENT | CTRL_LOGOFF_EVENT
        | CTRL_SHUTDOWN_EVENT => {}
        _ => return 0,
    }
    INTERRUPTED.store(kind + 1, Ordering::Relaxed);
    wake();
    if matches!(
        kind,
        CTRL_CLOSE_EVENT | CTRL_LOGOFF_EVENT | CTRL_SHUTDOWN_EVENT
    ) && let Some(handle) = CLEANED.get()
    {
        // SAFETY: the event lives for the lifetime of the process.
        unsafe {
            WaitForSingleObject(handle.as_raw_handle(), 1500);
        }
    }
    1
}

pub(crate) struct Events;

impl Events {
    pub(crate) fn new() -> io::Result<Self> {
        if WAKE.get().is_none() {
            let _ = WAKE.set(event(false)?);
        }
        if CLEANED.get().is_none() {
            let _ = CLEANED.set(event(true)?);
        }
        INTERRUPTED.store(0, Ordering::Relaxed);
        HANDED_OFF.store(false, Ordering::Relaxed);
        // SAFETY: static callback and a process-lifetime event.
        unsafe {
            check(ResetEvent(CLEANED.get().unwrap().as_raw_handle()))?;
            check(SetConsoleCtrlHandler(Some(control), 1))?;
        }
        Ok(Self)
    }

    pub(crate) fn callback(&self) -> Arc<dyn Fn() + Send + Sync> {
        Arc::new(wake)
    }

    pub(crate) fn interrupted(&self) -> bool {
        INTERRUPTED.load(Ordering::Relaxed) != 0
    }

    pub(crate) fn handoff(&self, active: bool) {
        HANDED_OFF.store(active, Ordering::Relaxed);
    }

    pub(crate) fn wait(
        &self,
        screen: &Screen,
        input: Option<&File>,
        timeout: i32,
    ) -> io::Result<(bool, bool)> {
        let handles = [
            screen.input.as_raw_handle(),
            WAKE.get().unwrap().as_raw_handle(),
        ];
        let ready = input.map(pipe_ready).transpose()?.unwrap_or(false);
        let interval = if ready {
            0
        } else if input.is_some() {
            if timeout < 0 {
                16
            } else {
                timeout.min(16) as u32
            }
        } else if timeout < 0 {
            INFINITE
        } else {
            timeout as u32
        };
        // SAFETY: both handles and the handle array remain live for the wait.
        match unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, interval) } {
            WAIT_OBJECT_0 => Ok((true, ready)),
            value if value == WAIT_OBJECT_0 + 1 || value == WAIT_TIMEOUT => Ok((false, ready)),
            WAIT_FAILED => Err(io::Error::last_os_error()),
            _ => Err(io::Error::other("unexpected console wait result")),
        }
    }
}

impl Drop for Events {
    fn drop(&mut self) {
        // SAFETY: process-lifetime event and matching registered callback.
        unsafe {
            SetEvent(CLEANED.get().unwrap().as_raw_handle());
            SetConsoleCtrlHandler(Some(control), 0);
        }
    }
}
