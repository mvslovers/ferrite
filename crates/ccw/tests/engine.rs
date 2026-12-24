//! Tests of the CCW engine with the loopback device.

use ferrite_ccw::loopback::{COMMAND_REJECT, Loopback};
use ferrite_ccw::{
    Access, Ccw, Completion, DataTransfer, Device, Idaws, Start, Trace, Waiting, Watch, channel,
    clear, halt, initial_program_load_watched, resume, resume_watched, start, start_watched,
    start_with, unit,
};
use ferrite_mem::{MainStorage, StorageKey};

const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;

fn ccw(command: u8, address: u32, flags: u8, count: u16) -> [u8; 8] {
    let dw = u64::from(command) << 56
        | u64::from(address) << 32
        | u64::from(flags) << 24
        | u64::from(count);
    dw.to_be_bytes()
}

/// Storage with the CCWs at X'100'.
fn program(ccws: &[[u8; 8]]) -> MainStorage {
    let mem = MainStorage::new(64 * 1024);
    for (i, c) in ccws.iter().enumerate() {
        mem.write(0x100 + 8 * i as u64, c).unwrap();
    }
    mem
}

fn completed(s: Start) -> Completion {
    match s {
        Start::Completed(c) => c,
        other => panic!("not completed: {other:?}"),
    }
}

#[test]
fn write_then_read_with_command_chaining() {
    let mem = program(&[ccw(0x01, 0x1000, Ccw::CC, 80), ccw(0x02, 0x2000, 0, 80)]);
    mem.write(0x1000, &[0xC1; 80]).unwrap();
    let mut dev = Loopback::new(80);
    let c = completed(start(&mem, 0x100, &mut dev));
    assert_eq!(
        (c.ccw_address, c.unit, c.channel, c.count),
        (0x110, END, 0, 0)
    );
    let mut buf = [0u8; 80];
    mem.read(0x2000, &mut buf).unwrap();
    assert_eq!(buf, [0xC1; 80]);
    assert_eq!(dev.commands, [0x01, 0x02]);
}

#[test]
fn incorrect_length() {
    // Count larger than the record: IL with the residual count.
    let mut dev = Loopback::new(80);
    let c = completed(start(
        &program(&[ccw(0x02, 0x2000, 0, 100)]),
        0x100,
        &mut dev,
    ));
    assert_eq!((c.channel, c.count), (channel::INCORRECT_LENGTH, 20));
    // Suppressed by SLI.
    let c = completed(start(
        &program(&[ccw(0x02, 0x2000, Ccw::SLI, 100)]),
        0x100,
        &mut dev,
    ));
    assert_eq!((c.channel, c.count), (0, 20));
    // Smaller: IL, and command chaining ends.
    let mem = program(&[ccw(0x02, 0x2000, Ccw::CC, 40), ccw(0x03, 0, 0, 1)]);
    let c = completed(start(&mem, 0x100, &mut dev));
    assert_eq!(
        (c.ccw_address, c.channel, c.count),
        (0x108, channel::INCORRECT_LENGTH, 0)
    );
    // Data chaining: 40 + 40.
    let mem = program(&[ccw(0x02, 0x2000, Ccw::CD, 40), ccw(0x00, 0x3000, 0, 40)]);
    let c = completed(start(&mem, 0x100, &mut dev));
    assert_eq!((c.ccw_address, c.channel, c.count), (0x110, 0, 0));
}

#[test]
fn program_checks() {
    let mut dev = Loopback::new(80);
    let rejected = |mem: &MainStorage, caw: u32, dev: &mut Loopback| match start(mem, caw, dev) {
        Start::Rejected { channel, .. } => channel,
        other => panic!("{other:?}"),
    };
    // TIC first, invalid command, count zero, reserved flag, CAW.
    for c in [
        ccw(0x08, 0x200, 0, 0),
        ccw(0x00, 0x2000, 0, 8),
        ccw(0x02, 0x2000, 0, 0),
        ccw(0x02, 0x2000, 0x01, 8),
    ] {
        assert_eq!(
            rejected(&program(&[c]), 0x100, &mut dev),
            channel::PROGRAM_CHECK
        );
    }
    let mem = program(&[ccw(0x03, 0, 0, 1)]);
    assert_eq!(rejected(&mem, 0x104, &mut dev), channel::PROGRAM_CHECK);
    assert_eq!(
        rejected(&mem, 0x0100_0100, &mut dev),
        channel::PROGRAM_CHECK
    );
    // TIC to TIC in command chaining.
    let mem = program(&[
        ccw(0x03, 0, Ccw::CC, 1),
        ccw(0x08, 0x110, 0, 0),
        ccw(0x08, 0x100, 0, 0),
    ]);
    // The CCW address is that of the second TIC plus 8; the device end
    // that caused chaining is not presented (pp. 13-43, 13-76, 13-79).
    let c = completed(start(&mem, 0x100, &mut dev));
    assert_eq!(
        (c.ccw_address, c.unit, c.channel),
        (0x118, 0, channel::PROGRAM_CHECK)
    );
    // In command chaining: an invalid command code, a TIC to an address
    // not on a doubleword, a TIC to a location outside storage.
    for (second, address) in [
        (ccw(0x00, 0x2000, 0, 8), 0x110),
        (ccw(0x08, 0x204, 0, 0), 0x110),
        (ccw(0x08, 0xFF_0000, 0, 0), 0x110),
    ] {
        let mem = program(&[ccw(0x03, 0, Ccw::CC, 1), second]);
        let c = completed(start(&mem, 0x100, &mut dev));
        assert_eq!(
            (c.ccw_address, c.unit, c.channel),
            (address, 0, channel::PROGRAM_CHECK)
        );
    }
    // A data address outside storage, recognized at the data transfer:
    // the device ends the operation, with the CCW in control plus 8
    // (pp. 13-71, 13-76).
    let mem = program(&[ccw(0x03, 0, Ccw::CC, 1), ccw(0x01, 0xFF_0000, 0, 8)]);
    let c = completed(start(&mem, 0x100, &mut dev));
    assert_eq!(
        (c.ccw_address, c.unit, c.channel),
        (0x110, END, channel::PROGRAM_CHECK)
    );
}

