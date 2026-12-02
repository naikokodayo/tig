// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg(windows)]

use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{self, pipe, Read, Write},
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    process::Command,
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

fn child(
    exe: &Path,
    arguments: &str,
    console: &Console,
    stdio: Option<(&File, &File)>,
    cwd: Option<&Path>,
    extra_env: &[(&str, &OsStr)],
) -> io::Result<Process> {
    let mut size = 0;
    let count = if stdio.is_some() { 2 } else { 1 };
    // SAFETY: the null pointer is the documented sizing query.
    unsafe { InitializeProcThreadAttributeList(null_mut(), count, 0, &mut size) };
    let mut storage = vec![0_usize; size.div_ceil(size_of::<usize>())];
    let list = storage.as_mut_ptr().cast();
    // SAFETY: storage is aligned and has at least the requested byte length.
    unsafe { ok(InitializeProcThreadAttributeList(list, count, 0, &mut size))? };
    let _attrs = Attributes(storage);
    let handles: Option<[HANDLE; 2]> =
        stdio.map(|(stdin, stdout)| [stdin.as_raw_handle(), stdout.as_raw_handle()]);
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
        if let Some(handles) = &handles {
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
    }
    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    if let Some(handles) = &handles {
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = handles[0];
        startup.StartupInfo.hStdOutput = handles[1];
        startup.StartupInfo.hStdError = handles[1];
    }
    startup.lpAttributeList = list;
    let mut process = PROCESS_INFORMATION::default();
    let exe: Vec<_> = exe.as_os_str().encode_wide().chain([0]).collect();
    let mut command_line = [b'"' as u16]
        .into_iter()
        .chain(exe[..exe.len() - 1].iter().copied())
        .chain([b'"' as u16, b' ' as u16])
        .chain(arguments.encode_utf16())
        .chain([0])
        .collect::<Vec<_>>();
    let directory: Option<Vec<_>> =
        cwd.map(|path| path.as_os_str().encode_wide().chain([0]).collect());
    let home = std::env::temp_dir().join(format!("tig-conpty-no-home-{}", std::process::id()));
    let system = std::env::var_os("SystemRoot").ok_or(io::ErrorKind::NotFound)?;
    let mut environment = Vec::new();
    let mut vars = vec![
        ("HOME", home.as_os_str()),
        ("SystemRoot", system.as_os_str()),
        ("TIGRC_SYSTEM", OsStr::new("")),
        ("TIGRC_USER", OsStr::new("")),
    ];
    vars.retain(|(key, _)| {
        !extra_env
            .iter()
            .any(|(extra, _)| extra.eq_ignore_ascii_case(key))
    });
    vars.extend_from_slice(extra_env);
    vars.sort_unstable_by_key(|(key, _)| key.to_ascii_uppercase());
    for (key, value) in vars {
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
            command_line.as_mut_ptr(),
            null(),
            null(),
            i32::from(handles.is_some()),
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
            environment.as_ptr().cast(),
            directory.as_ref().map_or(null(), |path| path.as_ptr()),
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

fn open_console() -> io::Result<(Console, io::PipeWriter, Receiver<Vec<u8>>)> {
    let (input, keyboard) = pipe()?;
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
    Ok((console, keyboard, screen))
}

fn pager_with_key(key: &[u8], expected_exit: u32) -> io::Result<()> {
    let (console, mut keyboard, screen) = open_console()?;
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
        &bin("tig"),
        "",
        &console,
        Some((&stdin, &stdout)),
        None,
        &[],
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
    let result = Command::new(bin("tig-pick")).arg("--version").output()?;
    assert_eq!(result.status.code(), Some(1));
    assert!(result.stdout.is_empty());
    assert!(result.stderr.starts_with(b"tig version "));
    Ok(())
}

fn bin(name: &str) -> PathBuf {
    if let Some(dir) = std::env::var_os("TIG_NATIVE_BINDIR") {
        return PathBuf::from(dir).join(format!("{name}.exe"));
    }
    match name {
        "tig" => env!("CARGO_BIN_EXE_tig").into(),
        "tig-pick" => env!("CARGO_BIN_EXE_tig-pick").into(),
        _ => unreachable!(),
    }
}

fn git_exe() -> io::Result<PathBuf> {
    if let Some(path) = std::env::var_os("TIG_NATIVE_GIT") {
        let path = PathBuf::from(path);
        if path.is_absolute() && path.is_file() {
            return Ok(path);
        }
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .filter(|part| part.is_absolute())
        .map(|dir| dir.join("git.exe"))
        .find(|path| path.is_file())
        .ok_or_else(|| {
            io::Error::other("set TIG_NATIVE_GIT to an absolute Git for Windows executable")
        })
}

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> io::Result<Self> {
        for id in 0..64 {
            let root =
                std::env::temp_dir().join(format!("tig NTFS 界 {} {id}", std::process::id()));
            match fs::create_dir(&root) {
                Ok(()) => return Ok(Self(root)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        Err(io::ErrorKind::AlreadyExists.into())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn fixture_git(exe: &Path, cwd: &Path, args: &[&str]) -> io::Result<Vec<u8>> {
    let output = Command::new(exe)
        .current_dir(cwd)
        .env_clear()
        .env(
            "SystemRoot",
            std::env::var_os("SystemRoot").ok_or(io::ErrorKind::NotFound)?,
        )
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args([
            "-c",
            "user.name=Tig Test",
            "-c",
            "user.email=tig@example.invalid",
        ])
        .args(args)
        .output()?;
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(output.stdout)
}

fn snapshot(root: &Path) -> io::Result<Vec<(PathBuf, Vec<u8>)>> {
    fn collect(root: &Path, dir: &Path, result: &mut Vec<(PathBuf, Vec<u8>)>) -> io::Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            if entry.file_type()?.is_dir() {
                collect(root, &path, result)?;
            } else {
                result.push((
                    path.strip_prefix(root).unwrap().to_owned(),
                    fs::read(&path)?,
                ));
            }
        }
        Ok(())
    }
    let mut result = Vec::new();
    collect(root, root, &mut result)?;
    result.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));
    Ok(result)
}

fn screen_text(mut bytes: &[u8]) -> String {
    let mut text = Vec::with_capacity(bytes.len());
    while let Some((&byte, rest)) = bytes.split_first() {
        bytes = rest;
        if byte != 0x1b {
            text.push(byte);
        } else if let Some(csi) = bytes.strip_prefix(b"[") {
            let Some(end) = csi.iter().position(|byte| (0x40..=0x7e).contains(byte)) else {
                break;
            };
            match csi[end] {
                b'C' => {
                    let columns = std::str::from_utf8(&csi[..end])
                        .ok()
                        .and_then(|text| text.parse::<usize>().ok())
                        .unwrap_or(1)
                        .clamp(1, 80);
                    text.extend(std::iter::repeat_n(b' ', columns));
                }
                b'm' => {}
                _ => text.push(b'\n'),
            }
            bytes = &csi[end + 1..];
        } else if let Some(osc) = bytes.strip_prefix(b"]") {
            let Some(end) = osc.iter().position(|&byte| byte == 7) else {
                break;
            };
            bytes = &osc[end + 1..];
        }
    }
    String::from_utf8_lossy(&text).into_owned()
}

#[test]
fn screen_wait_matches_conpty_cursor_forward_spaces() {
    assert!(
        screen_text(b"\x1b[1;11Hindex.lock\x1b[1Calready\x1b[1Cexists\x1b[m")
            .contains("index.lock already exists")
    );
    assert!(
        !screen_text(b"index.lock\x1b[2;1Halready exists").contains("index.lock already exists")
    );
}

fn wait_screen(screen: &Receiver<Vec<u8>>, seen: &mut Vec<u8>, expected: &str) -> io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !String::from_utf8_lossy(seen).contains(expected) && !screen_text(seen).contains(expected)
    {
        let chunk = screen
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|error| {
                io::Error::other(format!(
                    "waiting for {expected:?}: {error}; screen={:?}",
                    String::from_utf8_lossy(seen)
                ))
            })?;
        seen.extend(chunk);
    }
    Ok(())
}

fn view_in_conpty(
    root: &Path,
    git: &Path,
    command: &str,
    expected: &str,
    redirected: Option<&[u8]>,
) -> io::Result<()> {
    let (console, mut keyboard, screen) = open_console()?;
    let (stdin, mut input_writer) = inherited_pipe()?;
    let (diagnostics, output_writer) = inherited_pipe()?;
    let tig = bin("tig").canonicalize()?;
    let process = if let Some(input) = redirected {
        let process = child(
            &tig,
            command,
            &console,
            Some((&stdin, &output_writer)),
            Some(root),
            &[("TIG_NATIVE_GIT", git.as_os_str())],
        )?;
        input_writer.write_all(input)?;
        process
    } else {
        child(
            &std::env::current_exe()?,
            "--ignored --exact interactive_fixture --nocapture",
            &console,
            Some((&stdin, &output_writer)),
            Some(root),
            &[
                ("TIG_NATIVE_GIT", git.as_os_str()),
                ("TIG_CONPTY_EXE", tig.as_os_str()),
                ("TIG_CONPTY_VIEW", OsStr::new(command)),
            ],
        )?
    };
    drop((stdin, input_writer, output_writer));
    let diagnostics = drain(diagnostics);
    if let Err(error) = wait_screen(&screen, &mut Vec::new(), expected) {
        let output: Vec<_> = diagnostics.try_iter().flatten().collect();
        return Err(io::Error::other(format!(
            "{error}; {command} diagnostics={:?}",
            String::from_utf8_lossy(&output)
        )));
    }
    keyboard.write_all(b"q")?;
    let mut exit = 1;
    // SAFETY: the child handle remains live through both calls.
    unsafe {
        assert_eq!(
            WaitForSingleObject(process.0.as_raw_handle(), 10_000),
            WAIT_OBJECT_0
        );
        ok(GetExitCodeProcess(process.0.as_raw_handle(), &mut exit))?;
    }
    assert_eq!(exit, 0);
    Ok(())
}

#[test]
fn repository_pick_status_diff_and_no_write_controls() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let root = &fixture.0;
    let git = git_exe()?;
    assert!(
        String::from_utf8_lossy(&fixture_git(&git, root, &["--version"])?)
            .starts_with("git version ")
    );
    fixture_git(&git, root, &["init", "-q"])?;
    fs::write(root.join("文件.txt"), b"tracked before\n")?;
    fixture_git(&git, root, &["add", "--", "文件.txt"])?;
    fixture_git(&git, root, &["commit", "-qm", "TIG-CONPTY-HEAD"])?;
    let oid = String::from_utf8(fixture_git(&git, root, &["rev-parse", "HEAD"])?)
        .map_err(io::Error::other)?;
    let oid = oid.trim();
    assert_eq!(oid.len(), 40);
    assert!(oid.bytes().all(|byte| byte.is_ascii_hexdigit()));
    let before = snapshot(root)?;

    let (console, mut keyboard, screen) = open_console()?;
    let pick = bin("tig-pick").canonicalize()?;
    let (stdin, input_writer) = inherited_pipe()?;
    let (diagnostics, output_writer) = inherited_pipe()?;
    let process = child(
        &std::env::current_exe()?,
        "--ignored --exact interactive_fixture --nocapture",
        &console,
        Some((&stdin, &output_writer)),
        Some(root),
        &[
            ("TIG_NATIVE_GIT", git.as_os_str()),
            ("TIG_CONPTY_EXE", pick.as_os_str()),
            ("TIG_CONPTY_PICK_OID", OsStr::new(oid)),
        ],
    )?;
    drop((stdin, input_writer, output_writer));
    let diagnostics = drain(diagnostics);
    let mut seen = Vec::new();
    if let Err(error) = wait_screen(&screen, &mut seen, "TIG-CONPTY-HEAD") {
        let output: Vec<_> = diagnostics.try_iter().flatten().collect();
        return Err(io::Error::other(format!(
            "{error}; wrapper output={:?}",
            String::from_utf8_lossy(&output)
        )));
    }
    keyboard.write_all(b"\r")?;
    let mut exit = 1;
    // SAFETY: the test wrapper handle remains live until after both process operations.
    let wait = unsafe {
        let wait = WaitForSingleObject(process.0.as_raw_handle(), 10_000);
        if wait == WAIT_OBJECT_0 {
            ok(GetExitCodeProcess(process.0.as_raw_handle(), &mut exit))?;
        }
        wait
    };
    let mut output = Vec::new();
    while let Ok(chunk) = diagnostics.recv_timeout(Duration::from_millis(250)) {
        output.extend(chunk);
    }
    assert_eq!(
        (wait, exit),
        (WAIT_OBJECT_0, 0),
        "wrapper output={:?}",
        String::from_utf8_lossy(&output)
    );
    assert_eq!(snapshot(root)?, before);

    fs::write(root.join("文件.txt"), b"tracked after\n")?;
    let before = snapshot(root)?;
    let read = |args: &[&str]| {
        Command::new(bin("tig"))
            .current_dir(root)
            .env("TIG_NATIVE_GIT", &git)
            .env_remove("GIT_WORK_TREE")
            .arg("--internal-windows-git-read")
            .args(args)
            .output()
    };
    let status = read(&["status", "--porcelain=v2", "--"])?;
    assert!(status.status.success(), "{:?}", status);
    assert!(status.stdout.starts_with(b"1 .M "));
    let diff = read(&["diff", "--no-color", "--"])?;
    assert!(diff.status.success(), "{:?}", diff);
    assert!(String::from_utf8_lossy(&diff.stdout).contains("+tracked after"));
    let show_args = [
        "show",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--pretty=fuller",
        "--decorate=short",
        "--root",
        "--patch-with-stat",
        "--stat=80",
        "--use-mailmap",
    ];
    let show = read(&show_args)?;
    assert!(show.status.success(), "Git {show_args:?}: {show:?}");
    assert!(
        String::from_utf8_lossy(&show.stdout).contains("+tracked before"),
        "{show:?}"
    );
    view_in_conpty(root, &git, "status", ".txt", None)?;
    view_in_conpty(root, &git, "show", "tracked before", None)?;
    view_in_conpty(
        root,
        &git,
        "show",
        "TIG-STDIN-PATCH",
        Some(b"+TIG-STDIN-PATCH (redirected input)\n"),
    )?;
    assert!(!read(&["diff", "--output=unexpected", "--"])?
        .status
        .success());
    assert_eq!(snapshot(root)?, before);

    fs::write(root.join(".gitattributes"), b"* filter=probe\n")?;
    let outside = Fixture::new()?;
    let canary = outside.0.join("outside-canary");
    fs::write(&canary, b"unchanged\n")?;
    let helper = format!(
        "echo unexpected > \"{}\"",
        canary.to_string_lossy().replace('\\', "/")
    );
    fixture_git(&git, root, &["config", "filter.probe.clean", &helper])?;
    let before = snapshot(root)?;
    let rejected = read(&["status", "--porcelain=v2", "--"])?;
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("filter.probe.clean"));
    assert_eq!(fs::read(&canary)?, b"unchanged\n");
    assert_eq!(snapshot(root)?, before);
    Ok(())
}

