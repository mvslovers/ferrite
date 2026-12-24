//! X'75', Hercules' TCP/IP instruction: its two executions per call, the
//! registers, a re-execution after an access exception, the checked
//! handles, the facility; with a host side that records the calls.

use std::sync::{Arc, Mutex};

use ferrite_arch_s370::{
    Cpu, MAX_CONVERSATIONS, MAX_REQUEST, Psw, Reset, RunState, S370_FACILITIES, SocketCalls, Tcpip,
};
use ferrite_mem::{MainStorage, StorageKey};

/// A call the host side got: the function, its arguments and the request.
type Call = (u32, u32, u32, Vec<u8>);

#[derive(Default)]
struct Recorder {
    calls: Mutex<Vec<Call>>,
    answer: Mutex<(u32, Vec<u8>)>,
    resets: Mutex<u32>,
}

/// The recorder as the host side.
struct Host(Arc<Recorder>);

impl SocketCalls for Host {
    fn call(&self, function: u32, aux1: u32, aux2: u32, request: &[u8]) -> (u32, Vec<u8>) {
        self.0
            .calls
            .lock()
            .unwrap()
            .push((function, aux1, aux2, request.to_vec()));
        self.0.answer.lock().unwrap().clone()
    }

    fn reset(&self) {
        *self.0.resets.lock().unwrap() += 1;
    }
}

const NEG1: u32 = u32::MAX;
/// The program new PSW: a disabled wait at X'2000'.
const PROGRAM_NEW: u32 = 0x2000;

fn facility(id: &str) -> u8 {
    S370_FACILITIES.iter().find(|f| f.id == id).unwrap().index
}

/// A CPU in the EC mode, key 0, supervisor state, with `tcpip` installed
/// and X'75' on a recording host side; TCPIP 0,0(0,5) at X'1000'.
fn machine() -> (Cpu, MainStorage, Arc<Recorder>) {
    let mem = MainStorage::new(64 * 1024);
    mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.facilities.insert(facility("tcpip"));
    cpu.state = RunState::Operating;
    let host = Arc::new(Recorder::default());
    cpu.config
        .set_tcpip(Arc::new(Tcpip::new(Box::new(Host(Arc::clone(&host))))));
    (cpu, mem, host)
}

/// Executes TCPIP 0,0(0,`base`) at X'1000' with the PSW key `key`.
fn tcpip(cpu: &mut Cpu, mem: &MainStorage, base: u8, key: u8) {
    mem.write(0x1000, &[0x75, 0x00, base << 4, 0x00]).unwrap();
    cpu.psw = Psw::from_bytes([0x00, 0x08 | key << 4, 0, 0, 0, 0, 0x10, 0x00]);
    cpu.psw.cc = 2;
    cpu.step(mem);
}

fn read(mem: &MainStorage, addr: u32, len: usize) -> Vec<u8> {
    let mut b = vec![0u8; len];
    mem.read(u64::from(addr), &mut b).unwrap();
    b
}

/// The request (GR3 0) of SEND on socket 3: GR1 bytes at GR5.
fn request(cpu: &mut Cpu, length: u32) {
    cpu.gpr[0] = 0;
    cpu.gpr[1] = length;
    cpu.gpr[3] = 0;
    cpu.gpr[5] = 0x3000;
    cpu.gpr[7] = 3 << 16 | 10;
    cpu.gpr[8] = 3;
    cpu.gpr[9] = 0;
}

