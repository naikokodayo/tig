// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    io,
    mem::{size_of, zeroed},
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    process::{Child, Command},
    ptr::null,
};
use windows_sys::Win32::{
    Foundation::{HANDLE, INVALID_HANDLE_VALUE},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
        },
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
            SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        },
        Threading::{
            OpenThread, ResumeThread, CREATE_NO_WINDOW, CREATE_SUSPENDED, THREAD_SUSPEND_RESUME,
        },
    },
};

pub(crate) struct Job(OwnedHandle);

impl Job {
    pub(crate) fn spawn(
        command: &mut Command,
        spawn: impl FnOnce(&mut Command) -> io::Result<Child>,
    ) -> io::Result<(Self, Child)> {
        // SAFETY: null security and name pointers request a private non-inheritable job.
        let job = Self(handle(unsafe { CreateJobObjectW(null(), null()) })?);
        // SAFETY: this Win32 structure is plain integer/pointer data.
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: the handle and the structure remain valid for the call.
        if unsafe {
            SetInformationJobObject(
                job.0.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut child = spawn(command.creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW))?;
        // SAFETY: both handles remain valid. The child starts with its sole thread suspended.
        let result =
            if unsafe { AssignProcessToJobObject(job.0.as_raw_handle(), child.as_raw_handle()) }
                == 0
            {
                Err(io::Error::last_os_error())
            } else {
                resume_initial_thread(child.id())
            };
        if let Err(error) = result {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        Ok((job, child))
    }
}

fn handle(raw: HANDLE) -> io::Result<OwnedHandle> {
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: caller passes a successful Win32 result giving us ownership.
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}

fn resume_initial_thread(pid: u32) -> io::Result<()> {
    // std::process closes the primary thread handle, so locate the suspended thread by PID.
    // SAFETY: the snapshot needs no input buffers.
    let snapshot = handle(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) })?;
    // SAFETY: zero is valid for this integer-only structure.
    let mut entry: THREADENTRY32 = unsafe { zeroed() };
    entry.dwSize = size_of::<THREADENTRY32>() as u32;
    // SAFETY: the snapshot and the output buffer are valid for these calls.
    let mut more = unsafe { Thread32First(snapshot.as_raw_handle(), &mut entry) };
    while more != 0 {
        if entry.th32OwnerProcessID == pid {
            // SAFETY: the suspended process is still owned by the caller.
            let thread =
                handle(unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) })?;
            return match unsafe { ResumeThread(thread.as_raw_handle()) } {
                1 => Ok(()),
                u32::MAX => Err(io::Error::last_os_error()),
                _ => Err(io::Error::other(
                    "unexpected suspend count for child process",
                )),
            };
        }
        entry.dwSize = size_of::<THREADENTRY32>() as u32;
        more = unsafe { Thread32Next(snapshot.as_raw_handle(), &mut entry) };
    }
    Err(io::Error::other("suspended child thread not found"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader},
        process::Stdio,
        sync::mpsc,
        thread,
        time::Duration,
    };
    use windows_sys::Win32::{
        Foundation::WAIT_OBJECT_0,
        System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
    };

    #[test]
    fn closing_job_cancels_descendants() -> io::Result<()> {
        let mut command = Command::new(std::env::current_exe()?);
        command
            .args([
                "--exact",
                "platform::windows::job::tests::job_fixture",
                "--nocapture",
            ])
            .env("TIG_JOB_FIXTURE", "child")
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let (job, mut child) = Job::spawn(&mut command, |command| command.spawn())?;
        let stdout = child.stdout.take().unwrap();
        let (send, receive) = mpsc::sync_channel(1);
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Some((_, pid)) = line.trim_end().split_once("descendant=") {
                    let _ = send.send(pid.parse::<u32>());
                    return;
                }
            }
        });
        let pid = receive
            .recv_timeout(Duration::from_secs(5))
            .map_err(io::Error::other)?
            .map_err(io::Error::other)?;
        // SAFETY: the reported PID is live, and this requests wait-only access.
        let descendant = handle(unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) })?;
        drop(job);
        // SAFETY: the process handles are live for both waits.
        unsafe {
            assert_eq!(
                WaitForSingleObject(child.as_raw_handle(), 5000),
                WAIT_OBJECT_0
            );
            assert_eq!(
                WaitForSingleObject(descendant.as_raw_handle(), 5000),
                WAIT_OBJECT_0
            );
        }
        Ok(())
    }

    #[test]
    fn job_fixture() -> io::Result<()> {
        match std::env::var("TIG_JOB_FIXTURE").as_deref() {
            Ok("child") => {
                let mut descendant = Command::new(std::env::current_exe()?)
                    .args(["--exact", "platform::windows::job::tests::job_fixture"])
                    .env("TIG_JOB_FIXTURE", "descendant")
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()?;
                println!("descendant={}", descendant.id());
                descendant.wait()?;
            }
            Ok("descendant") => thread::sleep(Duration::from_secs(20)),
            _ => {}
        }
        Ok(())
    }
}
