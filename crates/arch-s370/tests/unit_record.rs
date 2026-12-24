//! A card is read from a 3505 and printed on a 1403, waiting for each
//! channel end and device end in an enabled wait state (Ferrite only).

use std::sync::{Arc, Mutex};

use ferrite_arch_s370::{ChannelType, Cpu, Psw, Step};
use ferrite_ccw::{DataTransfer, Device};
use ferrite_devices::printer::Printer;
use ferrite_devices::reader::CardReader;
use ferrite_mem::MainStorage;

/// A device that the test can inspect after attaching it.
struct Shared<T>(Arc<Mutex<T>>);

impl<T: Device> Device for Shared<T> {
    fn execute(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
        self.0.lock().unwrap().execute(command, data)
    }
    fn deferred(&mut self) -> Option<(u64, u8)> {
        self.0.lock().unwrap().deferred()
    }
}

/// An enabled wait PSW (BC mode, channel 0) that continues at `next`.
fn wait(next: u16) -> [u8; 8] {
    [0x80, 0x02, 0, 0, 0, 0, (next >> 8) as u8, next as u8]
}

#[test]
fn card_to_printer() {
    let mem = MainStorage::new(64 * 1024);
    let program: &[(u64, &[u8])] = &[
        (
            0x1000,
            &[
                0xD2, 0x03, 0x00, 0x48, 0x0F, 0x40, // MVC   72(4),X'F40'   CAW: read
                0x9C, 0x00, 0x00, 0x0C, //             SIO   X'00C'
                0x82, 0x00, 0x0E, 0x00, //             LPSW  X'E00'         wait: CE
            ],
        ),
        (0x1020, &[0x82, 0x00, 0x0E, 0x08]), //        LPSW  X'E08'         wait: DE
        (
            0x1030,
            &[
                0xD2, 0x03, 0x00, 0x48, 0x0F, 0x44, // MVC   72(4),X'F44'   CAW: print
                0x9C, 0x00, 0x00, 0x0E, //             SIO   X'00E'
                0x82, 0x00, 0x0E, 0x10, //             LPSW  X'E10'         wait: CE
            ],
        ),
        (0x1050, &[0x82, 0x00, 0x0E, 0x18]), //        LPSW  X'E18'         wait: DE
        (0x1060, &[0x82, 0x00, 0x0E, 0x20]), //        LPSW  X'E20'         done
        // I/O interruption: continue at the address of the wait PSW.
        (
            0x1100,
            &[
                0xD2, 0x07, 0x0F, 0x80, 0x00, 0x38, // MVC   X'F80'(8),56   old PSW
                0x94, 0x00, 0x0F, 0x80, //             NI    X'F80',0       disabled
                0x94, 0xFD, 0x0F, 0x81, //             NI    X'F81',X'FD'   not waiting
                0x82, 0x00, 0x0F, 0x80, //             LPSW  X'F80'
            ],
        ),
        (120, &[0, 0, 0, 0, 0, 0, 0x11, 0x00]),
        (0x0F40, &[0, 0, 0x0F, 0x48, 0, 0, 0x0F, 0x50]),
        // CCWs: read 80 bytes to X'2000'; write, space 1, from X'2000'
        (0x0F48, &[0x02, 0x00, 0x20, 0x00, 0x00, 0x00, 0x00, 0x50]),
        (0x0F50, &[0x09, 0x00, 0x20, 0x00, 0x00, 0x00, 0x00, 0x50]),
    ];
    for (addr, bytes) in program {
        mem.write(*addr, bytes).unwrap();
    }
    for (i, next) in [0x1020u16, 0x1030, 0x1050, 0x1060].iter().enumerate() {
        mem.write(0x0E00 + 8 * i as u64, &wait(*next)).unwrap();
    }
    mem.write(0x0E20, &[0, 0x02, 0, 0, 0, 0xAA, 0xAA, 0xAA])
        .unwrap();

    let mut card = [0x40u8; 80];
    let text = ferrite_media::ebcdic::encode("HELLO FROM A CARD");
    card[..text.len()].copy_from_slice(&text);
    let reader = Arc::new(Mutex::new(CardReader::with_cards([card])));
    let printer = Arc::new(Mutex::new(Printer::default()));
    let mut cpu = Cpu::new();
    cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
    cpu.io.attach(
        0x00C,
        ChannelType::ByteMultiplexer,
        Box::new(Shared(reader.clone())),
    );
    cpu.io.attach(
        0x00E,
        ChannelType::ByteMultiplexer,
        Box::new(Shared(printer.clone())),
    );

    let mut interruptions = Vec::new();
    for _ in 0..200 {
        match cpu.step(&mem) {
            Step::Wait => break,
            Step::IoInterruption(a) => interruptions.push(a),
            Step::Executed => {}
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(cpu.psw.address, 0xAAAAAA);
    // Channel end and device end of each device, separately.
    assert_eq!(interruptions, [0x00C, 0x00C, 0x00E, 0x00E]);
    assert_eq!(printer.lock().unwrap().text(), "HELLO FROM A CARD\n");
    assert_eq!(reader.lock().unwrap().stacked.len(), 1);
    // Virtual time: a feed cycle and a print with a space.
    assert!(cpu.tod.value > 50 * ferrite_devices::MILLISECOND);
}

/// An IPL deck: the first card holds the PSW (`psw`) and a CCW that reads
/// the second card to X'1000'; the second card loads a disabled wait.
fn ipl_deck(psw: [u8; 8]) -> [[u8; 80]; 2] {
    let mut first = [0u8; 80];
    first[..8].copy_from_slice(&psw);
    first[8..16].copy_from_slice(&[0x02, 0x00, 0x10, 0x00, 0x00, 0x00, 0x00, 0x50]);
    let mut second = [0u8; 80];
    // BALR 12,0; LPSW 6(12): the wait PSW at X'1008'.
    second[..6].copy_from_slice(&[0x05, 0xC0, 0x82, 0x00, 0xC0, 0x06]);
    second[8..16].copy_from_slice(&[0x00, 0x02, 0, 0, 0, 0xAA, 0xAA, 0xAA]);
    [first, second]
}

#[test]
fn initial_program_load_from_the_reader() {
    let mem = MainStorage::new(64 * 1024);
    let mut cpu = Cpu::new();
    let deck = ipl_deck([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
    cpu.io.attach(
        0x00C,
        ChannelType::ByteMultiplexer,
        Box::new(CardReader::with_cards(deck)),
    );
    cpu.ipl(&mem, 0x00C).unwrap();
    // BC mode: the I/O address in the PSW and at locations 2-3.
    assert_eq!(
        (cpu.psw.address, cpu.psw.interruption_code),
        (0x1000, 0x000C)
    );
    assert_eq!(mem.read_u16(2).unwrap(), 0x000C);
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(cpu.step(&mem), Step::Wait);
    assert_eq!(cpu.psw.address, 0xAAAAAA);

    // EC mode: the I/O address at 186-187.
    let mem = MainStorage::new(64 * 1024);
    let deck = ipl_deck([0, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
    cpu.io.attach(
        0x00C,
        ChannelType::ByteMultiplexer,
        Box::new(CardReader::with_cards(deck)),
    );
    cpu.ipl(&mem, 0x00C).unwrap();
    assert_eq!(mem.read_u32(184).unwrap(), 0x0000_000C);
    assert!(cpu.psw.ec);
}

#[test]
fn failed_initial_program_load() {
    let mem = MainStorage::new(64 * 1024);
    let mut cpu = Cpu::new();
    cpu.io.attach(
        0x00C,
        ChannelType::ByteMultiplexer,
        Box::new(CardReader::default()),
    );
    assert_eq!(
        cpu.ipl(&mem, 0x00C),
        Err(ferrite_arch_s370::IplError::Status {
            unit: ferrite_ccw::unit::UNIT_CHECK,
            channel: 0
        })
    );
    assert_eq!(cpu.state, ferrite_arch_s370::RunState::Load);
    assert_eq!(cpu.step(&mem), Step::Stopped);
    assert_eq!(
        cpu.ipl(&mem, 0x00D),
        Err(ferrite_arch_s370::IplError::NotOperational)
    );
}