#[test]
fn immediate_and_rejected_commands() {
    let mut dev = Loopback::new(80);
    assert_eq!(
        start(&program(&[ccw(0x03, 0, 0, 1)]), 0x100, &mut dev),
        Start::Immediate {
            unit: END,
            channel: 0,
            deferred: None
        }
    );
    assert_eq!(
        start(&program(&[ccw(0x0B, 0, 0, 1)]), 0x100, &mut dev),
        Start::Rejected {
            unit: unit::UNIT_CHECK,
            channel: 0
        }
    );
    // The sense byte reports the reject.
    let mem = program(&[ccw(0x04, 0x2000, 0, 1)]);
    completed(start(&mem, 0x100, &mut dev));
    assert_eq!(mem.read_u8(0x2000).unwrap(), COMMAND_REJECT);
}

#[test]
fn status_modifier_skips_a_ccw() {
    let mem = program(&[
        ccw(0x07, 0, Ccw::CC, 1),
        ccw(0x0B, 0, 0, 1), // skipped
        ccw(0x03, 0, 0, 1),
    ]);
    let mut dev = Loopback::new(80);
    let c = completed(start(&mem, 0x100, &mut dev));
    assert_eq!((c.ccw_address, c.unit), (0x118, END));
    assert_eq!(dev.commands, [0x07, 0x03]);
}

#[test]
fn skip_protection_pci_and_backward() {
    let mut dev = Loopback::new(4);
    dev.record = vec![1, 2, 3, 4];
    // Skip: nothing stored.
    let mem = program(&[ccw(0x02, 0x2000, Ccw::SKIP, 4)]);
    let c = completed(start(&mem, 0x100, &mut dev));
    assert_eq!((c.count, mem.read_u32(0x2000).unwrap()), (0, 0));
    // Read backward: stored at descending addresses ending at X'2003'.
    let mem = program(&[ccw(0x0C, 0x2003, Ccw::PCI, 4)]);
    let c = completed(start(&mem, 0x100, &mut dev));
    assert_eq!(c.channel, channel::PCI);
    assert_eq!(mem.read_u32(0x2000).unwrap(), 0x0102_0304);
    // Protection: CAW key 1, storage key 2.
    let mem = program(&[ccw(0x02, 0x2000, 0, 4)]);
    mem.set_key(0x2000, StorageKey::from_byte(0x20)).unwrap();
    let c = completed(start(&mem, 0x1000_0100, &mut dev));
    assert_eq!(
        (c.key, c.channel, c.count),
        (1, channel::PROTECTION_CHECK, 4)
    );
}

/// The 24-bit and the 31-bit IDAW (GA22-7000-10, pp. 13-45, 13-46,
/// 13-71; D137): the reserved bits are 0-7 and bit 0; an address beyond
/// the storage is an invalid data address, a program check when the
/// transfer reaches it (N47).
#[test]
fn idaws_of_24_and_31_bits() {
    let mut dev = Loopback::new(8);
    dev.record = (1..=8).collect();
    let mem = MainStorage::new(32 << 20);
    mem.write(0x100, &ccw(0x02, 0x500, Ccw::IDA, 8)).unwrap();
    // 4 bytes at the end of the block at X'1FFF800', 4 at X'1000000'.
    mem.write(0x500, &0x01FF_FFFCu32.to_be_bytes()).unwrap();
    mem.write(0x504, &0x0100_0000u32.to_be_bytes()).unwrap();
    let c = completed(start_with(&mem, 0x100, &mut dev, Idaws::Bits31));
    assert_eq!((c.channel, c.count), (0, 0));
    assert_eq!(mem.read_u32(0x01FF_FFFC).unwrap(), 0x0102_0304);
    assert_eq!(mem.read_u32(0x0100_0000).unwrap(), 0x0506_0708);
    // The same with 24-bit IDAWs: the first IDAW is a program check.
    let c = completed(start_with(&mem, 0x100, &mut dev, Idaws::Bits24));
    assert_eq!((c.channel, c.count), (channel::PROGRAM_CHECK, 8));
    // Bit 0 of a 31-bit IDAW: a program check.
    mem.write(0x500, &0x8000_1000u32.to_be_bytes()).unwrap();
    let c = completed(start_with(&mem, 0x100, &mut dev, Idaws::Bits31));
    assert_eq!((c.channel, c.count), (channel::PROGRAM_CHECK, 8));
    // A second 31-bit IDAW beyond the storage: the first 4 bytes go in,
    // then a program check (invalid data address).
    mem.write(0x500, &0x0000_27FCu32.to_be_bytes()).unwrap();
    mem.write(0x504, &0x0400_0000u32.to_be_bytes()).unwrap();
    let c = completed(start_with(&mem, 0x100, &mut dev, Idaws::Bits31));
    assert_eq!((c.channel, c.count), (channel::PROGRAM_CHECK, 4));
    assert_eq!(mem.read_u32(0x27FC).unwrap(), 0x0102_0304);
}

