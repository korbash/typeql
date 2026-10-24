//! Local control channels never use an IP address supplied by a discovery file.
#[cfg(unix)]
pub use std::os::unix::net::{UnixListener as Listener, UnixStream as Stream};

#[cfg(unix)]
pub fn peek(stream: &Stream, bytes: &mut [u8]) -> std::io::Result<usize> {
    use std::os::fd::AsRawFd;
    let n = unsafe {
        libc::recv(
            stream.as_raw_fd(),
            bytes.as_mut_ptr().cast(),
            bytes.len(),
            libc::MSG_PEEK,
        )
    };
    if n < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(n as usize)
    }
}

/// Verify the OS identity before writing even a capability to the connection.
#[cfg(unix)]
pub fn verify(stream: &Stream, pid: u32) -> Result<(), String> {
    use std::os::fd::AsRawFd;
    #[cfg(target_os = "linux")]
    unsafe {
        let mut credentials: libc::ucred = std::mem::zeroed();
        let mut size = std::mem::size_of_val(&credentials) as libc::socklen_t;
        if libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut credentials as *mut libc::ucred).cast(),
            &mut size,
        ) != 0
        {
            return Err(std::io::Error::last_os_error().to_string());
        }
        if credentials.uid != libc::geteuid() || credentials.pid as u32 != pid {
            return Err("Local endpoint belongs to another process or user".into());
        }
    }
    #[cfg(not(target_os = "linux"))]
    unsafe {
        let (mut uid, mut gid) = (0, 0);
        if libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) != 0 || uid != libc::geteuid() {
            return Err("Local endpoint belongs to another user".into());
        }
        let _ = pid;
    }
    Ok(())
}

pub fn private_directory(path: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(path).map_err(|e| e.to_string())?;
    let metadata = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err("Local control directory must be a real directory".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if metadata.uid() != unsafe { libc::geteuid() } {
            return Err("Foreign local control directory".into());
        }
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(windows)]
#[path = "local_transport_windows.rs"]
mod windows;
#[cfg(windows)]
pub use windows::*;

#[cfg(unix)]
pub fn socket_path(directory: &std::path::Path, name: &str) -> Result<std::path::PathBuf, String> {
    let path = directory.join(name);
    if path.as_os_str().len() < 100 {
        return Ok(path);
    }
    let short = std::env::temp_dir().join(format!("typeql-local-{}", unsafe { libc::geteuid() }));
    private_directory(&short)?;
    Ok(short.join(crate::web::settings::hash(
        path.as_os_str().as_encoded_bytes(),
    )))
}
