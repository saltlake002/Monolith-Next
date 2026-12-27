//! A highest-privilege launch owns only the sampler and its lifetime.
//! The desktop creates a local, single-instance pipe. Both sides verify the
//! opposite process before handing it to a worker with a fixed command set.
use crate::windows_process::{self, wide, Handle};
use std::{
    env,
    ffi::OsStr,
    fs::{File, OpenOptions},
    io,
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle},
        process::CommandExt,
    },
    process::{self, Command, Stdio},
    ptr, thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*,
    Storage::FileSystem::*,
    System::{Pipes::*, Threading::*},
};

pub fn parent() -> Option<u32> {
    let mut args = env::args();
    args.find(|x| x == "--collector-parent")?;
    args.next()?.parse().ok()
}

fn names(desktop: u32, broker: u32) -> (String, Vec<u16>) {
    let id = format!("Monolith.Collector.{desktop}.{broker}");
    (
        format!(r"\\.\pipe\{id}"),
        wide(OsStr::new(&format!(r"Local\{id}.Stop"))),
    )
}

pub struct Session(std::os::windows::io::OwnedHandle);
impl Session {
    pub fn stop(self) {
        unsafe {
            SetEvent(self.0.as_raw_handle());
        }
    }
}

// Independent handles are required: a synchronous ReadFile waiting for the
// next command must never serialize a WriteFile containing the current reply.
fn server(path: &str) -> io::Result<File> {
    unsafe {
        let raw = CreateNamedPipeW(
            wide(OsStr::new(path)).as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_NOWAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            4096,
            4096,
            0,
            ptr::null(),
        );
        if raw == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(File::from_raw_handle(raw))
    }
}

fn accept(pipe: &File, broker: u32) -> io::Result<()> {
    unsafe {
        let raw = pipe.as_raw_handle();
        let start = Instant::now();
        while ConnectNamedPipe(raw, ptr::null_mut()) == 0 {
            match GetLastError() {
                ERROR_PIPE_CONNECTED => break,
                ERROR_PIPE_LISTENING if start.elapsed() < Duration::from_secs(3) => {
                    thread::sleep(Duration::from_millis(15))
                }
                _ => return Err(io::Error::last_os_error()),
            }
        }
        let mut peer = 0;
        if GetNamedPipeClientProcessId(raw, &mut peer) == 0 || peer != broker {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if SetNamedPipeHandleState(raw, &PIPE_WAIT, ptr::null(), ptr::null()) == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

pub fn connect(broker: u32) -> io::Result<(Session, File, File)> {
    let (path, event) = names(process::id(), broker);
    let session = unsafe {
        let stop = CreateEventW(ptr::null(), 1, 0, event.as_ptr());
        if stop.is_null() {
            return Err(io::Error::last_os_error());
        }
        let session = Session(std::os::windows::io::OwnedHandle::from_raw_handle(stop));
        ResetEvent(stop);
        session
    };
    let replies = server(&format!("{path}.replies"))?;
    let commands = server(&path)?;
    accept(&commands, broker)?;
    accept(&replies, broker)?;
    Ok((session, commands, replies))
}

fn open_desktop(path: &str, pid: u32) -> Option<File> {
    let pipe = OpenOptions::new()
        .read(true)
        .write(true)
        .security_qos_flags(SECURITY_IDENTIFICATION | SECURITY_SQOS_PRESENT)
        .open(path)
        .ok()?;
    let mut peer = 0;
    if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut peer) } == 0 || peer != pid {
        return None;
    }
    Some(pipe)
}

pub fn run() -> Result<(), String> {
    let (desktop, pid) = windows_process::start_desktop()?;
    let (path, event) = names(pid, process::id());
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    unsafe {
        while WaitForSingleObject(desktop.0, 200) == WAIT_TIMEOUT {
            let Some(reader) = open_desktop(&path, pid) else {
                continue;
            };
            let Some(pipe) = open_desktop(&format!("{path}.replies"), pid) else {
                continue;
            };
            if WaitForSingleObject(desktop.0, 0) != WAIT_TIMEOUT {
                break;
            }
            let stop = Handle(OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, 0, event.as_ptr()));
            if stop.0.is_null() {
                continue;
            }
            let Ok(mut child) = Command::new(&exe)
                .args(["--collector-worker", "resident"])
                .stdin(Stdio::from(reader))
                .stdout(Stdio::from(pipe))
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
            else {
                continue;
            };
            let handles = [desktop.0, stop.0, child.as_raw_handle()];
            if WaitForMultipleObjects(3, handles.as_ptr(), 0, INFINITE) != WAIT_OBJECT_0 + 2 {
                let _ = child.kill();
            }
            let _ = child.wait();
        }
        // Task Scheduler can only restart the broker if it observes the
        // failure of the normal-integrity Agent. User exit still returns 0.
        let mut code = 0;
        if GetExitCodeProcess(desktop.0, &mut code) == 0 {
            return Err(io::Error::last_os_error().to_string());
        }
        agent_exit(code)
    }
}

fn agent_exit(code: u32) -> Result<(), String> {
    if code == 0 {
        Ok(())
    } else {
        Err(format!("Monolith Agent exited with code {code:#x}"))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn report_only_abnormal_exit_to_scheduler() {
        assert!(super::agent_exit(0).is_ok());
        assert!(super::agent_exit(101).is_err());
        assert!(super::agent_exit(0xc0000005).is_err());
    }
}