/// Channel addresses past 16,777,215 wrap to 0, also with more storage
/// (N48; GA22-7000-10, pp. 3-3, 13-39, 13-45): a CCW's data from
/// X'FFFFF8', and an IDAW list from X'FFFFFC'; nothing goes to X'1000000'.
#[test]
fn channel_addresses_wrap_at_16_mib() {
    let mem = MainStorage::new(64 << 20);
    let mut dev = Loopback::new(16);
    dev.record = (1..=16).collect();
    mem.write(0x100, &ccw(0x02, 0x00FF_FFF8, 0, 16)).unwrap();
    let c = completed(start_with(&mem, 0x100, &mut dev, Idaws::Bits31));
    assert_eq!((c.channel, c.count), (0, 0));
    let (mut high, mut low, mut beyond) = ([0u8; 8], [0u8; 8], [0u8; 8]);
    mem.read(0x00FF_FFF8, &mut high).unwrap();
    mem.read(0, &mut low).unwrap();
    mem.read(0x0100_0000, &mut beyond).unwrap();
    assert_eq!(
        (high, low, beyond),
        (
            [1, 2, 3, 4, 5, 6, 7, 8],
            [9, 10, 11, 12, 13, 14, 15, 16],
            [0; 8]
        )
    );
    // IDAWs at X'FFFFFC' and, wrapped, at 0: 2 bytes at X'17FE', the
    // rest from X'2000'.
    let mem = MainStorage::new(64 << 20);
    dev.record = (1..=8).collect();
    mem.write(0x100, &ccw(0x02, 0x00FF_FFFC, Ccw::IDA, 8))
        .unwrap();
    mem.write(0x00FF_FFFC, &0x0000_17FEu32.to_be_bytes())
        .unwrap();
    mem.write(0, &0x0000_2000u32.to_be_bytes()).unwrap();
    mem.write(0x0100_0000, &0x0000_3000u32.to_be_bytes())
        .unwrap();
    let c = completed(start_with(&mem, 0x100, &mut dev, Idaws::Bits31));
    assert_eq!((c.channel, c.count), (0, 0));
    assert_eq!(mem.read_u16(0x17FE).unwrap(), 0x0102);
    assert_eq!(mem.read_u32(0x2000).unwrap(), 0x0304_0506);
    assert_eq!(mem.read_u32(0x3000).unwrap(), 0);
}

#[test]
fn indirect_data_addressing() {
    // 8 bytes from X'27FC': the IDAWs designate X'27FC' and X'4000'.
    let mut dev = Loopback::new(8);
    dev.record = (1..=8).collect();
    let mem = program(&[ccw(0x02, 0x500, Ccw::IDA, 8)]);
    mem.write(0x500, &[0x00, 0x00, 0x27, 0xFC, 0x00, 0x00, 0x40, 0x00])
        .unwrap();
    let c = completed(start(&mem, 0x100, &mut dev));
    assert_eq!((c.channel, c.count), (0, 0));
    assert_eq!(mem.read_u32(0x27FC).unwrap(), 0x0102_0304);
    assert_eq!(mem.read_u32(0x4000).unwrap(), 0x0506_0708);
    // A second IDAW not at a 2K boundary: program check.
    mem.write(0x504, &[0x00, 0x00, 0x40, 0x10]).unwrap();
    let c = completed(start(&mem, 0x100, &mut dev));
    assert_eq!((c.channel, c.count), (channel::PROGRAM_CHECK, 4));
}

fn waiting(s: Start) -> Waiting {
    match s {
        Start::Waiting(w) => w,
        other => panic!("not waiting: {other:?}"),
    }
}

#[test]
fn a_read_waits_for_its_device_and_goes_on() {
    // A write, then a read that waits for a line, then a no-op.
    let mem = program(&[
        ccw(0x01, 0x1000, Ccw::CC, 4),
        ccw(0x0A, 0x2000, Ccw::CC | Ccw::PCI, 10),
        ccw(0x03, 0, 0, 1),
    ]);
    let mut dev = Loopback::new(4);
    let w = waiting(start(&mem, 0x100, &mut dev));
    // The chain has not ended while the program waits.
    assert_eq!(
        (dev.commands.as_slice(), dev.chains),
        (&[0x01, 0x0A][..], 0)
    );
    // Still nothing typed: it waits again at the same command.
    let w = waiting(resume(&mem, w, &mut dev));
    assert_eq!(dev.chains, 0);
    dev.line = Some(vec![0xC1, 0xC2, 0xC3]);
    let c = completed(resume(&mem, w, &mut dev));
    assert_eq!(
        (c.ccw_address, c.unit, c.channel, c.count),
        (0x110, END, channel::PCI | channel::INCORRECT_LENGTH, 7)
    );
    let mut buf = [0u8; 3];
    mem.read(0x2000, &mut buf).unwrap();
    assert_eq!(buf, [0xC1, 0xC2, 0xC3]);
    assert_eq!(
        (dev.commands.as_slice(), dev.chains),
        (&[0x01, 0x0A, 0x0A, 0x0A][..], 1)
    );
    // With SLI, chaining goes on to the no-op after the line.
    let mem = program(&[
        ccw(0x0A, 0x2000, Ccw::CC | Ccw::SLI, 10),
        ccw(0x03, 0, 0, 1),
    ]);
    let w = waiting(start(&mem, 0x100, &mut dev));
    dev.line = Some(vec![0xC4]);
    let c = completed(resume(&mem, w, &mut dev));
    assert_eq!((c.ccw_address, c.unit, c.channel), (0x110, END, 0));
}