#[test]
fn a_call_in_two_executions() {
    let (mut cpu, mem, host) = machine();
    mem.write(0x3000, b"HELLO").unwrap();
    request(&mut cpu, 5);
    cpu.gpr[15] = 0xDEAD;
    tcpip(&mut cpu, &mem, 5, 0);
    assert_eq!(cpu.psw.address, 0x1004);
    assert_eq!(cpu.psw.cc, 2, "the condition code is unchanged");
    assert_eq!(cpu.gpr[15], 0);
    assert_eq!((cpu.gpr[0], cpu.gpr[1], cpu.gpr[5]), (1, 0, 0x3005));
    let handle = cpu.gpr[14];
    assert_ne!(handle, 0);
    assert_eq!(cpu.gpr[2], handle << 1);
    assert_eq!(
        *host.calls.lock().unwrap(),
        [(3 << 16 | 10, 3, 0, b"HELLO".to_vec())]
    );
    // The result (GR3 1): GR1, GR2 and GR4 from the call, the bytes at
    // GR6, the conversation closed.
    *host.answer.lock().unwrap() = (6, b"WORLD!".to_vec());
    // (The answer is given at the call: once more with it.)
    request(&mut cpu, 5);
    tcpip(&mut cpu, &mem, 5, 0);
    let handle = cpu.gpr[14];
    cpu.gpr[0] = 0;
    cpu.gpr[3] = 1;
    cpu.gpr[6] = 0x4000;
    tcpip(&mut cpu, &mem, 6, 0);
    assert_eq!(cpu.gpr[15], 0);
    assert_eq!(cpu.gpr[4], 6);
    assert_eq!((cpu.gpr[0], cpu.gpr[1], cpu.gpr[6]), (1, 0, 0x4006));
    assert_eq!(cpu.gpr[2], handle << 1 | 1);
    assert_eq!(cpu.gpr[14], 0);
    assert_eq!(read(&mem, 0x4000, 7), b"WORLD!\0");
    assert_eq!(
        cpu.config.tcpip().unwrap().open(),
        1,
        "the first stays open"
    );
}

/// A request of 600 bytes from X'3700': its second piece, at X'3800',
/// is fetch-protected. The exception keeps the progress in GR1 and GR5;
/// executed again (as after a page fault), the copy goes on there.
#[test]
fn again_after_an_access_exception() {
    let (mut cpu, mem, host) = machine();
    let data: Vec<u8> = (0..600u32).map(|i| (i % 251) as u8).collect();
    mem.write(0x3700, &data).unwrap();
    mem.set_key(0x3000, StorageKey::from_byte(0x10)).unwrap();
    mem.set_key(0x3800, StorageKey::from_byte(0x28)).unwrap();
    request(&mut cpu, 600);
    cpu.gpr[5] = 0x3700;
    tcpip(&mut cpu, &mem, 5, 1);
    assert_eq!(cpu.psw.address, PROGRAM_NEW);
    assert_eq!(mem.read_u16(142).unwrap(), 4, "protection");
    assert_eq!((cpu.gpr[0], cpu.gpr[1], cpu.gpr[5]), (1, 344, 0x3800));
    assert!(host.calls.lock().unwrap().is_empty());
    mem.set_key(0x3800, StorageKey::from_byte(0x10)).unwrap();
    tcpip(&mut cpu, &mem, 5, 1);
    assert_eq!(cpu.gpr[15], 0);
    assert_eq!((cpu.gpr[1], cpu.gpr[5]), (0, 0x3958));
    assert_eq!(host.calls.lock().unwrap()[0].3, data);
    // The result likewise: 600 bytes to X'4700', X'4800' store-protected.
    let answer: Vec<u8> = (0..600u32).map(|i| (i % 13) as u8).collect();
    *host.answer.lock().unwrap() = (600, answer.clone());
    request(&mut cpu, 0);
    tcpip(&mut cpu, &mem, 5, 1);
    // Any GR3 but 0 is the result, as in Hercules.
    cpu.gpr[0] = 0;
    cpu.gpr[3] = 2;
    cpu.gpr[6] = 0x4700;
    mem.set_key(0x4000, StorageKey::from_byte(0x10)).unwrap();
    mem.set_key(0x4800, StorageKey::from_byte(0x20)).unwrap();
    tcpip(&mut cpu, &mem, 6, 1);
    assert_eq!(cpu.psw.address, PROGRAM_NEW);
    assert_eq!((cpu.gpr[1], cpu.gpr[6]), (344, 0x4800));
    mem.set_key(0x4800, StorageKey::from_byte(0x10)).unwrap();
    tcpip(&mut cpu, &mem, 6, 1);
    assert_eq!(cpu.gpr[15], 0);
    assert_eq!(read(&mem, 0x4700, 600), answer);
    assert_eq!(cpu.gpr[14], 0);
}

