//! The limit of file descriptors, raised at the start. Alone in its file, as
//! the limit is the process's.
#![cfg(unix)]

use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};

#[test]
fn the_limit_is_raised_and_not_lowered() {
    let most = getrlimit(Resource::Nofile).maximum;
    let set = |current| {
        let limit = Rlimit {
            current: Some(current),
            maximum: most,
        };
        setrlimit(Resource::Nofile, limit).unwrap();
    };
    let wanted = most.map_or(10_240, |m| m.min(10_240));
    set(256);
    ferrite::descriptors::raise();
    assert_eq!(getrlimit(Resource::Nofile).current, Some(wanted));
    if most.is_some_and(|m| m > wanted) {
        set(wanted + 1);
        ferrite::descriptors::raise();
        assert_eq!(getrlimit(Resource::Nofile).current, Some(wanted + 1));
    }
}
