// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    env,
    ffi::{OsStr, OsString},
    fs::File,
    io,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::AsRawHandle,
    },
    process::{Command, Stdio},
};
use windows_sys::Win32::System::Console::{GetConsoleCP, GetConsoleMode, GetConsoleOutputCP};

const KEY: &str = "TIG_NATIVE_PROBE_WIDE";
const TEXT: &str = "目录 😀 \"quoted\" tail\\";

pub(crate) fn check() -> io::Result<bool> {
    let mut args = env::args_os().skip(1);
    match args.next().as_deref() {
        Some(mode) if mode == "--child" => {
            assert_eq!(args.next().as_deref(), Some(OsStr::new(TEXT)));
            assert_eq!(args.next().as_deref(), Some(OsStr::new("")));
            assert_eq!(args.next(), None);
            // Environment keys are case-insensitive on Windows.
            assert_eq!(
                env::var_os(KEY.to_ascii_lowercase()).as_deref(),
                Some(OsStr::new(TEXT))
            );
            assert_eq!(
                env::var_os("TIG_NATIVE_PROBE_CWD").as_deref(),
                Some(env::current_dir()?.as_os_str())
            );
            return Ok(true);
        }
        None => {}
        _ => return Err(io::Error::other("unexpected probe argument")),
    }

    let wide = [0x0061, 0xd800, 0x0062];
    assert!(OsString::from_wide(&wide).encode_wide().eq(wide));
    let cwd = env::current_dir()?;
    let result = Command::new(env::current_exe()?)
        .args(["--child", TEXT, ""])
        .env(KEY, TEXT)
        .env("TIG_NATIVE_PROBE_CWD", &cwd)
        .current_dir(&cwd)
        .stdin(Stdio::null())
        .status()?;
    if !result.success() {
        return Err(io::Error::other(format!("wide argument child: {result}")));
    }
    println!("native wide argv, environment and current directory roundtrip passed");

    for device in ["CONIN$", "CONOUT$"] {
        let file = File::open(device)?;
        let mut mode = 0;
        // SAFETY: the live file handle and output pointer are valid for the call.
        if unsafe { GetConsoleMode(file.as_raw_handle(), &mut mode) } == 0 {
            return Err(io::Error::last_os_error());
        }
        println!("{device} console mode = {mode:#x}");
    }
    // SAFETY: these console queries take no pointers and change no modes.
    let (input, output) = unsafe { (GetConsoleCP(), GetConsoleOutputCP()) };
    println!("console code pages: input {input}, output {output}");
    Ok(false)
}
