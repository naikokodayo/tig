// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg(windows)]

use std::{
    ffi::OsStr,
    fs::File,
    io::{self, pipe, Read, Write},
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    ptr::{null, null_mut},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{SetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT, WAIT_OBJECT_0},
    Security::SECURITY_ATTRIBUTES,
    System::{
        Console::{ClosePseudoConsole, CreatePseudoConsole, COORD, HPCON},
        Pipes::CreatePipe,
        Threading::{
            CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess,
            InitializeProcThreadAttributeList, TerminateProcess, UpdateProcThreadAttribute,
            WaitForSingleObject, CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT,
            PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, STARTF_USESTDHANDLES, STARTUPINFOEXW,
        },
    },
};

struct Console(HPCON);

impl Drop for Console {
    fn drop(&mut self) {
        // SAFETY: this owns the pseudoconsole and output is drained by a separate thread.
        unsafe { ClosePseudoConsole(self.0) }
    }
}

struct Attributes(Vec<usize>);

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: this buffer was initialized and remains aligned and live.
        unsafe { DeleteProcThreadAttributeList(self.0.as_mut_ptr().cast()) }
    }
}

struct Process(OwnedHandle);

impl Drop for Process {
    fn drop(&mut self) {
        // SAFETY: this process is the isolated test child.
        unsafe {
            TerminateProcess(self.0.as_raw_handle(), 1);
            WaitForSingleObject(self.0.as_raw_handle(), 1000);
        }
    }
}

fn ok(result: i32) -> io::Result<()> {
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn inherited_pipe() -> io::Result<(File, File)> {
    let attrs = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: null_mut(),
        bInheritHandle: 1,
    };
    let (mut read, mut write) = (null_mut(), null_mut());
    // SAFETY: writable outputs and a valid initialized attributes structure.
    unsafe {
        ok(CreatePipe(&mut read, &mut write, &attrs, 0))?;
        Ok((File::from_raw_handle(read), File::from_raw_handle(write)))
    }
}

fn child(exe: &OsStr, console: &Console, stdin: &File, stdout: &File) -> io::Result<Process> {
    let mut size = 0;
    // SAFETY: the null pointer is the documented sizing query.
    unsafe { InitializeProcThreadAttributeList(null_mut(), 2, 0, &mut size) };
    let mut storage = vec![0_usize; size.div_ceil(size_of::<usize>())];
    let list = storage.as_mut_ptr().cast();
    // SAFETY: storage is aligned and has at least the requested byte length.
    unsafe { ok(InitializeProcThreadAttributeList(list, 2, 0, &mut size))? };
    let _attrs = Attributes(storage);
    let handles: [HANDLE; 2] = [stdin.as_raw_handle(), stdout.as_raw_handle()];
    // SAFETY: the pseudoconsole and the inherited handle list outlive CreateProcessW.
    unsafe {
        ok(UpdateProcThreadAttribute(
            list,
            0,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
            console.0 as *const _,
            size_of::<HPCON>(),
            null_mut(),
            null(),
        ))?;
        ok(UpdateProcThreadAttribute(
            list,
            0,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
            handles.as_ptr().cast(),
            size_of::<[HANDLE; 2]>(),
            null_mut(),
            null(),
        ))?;
    }
    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = handles[0];
    startup.StartupInfo.hStdOutput = handles[1];
    startup.StartupInfo.hStdError = handles[1];
    startup.lpAttributeList = list;
    let mut process = PROCESS_INFORMATION::default();
    let exe: Vec<_> = exe.encode_wide().chain([0]).collect();
    let home = std::env::temp_dir().join(format!("tig-conpty-no-home-{}", std::process::id()));
    let system = std::env::var_os("SystemRoot").ok_or(io::ErrorKind::NotFound)?;
    let mut environment = Vec::new();
    for (key, value) in [
        ("HOME", home.as_os_str()),
        ("SystemRoot", system.as_os_str()),
        ("TIGRC_SYSTEM", OsStr::new("")),
        ("TIGRC_USER", OsStr::new("")),
    ] {
        environment.extend(
            key.encode_utf16()
                .chain([b'=' as u16])
                .chain(value.encode_wide())
                .chain([0]),
        );
    }
    environment.push(0);
    // SAFETY: startup and process information are live, and exe is NUL terminated.
    unsafe {
        ok(CreateProcessW(
            exe.as_ptr(),
            null_mut(),
            null(),
            null(),
            1,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
            environment.as_ptr().cast(),
            null(),
            &startup.StartupInfo,
            &mut process,
        ))?;
        drop(OwnedHandle::from_raw_handle(process.hThread));
        Ok(Process(OwnedHandle::from_raw_handle(process.hProcess)))
    }
}