#[test]
fn a_halted_read_ends_with_its_count() {
    let mut dev = Loopback::new(4);
    let mem = program(&[ccw(0x0A, 0x2000, Ccw::CC, 10), ccw(0x03, 0, 0, 1)]);
    let c = halt(waiting(start(&mem, 0x100, &mut dev)), &mut dev);
    assert_eq!(
        (c.ccw_address, c.unit, c.channel, c.count),
        (0x108, END, channel::INCORRECT_LENGTH, 10)
    );
    assert_eq!((dev.halts, dev.chains, dev.commands.len()), (1, 1, 1));
    // Without incorrect length when SLI suppresses it.
    let mem = program(&[ccw(0x0A, 0x2000, Ccw::SLI, 10)]);
    let c = halt(waiting(start(&mem, 0x100, &mut dev)), &mut dev);
    assert_eq!((c.channel, c.count), (0, 10));
}

/// A device that notes, for each command, whether the program chains a
/// command to it.
struct ChainProbe(std::sync::Arc<std::sync::Mutex<Vec<bool>>>);

impl Device for ChainProbe {
    fn execute(&mut self, _command: u8, data: &mut dyn DataTransfer) -> u8 {
        self.0.lock().unwrap().push(data.command_chained());
        unit::CHANNEL_END | unit::DEVICE_END
    }
}

/// `DataTransfer::command_chained`: the CC flag of the CCW, also through
/// the `Trace` wrapper.
#[test]
fn command_chained_is_the_cc_flag() {
    for traced in [false, true] {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let probe: Box<dyn Device> = Box::new(ChainProbe(std::sync::Arc::clone(&seen)));
        let mut device: Box<dyn Device> = if traced {
            Box::new(Trace {
                address: 0x0C7,
                device: probe,
            })
        } else {
            probe
        };
        let mem = MainStorage::new(64 * 1024);
        mem.write(0x100, &[0x03, 0, 0, 0, Ccw::CC, 0, 0, 1])
            .unwrap();
        mem.write(0x108, &[0x03, 0, 0, 0, 0, 0, 0, 1]).unwrap();
        start(&mem, 0x100, device.as_mut());
        assert_eq!(*seen.lock().unwrap(), [true, false], "traced {traced}");
    }
}

/// A device that notes the count its command can still transfer.
struct CountProbe(std::sync::Arc<std::sync::Mutex<Vec<Option<usize>>>>);

impl Device for CountProbe {
    fn execute(&mut self, _command: u8, data: &mut dyn DataTransfer) -> u8 {
        self.0.lock().unwrap().push(data.count());
        unit::CHANNEL_END | unit::DEVICE_END
    }
}

/// `DataTransfer::count`: the residual count with the counts of the CCWs
/// data-chained to it, through a TIC, also through `Trace`.
#[test]
fn count_follows_the_data_chain() {
    for traced in [false, true] {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let probe: Box<dyn Device> = Box::new(CountProbe(std::sync::Arc::clone(&seen)));
        let mut device: Box<dyn Device> = if traced {
            Box::new(Trace {
                address: 0x100,
                device: probe,
            })
        } else {
            probe
        };
        let mem = MainStorage::new(64 * 1024);
        // A read of 5 chaining data to 3, through a TIC to 7; then, on its
        // own, a read of 4.
        mem.write(0x100, &[0x02, 0, 0x20, 0, Ccw::CD | Ccw::SLI, 0, 0, 5])
            .unwrap();
        mem.write(0x108, &[0x02, 0, 0x21, 0, Ccw::CD | Ccw::SLI, 0, 0, 3])
            .unwrap();
        mem.write(0x110, &[0x08, 0, 0x02, 0, 0, 0, 0, 0]).unwrap();
        mem.write(0x200, &[0x02, 0, 0x22, 0, Ccw::SLI, 0, 0, 7])
            .unwrap();
        mem.write(0x300, &[0x02, 0, 0x23, 0, Ccw::SLI, 0, 0, 4])
            .unwrap();
        // A read of 6 chaining data to a TIC to a TIC: the count stops
        // there (the channel's program check comes later).
        mem.write(0x400, &[0x02, 0, 0x24, 0, Ccw::CD | Ccw::SLI, 0, 0, 6])
            .unwrap();
        mem.write(0x408, &[0x08, 0, 0x05, 0, 0, 0, 0, 0]).unwrap();
        // (A TIC's flags and count are ignored.)
        mem.write(0x500, &[0x08, 0, 0x02, 0, 0, 0, 0, 9]).unwrap();
        start(&mem, 0x100, device.as_mut());
        start(&mem, 0x300, device.as_mut());
        start(&mem, 0x400, device.as_mut());
        assert_eq!(
            *seen.lock().unwrap(),
            [Some(15), Some(4), Some(6)],
            "traced {traced}"
        );
    }
}

