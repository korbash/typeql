//! Local control channels never use an IP address supplied by a discovery file.
#[cfg(unix)]
pub use std::os::unix::net::{UnixListener as Listener, UnixStream as Stream};

/// Keep the owner's idle checks bounded while waking immediately for a client.
#[cfg(unix)]
pub fn wait_for_connection(
    listener: &Listener,
    timeout: std::time::Duration,
) -> std::io::Result<bool> {
    use std::os::fd::AsRawFd;
    let mut descriptor = libc::pollfd {
        fd: listener.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let ready = unsafe {
        libc::poll(
            &mut descriptor,
            1,
            timeout.as_millis().min(i32::MAX as u128) as i32,
        )
    };
    if ready < 0 {
        let error = std::io::Error::last_os_error();
        return if error.kind() == std::io::ErrorKind::Interrupted {
            Ok(false)
        } else {
            Err(error)
        };
    }
    if descriptor.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
        return Err(std::io::Error::other("Local listener is unavailable"));
    }
    Ok(descriptor.revents & libc::POLLIN != 0)
}

#[cfg(windows)]
pub fn wait_for_connection(_: &Listener, timeout: std::time::Duration) -> std::io::Result<bool> {
    std::thread::sleep(timeout);
    Ok(false)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    #[test]
    fn listener_wait_observes_queued_connections_and_timeouts() {
        let path = std::env::temp_dir().join(format!("typeql-listener-{}", uuid::Uuid::new_v4()));
        let listener = Listener::bind(&path).unwrap();
        listener.set_nonblocking(true).unwrap();
        assert!(!wait_for_connection(&listener, std::time::Duration::ZERO).unwrap());
        let client = Stream::connect(&path).unwrap();
        assert!(wait_for_connection(&listener, std::time::Duration::from_secs(1)).unwrap());
        let (server, _) = listener.accept().unwrap();
        assert!(!wait_for_connection(&listener, std::time::Duration::ZERO).unwrap());
        drop((client, server, listener));
        std::fs::remove_file(path).unwrap();
    }
}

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
