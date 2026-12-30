//! The numbers of errors in 2.11BSD (`/usr/include/sys/errno.h`).

pub const ENOENT: u16 = 2;
pub const ESRCH: u16 = 3;
pub const EINTR: u16 = 4;
pub const EIO: u16 = 5;
pub const E2BIG: u16 = 7;
pub const ENOEXEC: u16 = 8;
pub const EBADF: u16 = 9;
pub const ECHILD: u16 = 10;
pub const ENOMEM: u16 = 12;
pub const EACCES: u16 = 13;
pub const EFAULT: u16 = 14;
pub const EISDIR: u16 = 21;
pub const EINVAL: u16 = 22;
pub const EMFILE: u16 = 24;
pub const ENOTTY: u16 = 25;
pub const ESPIPE: u16 = 29;
pub const EPIPE: u16 = 32;
pub const ENOTDIR: u16 = 20;
pub const ELOOP: u16 = 62;

/// The number for an error of the host.
pub fn number(e: &std::io::Error) -> u16 {
    // From 35 on, the numbers of Linux are others.
    match e.raw_os_error() {
        Some(n @ 1..=34) => n as u16,
        Some(36) => 63,
        Some(39) => 66,
        Some(40) => ELOOP,
        _ => EIO,
    }
}