#[test]
#[ignore = "launched inside the interactive repository ConPTY tests"]
fn interactive_fixture() -> io::Result<()> {
    let exe = std::env::var_os("TIG_CONPTY_EXE").ok_or(io::ErrorKind::NotFound)?;
    use windows_sys::Win32::System::Console::{GetConsoleMode, GetConsoleOutputCP};
    let input = OpenOptions::new().read(true).open("CONIN$")?;
    if let Some(view) = std::env::var_os("TIG_CONPTY_VIEW") {
        let status = Command::new(exe).arg(view).stdin(input).status()?;
        assert!(status.success(), "{status}");
        return Ok(());
    }
    let oid = std::env::var("TIG_CONPTY_PICK_OID").map_err(io::Error::other)?;
    let output = OpenOptions::new().read(true).open("CONOUT$")?;
    let modes = || -> io::Result<(u32, u32, u32)> {
        let (mut read, mut write) = (0, 0);
        // SAFETY: both console files and the mode output variables are live.
        unsafe {
            ok(GetConsoleMode(input.as_raw_handle(), &mut read))?;
            ok(GetConsoleMode(output.as_raw_handle(), &mut write))?;
            Ok((read, write, GetConsoleOutputCP()))
        }
    };
    let before = modes()?;
    // The wrapper may inherit non-console stdin even while attached to the pseudoconsole.
    let result = Command::new(exe).stdin(input.try_clone()?).output()?;
    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stdout, format!("{oid}\n").as_bytes(), "{result:?}");
    assert_eq!(modes()?, before, "{result:?}");
    Ok(())
}

