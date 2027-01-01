//! `maxrates` (D277): the highest rates since the power-on reset, kept
//! over a system reset and a load.

mod common;

use common::Scratch;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use ferrite::console::{Action, Origin, execute_as, load_by};
use ferrite::inprocess::Direct;
use ferrite::{PoweredOn, power_on_reset};
use ferrite_control::{OrderKind, ReplyKind};
use ferrite_se::config::CpcDirectory;

/// The CPC of the other tests with a program that gives its printer
/// No-operations for ever: SIO, TEST I/O until it is available, and again.
fn cpc() -> (Scratch, CpcDirectory) {
    let d = common::directory("max-rates");
    common::cpc(&d);
    let mut program = vec![0u8; 0x308];
    // The IPL PSW: BC mode, disabled, X'200'; the CAW.
    program[6] = 0x02;
    program[0x4A] = 0x03;
    program[0x200..0x210].copy_from_slice(&[
        0x9C, 0x00, 0x00, 0x0E, // SIO   X'00E'
        0x9D, 0x00, 0x00, 0x0E, // TIO   X'00E'
        0x47, 0x70, 0x02, 0x04, // BNZ   *-4
        0x47, 0xF0, 0x02, 0x00, // B     X'200'
    ]);
    // No-operation, SLI.
    program[0x300..].copy_from_slice(&[0x03, 0, 0, 0, 0x20, 0, 0, 1]);
    std::fs::write(d.join("prog.bin"), program).unwrap();
    let dir = CpcDirectory::open(&d).unwrap();
    (d, dir)
}

/// A command as a program gives it, or as the operator where it controls
/// the machine: `maxrates` is for both.
fn command(on: &mut PoweredOn, dir: &CpcDirectory, line: &str) -> String {
    let origin = match line {
        "maxrates" => Origin::Program,
        _ => Origin::Operator,
    };
    let mut cpc = Direct::new(on, dir);
    match execute_as(&mut cpc, dir, "default", line, origin).unwrap() {
        Action::Continue(Some(m)) | Action::Reset { message: m, .. } => m.to_string(),
        Action::Load(order) => load_by(&mut cpc, &order).unwrap().0.to_string(),
        other => panic!("{line}: {other:?}"),
    }
}

/// The steps, the starts and the highest rates, by the status.
fn counted(on: &mut PoweredOn, dir: &CpcDirectory) -> (u64, u64, ferrite_control::Highest) {
    use ferrite::console::Orders;
    match Direct::new(on, dir).order(OrderKind::Status).unwrap() {
        ReplyKind::Status {
            steps,
            io_starts: Some(starts),
            highest: Some(highest),
            ..
        } => (steps, starts, highest),
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_highest_rates_since_the_power_on_reset() {
    let (_d, dir) = cpc();
    let (reports, _received) = channel();
    let mut on = power_on_reset(&dir, "default", reports).unwrap();
    assert_eq!(
        command(&mut on, &dir, "maxrates"),
        "FE0324I highest rates since the power-on reset, each over one second:\n        \
         no instructions yet\n        no I/O yet"
    );
    command(&mut on, &dir, "load");
    let end = Instant::now() + Duration::from_secs(60);
    while counted(&mut on, &dir).2.io_starts.is_none() {
        assert!(Instant::now() < end, "no highest rate after a minute");
        std::thread::sleep(Duration::from_millis(50));
    }
    command(&mut on, &dir, "stop");
    let (steps, starts, kept) = counted(&mut on, &dir);
    let (i, io) = (kept.instructions.unwrap(), kept.io_starts.unwrap());
    // Of what was counted, over a second or more.
    assert!(i.count <= steps && io.count <= starts, "{kept:?}");
    assert!(i.interval_ns >= 1_000_000_000, "{kept:?}");
    assert!(io.interval_ns >= 1_000_000_000, "{kept:?}");
    let shown = command(&mut on, &dir, "maxrates");
    assert!(
        shown.contains(&format!("\n        {:.1} io/s ", io.per_second())),
        "{shown}"
    );

    // Neither a system reset nor a load clears them. Nothing runs after the
    // load and stop, but the second in which the CPU stopped may have been
    // a higher one still: no rate is lower.
    command(&mut on, &dir, "reset clear");
    command(&mut on, &dir, "load stop");
    std::thread::sleep(Duration::from_millis(1100));
    let later = counted(&mut on, &dir).2;
    assert!(!i.exceeds(&later.instructions.unwrap()), "{later:?}");
    assert!(!io.exceeds(&later.io_starts.unwrap()), "{later:?}");

    // A power-on reset begins anew.
    drop(on);
    let (reports, _received) = channel();
    let mut on = power_on_reset(&dir, "default", reports).unwrap();
    assert_eq!(counted(&mut on, &dir).2, Default::default());
}
