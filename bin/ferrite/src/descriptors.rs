//! The file descriptors that this process may have.
//!
//! A display, a console and each place of a port takes two or three. On
//! macOS a process starts with 256 and may ask for more; elsewhere it is
//! 1,024 as a rule.

/// What is asked for, if the host lets this user have it. A number of its
/// own: macOS names no most, and refuses to have none.
#[cfg(unix)]
const WANTED: u64 = 10_240;

/// Raises the number of file descriptors that this process may have, up to
/// the most the host allows it. Without more the process goes on with what it
/// has: a port that has none says so (FE0244W).
#[cfg(unix)]
pub fn raise() {
    use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
    let now = getrlimit(Resource::Nofile);
    let wanted = now.maximum.map_or(WANTED, |most| most.min(WANTED));
    // None is no limit.
    if now.current.is_some_and(|n| n < wanted) {
        let _ = setrlimit(
            Resource::Nofile,
            Rlimit {
                current: Some(wanted),
                maximum: now.maximum,
            },
        );
    }
}

/// Windows has no such limit for sockets and files.
#[cfg(not(unix))]
pub fn raise() {}