fn status_action(
    root: &Path,
    git: &Path,
    key: u8,
    env: &[(&str, &OsStr)],
    done: impl FnOnce(&Receiver<Vec<u8>>, &mut Vec<u8>) -> io::Result<()>,
) -> io::Result<()> {
    let (console, mut keyboard, screen) = open_console()?;
    let mut vars = vec![("TIG_NATIVE_GIT", git.as_os_str())];
    vars.extend_from_slice(env);
    let process = child(
        &bin("tig").canonicalize()?,
        "status",
        &console,
        None,
        Some(root),
        &vars,
    )?;
    let mut seen = Vec::new();
    wait_screen(&screen, &mut seen, "window-fixture.txt")?;
    keyboard.write_all(b"/window-fixture.txt\r")?;
    keyboard.write_all(&[key])?;
    done(&screen, &mut seen)?;
    keyboard.write_all(b"q")?;
    let mut exit = 1;
    // SAFETY: the child and exit-code output remain live for both calls.
    unsafe {
        assert_eq!(
            WaitForSingleObject(process.0.as_raw_handle(), 10_000),
            WAIT_OBJECT_0
        );
        ok(GetExitCodeProcess(process.0.as_raw_handle(), &mut exit))?;
    }
    assert_eq!(exit, 0);
    Ok(())
}

