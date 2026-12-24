//! The end of a stream by the user (D246 Q2): `events` and `console
//! --follow` run until interrupted, and end with exit code 0. On Unix
//! SIGINT (Ctrl-C), SIGTERM and SIGHUP interrupt; on Windows Ctrl-C and
//! Ctrl-Break, which `ctrlc` takes as one (D183). The first interrupt
//! asks the stream to end; a second, while it has not, ends the process
//! at once, with exit code 0 as well.

use std::io;

/// Calls `stop` at the first interrupt, on a thread of its own.
pub fn on_interrupt(stop: impl Fn() + Send + 'static) -> io::Result<()> {
    #[cfg(unix)]
    {
        use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
        let mut signals = signal_hook::iterator::Signals::new([SIGINT, SIGTERM, SIGHUP])?;
        std::thread::spawn(move || {
            let mut first = true;
            for _ in signals.forever() {
                if first {
                    first = false;
                    stop();
                } else {
                    std::process::exit(0);
                }
            }
        });
    }
    #[cfg(windows)]
    {
        use std::sync::atomic::{AtomicBool, Ordering};
        let first = AtomicBool::new(true);
        ctrlc::set_handler(move || {
            if first.swap(false, Ordering::SeqCst) {
                stop();
            } else {
                std::process::exit(0);
            }
        })
        .map_err(io::Error::other)?;
    }
    Ok(())
}