/// A device that notes the count of its command and whether its data
/// chain loops.
type Seen = std::sync::Arc<std::sync::Mutex<Vec<(Option<usize>, bool)>>>;

struct LoopProbe(Seen);

impl Device for LoopProbe {
    fn execute(&mut self, _command: u8, data: &mut dyn DataTransfer) -> u8 {
        self.0
            .lock()
            .unwrap()
            .push((data.count(), data.chain_loops()));
        unit::CHANNEL_END | unit::DEVICE_END
    }
}

/// A data chain that comes back to a CCW it has passed (TCAM's idles, a
/// TIC back to the Write): `count` takes each CCW once and stops there,
/// `chain_loops` says so, also through `Trace`; a chain that does not
/// come back does not loop.
#[test]
fn a_data_chain_that_loops() {
    for traced in [false, true] {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let probe: Box<dyn Device> = Box::new(LoopProbe(std::sync::Arc::clone(&seen)));
        let mut device: Box<dyn Device> = if traced {
            Box::new(Trace {
                address: 0x100,
                device: probe,
            })
        } else {
            probe
        };
        let mem = MainStorage::new(64 * 1024);
        // A write of 3 chaining data to a TIC back to itself.
        mem.write(0x100, &[0x01, 0, 0x20, 0, Ccw::CD | Ccw::SLI, 0, 0, 3])
            .unwrap();
        mem.write(0x108, &[0x08, 0, 0x01, 0x00, 0, 0, 0, 0])
            .unwrap();
        // A write of 2 chaining data to 4, which chains to a TIC back to
        // the 4.
        mem.write(0x200, &[0x01, 0, 0x20, 0, Ccw::CD, 0, 0, 2])
            .unwrap();
        mem.write(0x208, &[0x01, 0, 0x21, 0, Ccw::CD, 0, 0, 4])
            .unwrap();
        mem.write(0x210, &[0x08, 0, 0x02, 0x08, 0, 0, 0, 0])
            .unwrap();
        // A write of 2 chaining data to 4 that ends.
        mem.write(0x300, &[0x01, 0, 0x20, 0, Ccw::CD, 0, 0, 2])
            .unwrap();
        mem.write(0x308, &[0x01, 0, 0x21, 0, Ccw::SLI, 0, 0, 4])
            .unwrap();
        // The devices are asked at the command's start; the loops never
        // end here, so the probe takes no data and the channel program
        // ends with the device's status.
        start(&mem, 0x100, device.as_mut());
        start(&mem, 0x200, device.as_mut());
        start(&mem, 0x300, device.as_mut());
        assert_eq!(
            *seen.lock().unwrap(),
            [(Some(3), true), (Some(6), true), (Some(6), false)],
            "traced {traced}"
        );
    }
}

/// A device whose write looks at its data, waits, and fetches it at its
/// end.
#[derive(Default)]
struct PeekProbe {
    /// What it saw, twice: by `peek` before it waits, by `fetch` at its
    /// end.
    seen: std::sync::Arc<std::sync::Mutex<Vec<Vec<u8>>>>,
    /// The write waits.
    waits: bool,
}

impl Device for PeekProbe {
    fn execute(&mut self, _command: u8, data: &mut dyn DataTransfer) -> u8 {
        let mut seen = self.seen.lock().unwrap();
        let mut b = [0u8; 16];
        if seen.is_empty() {
            let n = data.peek(&mut b);
            seen.push(b[..n].to_vec());
            // A second look sees the same.
            let n = data.peek(&mut b);
            seen.push(b[..n].to_vec());
            self.waits = true;
            return 0;
        }
        self.waits = false;
        let n = data.fetch_up_to(&mut b);
        seen.push(b[..n].to_vec());
        END
    }

    fn waiting(&mut self) -> bool {
        self.waits
    }
}

/// `DataTransfer::peek`: the data a fetch would give, with the data chain,
/// and nothing moved, so that the command can wait; also through `Trace`.
#[test]
fn peek_moves_nothing() {
    for traced in [false, true] {
        let mem = program(&[ccw(0x01, 0x1000, Ccw::CD, 3), ccw(0x01, 0x2000, 0, 2)]);
        mem.write(0x1000, &[1, 2, 3]).unwrap();
        mem.write(0x2000, &[4, 5]).unwrap();
        let probe = PeekProbe::default();
        let seen = std::sync::Arc::clone(&probe.seen);
        let mut device: Box<dyn Device> = if traced {
            Box::new(Trace {
                address: 0x0C0,
                device: Box::new(probe),
            })
        } else {
            Box::new(probe)
        };
        let w = waiting(start(&mem, 0x100, device.as_mut()));
        assert_eq!(seen.lock().unwrap().len(), 2, "traced {traced}");
        let c = completed(resume(&mem, w, device.as_mut()));
        assert_eq!((c.unit, c.channel, c.count), (END, 0, 0));
        let five = vec![1, 2, 3, 4, 5];
        assert_eq!(
            *seen.lock().unwrap(),
            [five.clone(), five.clone(), five],
            "traced {traced}"
        );
    }
    // The default gives nothing.
    struct Nothing;
    impl DataTransfer for Nothing {
        fn fetch(&mut self, _: &mut [u8]) -> usize {
            0
        }
        fn store(&mut self, _: &[u8]) -> usize {
            0
        }
    }
    assert_eq!(Nothing.peek(&mut [0; 4]), 0);
}

