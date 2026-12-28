//! Purpose: Bind and authenticate host VSOCK endpoints for disposable Thot KVM guests.
//! Author: Carlos; created 2026-12-12; last edited 2026-12-13.

use std::{
    fs,
    time::{Duration, Instant},
};
use thot_core::sandbox_protocol::{FailureKind, StepError};
/// Bind a VSOCK listener on the host for one authenticated guest session.
///
/// # Parameters
/// - `port`: requested guest connection port, or zero to select an available port.
pub fn vsock_listener(port: u16) -> Result<std::fs::File, String> {
    use std::os::fd::FromRawFd;
    let fd = unsafe { libc::socket(libc::AF_VSOCK, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let addr = libc::sockaddr_vm {
        svm_family: libc::AF_VSOCK as libc::sa_family_t,
        svm_reserved1: 0,
        svm_port: if port == 0 {
            libc::VMADDR_PORT_ANY
        } else {
            port as u32
        },
        svm_cid: libc::VMADDR_CID_ANY,
        svm_zero: [0; 4],
    };
    let ok = unsafe {
        libc::bind(
            fd,
            &addr as *const _ as *const libc::sockaddr,
            std::mem::size_of_val(&addr) as libc::socklen_t,
        )
    } == 0
        && unsafe { libc::listen(fd, 1) } == 0;
    if !ok {
        let e = std::io::Error::last_os_error();
        unsafe { libc::close(fd) };
        return Err(format!("cannot listen on VSOCK: {e}"));
    }
    Ok(unsafe { std::fs::File::from_raw_fd(fd) })
}

/// Apply receive and send deadlines to a VSOCK stream.
///
/// # Parameters
/// - `socket`: connected or listening VSOCK descriptor.
/// - `seconds`: maximum blocking duration for socket I/O.
pub(super) fn socket_deadline(socket: &fs::File, seconds: u32) -> Result<(), String> {
    use std::os::fd::AsRawFd;
    let t = libc::timeval {
        tv_sec: seconds.into(),
        tv_usec: 0,
    };
    for option in [libc::SO_RCVTIMEO, libc::SO_SNDTIMEO] {
        if unsafe {
            libc::setsockopt(
                socket.as_raw_fd(),
                libc::SOL_SOCKET,
                option,
                (&t as *const libc::timeval).cast(),
                std::mem::size_of_val(&t) as _,
            )
        } != 0
        {
            return Err(std::io::Error::last_os_error().to_string());
        }
    }
    Ok(())
}
/// Accept a guest connection while checking cancellation and a startup deadline.
///
/// # Parameters
/// - `listener`: host VSOCK listening descriptor.
/// - `timeout_seconds`: maximum wait for a guest connection.
/// - `cancel`: run cancellation flag checked between polls.
pub(super) fn accept_vsock(
    listener: &std::fs::File,
    timeout_seconds: u32,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<(std::fs::File, u32), StepError> {
    use std::os::fd::{AsRawFd, FromRawFd};
    let deadline = Instant::now() + Duration::from_secs(u64::from(timeout_seconds));
    loop {
        if cancel.load(std::sync::atomic::Ordering::SeqCst) {
            return Err("guest startup cancelled".into());
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(StepError::new(
                FailureKind::Transport,
                format!("guest agent did not connect over VSOCK within {timeout_seconds} seconds"),
            ));
        }
        let mut poll_fd = libc::pollfd {
            fd: listener.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let millis = remaining.as_millis().clamp(1, 1000) as i32;
        let ready = unsafe { libc::poll(&mut poll_fd, 1, millis) };
        if ready == 0 {
            continue;
        }
        if ready < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(StepError::new(
                FailureKind::Transport,
                format!("cannot wait for guest VSOCK connection: {error}"),
            ));
        }
        let mut addr: libc::sockaddr_vm = unsafe { std::mem::zeroed() };
        let mut len = std::mem::size_of_val(&addr) as libc::socklen_t;
        let fd = unsafe {
            libc::accept4(
                listener.as_raw_fd(),
                &mut addr as *mut _ as *mut libc::sockaddr,
                &mut len,
                libc::SOCK_CLOEXEC,
            )
        };
        if fd >= 0 {
            return Ok((unsafe { std::fs::File::from_raw_fd(fd) }, addr.svm_cid));
        }
        let error = std::io::Error::last_os_error();
        if matches!(
            error.kind(),
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
        ) {
            continue;
        }
        return Err(StepError::new(
            FailureKind::Transport,
            format!("cannot accept guest VSOCK connection: {error}"),
        ));
    }
}