#[test]
fn handles_are_checked() {
    let (mut cpu, mem, _) = machine();
    // A result for a conversation that is not open.
    cpu.gpr[0] = 0;
    cpu.gpr[1] = 7;
    cpu.gpr[3] = 1;
    cpu.gpr[14] = 12345;
    cpu.gpr[6] = 0x4000;
    tcpip(&mut cpu, &mem, 6, 0);
    assert_eq!(cpu.gpr[15], NEG1);
    assert_eq!((cpu.gpr[0], cpu.gpr[1], cpu.gpr[6]), (0, 7, 0x4000));
    // A slot that is not the conversation's (a re-execution with GR0 1).
    request(&mut cpu, 4);
    tcpip(&mut cpu, &mem, 5, 0);
    cpu.gpr[0] = 1;
    cpu.gpr[1] = 4;
    cpu.gpr[2] = 0x1234_5678;
    tcpip(&mut cpu, &mem, 5, 0);
    assert_eq!(cpu.gpr[15], NEG1);
    // More left than the buffer has.
    request(&mut cpu, 4);
    tcpip(&mut cpu, &mem, 5, 0);
    cpu.gpr[0] = 1;
    cpu.gpr[1] = 5;
    tcpip(&mut cpu, &mem, 5, 0);
    assert_eq!(cpu.gpr[15], NEG1);
    // A request too long.
    request(&mut cpu, MAX_REQUEST + 1);
    let open = cpu.config.tcpip().unwrap().open();
    tcpip(&mut cpu, &mem, 5, 0);
    assert_eq!(cpu.gpr[15], NEG1);
    assert_eq!(cpu.gpr[0], 0);
    assert_eq!(cpu.config.tcpip().unwrap().open(), open);
}

#[test]
fn the_oldest_conversation_gives_way() {
    let (mut cpu, mem, _) = machine();
    request(&mut cpu, 0);
    tcpip(&mut cpu, &mem, 5, 0);
    let first = cpu.gpr[14];
    for _ in 0..MAX_CONVERSATIONS {
        request(&mut cpu, 0);
        tcpip(&mut cpu, &mem, 5, 0);
        assert_eq!(cpu.gpr[15], 0);
    }
    let tcpip_state = cpu.config.tcpip().unwrap();
    assert_eq!(tcpip_state.open(), MAX_CONVERSATIONS);
    cpu.gpr[0] = 0;
    cpu.gpr[3] = 1;
    cpu.gpr[14] = first;
    tcpip(&mut cpu, &mem, 6, 0);
    assert_eq!(cpu.gpr[15], NEG1);
}

#[test]
fn facility_state_and_reset() {
    // Problem state: as in the supervisor state.
    let (mut cpu, mem, host) = machine();
    request(&mut cpu, 0);
    mem.write(0x1000, &[0x75, 0x00, 0x50, 0x00]).unwrap();
    cpu.psw = Psw::from_bytes([0x00, 0x09, 0, 0, 0, 0, 0x10, 0x00]);
    cpu.step(&mem);
    assert_eq!(cpu.psw.address, 0x1004);
    assert_eq!(cpu.gpr[15], 0);
    // A system reset of X'75': the conversations and the host's sockets.
    cpu.config.reset_tcpip();
    assert_eq!(cpu.config.tcpip().unwrap().open(), 0);
    assert_eq!(*host.resets.lock().unwrap(), 1);
    // A load is a system reset too, also if it fails (no device here).
    request(&mut cpu, 0);
    tcpip(&mut cpu, &mem, 5, 0);
    assert!(cpu.ipl(&mem, 0x00C).is_err());
    assert_eq!(cpu.config.tcpip().unwrap().open(), 0);
    assert_eq!(*host.resets.lock().unwrap(), 2);
    // Without the facility: an operation exception.
    let (mut cpu, mem, _) = machine();
    cpu.facilities.remove(facility("tcpip"));
    request(&mut cpu, 0);
    tcpip(&mut cpu, &mem, 5, 0);
    assert_eq!(cpu.psw.address, PROGRAM_NEW);
    assert_eq!(mem.read_u16(142).unwrap(), 1);
    // With it but without a host side: GR15 -1.
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.facilities.insert(facility("tcpip"));
    cpu.state = RunState::Operating;
    request(&mut cpu, 0);
    tcpip(&mut cpu, &mem, 5, 0);
    assert_eq!(cpu.psw.address, 0x1004);
    assert_eq!(cpu.gpr[15], NEG1);
}