/// A read that stores its bytes as they arrive and waits between them, as
/// a start/stop line's (D168): `arriving` is what the next look finds,
/// `done` ends the command after it.
struct Trickle {
    arriving: Vec<u8>,
    done: bool,
    opt_in: bool,
    halted: bool,
}

impl Trickle {
    fn new(opt_in: bool) -> Self {
        Self {
            arriving: Vec::new(),
            done: false,
            opt_in,
            halted: false,
        }
    }
}

impl Device for Trickle {
    fn execute(&mut self, _: u8, data: &mut dyn DataTransfer) -> u8 {
        let bytes = std::mem::take(&mut self.arriving);
        data.store(&bytes);
        if self.done { END } else { 0 }
    }
    fn waiting(&mut self) -> bool {
        !self.done && self.arriving.is_empty() && !self.halted
    }
    fn moves_while_waiting(&mut self) -> bool {
        self.opt_in
    }
    fn halt(&mut self) -> u8 {
        self.halted = true;
        END
    }
}

/// The program waits: its state.
fn waits(s: Start) -> Waiting {
    match s {
        Start::Waiting(w) => w,
        other => panic!("does not wait: {other:?}"),
    }
}

/// A read of 4 bytes at X'2000' data-chained to 4 at X'3000'.
fn chained() -> MainStorage {
    program(&[ccw(0x02, 0x2000, Ccw::CD, 4), ccw(0x00, 0x3000, 0, 4)])
}

#[test]
fn a_command_that_moved_data_waits_where_it_stands() {
    let mem = chained();
    let mut dev = Trickle::new(true);
    dev.arriving = b"AB".to_vec();
    let w = waits(start(&mem, 0x100, &mut dev));
    // Into the second CCW by data chaining, across a second wait.
    dev.arriving = b"CDE".to_vec();
    let w = waits(resume(&mem, w, &mut dev));
    dev.arriving = b"FGH".to_vec();
    dev.done = true;
    let c = completed(resume(&mem, w, &mut dev));
    assert_eq!(
        (c.ccw_address, c.unit, c.channel, c.count),
        (0x110, END, 0, 0)
    );
    let mut b = [0u8; 4];
    mem.read(0x2000, &mut b).unwrap();
    assert_eq!(&b, b"ABCD");
    mem.read(0x3000, &mut b).unwrap();
    assert_eq!(&b, b"EFGH");
}

#[test]
fn the_next_ccw_is_fetched_as_it_stands_when_reached() {
    let mem = chained();
    let mut dev = Trickle::new(true);
    dev.arriving = b"ABC".to_vec();
    let w = waits(start(&mem, 0x100, &mut dev));
    // The program points the data chain elsewhere while the command waits.
    mem.write(0x108, &ccw(0x00, 0x4000, 0, 4)).unwrap();
    dev.arriving = b"DEFGH".to_vec();
    dev.done = true;
    let c = completed(resume(&mem, w, &mut dev));
    assert_eq!((c.ccw_address, c.count), (0x110, 0));
    let mut b = [0u8; 4];
    mem.read(0x4000, &mut b).unwrap();
    assert_eq!(&b, b"EFGH");
    mem.read(0x3000, &mut b).unwrap();
    assert_eq!(b, [0; 4]);
}

#[test]
fn a_device_that_does_not_opt_in_keeps_the_rule() {
    // A command that moved data does not wait: the program ends with the
    // device's status, nothing (D168's opt-in is false by default).
    let mem = chained();
    let mut dev = Trickle::new(false);
    dev.arriving = b"AB".to_vec();
    assert!(!matches!(start(&mem, 0x100, &mut dev), Start::Waiting(_)));
}

#[test]
fn halt_and_clear_describe_where_the_command_stands() {
    // HALT I/O after part of the first CCW: its address + 8, its residual
    // count, incorrect length (p. 13-75).
    let mem = chained();
    let mut dev = Trickle::new(true);
    dev.arriving = b"AB".to_vec();
    let w = waits(start(&mem, 0x100, &mut dev));
    let c = halt(w, &mut dev);
    assert_eq!(
        (c.ccw_address, c.unit, c.channel, c.count),
        (0x108, END, channel::INCORRECT_LENGTH, 2)
    );
    // After data chaining into the second CCW.
    let mut dev = Trickle::new(true);
    dev.arriving = b"ABCDE".to_vec();
    let w = waits(start(&mem, 0x100, &mut dev));
    let c = halt(w, &mut dev);
    assert_eq!(
        (c.ccw_address, c.channel, c.count),
        (0x110, channel::INCORRECT_LENGTH, 3)
    );
    // The second CCW with SLI: no incorrect length.
    mem.write(0x108, &ccw(0x00, 0x3000, Ccw::SLI, 4)).unwrap();
    let mut dev = Trickle::new(true);
    dev.arriving = b"ABCDE".to_vec();
    let w = waits(start(&mem, 0x100, &mut dev));
    assert_eq!(halt(w, &mut dev).channel, 0);
    // CLEAR I/O: the same place, status zero.
    let mut dev = Trickle::new(true);
    dev.arriving = b"ABCDEF".to_vec();
    let w = waits(start(&mem, 0x100, &mut dev));
    let c = clear(w, &mut dev);
    assert_eq!(
        (c.ccw_address, c.unit, c.channel, c.count),
        (0x110, 0, 0, 2)
    );
}

