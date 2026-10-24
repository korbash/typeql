//! Owner-only, local named pipes. There is deliberately no TCP fallback.
use std::{
    fs::File,
    io::{self, Read, Write},
    os::windows::io::{AsRawHandle, FromRawHandle},
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{
        LocalFree, ERROR_BROKEN_PIPE, ERROR_NO_DATA, ERROR_PIPE_CONNECTED, ERROR_PIPE_LISTENING,
        INVALID_HANDLE_VALUE,
    },
    Security::{
        Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
        SECURITY_ATTRIBUTES,
    },
    Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX},
    System::Pipes::*,
};

pub struct Stream {
    file: File,
    closed: Arc<AtomicBool>,
    nonblocking: AtomicBool,
    timeout: Mutex<Option<Duration>>,
}
impl Stream {
    fn new(file: File) -> Self {
        Self {
            file,
            closed: Default::default(),
            nonblocking: AtomicBool::new(false),
            timeout: Mutex::new(None),
        }
    }
    pub fn connect(path: impl AsRef<Path>) -> io::Result<Self> {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(path.as_ref())
            {
                Ok(file) => return Ok(Self::new(file)),
                Err(e)
                    if e.raw_os_error()
                        == Some(windows_sys::Win32::Foundation::ERROR_PIPE_BUSY as i32)
                        && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(2))
                }
                Err(e) => return Err(e),
            }
        }
    }
    pub fn try_clone(&self) -> io::Result<Self> {
        Ok(Self {
            file: self.file.try_clone()?,
            closed: self.closed.clone(),
            nonblocking: AtomicBool::new(false),
            timeout: Mutex::new(None),
        })
    }
    pub fn set_nonblocking(&self, value: bool) -> io::Result<()> {
        self.nonblocking.store(value, Ordering::Release);
        Ok(())
    }
    pub fn set_read_timeout(&self, value: Option<Duration>) -> io::Result<()> {
        *self.timeout.lock().unwrap() = value;
        Ok(())
    }
    pub fn set_write_timeout(&self, _: Option<Duration>) -> io::Result<()> {
        Ok(())
    }
    pub fn shutdown(&self, _: std::net::Shutdown) -> io::Result<()> {
        self.closed.store(true, Ordering::Release);
        unsafe {
            DisconnectNamedPipe(self.file.as_raw_handle());
        }
        Ok(())
    }
}
pub fn peek(stream: &Stream, bytes: &mut [u8]) -> io::Result<usize> {
    if stream.closed.load(Ordering::Acquire) {
        return Ok(0);
    }
    let mut read = 0;
    let mut available = 0;
    let result = unsafe {
        PeekNamedPipe(
            stream.file.as_raw_handle(),
            bytes.as_mut_ptr().cast(),
            bytes.len() as u32,
            &mut read,
            &mut available,
            std::ptr::null_mut(),
        )
    };
    if result == 0 {
        let e = io::Error::last_os_error();
        return if e.raw_os_error() == Some(ERROR_BROKEN_PIPE as i32) {
            Ok(0)
        } else {
            Err(e)
        };
    }
    if available == 0 {
        Err(io::ErrorKind::WouldBlock.into())
    } else {
        Ok(read as usize)
    }
}
impl Read for &Stream {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        let start = Instant::now();
        loop {
            match peek(self, &mut [0]) {
                Ok(0) => return Ok(0),
                Ok(_) => return (&self.file).read(bytes),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    if self.nonblocking.load(Ordering::Acquire) {
                        return Err(e);
                    }
                    if self
                        .timeout
                        .lock()
                        .unwrap()
                        .is_some_and(|limit| start.elapsed() >= limit)
                    {
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(e) => return Err(e),
            }
        }
    }
}
impl Write for &Stream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        (&self.file).write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        (&self.file).flush()
    }
}
pub fn verify(stream: &Stream, pid: u32) -> Result<(), String> {
    let mut actual = 0;
    if unsafe { GetNamedPipeServerProcessId(stream.file.as_raw_handle(), &mut actual) } == 0
        || actual != pid
    {
        return Err("Foreign named pipe server".into());
    }
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        Security::{EqualSid, GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER},
        System::Threading::{
            GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
        },
    };
    unsafe fn user(process: windows_sys::Win32::Foundation::HANDLE) -> Result<Vec<usize>, String> {
        let mut token = std::ptr::null_mut();
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error().to_string());
        }
        let mut size = 0;
        unsafe {
            GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut size);
        }
        let mut bytes = vec![
            0usize;
            (size as usize + std::mem::size_of::<usize>() - 1)
                / std::mem::size_of::<usize>()
        ];
        let result = unsafe {
            GetTokenInformation(token, TokenUser, bytes.as_mut_ptr().cast(), size, &mut size)
        };
        unsafe {
            CloseHandle(token);
        }
        if result == 0 {
            return Err(io::Error::last_os_error().to_string());
        }
        Ok(bytes)
    }
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return Err(io::Error::last_os_error().to_string());
        }
        let remote = user(process);
        CloseHandle(process);
        let remote = remote?;
        let local = user(GetCurrentProcess())?;
        if EqualSid(
            (*(remote.as_ptr().cast::<TOKEN_USER>())).User.Sid,
            (*(local.as_ptr().cast::<TOKEN_USER>())).User.Sid,
        ) == 0
        {
            return Err("Foreign named pipe user".into());
        }
    }
    Ok(())
}
pub struct Listener {
    path: String,
    pending: Mutex<Stream>,
}
fn pipe(path: &str, first: bool) -> io::Result<Stream> {
    let sddl: Vec<u16> = "D:P(A;;GA;;;OW)".encode_utf16().chain(Some(0)).collect();
    let name: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    let mut descriptor = std::ptr::null_mut();
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            std::ptr::null_mut(),
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let handle = CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_DUPLEX
                | if first {
                    FILE_FLAG_FIRST_PIPE_INSTANCE
                } else {
                    0
                },
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_NOWAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            65536,
            65536,
            0,
            &attributes,
        );
        LocalFree(descriptor);
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(Stream::new(File::from_raw_handle(handle)))
    }
}
impl Listener {
    pub fn bind(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = path.as_ref().to_string_lossy().into_owned();
        let pending = Mutex::new(pipe(&path, true)?);
        Ok(Self { path, pending })
    }
    pub fn set_nonblocking(&self, _: bool) -> io::Result<()> {
        Ok(())
    }
    pub fn accept(&self) -> io::Result<(Stream, ())> {
        let mut pending = self.pending.lock().unwrap();
        let result =
            unsafe { ConnectNamedPipe(pending.file.as_raw_handle(), std::ptr::null_mut()) };
        if result == 0 {
            let e = io::Error::last_os_error();
            match e.raw_os_error().map(|v| v as u32) {
                Some(ERROR_PIPE_CONNECTED) => {}
                Some(ERROR_NO_DATA) => {
                    unsafe {
                        DisconnectNamedPipe(pending.file.as_raw_handle());
                    }
                    return Err(io::ErrorKind::WouldBlock.into());
                }
                Some(ERROR_PIPE_LISTENING) => return Err(io::ErrorKind::WouldBlock.into()),
                _ => return Err(e),
            }
        }
        let next = pipe(&self.path, false)?;
        let stream = std::mem::replace(&mut *pending, next);
        // Reads are preceded by PeekNamedPipe, allowing cancellation and timeout.
        let mode = PIPE_READMODE_BYTE | PIPE_WAIT;
        if unsafe {
            SetNamedPipeHandleState(
                stream.file.as_raw_handle(),
                &mode,
                std::ptr::null(),
                std::ptr::null(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok((stream, ()))
    }
}

impl Read for Stream {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        (&*self).read(bytes)
    }
}
impl Write for Stream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        (&*self).write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        (&*self).flush()
    }
}
