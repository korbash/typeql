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
    use std::{fs, os::unix::fs::MetadataExt, path::Path};

    #[test]
    fn listener_wait_observes_queued_connections_and_timeouts() {
        let name = format!("typeql-listener-{}", uuid::Uuid::new_v4());
        let path = socket_path(&std::env::temp_dir(), &name).unwrap();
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

    #[test]
    fn long_project_and_temp_paths_use_a_private_bindable_socket() {
        let directory = Path::new("/").join(format!("{}-{}", "ю".repeat(32), uuid::Uuid::new_v4()));
        let requested = directory.join("workspace-owner.sock");
        let temp = Path::new("/").join("ю".repeat(14));
        let path = socket_path_in(&requested, [temp.clone(), "/tmp".into()]).unwrap();
        let parent = Path::new(&path).parent().unwrap();
        assert_eq!(parent.parent(), Some(Path::new("/tmp")));
        let metadata = fs::symlink_metadata(parent).unwrap();
        assert!(metadata.is_dir());
        assert_eq!(metadata.uid(), unsafe { libc::geteuid() });
        assert_eq!(metadata.mode() & 0o777, 0o700);
        assert_eq!(path, socket_path_in(&requested, ["/tmp".into()]).unwrap());
        assert_ne!(
            path,
            socket_path_in(&directory.join("other.sock"), ["/tmp".into()]).unwrap()
        );
        let listener = Listener::bind(&path).unwrap();
        let client = Stream::connect(&path).unwrap();
        let (peer, _) = listener.accept().unwrap();
        verify(&peer, std::process::id()).unwrap();
        drop((peer, client, listener));
        fs::remove_file(path).unwrap();

        assert!(socket_path_in(&requested, [temp, "relative".into()])
            .unwrap_err()
            .contains("Unix socket"));
        let short = Path::new("/project/.typeql/workspace-owner.sock");
        assert_eq!(socket_path_in(short, []).unwrap(), short.to_str().unwrap());
    }

    #[test]
    fn control_directory_rejects_symlink_before_changing_permissions() {
        let root = std::env::temp_dir().join(format!("tq-link-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let link = root.join("link");
        std::os::unix::fs::symlink(&root, &link).unwrap();
        let mode = fs::metadata(&root).unwrap().mode();
        assert!(private_directory(&link).is_err());
        assert_eq!(fs::metadata(&root).unwrap().mode(), mode);
        fs::remove_file(link).unwrap();
        fs::remove_dir(root).unwrap();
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

pub fn endpoint_hash(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(bytes))
}

#[cfg(unix)]
pub fn socket_path(directory: &std::path::Path, name: &str) -> Result<String, String> {
    socket_path_in(&directory.join(name), [std::env::temp_dir(), "/tmp".into()])
}

#[cfg(unix)]
fn socket_path_in(
    requested: &std::path::Path,
    roots: impl IntoIterator<Item = std::path::PathBuf>,
) -> Result<String, String> {
    use std::{os::unix::net::SocketAddr, path::Path};

    // Discovery stores an absolute UTF-8 string. Check its exact bytes with
    // the platform's own sun_path limit, including the terminating NUL.
    fn address(path: &Path) -> Option<String> {
        if !path.is_absolute() || SocketAddr::from_pathname(path).is_err() {
            return None;
        }
        path.to_str().map(str::to_owned)
    }

    if let Some(path) = address(requested) {
        return Ok(path);
    }
    let directory = format!("typeql-local-{}", unsafe { libc::geteuid() });
    let name = endpoint_hash(requested.as_os_str().as_encoded_bytes());
    for root in roots {
        let private = root.join(&directory);
        if let Some(path) = address(&private.join(&name)) {
            private_directory(&private)
                .map_err(|e| format!("Cannot prepare private Unix socket directory: {e}"))?;
            return Ok(path);
        }
    }
    Err("No absolute Unix socket path fits the platform byte limit".into())
}