#[test]
fn indirect_addressing_goes_on_across_a_wait() {
    // IDAWs: two bytes before the end of a 2K block, then X'5000'.
    let mem = program(&[ccw(0x02, 0x500, Ccw::IDA, 4)]);
    mem.write(0x500, &0x27FEu32.to_be_bytes()).unwrap();
    mem.write(0x504, &0x5000u32.to_be_bytes()).unwrap();
    let mut dev = Trickle::new(true);
    dev.arriving = b"AB".to_vec();
    let w = waits(start_with(&mem, 0x100, &mut dev, Idaws::Bits31));
    dev.arriving = b"CD".to_vec();
    dev.done = true;
    let c = completed(resume(&mem, w, &mut dev));
    assert_eq!((c.channel, c.count), (0, 0));
    let mut b = [0u8; 2];
    mem.read(0x27FE, &mut b).unwrap();
    assert_eq!(&b, b"AB");
    mem.read(0x5000, &mut b).unwrap();
    assert_eq!(&b, b"CD");
}

#[test]
fn pci_flags_passed_in_one_wait_are_one_condition() {
    // Two flagged CCWs passed by data chaining while the command waits:
    // one condition, at the last flag (p. 13-44, not stacked; D164, D168).
    let mem = program(&[
        ccw(0x02, 0x2000, Ccw::CD, 2),
        ccw(0x00, 0x2002, Ccw::CD | Ccw::PCI, 2),
        ccw(0x00, 0x2004, Ccw::PCI, 4),
    ]);
    let mut dev = Trickle::new(true);
    dev.arriving = b"ABCDE".to_vec();
    let mut w = waits(start(&mem, 0x100, &mut dev));
    let pci = w.pci().expect("a PCI condition");
    assert_eq!(
        (pci.ccw_address, pci.channel, pci.count),
        (0x118, channel::PCI, 0)
    );
    // Presented: the ending carries none.
    w.pci_presented();
    dev.arriving = b"FGH".to_vec();
    dev.done = true;
    let c = completed(resume(&mem, w, &mut dev));
    assert_eq!((c.ccw_address, c.channel, c.count), (0x118, 0, 0));
    // A flag the transfer reaches after the condition was presented is a
    // new condition.
    let mut dev = Trickle::new(true);
    dev.arriving = b"ABC".to_vec();
    let mut w = waits(start(&mem, 0x100, &mut dev));
    assert_eq!(w.pci().map(|c| c.ccw_address), Some(0x110));
    w.pci_presented();
    dev.arriving = b"DE".to_vec();
    let w = waits(resume(&mem, w, &mut dev));
    assert_eq!(w.pci().map(|c| c.ccw_address), Some(0x118));
}

/// The references a watch is told of, in their order: the address, the
/// length and the kind.
#[derive(Default)]
struct Watched(std::cell::RefCell<Vec<(u32, u32, Access)>>);

impl Watch for Watched {
    fn referenced(&self, at: u32, len: u32, access: Access) {
        self.0.borrow_mut().push((at, len, access));
    }
}

impl Watched {
    fn take(&self) -> Vec<(u32, u32, Access)> {
        std::mem::take(&mut *self.0.borrow_mut())
    }
}

/// The program's references as an io compare sees them (D218 Q2,
/// GA22-7000-10 p. 12-2): each CCW the channel fetches, a TIC included,
/// and the data of a write as it is fetched and of a read as it is stored.
#[test]
fn a_watch_sees_the_ccws_and_the_data() {
    let mem = program(&[ccw(0x01, 0x1000, Ccw::CC, 80), ccw(0x08, 0x200, 0, 0)]);
    mem.write(0x200, &ccw(0x02, 0x2000, 0, 80)).unwrap();
    let mut dev = Loopback::new(80);
    let seen = Watched::default();
    let c = completed(start_watched(
        &mem,
        0x100,
        &mut dev,
        Idaws::Bits24,
        Some(&seen),
        None,
    ));
    assert_eq!((c.ccw_address, c.unit, c.channel), (0x208, END, 0));
    assert_eq!(
        seen.take(),
        [
            (0x100, 8, Access::Ccw),
            (0x1000, 80, Access::Fetch),
            (0x108, 8, Access::Ccw),
            (0x200, 8, Access::Ccw),
            (0x2000, 80, Access::Store),
        ]
    );
    // Without a watch, the same program.
    let c = completed(start_with(&mem, 0x100, &mut dev, Idaws::Bits24));
    assert_eq!((c.ccw_address, c.unit, c.channel), (0x208, END, 0));
}