fn until(
    screen: &Receiver<Vec<u8>>,
    seen: &mut Vec<u8>,
    expected: &str,
    mut matches: impl FnMut() -> bool,
) -> io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !matches() {
        if Instant::now() >= deadline {
            seen.extend(screen.try_iter().flatten());
            return Err(io::Error::other(format!(
                "Timed out waiting for {expected}; screen={:?}; raw={:?}",
                screen_text(seen),
                String::from_utf8_lossy(seen)
            )));
        }
        thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

#[test]
fn status_index_updates_and_native_editor_on_isolated_worktree() -> io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

    let fixture = Fixture::new()?;
    let root = &fixture.0;
    let git = git_exe()?;
    let path = root.join("界-window-fixture.txt");
    let canary = root.join("unselected-canary.txt");
    let index = root.join(".git/index");
    let index_lock = root.join(".git/index.lock");
    fixture_git(&git, root, &["init", "-q"])?;
    fs::write(&path, b"before\n")?;
    fs::write(&canary, b"canary\n")?;
    fixture_git(
        &git,
        root,
        &[
            "add",
            "--",
            "界-window-fixture.txt",
            "unselected-canary.txt",
        ],
    )?;
    fixture_git(&git, root, &["commit", "-qm", "index fixture"])?;
    // An otherwise enabled write hook must never run from Tig's fixed index operation.
    fs::write(
        root.join(".git/hooks/post-index-change"),
        b"#!/bin/sh\nprintf unexpected > unselected-canary.txt\n",
    )?;
    fs::write(&path, b"working change\n")?;
    fs::write(&canary, b"unselected change\n")?;
    let original = fs::read(&index)?;

    fs::write(&index_lock, b"already locked")?;
    status_action(root, &git, b'u', &[], |screen, seen| {
        wait_screen(screen, seen, "index.lock already exists")
    })?;
    assert_eq!(fs::read(&index)?, original);
    assert_eq!(fs::read(&index_lock)?, b"already locked");
    fs::remove_file(&index_lock)?;

    status_action(root, &git, b'u', &[], |screen, seen| {
        until(screen, seen, "staging selected file", || {
            fs::read(&index).is_ok_and(|current| current != original)
        })
    })?;
    let staged = fixture_git(&git, root, &["diff", "--cached", "--name-only", "-z"])?;
    assert_eq!(staged, "界-window-fixture.txt\0".as_bytes());
    assert_eq!(fs::read(&path)?, b"working change\n");
    assert_eq!(fs::read(&canary)?, b"unselected change\n");
    let staged_bytes = fs::read(&index)?;

    let reader = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&index)?;
    status_action(root, &git, b'u', &[], |screen, seen| {
        // ConPTY may split the start of this notification across redraws.
        wait_screen(screen, seen, "Git index:")
    })?;
    drop(reader);
    assert_eq!(fs::read(&index)?, staged_bytes);
    assert!(!index_lock.exists());

    status_action(root, &git, b'u', &[], |screen, seen| {
        until(screen, seen, "unstaging selected file", || {
            fs::read(&index).is_ok_and(|current| current != staged_bytes)
        })
    })?;
    assert!(fixture_git(&git, root, &["diff", "--cached", "--name-only", "-z"])?.is_empty());
    assert_eq!(fs::read(&path)?, b"working change\n");
    assert!(!index_lock.exists());

    status_action(root, &git, b'!', &[], |screen, seen| {
        wait_screen(screen, seen, "Windows supports staging")
    })?;
    assert_eq!(fs::read(&path)?, b"working change\n");

    let config = root.join("editor.tigrc");
    fs::write(&config, b"set editor-line-number = no\n")?;
    let script = root.join("editor fixture.ps1");
    fs::write(&script, b"param([string]$Path)\nif ([IO.Path]::GetFullPath($Path) -ine [IO.Path]::GetFullPath($env:TIG_EXPECT_EDITOR_PATH)) { exit 31 }\n[IO.File]::WriteAllText($Path, 'edited by native process')\n")?;
    let powershell = PathBuf::from(std::env::var_os("SystemRoot").ok_or(io::ErrorKind::NotFound)?)
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let editor = format!(
        "\"{}\" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File \"{}\"",
        powershell.display(),
        script.display()
    );
    status_action(
        root,
        &git,
        b'e',
        &[
            ("TIGRC_USER", config.as_os_str()),
            ("TIG_EDITOR", OsStr::new(&editor)),
            ("TIG_EXPECT_EDITOR_PATH", path.as_os_str()),
        ],
        |screen, seen| {
            until(screen, seen, "native editor write", || {
                fs::read(&path).is_ok_and(|bytes| bytes == b"edited by native process")
            })
        },
    )?;
    assert_eq!(fs::read(&canary)?, b"unselected change\n");
    assert!(fixture_git(&git, root, &["diff", "--cached", "--name-only", "-z"])?.is_empty());
    Ok(())
}
