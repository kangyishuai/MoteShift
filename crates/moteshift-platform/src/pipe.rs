//! Bounded reads of a private stdout pipe owned by one worker. No device,
//! session, UI dispatch or general handle entry point.
use std::{
    io::{self, Read},
    process::ChildStdout,
};

/// Read an available chunk of a freshly created child's stdout, returning
/// WouldBlock when its writer is quiet and 0 only at EOF. Use one reader and
/// never duplicate the read handle. Unix enables nonblocking mode on it.
pub fn read_pipe(output: &mut ChildStdout, buffer: &mut [u8]) -> io::Result<usize> {
    if buffer.is_empty() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        let fd = output.as_raw_fd();
        // SAFETY: ChildStdout owns the live descriptor throughout both
        // calls. These commands take no pointer and keep all existing flags.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 {
            return Err(io::Error::last_os_error());
        }
        if flags & libc::O_NONBLOCK == 0 {
            // SAFETY: F_SETFL takes the integer flags obtained above.
            if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
                return Err(io::Error::last_os_error());
            }
        }
        output.read(buffer)
    }
    #[cfg(windows)]
    {
        use std::{ffi::c_void, os::windows::io::AsRawHandle, ptr::null_mut};
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn PeekNamedPipe(
                pipe: *mut c_void,
                buffer: *mut c_void,
                size: u32,
                read: *mut u32,
                available: *mut u32,
                left: *mut u32,
            ) -> i32;
        }
        let mut available = 0;
        // SAFETY: one private pipe owned by this worker with no concurrent
        // read or pending operation. Only the one stack DWORD is written.
        let ok = unsafe {
            PeekNamedPipe(
                output.as_raw_handle(),
                null_mut(),
                0,
                null_mut(),
                &mut available,
                null_mut(),
            )
        };
        if ok == 0 {
            let err = io::Error::last_os_error();
            return if err.kind() == io::ErrorKind::BrokenPipe {
                Ok(0)
            } else {
                Err(err)
            };
        }
        if available == 0 {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let n = buffer.len().min(available as usize);
        output.read(&mut buffer[..n])
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = output;
        Err(io::ErrorKind::Unsupported.into())
    }
}