/// The IDAWs, a read backward, data chaining, the skip flag and a
/// protection check.
#[test]
fn a_watch_sees_idaws_and_runs() {
    let seen = Watched::default();
    let go = |mem: &MainStorage, caw: u32, dev: &mut Loopback| {
        completed(start_watched(
            mem,
            caw,
            dev,
            Idaws::Bits24,
            Some(&seen),
            None,
        ))
    };
    let mut dev = Loopback::new(8);
    dev.record = (1..=8).collect();
    // 4 bytes at X'27FC', 4 at X'4000', each IDAW as it is fetched.
    let mem = program(&[ccw(0x02, 0x500, Ccw::IDA, 8)]);
    mem.write(0x500, &[0x00, 0x00, 0x27, 0xFC, 0x00, 0x00, 0x40, 0x00])
        .unwrap();
    assert_eq!(go(&mem, 0x100, &mut dev).count, 0);
    assert_eq!(
        seen.take(),
        [
            (0x100, 8, Access::Ccw),
            (0x500, 4, Access::Idaw),
            (0x27FC, 4, Access::Store),
            (0x504, 4, Access::Idaw),
            (0x4000, 4, Access::Store),
        ]
    );
    // Read backward: the bytes from X'2000' to X'2003'.
    dev.record = vec![1, 2, 3, 4];
    let mem = program(&[ccw(0x0C, 0x2003, 0, 4)]);
    go(&mem, 0x100, &mut dev);
    assert_eq!(
        seen.take(),
        [(0x100, 8, Access::Ccw), (0x2000, 4, Access::Store)]
    );
    // Data chaining: 2 bytes and 2 bytes, the second CCW between them.
    let mem = program(&[ccw(0x02, 0x2000, Ccw::CD, 2), ccw(0x02, 0x3000, 0, 2)]);
    go(&mem, 0x100, &mut dev);
    assert_eq!(
        seen.take(),
        [
            (0x100, 8, Access::Ccw),
            (0x2000, 2, Access::Store),
            (0x108, 8, Access::Ccw),
            (0x3000, 2, Access::Store),
        ]
    );
    // Skip: nothing stored, nothing referenced.
    let mem = program(&[ccw(0x02, 0x2000, Ccw::SKIP, 4)]);
    go(&mem, 0x100, &mut dev);
    assert_eq!(seen.take(), [(0x100, 8, Access::Ccw)]);
    // Protection check: the store is not made.
    let mem = program(&[ccw(0x02, 0x2000, 0, 4)]);
    mem.set_key(0x2000, StorageKey::from_byte(0x20)).unwrap();
    let c = go(&mem, 0x1000_0100, &mut dev);
    assert_eq!(c.channel, channel::PROTECTION_CHECK);
    assert_eq!(seen.take(), [(0x100, 8, Access::Ccw)]);
}

/// A device that looks ahead in the data chain and at the data before it
/// takes them: only what it takes is referenced.
struct LooksAhead;

impl Device for LooksAhead {
    fn execute(&mut self, _: u8, data: &mut dyn DataTransfer) -> u8 {
        let mut buf = [0u8; 4];
        assert_eq!(data.count(), Some(4));
        assert_eq!(data.peek(&mut buf), 4);
        assert_eq!(data.fetch(&mut buf), 4);
        END
    }
}

#[test]
fn a_look_ahead_is_no_reference() {
    let mem = program(&[ccw(0x01, 0x1000, Ccw::CD, 2), ccw(0x01, 0x2000, 0, 2)]);
    let seen = Watched::default();
    let c = completed(start_watched(
        &mem,
        0x100,
        &mut LooksAhead,
        Idaws::Bits24,
        Some(&seen),
        None,
    ));
    assert_eq!((c.unit, c.channel, c.count), (END, 0, 0));
    assert_eq!(
        seen.take(),
        [
            (0x100, 8, Access::Ccw),
            (0x1000, 2, Access::Fetch),
            (0x108, 8, Access::Ccw),
            (0x2000, 2, Access::Fetch),
        ]
    );
}

/// A program that waits goes on watched, and the load's implied CCW is
/// not fetched.
#[test]
fn a_watch_goes_on_with_the_program_and_the_load() {
    let mem = program(&[ccw(0x0A, 0x2000, Ccw::SLI, 8)]);
    let mut dev = Loopback::new(8);
    let seen = Watched::default();
    let w = waiting(start_watched(
        &mem,
        0x100,
        &mut dev,
        Idaws::Bits24,
        Some(&seen),
        None,
    ));
    assert_eq!(seen.take(), [(0x100, 8, Access::Ccw)]);
    dev.line = Some(b"HI".to_vec());
    completed(resume_watched(&mem, w, &mut dev, Some(&seen)));
    assert_eq!(seen.take(), [(0x2000, 2, Access::Store)]);
    // The load: 24 bytes at 0, then the CCW at 8 they hold.
    let mem = MainStorage::new(64 * 1024);
    let mut dev = Loopback::new(24);
    dev.record = [[0u8; 8], ccw(0x03, 0, 0, 1), [0u8; 8]].concat();
    let c = completed(initial_program_load_watched(
        &mem,
        &mut dev,
        Idaws::Bits24,
        Some(&seen),
        None,
    ));
    assert_eq!((c.unit, c.channel), (END, 0));
    assert_eq!(seen.take(), [(0, 24, Access::Store), (8, 8, Access::Ccw)]);
}