fn drain(mut reader: impl Read + Send + 'static) -> Receiver<Vec<u8>> {
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = [0; 8192];
        while let Ok(len) = reader.read(&mut bytes) {
            if len == 0 || send.send(bytes[..len].to_vec()).is_err() {
                break;
            }
        }
    });
    receive
}

fn contains_pager_row(screen: &[u8]) -> bool {
    let text = String::from_utf8_lossy(screen);
    // The wide cell may be followed by a cursor move before the next drawn cell.
    ["pager", "界", "row"]
        .iter()
        .all(|fragment| text.contains(fragment))
}

fn pager_with_key(key: &[u8], expected_exit: u32) -> io::Result<()> {
    let (input, mut keyboard) = pipe()?;
    let (screen, output) = pipe()?;
    let screen = drain(screen);
    let mut raw = 0;
    // SAFETY: both pipe ends and the output console handle are valid.
    let status = unsafe {
        CreatePseudoConsole(
            COORD { X: 80, Y: 24 },
            input.as_raw_handle(),
            output.as_raw_handle(),
            0,
            &mut raw,
        )
    };
    assert!(status >= 0, "CreatePseudoConsole HRESULT {status:#x}");
    let console = Console(raw);
    drop((input, output));

    let (stdin, mut text) = inherited_pipe()?;
    let (log, stdout) = inherited_pipe()?;
    // SAFETY: clear inheritance for the two parent-only handles.
    unsafe {
        ok(SetHandleInformation(
            text.as_raw_handle(),
            HANDLE_FLAG_INHERIT,
            0,
        ))?;
        ok(SetHandleInformation(
            log.as_raw_handle(),
            HANDLE_FLAG_INHERIT,
            0,
        ))?;
    }
    let log = drain(log);
    let process = child(
        OsStr::new(env!("CARGO_BIN_EXE_tig")),
        &console,
        &stdin,
        &stdout,
    )?;
    drop((stdin, stdout));
    text.write_all("pager 界 row\n".as_bytes())?;
    drop(text);

    let deadline = Instant::now() + Duration::from_secs(15);
    let mut seen = Vec::new();
    while !contains_pager_row(&seen) && Instant::now() < deadline {
        match screen.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(chunk) => seen.extend(chunk),
            Err(_) => break,
        }
    }
    assert!(
        contains_pager_row(&seen),
        "screen: {:?}, redirected diagnostics: {:?}",
        String::from_utf8_lossy(&seen),
        log.try_iter().flatten().collect::<Vec<_>>()
    );
    keyboard.write_all(key)?;
    let mut exit = 1;
    // SAFETY: keep the process handle live through wait and exit-code observation.
    unsafe {
        assert_eq!(
            WaitForSingleObject(process.0.as_raw_handle(), 10_000),
            WAIT_OBJECT_0
        );
        ok(GetExitCodeProcess(process.0.as_raw_handle(), &mut exit))?;
    }
    assert_eq!(exit, expected_exit);
    drop(process);
    drop(keyboard);
    drop(console);
    Ok(())
}

#[test]
fn pager_keeps_redirected_stdin_separate_from_conpty() -> io::Result<()> {
    pager_with_key(b"q", 0)
}

#[test]
fn pager_ctrl_c_exits_with_interrupt_status() -> io::Result<()> {
    pager_with_key(b"\x03", 130)
}

#[test]
fn pick_version_preserves_stderr_and_failure_contract() -> io::Result<()> {
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_tig-pick"))
        .arg("--version")
        .output()?;
    assert_eq!(result.status.code(), Some(1));
    assert!(result.stdout.is_empty());
    assert!(result.stderr.starts_with(b"tig version "));
    Ok(())
}
