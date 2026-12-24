//! The message-security assist's base and its DEA facility, as ESA/390
//! defines them (SA22-7201-08), on an S/370's registers of 32 bits and
//! addresses of 24: KM, KMC, KMAC, KIMD and KLMD with the query, DEA,
//! TDEA-128, TDEA-192 and SHA-1.
//!
//! The ciphers and the digest are tested in `ferrite_arch::msa`; here
//! are the decoding, the function codes of the facilities, the
//! registers, how much one execution processes, the exceptions and PER.
//! The values that the functions give are those that the oracle gave.

use ferrite_arch_s370::{Cpu, ProgramException as P, Psw, Reset, RunState, S370_FACILITIES, Step};
use ferrite_mem::{MainStorage, StorageKey};

const MSA: &str = "message-security-assist";
const DEA: &str = "msa-dea";
const EXTENSION_1: &str = "msa-extension-1";
const EXTENSION_2: &str = "msa-extension-2";
const EXTENSION_3: &str = "msa-extension-3";
const EXTENSION_4: &str = "msa-extension-4";

const KMAC: u8 = 0x1E;
const KMF: u8 = 0x2A;
const KMO: u8 = 0x2B;
const PCC: u8 = 0x2C;
const KMCTR: u8 = 0x2D;
const KM: u8 = 0x2E;
const KMC: u8 = 0x2F;
const KIMD: u8 = 0x3E;
const KLMD: u8 = 0x3F;

const ALL: [u8; 5] = [KMAC, KM, KMC, KIMD, KLMD];

const NOW: &[u8; 24] = b"Now is the time for all ";
/// SP 800-67's example, as the standard spells it.
const QUICK: &[u8; 24] = b"The qufck brown fox jump";
const K1: u64 = 0x0123_4567_89AB_CDEF;
const K2: u64 = 0x2345_6789_ABCD_EF01;
const K3: u64 = 0x4567_89AB_CDEF_0123;
const SHA1_IV: [u32; 5] = [
    0x6745_2301,
    0xEFCD_AB89,
    0x98BA_DCFE,
    0x1032_5476,
    0xC3D2_E1F0,
];

fn facility(id: &str) -> u8 {
    S370_FACILITIES.iter().find(|f| f.id == id).unwrap().index
}

/// A CPU in the EC mode and the supervisor state at X'1000', with the
/// assist and its DEA facility and the condition code 3; a program
/// interruption leads to a disabled wait at X'2000'. Main storage has
/// 256K bytes; the parameter block is at X'800', the first operand at
/// X'3000', the second at X'4000'.
fn machine() -> (Cpu, MainStorage) {
    let mem = MainStorage::new(256 * 1024);
    mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.facilities.insert(facility(MSA));
    cpu.facilities.insert(facility(DEA));
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0x00, 0x08, 0x30, 0, 0, 0, 0x10, 0x00]);
    cpu.gpr[1] = 0x800;
    cpu.gpr[2] = 0x3000;
    cpu.gpr[4] = 0x4000;
    (cpu, mem)
}

/// One step of `text` at X'1000' after `setup`.
fn exec(text: &[u8], setup: impl FnOnce(&mut Cpu, &MainStorage)) -> (Cpu, MainStorage, Step) {
    let (mut cpu, mem) = machine();
    mem.write(0x1000, text).unwrap();
    setup(&mut cpu, &mem);
    match cpu.step(&mem) {
        Step::Unimplemented(w) => panic!("{w}"),
        step => (cpu, mem, step),
    }
}

/// An instruction of X'B9': the operation code's second byte, R1, R2.
fn rre(op: u8, r1: u8, r2: u8) -> [u8; 4] {
    [0xB9, op, 0, r1 << 4 | r2]
}

fn bytes(mem: &MainStorage, address: u64, n: usize) -> Vec<u8> {
    let mut b = vec![0u8; n];
    mem.read(address, &mut b).unwrap();
    b
}

fn hex(s: &str) -> Vec<u8> {
    let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn keys(k: &[u64]) -> Vec<u8> {
    k.iter().flat_map(|k| k.to_be_bytes()).collect()
}

fn sha1_parameters(mbl: Option<u64>) -> Vec<u8> {
    let mut p: Vec<u8> = SHA1_IV.iter().flat_map(|w| w.to_be_bytes()).collect();
    if let Some(bits) = mbl {
        p.extend(bits.to_be_bytes());
    }
    p
}

/// A case of a cipher: the instruction, the function code, the
/// parameter block, the second operand and the first operand after it.
type Cipher<'a> = (u8, u32, Vec<u8>, &'a [u8], &'a str);

/// The old PSW's condition code of a program interruption.
fn old_cc(mem: &MainStorage) -> u8 {
    mem.read_u8(42).unwrap() >> 4 & 3
}

/// One execution of `op 2,4` with the function code `code`, the
/// parameter block `parameters` and the second operand `data`.
fn run(op: u8, code: u32, parameters: &[u8], data: &[u8]) -> (Cpu, MainStorage, Step) {
    exec(&rre(op, 2, 4), |cpu, mem| {
        cpu.gpr[0] = code;
        mem.write(0x800, parameters).unwrap();
        mem.write(0x4000, data).unwrap();
        cpu.gpr[5] = data.len() as u32;
    })
}

#[test]
fn the_queries() {
    // The status word at general register 1's address, condition code
    // 0, the registers as they were; the length and the modifier of KM
    // and KMC do not count.
    for (op, word) in [
        (KMAC, "F0000000 00000000 00000000 00000000"),
        (KM, "F0000000 00000000 00000000 00000000"),
        (KMC, "F0000000 00000000 00000000 00000000"),
        (KIMD, "C0000000 00000000 00000000 00000000"),
        (KLMD, "C0000000 00000000 00000000 00000000"),
    ] {
        let code = if matches!(op, KM | KMC) {
            0xFFFF_FF80
        } else {
            0xFFFF_FF00
        };
        let (cpu, mem, step) = exec(&rre(op, 2, 4), |cpu, _| {
            cpu.gpr[0] = code;
            cpu.gpr[1] = 0xFF00_0801;
            cpu.gpr[5] = 7;
        });
        assert_eq!(step, Step::Executed, "{op:02X}");
        assert_eq!(bytes(&mem, 0x801, 16), hex(word), "{op:02X}");
        assert_eq!(cpu.psw.cc, 0);
        assert_eq!(
            (cpu.gpr[0], cpu.gpr[1], cpu.gpr[2], cpu.gpr[4], cpu.gpr[5]),
            (code, 0xFF00_0801, 0x3000, 0x4000, 7)
        );
    }
    // Without the DEA facility the ciphers have the query alone, and
    // the problem state may ask.
    let (_, mem, step) = exec(&rre(KM, 2, 4), |cpu, _| {
        cpu.facilities.remove(facility(DEA));
        cpu.psw = Psw::from_bytes([0x00, 0x09, 0x30, 0, 0, 0, 0x10, 0x00]);
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(bytes(&mem, 0x800, 2), [0x80, 0]);
    // The status word is a store: where it cannot be stored, the
    // query's exception.
    let (_, _, step) = exec(&rre(KIMD, 2, 4), |cpu, _| cpu.gpr[1] = 0x3FFF8);
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
    let (_, mem, step) = exec(&rre(KMAC, 2, 4), |cpu, mem| {
        mem.set_key(0x800, StorageKey::from_byte(0x90)).unwrap();
        cpu.psw = Psw::from_bytes([0x00, 0x88, 0x30, 0, 0, 0, 0x10, 0x00]);
        mem.set_key(0x1000, StorageKey::from_byte(0x80)).unwrap();
    });
    assert_eq!(step, Step::ProgramInterruption(P::Protection));
    assert_eq!(bytes(&mem, 0x800, 1), [0]);
}

#[test]
fn the_special_conditions_are_specification_exceptions() {
    let spec = Step::ProgramInterruption(P::Specification);
    for op in ALL {
        // R2 odd or zero, for the query too.
        for r2 in [0, 5] {
            let (_, _, step) = exec(&rre(op, 2, r2), |_, _| {});
            assert_eq!(step, spec, "{op:02X} R2 {r2}");
        }
        // An unassigned code; and for the digests the ciphers' codes.
        for code in [4, 5, 17, 64, 65, 127] {
            let (_, _, step) = exec(&rre(op, 2, 4), |cpu, _| cpu.gpr[0] = code);
            assert_eq!(step, spec, "{op:02X} code {code}");
        }
        // Bit 24 of general register 0 in KMAC, KIMD and KLMD, the query
        // too; with a length of zero, before the condition code 0.
        if !matches!(op, KM | KMC) {
            for code in [0x80, 0x81] {
                let (_, _, step) = exec(&rre(op, 2, 4), |cpu, _| cpu.gpr[0] = code);
                assert_eq!(step, spec, "{op:02X} {code:X}");
            }
            // R1 does not count.
            let (_, _, step) = exec(&rre(op, 1, 4), |_, _| {});
            assert_eq!(step, Step::Executed);
        } else {
            for r1 in [0, 1, 3] {
                for code in [0, 1] {
                    let (_, _, step) = exec(&rre(op, r1, 4), |cpu, _| cpu.gpr[0] = code);
                    assert_eq!(step, spec, "{op:02X} R1 {r1}");
                }
            }
        }
    }
    // The code 2 and 3 of KIMD and KLMD are no function of the base.
    for op in [KIMD, KLMD] {
        for code in [2, 3] {
            let (_, _, step) = exec(&rre(op, 2, 4), |cpu, _| cpu.gpr[0] = code);
            assert_eq!(step, spec);
        }
    }
    // The DEA facility's codes without it.
    for op in [KM, KMC, KMAC] {
        for code in [1, 2, 3] {
            let (_, _, step) = exec(&rre(op, 2, 4), |cpu, _| {
                cpu.gpr[0] = code;
                cpu.facilities.remove(facility(DEA));
            });
            assert_eq!(step, spec);
        }
    }
    // A length that is no multiple of the block, but for the query and
    // KLMD.
    for (op, length) in [
        (KM, 7),
        (KMC, 9),
        (KMAC, 4),
        (KIMD, 63),
        (KIMD, 8),
        (KIMD, 32),
    ] {
        let (cpu, _, step) = exec(&rre(op, 2, 4), |cpu, _| {
            cpu.gpr[0] = 1;
            cpu.gpr[5] = length;
        });
        assert_eq!(step, spec);
        assert_eq!(cpu.gpr[5], length);
    }
}

#[test]
fn without_the_assist_an_operation_exception() {
    for op in ALL {
        let (_, _, step) = exec(&rre(op, 2, 4), |cpu, _| {
            cpu.facilities.remove(facility(DEA));
            cpu.facilities.remove(facility(MSA));
        });
        assert_eq!(step, Step::ProgramInterruption(P::Operation), "{op:02X}");
    }
}

#[test]
fn length_zero_accesses_nothing_but_klmd_pads() {
    for op in [KM, KMC, KMAC, KIMD] {
        let (cpu, _, step) = exec(&rre(op, 2, 4), |cpu, _| {
            cpu.gpr[0] = 1;
            cpu.gpr[1] = 0x3FFFF0;
            cpu.gpr[2] = 0x3FFFF0;
            cpu.gpr[4] = 0x3FFFF0;
        });
        assert_eq!(step, Step::Executed, "{op:02X}");
        assert_eq!(
            (cpu.psw.cc, cpu.gpr[2], cpu.gpr[4], cpu.gpr[5]),
            (0, 0x3FFFF0, 0x3FFFF0, 0)
        );
    }
    let (_, _, step) = exec(&rre(KLMD, 2, 4), |cpu, _| {
        cpu.gpr[0] = 1;
        cpu.gpr[1] = 0x3FFFF0;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
    let (cpu, mem, step) = run(KLMD, 1, &sha1_parameters(Some(0)), &[]);
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.psw.cc, cpu.gpr[4], cpu.gpr[5]), (0, 0x4000, 0));
    assert_eq!(
        bytes(&mem, 0x800, 28),
        hex("DA39A3EE5E6B4B0D3255BFEF95601890AFD80709 0000000000000000")
    );
}

#[test]
fn the_ciphers_known_answers() {
    // FIPS 81's DEA vector, with the key's parity bits other ones too.
    for key in [K1, 0x0022_4466_88AA_CCEE] {
        let (cpu, mem, step) = run(KM, 1, &key.to_be_bytes(), NOW);
        assert_eq!(step, Step::Executed);
        assert_eq!(
            (cpu.psw.cc, cpu.gpr[2], cpu.gpr[4], cpu.gpr[5]),
            (0, 0x3018, 0x4018, 0)
        );
        assert_eq!(
            bytes(&mem, 0x3000, 24),
            hex("3FA40E8A984D4815 6A271787AB8883F9 893D51EC4B563B53")
        );
    }
    let cases: [Cipher; 9] = [
        (
            KM,
            0x81,
            keys(&[K1]),
            &hex("3FA40E8A984D4815 6A271787AB8883F9 893D51EC4B563B53"),
            "4E6F77206973207468652074696D6520666F7220616C6C20",
        ),
        (
            KM,
            2,
            keys(&[K1, K2]),
            NOW,
            "B7835779EE26ACB7 5D2731A8D9B40162 3DD3FC69A08CC6D9",
        ),
        (
            KM,
            3,
            keys(&[K1, K2, K3]),
            QUICK,
            "A826FD8CE53B855F CCE21C8112256FE6 68D5C05DD9B6B900",
        ),
        (
            KM,
            0x83,
            keys(&[K1, K2, K3]),
            &hex("A826FD8CE53B855F CCE21C8112256FE6 68D5C05DD9B6B900"),
            "54686520717566636B2062726F776E20666F78206A756D70",
        ),
        (
            KMC,
            1,
            keys(&[0x1234_5678_90AB_CDEF, K1]),
            NOW,
            "E5C7CDDE872BF27C 43E934008C389C0F 683788499A7C05F6",
        ),
        (
            KMC,
            0x81,
            keys(&[0x1234_5678_90AB_CDEF, K1]),
            &hex("E5C7CDDE872BF27C 43E934008C389C0F 683788499A7C05F6"),
            "4E6F77206973207468652074696D6520666F7220616C6C20",
        ),
        (
            KMC,
            2,
            keys(&[0x1234_5678_90AB_CDEF, K1, K2]),
            NOW,
            "134B98F8EEB3F607 9F1A82E0640D5F2F 8E090661C42864A1",
        ),
        (
            KMC,
            3,
            keys(&[0x1234_5678_90AB_CDEF, K1, K2, K3]),
            QUICK,
            "38413D4BA2325CF1 141F707471AC2CED 57DB530F0123B5AC",
        ),
        (KM, 1, vec![0xEE; 8], &[0x11; 8], "6237A8127A770DA1"),
    ];
    for (op, code, parameters, data, out) in cases {
        let (cpu, mem, step) = run(op, code, &parameters, data);
        assert_eq!(step, Step::Executed);
        assert_eq!(cpu.psw.cc, 0);
        let out = hex(out);
        assert_eq!(bytes(&mem, 0x3000, out.len()), out, "{op:02X} {code:X}");
        // KMC's chaining value is the last ciphertext block.
        if op == KMC {
            let last = if code & 0x80 != 0 {
                data[16..].to_vec()
            } else {
                out[16..].to_vec()
            };
            assert_eq!(bytes(&mem, 0x800, 8), last);
        }
    }
    // KMAC: the chaining value from zero, the second operand's blocks
    // enciphered into it; nothing else is stored.
    for (code, k, data, mac) in [
        (1, keys(&[0, K1]), NOW, "70A30640CC76DD8B"),
        (2, keys(&[0, K1, K2]), NOW, "8B767E58910A00E0"),
        (3, keys(&[0, K1, K2, K3]), QUICK, "70D563820AFE8B35"),
    ] {
        let (cpu, mem, step) = run(KMAC, code, &k, data);
        assert_eq!(step, Step::Executed);
        assert_eq!(
            (cpu.psw.cc, cpu.gpr[2], cpu.gpr[4], cpu.gpr[5]),
            (0, 0x3000, 0x4018, 0)
        );
        assert_eq!(bytes(&mem, 0x800, 8), hex(mac));
        assert_eq!(bytes(&mem, 0x3000, 8), [0; 8]);
    }
}

#[test]
fn the_digests_known_answers() {
    for (op, parameters, data, digest) in [
        (
            KLMD,
            sha1_parameters(Some(24)),
            b"abc".to_vec(),
            "A9993E364706816ABA3E25717850C26C9CD0D89D",
        ),
        (
            KLMD,
            sha1_parameters(Some(448)),
            b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq".to_vec(),
            "84983E441C3BD26EBAAE4AA1F95129E5E54670F1",
        ),
        // The message bit length is the program's.
        (
            KLMD,
            sha1_parameters(Some(0x1234)),
            b"abc".to_vec(),
            "132C20D691071418F624EF5C7EB3A668B5CD5F62",
        ),
        (
            KIMD,
            sha1_parameters(None),
            vec![b'a'; 64],
            "DA4968EB2E377C1F884E8F5283524BEBE74EBDBD",
        ),
        // A chaining value of X'EE' and the length of the padding's cases.
        (
            KIMD,
            vec![0xEE; 20],
            vec![0x11; 64],
            "A0AAA9FEAD8CC460228E797DF0CC17CC544289EA",
        ),
        (
            KIMD,
            vec![0xEE; 20],
            vec![0x11; 128],
            "91D5B0650AE3A6727137D29C43EFB7A48C97F5AB",
        ),
        (
            KLMD,
            vec![0xEE; 28],
            vec![0x11; 1],
            "CFC3FC2231A2DA91737ED197D7E70FE03AE58ED6",
        ),
        (
            KLMD,
            vec![0xEE; 28],
            vec![0x11; 55],
            "E0824E7B2594C76008B17CA80094FD0F6F9179D2",
        ),
        (
            KLMD,
            vec![0xEE; 28],
            vec![0x11; 56],
            "4B23A4BD898C5EA41C83D47AF6F818D3D16063A8",
        ),
        (
            KLMD,
            vec![0xEE; 28],
            vec![0x11; 63],
            "0009D9B131A8D8F8B2528DFD8194A3B43423242F",
        ),
    ] {
        let (cpu, mem, step) = run(op, 1, &parameters, &data);
        assert_eq!(step, Step::Executed);
        assert_eq!(
            (cpu.psw.cc, cpu.gpr[4], cpu.gpr[5]),
            (0, 0x4000 + data.len() as u32, 0)
        );
        assert_eq!(
            bytes(&mem, 0x800, 20),
            hex(digest),
            "{op:02X} {}",
            data.len()
        );
        // KLMD leaves the message bit length.
        if op == KLMD {
            assert_eq!(bytes(&mem, 0x814, 8), parameters[20..]);
        }
    }
}

#[test]
fn one_execution_processes_16k_bytes() {
    let key = K1.to_be_bytes();
    for op in [KM, KMC, KMAC, KIMD, KLMD] {
        let (cpu, _, step) = exec(&rre(op, 2, 4), |cpu, mem| {
            cpu.gpr[0] = 1;
            mem.write(0x800, &[0; 8]).unwrap();
            mem.write(0x808, &key).unwrap();
            (cpu.gpr[2], cpu.gpr[4], cpu.gpr[5]) = (0x20004, 0x10400, 0x10000);
        });
        assert_eq!(step, Step::Executed);
        assert_eq!(cpu.psw.cc, 3);
        assert_eq!((cpu.gpr[4], cpu.gpr[5]), (0x14400, 0xC000), "{op:02X}");
        let first = if matches!(op, KM | KMC) {
            0x24004
        } else {
            0x20004
        };
        assert_eq!(cpu.gpr[2], first);
    }
    // KLMD: the whole blocks with condition code 3, the padding of the
    // rest in an execution of its own.
    for (length, amounts) in [
        (0x1005u32, [0x1000, 5]),
        (119, [64, 55]),
        (0x4040, [0x4000, 0x40]),
    ] {
        let (mut cpu, mem, step) = exec(&rre(KLMD, 2, 4), |cpu, mem| {
            cpu.gpr[0] = 1;
            mem.write(0x800, &sha1_parameters(Some(u64::from(length) * 8)))
                .unwrap();
            cpu.gpr[5] = length;
        });
        assert_eq!(step, Step::Executed);
        assert_eq!((cpu.psw.cc, cpu.gpr[5]), (3, length - amounts[0]));
        cpu.psw.address = 0x1000;
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!((cpu.psw.cc, cpu.gpr[5]), (0, 0));
        assert_eq!(cpu.gpr[4], 0x4000 + length);
        let _ = amounts[1];
    }
    // From another condition code, the padding of fewer than 64 bytes
    // left comes with the whole blocks; more left is condition code 3,
    // and the executions after it pad alone (as on the oracle).
    for (length, ends) in [
        (119u32, vec![(0u8, 0u32)]),
        (0x1005, vec![(0, 0)]),
        (0x4045, vec![(3, 0x45), (3, 5), (0, 0)]),
    ] {
        let (mut cpu, mem, step) = exec(&rre(KLMD, 2, 4), |cpu, mem| {
            cpu.gpr[0] = 1;
            cpu.psw.cc = 1;
            mem.write(0x800, &sha1_parameters(Some(u64::from(length) * 8)))
                .unwrap();
            cpu.gpr[5] = length;
        });
        assert_eq!(step, Step::Executed);
        assert_eq!((cpu.psw.cc, cpu.gpr[5]), ends[0], "{length:X}");
        for &end in &ends[1..] {
            cpu.psw.address = 0x1000;
            assert_eq!(cpu.step(&mem), Step::Executed);
            assert_eq!((cpu.psw.cc, cpu.gpr[5]), end, "{length:X}");
        }
    }
    // When the whole blocks end the operand, the padding comes with
    // them: condition code 0 (the oracle sets 3 with a length of zero
    // and pads in the next execution, H93).
    for length in [64u32, 128, 0x4000] {
        let (cpu, mem, step) = exec(&rre(KLMD, 2, 4), |cpu, mem| {
            cpu.gpr[0] = 1;
            mem.write(0x800, &[0xEE; 28]).unwrap();
            mem.write(0x4000, &vec![0x11; length as usize]).unwrap();
            cpu.gpr[5] = length;
        });
        assert_eq!(step, Step::Executed);
        assert_eq!(
            (cpu.psw.cc, cpu.gpr[4], cpu.gpr[5]),
            (0, 0x4000 + length, 0)
        );
        if length == 64 {
            // KIMD's digest of the block, then the empty block's padding.
            let (_, kimd, _) = run(KIMD, 1, &[0xEE; 20], &[0x11; 64]);
            assert_ne!(bytes(&mem, 0x800, 20), bytes(&kimd, 0x800, 20));
            let (_, pad, _) = exec(&rre(KLMD, 2, 4), |cpu, m| {
                cpu.gpr[0] = 1;
                let mut p = bytes(&kimd, 0x800, 20);
                p.extend([0xEE; 8]);
                m.write(0x800, &p).unwrap();
            });
            assert_eq!(bytes(&mem, 0x800, 20), bytes(&pad, 0x800, 20));
        }
    }
}

#[test]
fn the_address_registers_have_zeros_in_bits_0_to_7() {
    // As the manual has it (the oracle leaves the bits, H94). R1 = R2
    // advances once; a length with bit 0 on is a large one.
    let (cpu, mem, step) = exec(&rre(KM, 2, 4), |cpu, mem| {
        cpu.gpr[0] = 1;
        mem.write(0x800, &K1.to_be_bytes()).unwrap();
        (cpu.gpr[2], cpu.gpr[4], cpu.gpr[5]) = (0xAB00_3000, 0xCD00_4000, 0x8000_0010);
    });
    assert_eq!(step, Step::Executed);
    assert_eq!(
        (cpu.psw.cc, cpu.gpr[2], cpu.gpr[4], cpu.gpr[5]),
        (3, 0x7000, 0x8000, 0x7FFF_C010)
    );
    assert_eq!(bytes(&mem, 0x3000, 8), hex("D5D44FF720683D0D"));
    let (cpu, mem, step) = exec(&rre(KM, 4, 4), |cpu, mem| {
        cpu.gpr[0] = 1;
        mem.write(0x800, &K1.to_be_bytes()).unwrap();
        mem.write(0x4000, &NOW[..16]).unwrap();
        cpu.gpr[5] = 16;
    });
    assert_eq!(step, Step::Executed);
    assert_eq!((cpu.gpr[4], cpu.gpr[5]), (0x4010, 0));
    assert_eq!(bytes(&mem, 0x4000, 8), hex("3FA40E8A984D4815"));
    for op in [KMAC, KIMD, KLMD] {
        let (cpu, _, step) = exec(&rre(op, 2, 4), |cpu, _| {
            cpu.gpr[0] = 1;
            (cpu.gpr[2], cpu.gpr[4], cpu.gpr[5]) = (0x9900_3000, 0x7F00_FFC0, 0x40);
        });
        assert_eq!(step, Step::Executed);
        assert_eq!(
            (cpu.gpr[2], cpu.gpr[4], cpu.gpr[5]),
            (0x9900_3000, 0x0001_0000, 0)
        );
    }
}

/// The PSW key 8 and storage keys 8 for the first 256K bytes, but
/// `key` from `from` on for `blocks` blocks of 2K.
fn protected(cpu: &mut Cpu, mem: &MainStorage, from: u64, blocks: u64, key: u8) {
    for b in 0..128 {
        mem.set_key(b * 2048, StorageKey::from_byte(0x80)).unwrap();
    }
    for b in 0..blocks {
        mem.set_key(from + b * 2048, StorageKey::from_byte(key))
            .unwrap();
    }
    cpu.psw = Psw::from_bytes([0x00, 0x88, cpu.psw.cc << 4, 0, 0, 0, 0x10, 0x00]);
}

#[test]
fn an_exception_that_terminates_comes_after_the_blocks_before_it() {
    // Protection of the first operand from X'20800' on, which the
    // operand reaches from X'20004' in its block at X'207FC': the blocks
    // before it are stored, the registers and the chaining value after
    // them, the condition code as it was (as on the oracle).
    for (op, cc) in [(KM, 0), (KMC, 1)] {
        let (cpu, mem, step) = exec(&rre(op, 2, 4), |cpu, mem| {
            cpu.gpr[0] = 1;
            cpu.psw.cc = cc;
            mem.write(0x800, &keys(&[0, K1])).unwrap();
            if op == KM {
                mem.write(0x800, &K1.to_be_bytes()).unwrap();
            }
            (cpu.gpr[2], cpu.gpr[4], cpu.gpr[5]) = (0x20004, 0x10000, 0x1000);
            protected(cpu, mem, 0x20800, 1, 0x90);
        });
        assert_eq!(step, Step::ProgramInterruption(P::Protection));
        assert_eq!(old_cc(&mem), cc);
        assert_eq!(mem.read_u32(44).unwrap() & 0xFF_FFFF, 0x1004);
        assert_eq!(
            (cpu.gpr[2], cpu.gpr[4], cpu.gpr[5]),
            (0x207FC, 0x107F8, 0x808)
        );
        assert_eq!(bytes(&mem, 0x207F4, 16)[8..], [0; 8]);
        let last = bytes(&mem, 0x207F4, 8);
        assert_ne!(last, [0; 8]);
        if op == KMC {
            assert_eq!(bytes(&mem, 0x800, 8), last);
        }
    }
    // The second operand's fetch, KIMD's too, and the addressing
    // exception of a location beyond storage.
    let (cpu, mem, step) = exec(&rre(KIMD, 2, 4), |cpu, mem| {
        cpu.gpr[0] = 1;
        mem.write(0x800, &sha1_parameters(None)).unwrap();
        (cpu.gpr[4], cpu.gpr[5]) = (0x10020, 0x1000);
        protected(cpu, mem, 0x10800, 1, 0x98);
    });
    assert_eq!(step, Step::ProgramInterruption(P::Protection));
    assert_eq!((cpu.gpr[4], cpu.gpr[5]), (0x107E0, 0x840));
    assert_ne!(bytes(&mem, 0x800, 20), sha1_parameters(None));
    let (cpu, _, step) = exec(&rre(KMAC, 2, 4), |cpu, mem| {
        cpu.gpr[0] = 1;
        mem.write(0x808, &K1.to_be_bytes()).unwrap();
        (cpu.gpr[4], cpu.gpr[5]) = (0x3FF00, 0x200);
    });
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
    assert_eq!((cpu.gpr[4], cpu.gpr[5]), (0x40000, 0x100));
    // At the first block nothing changes.
    let (cpu, mem, step) = exec(&rre(KMC, 2, 4), |cpu, mem| {
        cpu.gpr[0] = 1;
        mem.write(0x800, &[0xEE; 16]).unwrap();
        (cpu.gpr[2], cpu.gpr[4], cpu.gpr[5]) = (0x20000, 0x10000, 0x1000);
        protected(cpu, mem, 0x20000, 1, 0x90);
    });
    assert_eq!(step, Step::ProgramInterruption(P::Protection));
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[4], cpu.gpr[5]),
        (0x20000, 0x10000, 0x1000)
    );
    assert_eq!(bytes(&mem, 0x800, 8), [0xEE; 8]);
}

#[test]
fn the_parameter_block_comes_first_then_the_second_operand() {
    // An addressing exception for one access and a protection exception
    // for the other tell which comes first, as on the oracle.
    let beyond = 0x40000;
    for (op, setup, expect) in [
        (KM, (Some(beyond), None, Some(0x90u8)), P::Addressing),
        (KMC, (Some(beyond), Some(0x98u8), None), P::Addressing),
        (KM, (None, None, None), P::Protection),
        (KMC, (None, Some(0x98), None), P::Protection),
    ] {
        let (_, _, step) = exec(&rre(op, 2, 4), |cpu, mem| {
            cpu.gpr[0] = 1;
            (cpu.gpr[2], cpu.gpr[4], cpu.gpr[5]) = (0x20000, 0x10000, 0x100);
            protected(cpu, mem, 0, 0, 0x80);
            if let Some(a) = setup.0 {
                cpu.gpr[1] = a;
            } else {
                mem.set_key(0x800, StorageKey::from_byte(0x98)).unwrap();
                cpu.gpr[4] = beyond;
            }
            if let Some(k) = setup.1 {
                mem.set_key(0x10000, StorageKey::from_byte(k)).unwrap();
            }
            if let Some(k) = setup.2 {
                mem.set_key(0x20000, StorageKey::from_byte(k)).unwrap();
            }
        });
        assert_eq!(
            step,
            Step::ProgramInterruption(expect),
            "{op:02X} {setup:?}"
        );
    }
    // The second operand before the first, in each block.
    for (op1, op2, expect) in [
        (beyond, Some(0x98u8), P::Protection),
        (0x20000, None, P::Addressing),
    ] {
        let (_, _, step) = exec(&rre(KM, 2, 4), |cpu, mem| {
            cpu.gpr[0] = 1;
            (cpu.gpr[2], cpu.gpr[4], cpu.gpr[5]) = (op1, 0x10000, 0x100);
            protected(cpu, mem, 0, 0, 0x80);
            match op2 {
                Some(k) => mem.set_key(0x10000, StorageKey::from_byte(k)).unwrap(),
                None => {
                    cpu.gpr[4] = beyond;
                    mem.set_key(0x20000, StorageKey::from_byte(0x90)).unwrap();
                }
            }
        });
        assert_eq!(step, Step::ProgramInterruption(expect));
    }
    // The chaining value's store is checked before anything is fetched:
    // KMC, KMAC and KIMD whose parameter block is store-protected.
    for op in [KMC, KMAC, KIMD, KLMD] {
        let (cpu, _, step) = exec(&rre(op, 2, 4), |cpu, mem| {
            cpu.gpr[0] = 1;
            cpu.gpr[5] = 64;
            protected(cpu, mem, 0x800, 1, 0x90);
        });
        assert_eq!(step, Step::ProgramInterruption(P::Protection), "{op:02X}");
        assert_eq!(cpu.gpr[5], 64);
    }
    // A parameter block across the end of storage.
    let (_, _, step) = exec(&rre(KMC, 2, 4), |cpu, _| {
        cpu.gpr[0] = 3;
        cpu.gpr[1] = 0x3FFE8;
        cpu.gpr[5] = 8;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
}

/// Dynamic address translation with pages of 2K bytes in one segment
/// of 64K bytes, each page at its own address, but page 11 (X'5800')
/// invalid; the CPU in the EC mode with DAT on.
fn translation(cpu: &mut Cpu, mem: &MainStorage) {
    let mut segments = Vec::new();
    segments.extend((0xF000_0000u32 | 0xE100).to_be_bytes());
    for _ in 1..16 {
        segments.extend(1u32.to_be_bytes());
    }
    mem.write(0xE000, &segments).unwrap();
    let mut pages = Vec::new();
    for page in 0..32u16 {
        let entry = if page == 11 { 0x0004 } else { page << 3 };
        pages.extend(entry.to_be_bytes());
    }
    mem.write(0xE100, &pages).unwrap();
    cpu.cr[0] = 0x0040_0000;
    cpu.cr[1] = 0xE000;
    cpu.psw = Psw::from_bytes([0x04, 0x08, 0x20, 0, 0, 0, 0x10, 0x00]);
}

#[test]
fn an_exception_that_nullifies_ends_the_execution_before_its_block() {
    // The first operand runs into a page that is invalid. None of the
    // five is interruptible, and a page-translation exception nullifies:
    // the execution ends before the block with condition code 3, and the
    // next execution has the exception with nothing changed (H58).
    for op in [KM, KMC, KMAC, KIMD, KLMD] {
        let (mut cpu, mem, step) = exec(&rre(op, 2, 4), |cpu, mem| {
            cpu.gpr[0] = 1;
            mem.write(0x808, &K1.to_be_bytes()).unwrap();
            if matches!(op, KM | KMC) {
                (cpu.gpr[2], cpu.gpr[4], cpu.gpr[5]) = (0x5000, 0x3000, 0x1000);
            } else {
                (cpu.gpr[2], cpu.gpr[4], cpu.gpr[5]) = (0x3000, 0x5000, 0x1000);
            }
            translation(cpu, mem);
        });
        assert_eq!(step, Step::Executed, "{op:02X}");
        assert_eq!((cpu.psw.cc, cpu.gpr[5]), (3, 0x800), "{op:02X}");
        cpu.psw.address = 0x1000;
        assert_eq!(
            cpu.step(&mem),
            Step::ProgramInterruption(P::PageTranslation)
        );
        assert_eq!(mem.read_u32(44).unwrap() & 0xFF_FFFF, 0x1000);
        assert_eq!((cpu.gpr[5], old_cc(&mem)), (0x800, 3));
    }
}

#[test]
fn a_per_event_for_the_first_operand_ends_the_execution_with_its_block() {
    // Storage alteration (CR9 bit 2) in the first operand: the
    // execution ends with the block that stores into the area, "fewer
    // than 4K additional bytes" after it (SA22-7201-08, p. 7-29; the
    // oracle stores the whole 16K, H95).
    let per = |op: u8, area: (u32, u32)| {
        exec(&rre(op, 2, 4), |cpu, mem| {
            cpu.gpr[0] = 1;
            mem.write(0x808, &K1.to_be_bytes()).unwrap();
            (cpu.gpr[2], cpu.gpr[4], cpu.gpr[5]) = (0x20000, 0x10000, 0x4000);
            cpu.psw = Psw::from_bytes([0x40, 0x08, 0x30, 0, 0, 0, 0x10, 0x00]);
            cpu.cr[9] = 0x2000_0000;
            (cpu.cr[10], cpu.cr[11]) = area;
        })
    };
    for op in [KM, KMC] {
        let (cpu, mem, step) = per(op, (0x21003, 0x21003));
        assert_eq!(step, Step::ProgramInterruption(P::Per), "{op:02X}");
        assert_eq!(mem.read_u16(150).unwrap() >> 12, 0x2);
        assert_eq!((cpu.gpr[2], cpu.gpr[5]), (0x21008, 0x2FF8));
        assert_eq!(old_cc(&mem), 3);
    }
    // The chaining value's store is an event after the execution.
    for op in [KMC, KMAC, KIMD] {
        let (cpu, mem, step) = per(op, (0x800, 0x807));
        assert_eq!(step, Step::ProgramInterruption(P::Per), "{op:02X}");
        assert_eq!(cpu.gpr[5], 0);
        assert_eq!(old_cc(&mem), 0);
    }
    // KM stores nothing in its parameter block, KMAC nothing beside it.
    let (_, _, step) = per(KM, (0x800, 0x807));
    assert_eq!(step, Step::Executed);
    let (_, _, step) = per(KMAC, (0x20000, 0x23FFF));
    assert_eq!(step, Step::Executed);
}

#[test]
fn the_addresses_wrap_at_16m() {
    // With 16M bytes of storage: operands that cross the top of the
    // 24-bit addresses go on at zero, and the registers have zeros in
    // bits 0-7 after them.
    let mem = MainStorage::new(16 * 1024 * 1024);
    mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    mem.write(0x1000, &rre(KM, 2, 4)).unwrap();
    mem.write(0x800, &K1.to_be_bytes()).unwrap();
    mem.write(0xFF_FFF8, &NOW[..8]).unwrap();
    mem.write(0, &NOW[8..16]).unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.facilities.insert(facility(MSA));
    cpu.facilities.insert(facility(DEA));
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0x00, 0x08, 0x30, 0, 0, 0, 0x10, 0x00]);
    (cpu.gpr[0], cpu.gpr[1]) = (1, 0x800);
    (cpu.gpr[2], cpu.gpr[4], cpu.gpr[5]) = (0x00FF_FFF8, 0x00FF_FFF8, 16);
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(
        (cpu.psw.cc, cpu.gpr[2], cpu.gpr[4], cpu.gpr[5]),
        (0, 8, 8, 0)
    );
    assert_eq!(bytes(&mem, 0xFF_FFF8, 8), hex("3FA40E8A984D4815"));
    assert_eq!(bytes(&mem, 0, 8), hex("6A271787AB8883F9"));
}

/// One execution of `op 2,4` as [`run`] has it, with extension 1.
fn run_1(op: u8, code: u32, parameters: &[u8], data: &[u8]) -> (Cpu, MainStorage, Step) {
    exec(&rre(op, 2, 4), |cpu, mem| {
        cpu.facilities.insert(facility(EXTENSION_1));
        cpu.gpr[0] = code;
        mem.write(0x800, parameters).unwrap();
        mem.write(0x4000, data).unwrap();
        cpu.gpr[5] = data.len() as u32;
    })
}

#[test]
fn extension_1_queries_and_codes() {
    // The queries with extension 1: KM 18, KMC 18 and 67, KIMD and KLMD
    // 2 besides.
    for (op, word) in [
        (KMAC, "F0000000 00000000 00000000 00000000"),
        (KM, "F0002000 00000000 00000000 00000000"),
        (KMC, "F0002000 00000000 10000000 00000000"),
        (KIMD, "E0000000 00000000 00000000 00000000"),
        (KLMD, "E0000000 00000000 00000000 00000000"),
    ] {
        let (_, mem, step) = run_1(op, 0, &[], &[]);
        assert_eq!(step, Step::Executed);
        assert_eq!(bytes(&mem, 0x800, 16), hex(word), "{op:02X}");
    }
    // Without it they are specification exceptions, and AES's length is
    // a multiple of 16, the generator's of 8.
    let spec = Step::ProgramInterruption(P::Specification);
    for (op, code) in [
        (KM, 18),
        (KMC, 18),
        (KMC, 67),
        (KIMD, 2),
        (KLMD, 2),
        (KMAC, 18),
    ] {
        let (_, _, step) = run(op, code, &[], &[]);
        assert_eq!(step, spec, "{op:02X} {code}");
    }
    let (_, _, step) = run_1(KMAC, 18, &[], &[]);
    assert_eq!(step, spec);
    for (op, code, length) in [
        (KM, 18u32, 8usize),
        (KMC, 18, 24),
        (KMC, 67, 7),
        (KIMD, 2, 32),
    ] {
        let (_, _, step) = run_1(op, code, &[0; 40], &vec![0; length]);
        assert_eq!(step, spec, "{op:02X} {code} {length}");
    }
    let (cpu, _, step) = run_1(KMC, 67, &[0; 32], &[0; 8]);
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 0));
}

#[test]
fn extension_1_known_answers() {
    // AES-128 by KM and KMC (SP 800-38A, F.1.1 and F.2.1), the generator
    // and SHA-256 and SHA-224 by KIMD and KLMD: the oracle's answers.
    let key = hex("2B7E151628AED2A6ABF7158809CF4F3C");
    let p = hex(
        "6BC1BEE22E409F96E93D7E117393172A AE2D8A571E03AC9C9EB76FAC45AF8E51 30C81C46A35CE411E5FBC1191A0A52EF F69F2445DF4F9B17AD2B417BE66C3710",
    );
    let (cpu, mem, step) = run_1(KM, 18, &key, &p);
    assert_eq!(
        (step, cpu.psw.cc, cpu.gpr[2], cpu.gpr[5]),
        (Step::Executed, 0, 0x3040, 0)
    );
    assert_eq!(
        bytes(&mem, 0x3000, 16),
        hex("3AD77BB40D7A3660A89ECAF32466EF97")
    );
    let mut parameters = hex("000102030405060708090A0B0C0D0E0F");
    parameters.extend(&key);
    let cbc = hex(
        "7649ABAC8119B246CEE98E9B12E9197D 5086CB9B507219EE95DB113A917678B2 73BED6B8E3C1743B7116E69E22229516 3FF1CAA1681FAC09120ECA307586E1A7",
    );
    let (_, mem, _) = run_1(KMC, 18, &parameters, &p);
    assert_eq!(bytes(&mem, 0x3000, 64), cbc);
    assert_eq!(bytes(&mem, 0x800, 16), cbc[48..]);
    let (_, mem, _) = run_1(KMC, 0x80 | 18, &parameters, &cbc);
    assert_eq!(bytes(&mem, 0x3000, 64), p);
    let prng = hex("1122334455667788 0123456789ABCDEF 23456789ABCDEF01 456789ABCDEF0123");
    for code in [67, 0x80 | 67] {
        let (cpu, mem, _) = run_1(KMC, code, &prng, NOW);
        assert_eq!((cpu.gpr[2], cpu.gpr[4], cpu.gpr[5]), (0x3018, 0x4018, 0));
        assert_eq!(
            bytes(&mem, 0x3000, 24),
            hex("F0D7A9678F62145F03DCE7F740A83FD92360702433245453")
        );
        assert_eq!(bytes(&mem, 0x800, 8), hex("F90E0E54FFFFA8EF"));
    }
    let sha256 = hex("6A09E667BB67AE853C6EF372A54FF53A510E527F9B05688C1F83D9AB5BE0CD19");
    let sha224 = hex("C1059ED8367CD5073070DD17F70E5939FFC00B316858151164F98FA7BEFA4FA4");
    for (iv, data, digest) in [
        (
            &sha256,
            b"abc".to_vec(),
            "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD",
        ),
        (
            &sha256,
            b"".to_vec(),
            "E3B0C44298FC1C149AFBF4C8996FB92427AE41E4649B934CA495991B7852B855",
        ),
        (
            &sha224,
            b"abc".to_vec(),
            "23097D223405D8228642A477BDA255B32AADBCE4BDA0B3F7E36C9DA7D2DA082D",
        ),
    ] {
        let mut parameters = iv.clone();
        parameters.extend((data.len() as u64 * 8).to_be_bytes());
        let (cpu, mem, step) = run_1(KLMD, 2, &parameters, &data);
        assert_eq!((step, cpu.psw.cc), (Step::Executed, 0));
        assert_eq!(bytes(&mem, 0x800, 32), hex(digest));
        assert_eq!(bytes(&mem, 0x820, 8), parameters[32..]);
    }
    let (_, mem, _) = run_1(KIMD, 2, &sha256, &[b'a'; 64]);
    assert_eq!(
        bytes(&mem, 0x800, 32),
        hex("DF5BB81CE81E0626FB45A8944FD40F31B25E6816D6D499C1AB90492900635E66")
    );
    // KLMD-SHA-256 from condition code 3 pads alone, as SHA-1 does.
    let mut parameters = sha256.clone();
    parameters.extend((119u64 * 8).to_be_bytes());
    let (cpu, _, _) = run_1(KLMD, 2, &parameters, &[0x11; 119]);
    assert_eq!((cpu.psw.cc, cpu.gpr[5]), (3, 55));
}

/// One execution of `op 2,4` as [`run`] has it, with extensions 1 and 2,
/// from the condition code `cc`.
fn run_2(op: u8, code: u32, parameters: &[u8], data: &[u8], cc: u8) -> (Cpu, MainStorage, Step) {
    exec(&rre(op, 2, 4), |cpu, mem| {
        cpu.facilities.insert(facility(EXTENSION_1));
        cpu.facilities.insert(facility(EXTENSION_2));
        cpu.psw.cc = cc;
        cpu.gpr[0] = code;
        mem.write(0x800, parameters).unwrap();
        mem.write(0x4000, data).unwrap();
        cpu.gpr[5] = data.len() as u32;
    })
}

#[test]
fn extension_2_queries_and_codes() {
    for (op, word) in [
        (KMAC, "F0000000 00000000 00000000 00000000"),
        (KM, "F0003800 00000000 00000000 00000000"),
        (KMC, "F0003800 00000000 10000000 00000000"),
        (KIMD, "F0000000 00000000 00000000 00000000"),
        (KLMD, "F0000000 00000000 00000000 00000000"),
    ] {
        let (_, mem, step) = run_2(op, 0, &[], &[], 3);
        assert_eq!(step, Step::Executed);
        assert_eq!(bytes(&mem, 0x800, 16), hex(word), "{op:02X}");
    }
    // Without extension 2 the codes are specification exceptions, and
    // KIMD-SHA-512's length is a multiple of 128.
    let spec = Step::ProgramInterruption(P::Specification);
    for (op, code) in [
        (KM, 19),
        (KM, 20),
        (KMC, 19),
        (KMC, 20),
        (KIMD, 3),
        (KLMD, 3),
    ] {
        let (_, _, step) = run_1(op, code, &[], &[]);
        assert_eq!(step, spec, "{op:02X} {code}");
    }
    for (op, code, length) in [
        (KIMD, 3u32, 64usize),
        (KIMD, 3, 192),
        (KM, 19, 8),
        (KMC, 20, 24),
    ] {
        let (_, _, step) = run_2(op, code, &[0; 64], &vec![0; length], 3);
        assert_eq!(step, spec, "{op:02X} {code} {length}");
    }
    let (cpu, _, step) = run_2(KIMD, 3, &[0; 64], &[0; 256], 3);
    assert_eq!((step, cpu.psw.cc, cpu.gpr[5]), (Step::Executed, 0, 0));
}

#[test]
fn extension_2_known_answers() {
    // AES-192 and AES-256 (FIPS 197, C.2 and C.3; SP 800-38A, F.2.3 and
    // F.2.5), SHA-512 and SHA-384 by KLMD: the oracle's answers.
    let p = hex("00112233445566778899AABBCCDDEEFF");
    for (code, key, c) in [
        (
            19,
            "000102030405060708090A0B0C0D0E0F1011121314151617",
            "DDA97CA4864CDFE06EAF70A0EC0D7191",
        ),
        (
            20,
            "000102030405060708090A0B0C0D0E0F101112131415161718191A1B1C1D1E1F",
            "8EA2B7CA516745BFEAFC49904B496089",
        ),
    ] {
        let (_, mem, _) = run_2(KM, code, &hex(key), &p, 3);
        assert_eq!(bytes(&mem, 0x3000, 16), hex(c));
        let (_, mem, _) = run_2(KM, 0x80 | code, &hex(key), &hex(c), 3);
        assert_eq!(bytes(&mem, 0x3000, 16), p);
    }
    let text = hex("6BC1BEE22E409F96E93D7E117393172A AE2D8A571E03AC9C9EB76FAC45AF8E51");
    for (code, key, c, cv) in [
        (
            19,
            "8E73B0F7DA0E6452C810F32B809079E562F8EAD2522C6B7B",
            "4F021DB243BC633D7178183A9FA071E8",
            "B4D9ADA9AD7DEDF4E5E738763F69145A",
        ),
        (
            20,
            "603DEB1015CA71BE2B73AEF0857D77811F352C073B6108D72D9810A30914DFF4",
            "F58C4C04D6E5F1BA779EABFB5F7BFBD6",
            "9CFC4E967EDB808D679F777BC6702C7D",
        ),
    ] {
        let mut parameters = hex("000102030405060708090A0B0C0D0E0F");
        parameters.extend(hex(key));
        let (cpu, mem, _) = run_2(KMC, code, &parameters, &text, 3);
        assert_eq!((cpu.psw.cc, cpu.gpr[5]), (0, 0));
        assert_eq!(bytes(&mem, 0x3000, 16), hex(c));
        assert_eq!(bytes(&mem, 0x800, 16), hex(cv));
    }
    let sha512 = hex(
        "6A09E667F3BCC908BB67AE8584CAA73B3C6EF372FE94F82BA54FF53A5F1D36F1
         510E527FADE682D19B05688C2B3E6C1F1F83D9ABFB41BD6B5BE0CD19137E2179",
    );
    let sha384 = hex(
        "CBBB9D5DC1059ED8629A292A367CD5079159015A3070DD17152FECD8F70E5939
         67332667FFC00B318EB44A8768581511DB0C2E0D64F98FA747B5481DBEFA4FA4",
    );
    for (iv, high, digest) in [
        (
            &sha512,
            0u64,
            "DDAF35A193617ABACC417349AE20413112E6FA4E89A97EA2",
        ),
        (
            &sha384,
            0,
            "CB00753F45A35E8BB5A03D699AC65007272C32AB0EDED163",
        ),
        (
            &sha512,
            1,
            "CC17042D5409A6E80BADA6F9BE28F5D624D29D776AC36999",
        ),
    ] {
        let mut parameters = iv.clone();
        parameters.extend(high.to_be_bytes());
        parameters.extend(24u64.to_be_bytes());
        let (cpu, mem, step) = run_2(KLMD, 3, &parameters, b"abc", 3);
        assert_eq!((step, cpu.psw.cc), (Step::Executed, 0));
        assert_eq!(bytes(&mem, 0x800, 24), hex(digest));
        assert_eq!(bytes(&mem, 0x840, 16), parameters[64..]);
    }
    // KLMD-SHA-512: X'4040' bytes pad with 16K of them from another
    // condition code, as fewer than a block of 128 are left; from 3 the
    // padding of the 64 is an execution of its own.
    let mut parameters = sha512.clone();
    parameters.extend((0x4040u128 * 8).to_be_bytes());
    let (cpu, _, _) = run_2(KLMD, 3, &parameters, &vec![0x11; 0x4040], 1);
    assert_eq!((cpu.psw.cc, cpu.gpr[5]), (0, 0));
    let (cpu, _, _) = run_2(KLMD, 3, &parameters, &vec![0x11; 0x4040], 3);
    assert_eq!((cpu.psw.cc, cpu.gpr[5]), (3, 0x40));
    // KIMD-SHA-512 of 128 times "a".
    let (_, mem, _) = run_2(KIMD, 3, &sha512, &[b'a'; 128], 3);
    assert_eq!(bytes(&mem, 0x800, 8), hex("03BF7C6E55C11B04"));
}

/// The machine with the extensions 1 to 3, the condition code `cc`,
/// `text` at X'1000' and `setup`, after `steps` steps (the last one's).
fn run_3(
    text: &[u8],
    cc: u8,
    steps: usize,
    setup: impl FnOnce(&mut Cpu, &MainStorage),
) -> (Cpu, MainStorage, Step) {
    let (mut cpu, mem) = machine();
    for f in [EXTENSION_1, EXTENSION_2, EXTENSION_3] {
        cpu.facilities.insert(facility(f));
    }
    cpu.psw.cc = cc;
    mem.write(0x1000, text).unwrap();
    setup(&mut cpu, &mem);
    let mut step = Step::Executed;
    for _ in 0..steps {
        step = cpu.step(&mem);
    }
    (cpu, mem, step)
}

const PCKMO: [u8; 4] = [0xB9, 0x28, 0, 0];

/// The block that PCKMO makes of `key` with the function code `code`:
/// the key wrapped by the configuration's keys, the pattern behind it.
fn wrapped(cpu: &Cpu, code: u32, key: &[u8]) -> Vec<u8> {
    let w = cpu.config.wrapping_keys();
    let mut k = key.to_vec();
    if code < 18 {
        ferrite_arch::msa::wrap::wrap_dea(&w.dea, &mut k);
        k.extend(w.dea_pattern);
    } else {
        ferrite_arch::msa::wrap::wrap_aes(&w.aes, &mut k);
        k.extend(w.aes_pattern);
    }
    k
}

#[test]
fn extension_3_queries_and_pckmo() {
    // The queries with extension 3: KM and KMC 9-11 and 26-28 besides,
    // KMAC 9-11; PCKMO's query 0-3 and 18-20, the condition code as it
    // was. Without the extension PCKMO is an operation exception and the
    // codes are specification exceptions.
    for (op, word) in [
        (KMAC, "F0700000 00000000 00000000 00000000"),
        (KM, "F0703838 00000000 00000000 00000000"),
        (KMC, "F0703838 00000000 10000000 00000000"),
        (KIMD, "F0000000 00000000 00000000 00000000"),
        (KLMD, "F0000000 00000000 00000000 00000000"),
    ] {
        let (cpu, mem, step) = run_3(&rre(op, 2, 4), 3, 1, |cpu, _| cpu.gpr[0] = 0);
        assert_eq!((step, cpu.psw.cc), (Step::Executed, 0));
        assert_eq!(bytes(&mem, 0x800, 16), hex(word), "{op:02X}");
    }
    for cc in [0, 1, 2, 3] {
        let (cpu, mem, step) = run_3(&[0xB9, 0x28, 0xFF, 0xFF], cc, 1, |cpu, _| {
            cpu.gpr[0] = 0xFFFF_FF00;
            cpu.gpr[1] = 0xAB00_0800;
        });
        assert_eq!((step, cpu.psw.cc), (Step::Executed, cc));
        assert_eq!(
            bytes(&mem, 0x800, 16),
            hex("F0003800 00000000 00000000 00000000")
        );
    }
    let spec = Step::ProgramInterruption(P::Specification);
    for code in [0x80, 0x81, 4, 8, 9, 17, 21, 26, 32, 65, 82, 127] {
        let (_, _, step) = run_3(&PCKMO, 3, 1, |cpu, _| cpu.gpr[0] = code);
        assert_eq!(step, spec, "{code}");
    }
    let (_, _, step) = run_3(&PCKMO, 3, 1, |cpu, _| cpu.psw.problem = true);
    assert_eq!(step, Step::ProgramInterruption(P::PrivilegedOperation));
    let (_, _, step) = exec(&PCKMO, |cpu, _| {
        cpu.facilities.insert(facility(EXTENSION_1));
        cpu.facilities.insert(facility(EXTENSION_2));
    });
    assert_eq!(step, Step::ProgramInterruption(P::Operation));
    for (op, code) in [(KM, 9), (KM, 28), (KMC, 26), (KMAC, 11)] {
        let (_, _, step) = run_2(op, code, &[], &[], 3);
        assert_eq!(step, spec, "{op:02X} {code}");
    }
    // KMAC has no AES of extension 3.
    let (_, _, step) = run_3(&rre(KMAC, 2, 4), 3, 1, |cpu, _| {
        cpu.gpr[0] = 26;
        cpu.gpr[5] = 16;
    });
    assert_eq!(step, spec);
}

#[test]
fn pckmo_wraps_the_key_in_place() {
    // Each function: the key wrapped in place, the pattern behind it,
    // the registers and the condition code as they were.
    let key: Vec<u8> = (0..32u8).map(|i| i.wrapping_mul(9) + 1).collect();
    for (code, n) in [
        (1u32, 8usize),
        (2, 16),
        (3, 24),
        (18, 16),
        (19, 24),
        (20, 32),
    ] {
        for cc in [0, 2] {
            let (cpu, mem, step) = run_3(&PCKMO, cc, 1, |cpu, mem| {
                cpu.gpr[0] = code;
                mem.write(0x800, &key[..n]).unwrap();
                mem.write(0x800 + n as u64, &[0xEE; 40]).unwrap();
            });
            assert_eq!((step, cpu.psw.cc), (Step::Executed, cc));
            let want = wrapped(&cpu, code, &key[..n]);
            assert_eq!(bytes(&mem, 0x800, want.len()), want, "{code}");
            assert_eq!(bytes(&mem, 0x800 + want.len() as u64, 1), [0xEE]);
            assert_eq!(cpu.gpr[0], code);
            assert_eq!(cpu.gpr[1], 0x800);
        }
    }
    // The block across a 2K boundary into storage that may not be
    // stored: a protection exception, and nothing is stored, the key
    // part either (as on the oracle).
    let (_, mem, step) = run_3(&PCKMO, 3, 1, |cpu, mem| {
        protected(cpu, mem, 0x800, 1, 0x90);
        cpu.gpr[0] = 1;
        cpu.gpr[1] = 0x7F8;
        mem.write(0x7F8, &K1.to_be_bytes()).unwrap();
    });
    assert_eq!(step, Step::ProgramInterruption(P::Protection));
    assert_eq!(bytes(&mem, 0x7F8, 8), K1.to_be_bytes());
    assert_eq!(bytes(&mem, 0x800, 8), [0; 8]);
}

#[test]
fn encrypted_keys_give_the_clear_keys_answers() {
    // PCKMO, then KM-Encrypted-DEA on its block: FIPS 81's answer.
    let text = [&PCKMO[..], &[0x41, 0x00, 0x00, 9], &rre(KM, 2, 4)].concat();
    let (cpu, mem, step) = run_3(&text, 3, 3, |cpu, mem| {
        cpu.gpr[0] = 1;
        cpu.gpr[5] = 8;
        mem.write(0x800, &K1.to_be_bytes()).unwrap();
        mem.write(0x4000, &NOW[..8]).unwrap();
    });
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 0));
    assert_eq!(bytes(&mem, 0x3000, 8), hex("3FA40E8A984D4815"));
    // Blocks made of the configuration's keys: KM, KMC and KMAC with
    // DEA, TDEA and AES, and their clear keys' answers.
    let aes128 = hex("000102030405060708090A0B0C0D0E0F");
    let aes256 = hex("000102030405060708090A0B0C0D0E0F101112131415161718191A1B1C1D1E1F");
    let p197 = hex("00112233445566778899AABBCCDDEEFF");
    let iv = 0x1234_5678_90AB_CDEFu64.to_be_bytes();
    for (op, code, cv, key, data, want) in [
        (
            KM,
            9u32,
            &[][..],
            keys(&[K1]),
            &NOW[..8],
            "3FA40E8A984D4815",
        ),
        (
            KM,
            11,
            &[][..],
            keys(&[K1, K2, K3]),
            &NOW[..8],
            "314F8327FA7A09A8",
        ),
        (
            KM,
            26,
            &[][..],
            aes128.clone(),
            &p197[..],
            "69C4E0D86A7B0430D8CDB78070B4C55A",
        ),
        (
            KM,
            28,
            &[][..],
            aes256.clone(),
            &p197[..],
            "8EA2B7CA516745BFEAFC49904B496089",
        ),
        (KMC, 9, &iv[..], keys(&[K1]), &NOW[..8], "E5C7CDDE872BF27C"),
        (
            KMAC,
            10,
            &iv[..],
            keys(&[K1, K2]),
            &NOW[..8],
            "134B98F8EEB3F607",
        ),
    ] {
        let (cpu, mem, step) = run_3(&rre(op, 2, 4), 3, 1, |cpu, mem| {
            cpu.gpr[0] = code;
            cpu.gpr[5] = data.len() as u32;
            let mut block = cv.to_vec();
            block.extend(wrapped(cpu, if code < 26 { 1 } else { 18 }, &key));
            mem.write(0x800, &block).unwrap();
            mem.write(0x4000, data).unwrap();
        });
        assert_eq!((step, cpu.psw.cc), (Step::Executed, 0), "{op:02X} {code}");
        let at = if op == KMAC { 0x800 } else { 0x3000 };
        assert_eq!(
            bytes(&mem, at, want.len() / 2),
            hex(want),
            "{op:02X} {code}"
        );
    }
}

#[test]
fn a_verification_pattern_of_another_generation() {
    // A block of the keys before a clear reset's: condition code 1, the
    // registers and both operands as they were, neither operand accessed;
    // a zero length is condition code 0 first; the parameter block's
    // accesses come before the compare.
    let block = |cpu: &mut Cpu, mem: &MainStorage| {
        let b = wrapped(cpu, 1, &K1.to_be_bytes());
        mem.write(0x800, &b).unwrap();
        mem.write(0x808, &b).unwrap();
        cpu.config.new_wrapping_keys();
    };
    let (cpu, mem, step) = run_3(&rre(KM, 2, 4), 3, 1, |cpu, mem| {
        block(cpu, mem);
        cpu.gpr[0] = 9;
        cpu.gpr[5] = 8;
        mem.write(0x4000, &NOW[..8]).unwrap();
    });
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 1));
    assert_eq!((cpu.gpr[2], cpu.gpr[4], cpu.gpr[5]), (0x3000, 0x4000, 8));
    assert_eq!(bytes(&mem, 0x3000, 8), [0; 8]);
    for (op, first, second) in [
        (KM, 0x3000, 0x7F_FFF0),
        (KM, 0x7F_FFF0, 0x4000),
        (KMAC, 0, 0x7F_FFF0),
    ] {
        let (cpu, _, step) = run_3(&rre(op, 2, 4), 3, 1, |cpu, mem| {
            block(cpu, mem);
            cpu.gpr[0] = 9;
            cpu.gpr[2] = first;
            cpu.gpr[4] = second;
            cpu.gpr[5] = 8;
        });
        assert_eq!((step, cpu.psw.cc), (Step::Executed, 1), "{op:02X}");
    }
    let (cpu, _, step) = run_3(&rre(KM, 2, 4), 3, 1, |cpu, mem| {
        block(cpu, mem);
        cpu.gpr[0] = 9;
        cpu.gpr[5] = 0;
    });
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 0));
    // KMC's chaining value may not be stored: the exception, not cc 1.
    let (_, _, step) = run_3(&rre(KMC, 2, 4), 3, 1, |cpu, mem| {
        block(cpu, mem);
        protected(cpu, mem, 0x800, 1, 0x90);
        cpu.gpr[0] = 9;
        cpu.gpr[5] = 8;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Protection));
    // The pattern beyond storage: an addressing exception.
    let (_, _, step) = run_3(&rre(KM, 2, 4), 3, 1, |cpu, _| {
        cpu.gpr[0] = 9;
        cpu.gpr[1] = 0x3_FFF8;
        cpu.gpr[5] = 8;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Addressing));
}

#[test]
fn a_mismatch_stores_the_chaining_value_back() {
    // KMC and KMAC with a pattern of another generation and PER's
    // storage alteration over the chaining value: it counts as stored
    // back unchanged, as its store was checked (PER's "Storage
    // Alteration"), so the event follows condition code 1, as on the
    // oracle. KM has no chaining value: no event.
    for op in [KMC, KMAC] {
        let (_, mem, step) = run_3(&rre(op, 2, 4), 3, 1, |cpu, mem| {
            let mut b = vec![0x55; 8];
            b.extend(wrapped(cpu, 1, &K1.to_be_bytes()));
            mem.write(0x800, &b).unwrap();
            cpu.config.new_wrapping_keys();
            cpu.gpr[0] = 9;
            cpu.gpr[5] = 8;
            cpu.psw = Psw::from_bytes([0x40, 0x08, 0x30, 0, 0, 0, 0x10, 0x00]);
            cpu.cr[9] = 0x2000_0000;
            (cpu.cr[10], cpu.cr[11]) = (0x800, 0x8FF);
        });
        assert_eq!(step, Step::ProgramInterruption(P::Per), "{op:02X}");
        assert_eq!(old_cc(&mem), 1);
        assert_eq!(bytes(&mem, 0x800, 8), [0x55; 8]);
        // The PER code: storage alteration; the change bit of the chaining
        // value's block, as for a store.
        assert_eq!(mem.read_u8(150).unwrap() & 0x20, 0x20);
        assert_ne!(mem.key(0x800).unwrap().to_byte() & 0x02, 0);
    }
    let (cpu, _, step) = run_3(&rre(KM, 2, 4), 3, 1, |cpu, mem| {
        mem.write(0x800, &wrapped(cpu, 1, &K1.to_be_bytes()))
            .unwrap();
        cpu.config.new_wrapping_keys();
        cpu.gpr[0] = 9;
        cpu.gpr[5] = 8;
        cpu.psw = Psw::from_bytes([0x40, 0x08, 0x30, 0, 0, 0, 0x10, 0x00]);
        cpu.cr[9] = 0x2000_0000;
        (cpu.cr[10], cpu.cr[11]) = (0x800, 0x8FF);
    });
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 1));
}

#[test]
fn pckmo_updates_its_block() {
    // The block is an update operand: in a protected segment, on a page
    // whose frame is outside storage, the store's protection exception
    // comes first, before the fetch's addressing (SA22-7832-12, Figure
    // 6-9, B.3.B before B.3.C; as on the oracle).
    let (_, mem, step) = run_3(&PCKMO, 3, 1, |cpu, mem| {
        translation(cpu, mem);
        mem.write(0xE000, &(0xF000_0000u32 | 0xE104).to_be_bytes())
            .unwrap();
        mem.write(0xE100 + 2 * 16, &0x8000u16.to_be_bytes())
            .unwrap();
        cpu.gpr[0] = 3;
        cpu.gpr[1] = 0x800F;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Protection));
    assert_eq!(bytes(&mem, 0x800F, 8), [0; 8]);
}

/// The machine with the extensions 1 to 4, the condition code `cc`,
/// `text` at X'1000' and `setup`, after `steps` steps (the last one's).
fn run_4(
    text: &[u8],
    cc: u8,
    steps: usize,
    setup: impl FnOnce(&mut Cpu, &MainStorage),
) -> (Cpu, MainStorage, Step) {
    run_3(text, cc, steps, |cpu, mem| {
        cpu.facilities.insert(facility(EXTENSION_4));
        setup(cpu, mem);
    })
}

/// KMCTR 2,6,4: the third operand, the counters, at X'5000'.
const KMCTR_2_6_4: [u8; 4] = [0xB9, KMCTR, 0x60, 0x24];

/// One execution of `op 2,4` (KMCTR 2,6,4) with the extensions 1 to 4,
/// general register 0 `gr0`, the parameter block `parameters`, the
/// second operand `data` and the counters `counters`.
fn run_ext4(
    op: u8,
    gr0: u32,
    parameters: &[u8],
    data: &[u8],
    counters: &[u8],
) -> (Cpu, MainStorage, Step) {
    let text = if op == KMCTR {
        KMCTR_2_6_4
    } else {
        rre(op, 2, 4)
    };
    run_4(&text, 3, 1, |cpu, mem| {
        cpu.gpr[0] = gr0;
        cpu.gpr[6] = 0x5000;
        mem.write(0x800, parameters).unwrap();
        mem.write(0x4000, data).unwrap();
        mem.write(0x5000, counters).unwrap();
        cpu.gpr[5] = data.len() as u32;
    })
}

/// SP 800-38A's AES-128 key, initial value and first plaintext block.
const AES_KEY: &str = "2B7E151628AED2A6ABF7158809CF4F3C";
const AES_IV: &str = "000102030405060708090A0B0C0D0E0F";
const AES_P1: &str = "6BC1BEE22E409F96E93D7E117393172A";
/// AES-128 of zeros with the key zero: the XTS parameter of IEEE 1619's
/// vector 1, and GCM's hash subkey of test case 2.
const AES_ZERO: &str = "66E94BD4EF8A2C3B884CFA59CA342B2E";

#[test]
fn extension_4_queries_and_codes() {
    // The queries with extension 4: KM's XTS (50, 52, 58, 60), KMAC's
    // AES (18-20, 26-28), KIMD's GHASH (65); KMF, KMO and KMCTR with the
    // codes 1-3, 9-11, 18-20, 26-28, PCC with them and the XTS codes, as
    // on the oracle (KMF, KMO, KMCTR and PCC measured).
    for (op, word) in [
        (KMAC, "F0703838 00000000 00000000 00000000"),
        (KM, "F0703838 00002828 00000000 00000000"),
        (KMC, "F0703838 00000000 10000000 00000000"),
        (KIMD, "F0000000 00000000 40000000 00000000"),
        (KLMD, "F0000000 00000000 00000000 00000000"),
        (KMF, "F0703838 00000000 00000000 00000000"),
        (KMO, "F0703838 00000000 00000000 00000000"),
        (KMCTR, "F0703838 00000000 00000000 00000000"),
        (PCC, "F0703838 00002828 00000000 00000000"),
    ] {
        let (cpu, mem, step) = run_ext4(op, 0, &[], &[], &[]);
        assert_eq!((step, cpu.psw.cc), (Step::Executed, 0), "{op:02X}");
        assert_eq!(bytes(&mem, 0x800, 16), hex(word), "{op:02X}");
    }
    // KMF's query ignores the length of cipher feedback; PCC's ignores
    // bits 0-23 of general register 0 and of the instruction.
    let (_, mem, step) = run_ext4(KMF, 55 << 24, &[], &[], &[]);
    assert_eq!(step, Step::Executed);
    assert_eq!(bytes(&mem, 0x800, 4), hex("F0703838"));
    let (cpu, mem, step) = run_4(&[0xB9, PCC, 0xFF, 0xFF], 3, 1, |cpu, _| {
        cpu.gpr[0] = 0xFFFF_FF00;
    });
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 0));
    assert_eq!(bytes(&mem, 0x800, 8), hex("F0703838 00002828"));
    // Without the extension the four are operation exceptions and its
    // codes specification exceptions.
    for op in [KMF, KMO, PCC] {
        let (_, _, step) = run_3(&rre(op, 2, 4), 3, 1, |cpu, _| cpu.gpr[0] = 0);
        assert_eq!(step, Step::ProgramInterruption(P::Operation), "{op:02X}");
    }
    let (_, _, step) = run_3(&KMCTR_2_6_4, 3, 1, |cpu, _| cpu.gpr[0] = 0);
    assert_eq!(step, Step::ProgramInterruption(P::Operation));
    let spec = Step::ProgramInterruption(P::Specification);
    for (op, code) in [(KM, 50), (KM, 60), (KIMD, 65), (KMAC, 18), (KMAC, 28)] {
        let (_, _, step) = run_3(&rre(op, 2, 4), 3, 1, |cpu, _| {
            cpu.gpr[0] = code;
            cpu.gpr[5] = 16;
        });
        assert_eq!(step, spec, "{op:02X} {code}");
    }
    // Codes the extension does not give.
    for (op, code) in [
        (KM, 51),
        (KM, 59),
        (KMC, 50),
        (KIMD, 64),
        (KLMD, 65),
        (KMF, 67),
        (KMO, 4),
        (KMCTR, 50),
        (PCC, 51),
        (PCC, 67),
    ] {
        let (_, _, step) = run_ext4(op, code, &[], &[0; 16], &[]);
        assert_eq!(step, spec, "{op:02X} {code}");
    }
}

#[test]
fn extension_4_special_conditions() {
    let spec = Step::ProgramInterruption(P::Specification);
    // KMF's length of cipher feedback: zero or above the block is a
    // specification exception, the length zero too (before condition
    // code 0 for it, as on the oracle); a length not a multiple of it.
    for (code, s, len) in [
        (1, 0, 8),
        (1, 9, 9),
        (1, 16, 16),
        (9, 9, 9),
        (18, 0, 16),
        (18, 17, 17),
        (28, 17, 17),
        (1, 0, 0),
        (18, 17, 0),
        (1, 3, 8),
        (18, 5, 16),
    ] {
        let (_, _, step) = run_ext4(KMF, s << 24 | code, &[0; 80], &vec![0; len], &[]);
        assert_eq!(step, spec, "{code} {s} {len}");
    }
    for (code, s, len) in [(1, 1, 3), (1, 8, 16), (18, 16, 32), (18, 5, 15), (2, 3, 0)] {
        let (cpu, _, step) = run_ext4(KMF, s << 24 | code, &[0; 80], &vec![0; len], &[]);
        assert_eq!((step, cpu.psw.cc), (Step::Executed, 0), "{code} {s} {len}");
    }
    // KMO, KMCTR and the XTS codes of KM: a multiple of the block.
    for (op, code, len) in [(KMO, 1, 12), (KMCTR, 18, 8), (KM, 50, 8), (KIMD, 65, 8)] {
        let (_, _, step) = run_ext4(op, code, &[0; 80], &vec![0; len], &[0; 16]);
        assert_eq!(step, spec, "{op:02X} {code}");
    }
    // KMCTR's R3: an even register, not 0, the query's too.
    for r3 in [0, 7] {
        let (_, _, step) = run_4(&[0xB9, KMCTR, r3 << 4, 0x24], 3, 1, |cpu, _| cpu.gpr[0] = 0);
        assert_eq!(step, spec, "{r3}");
    }
    // KMF's R1 and R2, the query's too.
    for rr in [0x34, 0x25, 0x04] {
        let (_, _, step) = run_4(&[0xB9, KMF, 0, rr], 3, 1, |cpu, _| cpu.gpr[0] = 0);
        assert_eq!(step, spec, "{rr:02X}");
    }
    // PCC's bit 24 of general register 0 (z/Architecture's 56), the
    // query's too; the oracle stores the query's status word (H96).
    for code in [0x80, 0x81, 0x92, 0xB2] {
        let (_, mem, step) = run_ext4(PCC, code, &[0; 16], &[], &[]);
        assert_eq!(step, spec, "{code:02X}");
        assert_eq!(bytes(&mem, 0x800, 16), [0; 16]);
    }
    // The modifier of KMAC and KIMD.
    for (op, code) in [(KMAC, 0x92), (KIMD, 0xC1)] {
        let (_, _, step) = run_ext4(op, code, &[0; 48], &[0; 16], &[]);
        assert_eq!(step, spec, "{op:02X} {code:02X}");
    }
}

#[test]
fn extension_4_known_answers() {
    let key = hex(AES_KEY);
    let iv = hex(AES_IV);
    let p1 = hex(AES_P1);
    let cv_key = [&iv[..], &key[..]].concat();
    // KMF-AES-128 with s = 16 and s = 1 (SP 800-38A, F.3.13 and F.3.7),
    // the chaining value the next input block.
    let (cpu, mem, step) = run_ext4(KMF, 16 << 24 | 18, &cv_key, &p1, &[]);
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 0));
    assert_eq!(
        bytes(&mem, 0x3000, 16),
        hex("3B3FD92EB72DAD20333449F8E83CFB4A")
    );
    assert_eq!(
        bytes(&mem, 0x800, 16),
        hex("3B3FD92EB72DAD20333449F8E83CFB4A")
    );
    assert_eq!((cpu.gpr[2], cpu.gpr[4], cpu.gpr[5]), (0x3010, 0x4010, 0));
    let (cpu, mem, step) = run_ext4(KMF, 1 << 24 | 18, &cv_key, &p1[..2], &[]);
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 0));
    assert_eq!(bytes(&mem, 0x3000, 2), hex("3B79"));
    assert_eq!(
        bytes(&mem, 0x800, 16),
        hex("02030405060708090A0B0C0D0E0F3B79")
    );
    // And back: the modifier.
    let (_, mem, _) = run_ext4(KMF, 1 << 24 | 0x80 | 18, &cv_key, &hex("3B79"), &[]);
    assert_eq!(bytes(&mem, 0x3000, 2), p1[..2]);
    // KMO-AES-128 (F.4.1): the chaining value the last output block.
    let p12 = [&p1[..], &hex("AE2D8A571E03AC9C9EB76FAC45AF8E51")].concat();
    let (cpu, mem, _) = run_ext4(KMO, 18, &cv_key, &p12, &[]);
    assert_eq!(cpu.psw.cc, 0);
    assert_eq!(
        bytes(&mem, 0x3000, 32),
        hex("3B3FD92EB72DAD20333449F8E83CFB4A 7789508D16918F03F53C52DAC54ED825")
    );
    // KMCTR-AES-128 (F.5.1): the counters from the third operand, which
    // advances with the others; the parameter block is the key alone.
    let ctr = hex("F0F1F2F3F4F5F6F7F8F9FAFBFCFDFEFF");
    let (cpu, mem, _) = run_ext4(KMCTR, 18, &key, &p1, &ctr);
    assert_eq!(cpu.psw.cc, 0);
    assert_eq!(
        bytes(&mem, 0x3000, 16),
        hex("874D6191B620E3261BEF6864990DB6CE")
    );
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[4], cpu.gpr[5], cpu.gpr[6]),
        (0x3010, 0x4010, 0, 0x5010)
    );
    assert_eq!(bytes(&mem, 0x800, 16), key);
    // KM-XTS-AES-128 (IEEE 1619, vector 1): the XTS parameter is the
    // encrypted tweak, and becomes the next block's, times 2 twice.
    let xts = [&[0u8; 16][..], &hex(AES_ZERO)].concat();
    let (cpu, mem, _) = run_ext4(KM, 50, &xts, &[0; 32], &[]);
    assert_eq!(cpu.psw.cc, 0);
    assert_eq!(
        bytes(&mem, 0x3000, 32),
        hex("917CF69EBD68B2EC9B9FE9A3EADDA692 CD43D2F59598ED858C02C2652FBF922E")
    );
    assert_eq!(
        bytes(&mem, 0x810, 16),
        hex("98A52F51BF2BB2EC2032E96729D3ACB8")
    );
    let (_, mem, _) = run_ext4(
        KM,
        0x80 | 50,
        &xts,
        &hex("917CF69EBD68B2EC9B9FE9A3EADDA692 CD43D2F59598ED858C02C2652FBF922E"),
        &[],
    );
    assert_eq!(bytes(&mem, 0x3000, 32), [0; 32]);
    // KIMD-GHASH of GCM's test case 2: the ICV, then H.
    let ghash = [&[0u8; 16][..], &hex(AES_ZERO)].concat();
    let data = hex("0388DACE60B6A392F328C2B971B2FE78 00000000000000000000000000000080");
    let (cpu, mem, _) = run_ext4(KIMD, 65, &ghash, &data, &[]);
    assert_eq!((cpu.psw.cc, cpu.gpr[4], cpu.gpr[5]), (0, 0x4020, 0));
    assert_eq!(
        bytes(&mem, 0x800, 16),
        hex("F38CBB1AD69223DCC3457AE5B6B0F885")
    );
    assert_eq!(bytes(&mem, 0x810, 16), hex(AES_ZERO));
    // KMAC-AES-128 of one block (FIPS 197, C.1): the AES encryption.
    let kmac = [&[0u8; 16][..], &hex(AES_IV)].concat();
    let (cpu, mem, _) = run_ext4(
        KMAC,
        18,
        &kmac,
        &hex("00112233445566778899AABBCCDDEEFF"),
        &[],
    );
    assert_eq!(cpu.psw.cc, 0);
    assert_eq!(
        bytes(&mem, 0x800, 16),
        hex("69C4E0D86A7B0430D8CDB78070B4C55A")
    );
}

/// PCC's CMAC block for AES-128: ML, 7 bytes, the message block, the
/// chaining value, the key.
fn cmac_block(ml: u8, message: &[u8], icv: &[u8], key: &[u8]) -> Vec<u8> {
    [&[ml][..], &[0; 7], message, icv, key].concat()
}

#[test]
fn pcc_computes_the_last_block_and_the_xts_parameter() {
    let key = hex(AES_KEY);
    let p1 = hex(AES_P1);
    // The CMAC of SP 800-38B's examples 1 and 2 (AES-128): the last
    // block of none and of 16 bytes, with the chaining value zero; the
    // registers stay.
    for (ml, want) in [
        (0, "BB1D6929E95937287FA37D129B756746"),
        (128, "070A16B46B4D4144F79BDD9DD04A287C"),
    ] {
        let block = cmac_block(ml, &p1, &[0; 16], &key);
        let (cpu, mem, step) = run_ext4(PCC, 18, &block, &[], &[]);
        assert_eq!((step, cpu.psw.cc), (Step::Executed, 0), "{ml}");
        assert_eq!(bytes(&mem, 0x818, 16), hex(want), "{ml}");
        assert_eq!(
            (cpu.gpr[0], cpu.gpr[1], cpu.gpr[2], cpu.gpr[4]),
            (18, 0x800, 0x3000, 0x4000)
        );
    }
    // ML above the block's bits: condition code 2, the chaining value
    // unchanged.
    let block = cmac_block(129, &p1, &[0x77; 16], &key);
    let (cpu, mem, _) = run_ext4(PCC, 18, &block, &[], &[]);
    assert_eq!(cpu.psw.cc, 2);
    assert_eq!(bytes(&mem, 0x818, 16), [0x77; 16]);
    // The XTS parameter (code 50): j = 0 gives the encryption of i, and
    // t 128; j = 2 gives it times 2 twice; t above 127 with j nonzero is
    // condition code 2.
    let xts = |j: u128, t: u128| -> Vec<u8> {
        [
            &[0u8; 16][..],
            &[0; 16],
            &j.to_be_bytes(),
            &t.to_be_bytes(),
            &[0x55; 16],
        ]
        .concat()
    };
    for (j, want) in [(0, AES_ZERO), (2, "98A52F51BF2BB2EC2032E96729D3ACB8")] {
        let (cpu, mem, _) = run_ext4(PCC, 50, &xts(j, 0), &[], &[]);
        assert_eq!(cpu.psw.cc, 0, "{j}");
        assert_eq!(bytes(&mem, 0x830, 16), 128u128.to_be_bytes(), "{j}");
        assert_eq!(bytes(&mem, 0x840, 16), hex(want), "{j}");
    }
    let (cpu, mem, _) = run_ext4(PCC, 50, &xts(1, 128), &[], &[]);
    assert_eq!(cpu.psw.cc, 2);
    assert_eq!(bytes(&mem, 0x840, 16), [0x55; 16]);
    // A store-protected block: a protection exception, the query's too.
    for (code, block) in [(0, vec![0; 16]), (18, cmac_block(128, &p1, &[0; 16], &key))] {
        let (_, mem, step) = run_4(&rre(PCC, 0, 0), 3, 1, |cpu, mem| {
            mem.write(0x800, &block).unwrap();
            protected(cpu, mem, 0x800, 1, 0x90);
            cpu.gpr[0] = code;
        });
        assert_eq!(step, Step::ProgramInterruption(P::Protection), "{code}");
        assert_eq!(bytes(&mem, 0x800, 16), block[..16], "{code}");
    }
}

#[test]
fn extension_4_with_encrypted_keys() {
    // The functions with an encrypted key give their clear keys'
    // answers with a block of PCKMO's making, and condition code 1 with
    // a pattern of another generation.
    let key = hex(AES_KEY);
    let iv = hex(AES_IV);
    let p1 = hex(AES_P1);
    let encrypted = |cpu: &Cpu| wrapped(cpu, 18, &key);
    let (cpu, mem, _) = run_4(&rre(KMO, 2, 4), 3, 1, |cpu, mem| {
        mem.write(0x800, &[&iv[..], &encrypted(cpu)].concat())
            .unwrap();
        mem.write(0x4000, &p1).unwrap();
        cpu.gpr[0] = 26;
        cpu.gpr[5] = 16;
    });
    assert_eq!(cpu.psw.cc, 0);
    assert_eq!(
        bytes(&mem, 0x3000, 16),
        hex("3B3FD92EB72DAD20333449F8E83CFB4A")
    );
    let (cpu, mem, _) = run_4(&rre(PCC, 0, 0), 3, 1, |cpu, mem| {
        let block = [&[0u8; 8][..], &[0; 16], &[0; 16], &encrypted(cpu)].concat();
        mem.write(0x800, &block).unwrap();
        cpu.gpr[0] = 26;
    });
    assert_eq!(cpu.psw.cc, 0);
    assert_eq!(
        bytes(&mem, 0x818, 16),
        hex("BB1D6929E95937287FA37D129B756746")
    );
    for (op, code) in [
        (KMF, 1 << 24 | 26),
        (KMCTR, 26),
        (KM, 58),
        (KMAC, 26),
        (PCC, 58),
    ] {
        let text = if op == KMCTR {
            KMCTR_2_6_4
        } else {
            rre(op, 2, 4)
        };
        let (cpu, mem, step) = run_4(&text, 3, 1, |cpu, mem| {
            let mut block = if matches!(op, KMF | KMAC) {
                vec![0x33; 16]
            } else {
                vec![]
            };
            block.extend(encrypted(cpu));
            block.extend([0x44; 64]);
            mem.write(0x800, &block).unwrap();
            cpu.config.new_wrapping_keys();
            cpu.gpr[0] = code;
            cpu.gpr[5] = 16;
            cpu.gpr[6] = 0x5000;
        });
        assert_eq!((step, cpu.psw.cc), (Step::Executed, 1), "{op:02X} {code}");
        assert_eq!((cpu.gpr[2], cpu.gpr[4], cpu.gpr[5]), (0x3000, 0x4000, 16));
        assert_eq!(bytes(&mem, 0x3000, 16), [0; 16]);
    }
}

#[test]
fn kmf_ends_an_execution_on_a_segment() {
    // The CPU-determined amount: the least multiple of s from 16K bytes
    // on, as on the oracle: X'4001' bytes for s = 5, X'4002' for s = 3.
    for (s, len, first) in [
        (5u32, 0x8002u32, 0x4001u32),
        (3, 0x8001, 0x4002),
        (8, 0x8000, 0x4000),
    ] {
        let (cpu, _, step) = run_4(&rre(KMF, 2, 4), 3, 1, |cpu, _| {
            cpu.gpr[0] = s << 24 | 1;
            cpu.gpr[2] = 0x10000;
            cpu.gpr[4] = 0x20000;
            cpu.gpr[5] = len;
        });
        assert_eq!((step, cpu.psw.cc), (Step::Executed, 3), "{s}");
        assert_eq!(
            (cpu.gpr[2], cpu.gpr[4], cpu.gpr[5]),
            (0x10000 + first, 0x20000 + first, len - first),
            "{s}"
        );
    }
}

#[test]
fn kmctr_increments_a_register_once() {
    // R1 = R2, R2 = R3, R1 = R3 and all three the same: each register by
    // the bytes processed once, as the manual has it, with AES too
    // (Hercules leaves R3 or increments it twice with AES: H97).
    for code in [1, 18, 0x80 | 20] {
        for (r1, r3, r2) in [(4u8, 8u8, 4u8), (6, 4, 4), (6, 6, 4), (4, 4, 4)] {
            let (cpu, _, step) = run_4(&[0xB9, KMCTR, r3 << 4, r1 << 4 | r2], 3, 1, |cpu, _| {
                cpu.gpr[0] = code;
                cpu.gpr[2] = 0x3000;
                cpu.gpr[4] = 0x4000;
                cpu.gpr[5] = 0x20;
                cpu.gpr[6] = 0x5000;
                cpu.gpr[8] = 0x6000;
            });
            assert_eq!(
                (step, cpu.psw.cc),
                (Step::Executed, 0),
                "{code} {r1},{r3},{r2}"
            );
            let mut want = [0u32, 0, 0x3000, 0, 0x4000, 0x20, 0x5000, 0, 0x6000];
            for r in [r1, r2, r3] {
                want[usize::from(r)] = match r {
                    2 => 0x3020,
                    4 => 0x4020,
                    6 => 0x5020,
                    _ => 0x6020,
                };
            }
            want[usize::from(r2) + 1] = 0;
            for r in [2, 4, 5, 6, 8] {
                assert_eq!(cpu.gpr[r], want[r], "{code} {r1},{r3},{r2}: R{r}");
            }
        }
    }
}

#[test]
fn pcc_checks_t_with_the_xts_parameter() {
    // The XTS parameter function's t and XTS parameter are fetch-and-
    // store fields of one list, checked before the block is fetched: t
    // store-protected is a protection exception also when condition code
    // 2 would end the function, and on condition code 2 PER's storage
    // alteration over t alone is recognized (Hercules checks t only when
    // it stores the result: H99).
    let mut block = vec![0u8; 80];
    block[47] = 1;
    block[48..64].fill(0xFF);
    // t at X'7F0' in a block of the storage key 9, the XTS parameter at
    // X'800' in one of key 8, the PSW key 8.
    let (_, mem, step) = run_4(&rre(PCC, 0, 0), 3, 1, |cpu, mem| {
        mem.write(0x7C0, &block).unwrap();
        protected(cpu, mem, 0, 1, 0x90);
        cpu.gpr[0] = 50;
        cpu.gpr[1] = 0x7C0;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Protection));
    assert_eq!(bytes(&mem, 0x7C0, 80), block);
    let (_, mem, step) = run_4(&rre(PCC, 0, 0), 3, 1, |cpu, mem| {
        mem.write(0x7C0, &block).unwrap();
        cpu.gpr[0] = 50;
        cpu.gpr[1] = 0x7C0;
        cpu.psw = Psw::from_bytes([0x40, 0x08, 0x30, 0, 0, 0, 0x10, 0x00]);
        cpu.cr[9] = 0x2000_0000;
        (cpu.cr[10], cpu.cr[11]) = (0x7F0, 0x7FF);
    });
    assert_eq!(step, Step::ProgramInterruption(P::Per));
    assert_eq!(old_cc(&mem), 2);
    assert_eq!(bytes(&mem, 0x7C0, 80), block);
    // The XTS parameter's store is checked first: the block from X'5FC0'
    // with its key in the invalid page X'5800' and the XTS parameter at
    // X'6000', which the PSW key 8 may not store, is a protection
    // exception, not a page-translation exception (as on the oracle).
    let (_, _, step) = run_4(&rre(PCC, 0, 0), 3, 1, |cpu, mem| {
        translation(cpu, mem);
        cpu.psw = Psw::from_bytes([0x04, 0x88, 0x20, 0, 0, 0, 0x10, 0x00]);
        cpu.gpr[0] = 50;
        cpu.gpr[1] = 0x5FC0;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Protection));
    // And then the block is fetched: t's store after it.
    let (_, _, step) = run_4(&rre(PCC, 0, 0), 3, 1, |cpu, mem| {
        translation(cpu, mem);
        cpu.gpr[0] = 50;
        cpu.gpr[1] = 0x5FD0;
    });
    assert_eq!(step, Step::ProgramInterruption(P::PageTranslation));
}

#[test]
fn kmctr_stops_at_a_counter_it_may_not_fetch() {
    // The counters from X'57F0', fetch-protected from X'5800': the first
    // block is processed, then the protection exception, the registers
    // after the block (as on the oracle; `msa1probe.rs`, part `ii`).
    let (cpu, mem, step) = run_4(&KMCTR_2_6_4, 3, 1, |cpu, mem| {
        protected(cpu, mem, 0x5800, 1, 0x98);
        cpu.gpr[0] = 18;
        mem.write(0x800, &hex(AES_KEY)).unwrap();
        cpu.gpr[5] = 0x20;
        cpu.gpr[6] = 0x57F0;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Protection));
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[4], cpu.gpr[5], cpu.gpr[6]),
        (0x3010, 0x4010, 0x10, 0x5800)
    );
    assert_ne!(bytes(&mem, 0x3000, 16), [0; 16]);
    assert_eq!(bytes(&mem, 0x3010, 16), [0; 16]);
}

/// One instruction at X'1000' on the machine, with general registers 0
/// and 1 as given.
fn exec_on(cpu: &mut Cpu, mem: &MainStorage, insn: &[u8], gr0: u32, gr1: u32) -> Step {
    mem.write(0x1000, insn).unwrap();
    cpu.psw.address = 0x1000;
    cpu.gpr[0] = gr0;
    cpu.gpr[1] = gr1;
    cpu.step(mem)
}

#[test]
fn extension_4_with_aes_256_and_192() {
    // IEEE 1619's vector 10 (XTS-AES-256): PCC 52 makes the XTS parameter
    // from key 2 and the data unit's number (X'FF'), KM 52 enciphers the
    // first 64 bytes with key 1 and it, as on the oracle (part `q`); with
    // the keys wrapped as PCKMO wraps them, PCC 60 and KM 60 the same.
    let key1 = hex("2718281828459045235360287471352662497757247093699959574966967627");
    let key2 = hex("3141592653589793238462643383279502884197169399375105820974944592");
    let plain: Vec<u8> = (0..64u8).collect();
    let want = hex(
        "1C3B3A102F770386E4836C99E370CF9B EA00803F5E482357A4AE12D414A3E63B \
         5D31E276F8FE4A8D66B317F9AC683F44 680A86AC35ADFC3345BEFECB4BB188FD",
    );
    let mut tweak = vec![0u8; 16];
    tweak[0] = 0xFF;
    for (pcc, km) in [(52u32, 52u32), (60, 60)] {
        let (mut cpu, mem, _) = run_4(&[], 3, 0, |_, _| {});
        let (k1, k2) = if pcc == 60 {
            (wrapped(&cpu, 20, &key1), wrapped(&cpu, 20, &key2))
        } else {
            (key1.clone(), key2.clone())
        };
        mem.write(0x900, &[&k2[..], &tweak, &[0; 32]].concat())
            .unwrap();
        let step = exec_on(&mut cpu, &mem, &rre(PCC, 0, 0), pcc, 0x900);
        assert_eq!((step, cpu.psw.cc), (Step::Executed, 0), "{pcc}");
        let xts = bytes(&mem, 0x900 + k2.len() as u64 + 48, 16);
        mem.write(0x800, &[&k1[..], &xts].concat()).unwrap();
        mem.write(0x4000, &plain).unwrap();
        cpu.gpr[5] = 64;
        let step = exec_on(&mut cpu, &mem, &rre(KM, 2, 4), km, 0x800);
        assert_eq!((step, cpu.psw.cc), (Step::Executed, 0), "{km}");
        assert_eq!(bytes(&mem, 0x3000, 64), want, "{km}");
        assert_eq!(
            bytes(&mem, 0x800 + k1.len() as u64, 16),
            hex("9865527797CAA06AED8AE92812A7B4B2"),
            "{km}"
        );
    }
    // PCC's CMAC with AES-192 (SP 800-38B's examples, as on the oracle:
    // part `kk`), with the key encrypted (27) the same; with DEA (FIPS
    // 81's key) and its encrypted key (9) the same.
    let key = hex("8E73B0F7DA0E6452C810F32B809079E562F8EAD2522C6B7B");
    let p1 = hex(AES_P1);
    for (code, ml, want) in [
        (19u32, 0u8, "D17DDF46ADAACDE531CAC483DE7A9367"),
        (19, 128, "9E99A7BF31E710900662F65E617C5184"),
        (27, 0, "D17DDF46ADAACDE531CAC483DE7A9367"),
        (27, 128, "9E99A7BF31E710900662F65E617C5184"),
    ] {
        let (mut cpu, mem, _) = run_4(&[], 3, 0, |_, _| {});
        let k = if code == 27 {
            wrapped(&cpu, 19, &key)
        } else {
            key.clone()
        };
        mem.write(0x800, &cmac_block(ml, &p1, &[0; 16], &k))
            .unwrap();
        let step = exec_on(&mut cpu, &mem, &rre(PCC, 0, 0), code, 0x800);
        assert_eq!((step, cpu.psw.cc), (Step::Executed, 0), "{code} {ml}");
        assert_eq!(bytes(&mem, 0x818, 16), hex(want), "{code} {ml}");
    }
    for code in [1u32, 9] {
        let (mut cpu, mem, _) = run_4(&[], 3, 0, |_, _| {});
        let k = if code == 9 {
            wrapped(&cpu, 1, &K1.to_be_bytes())
        } else {
            K1.to_be_bytes().to_vec()
        };
        let block = [&[64u8, 0, 0, 0, 0, 0, 0, 0][..], &NOW[..8], &[0; 8], &k].concat();
        mem.write(0x800, &block).unwrap();
        let step = exec_on(&mut cpu, &mem, &rre(PCC, 0, 0), code, 0x800);
        assert_eq!((step, cpu.psw.cc), (Step::Executed, 0), "{code}");
        assert_eq!(bytes(&mem, 0x810, 8), hex("EB28D4AE112D5A24"), "{code}");
    }
}

#[test]
fn extension_4_odds_and_ends() {
    // KMCTR's R3 with ones in bits 0-7: zeros after it (the 24-bit mode;
    // Hercules leaves them: H94).
    let (cpu, _, step) = run_4(&KMCTR_2_6_4, 3, 1, |cpu, mem| {
        cpu.gpr[0] = 18;
        mem.write(0x800, &hex(AES_KEY)).unwrap();
        cpu.gpr[5] = 16;
        cpu.gpr[6] = 0xAB00_5000;
    });
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 0));
    assert_eq!(cpu.gpr[6], 0x5010);
    // KIMD's GHASH with a zero length accesses nothing: the parameter
    // block beyond storage, condition code 0.
    let (cpu, _, step) = run_4(&rre(KIMD, 2, 4), 3, 1, |cpu, _| {
        cpu.gpr[0] = 65;
        cpu.gpr[1] = 0xFF_FFF0;
        cpu.gpr[5] = 0;
    });
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 0));
    // PER's storage alteration over the field that counts as stored when
    // condition code 2 or 1 ends PCC: the CMAC's chaining value with ML
    // 200, an encrypted key's pattern not the machine's for the CMAC and
    // the XTS parameter (as on the oracle: parts `s` and `z`).
    for (code, ml, icv, cc) in [
        (18u32, 200u8, 0x818u32, 2u8),
        (26, 0, 0x818, 1),
        (58, 0, 0x860, 1),
    ] {
        let (_, mem, step) = run_4(&rre(PCC, 0, 0), 3, 1, |cpu, mem| {
            mem.write(0x800, &[ml]).unwrap();
            cpu.gpr[0] = code;
            cpu.psw = Psw::from_bytes([0x40, 0x08, 0x30, 0, 0, 0, 0x10, 0x00]);
            cpu.cr[9] = 0x2000_0000;
            (cpu.cr[10], cpu.cr[11]) = (icv, icv + 15);
        });
        assert_eq!(step, Step::ProgramInterruption(P::Per), "{code}");
        assert_eq!(old_cc(&mem), cc, "{code}");
    }
}

const EXTENSION_5: &str = "msa-extension-5";
const EXTENSION_7: &str = "msa-extension-7";
const PRNO: u8 = 0x3C;

/// The machine with the extensions 1 to 5, and 7 when `trng`.
fn run_6(
    text: &[u8],
    trng: bool,
    steps: usize,
    setup: impl FnOnce(&mut Cpu, &MainStorage),
) -> (Cpu, MainStorage, Step) {
    run_4(text, 3, steps, |cpu, mem| {
        cpu.facilities.insert(facility(EXTENSION_5));
        if trng {
            cpu.facilities.insert(facility(EXTENSION_7));
        }
        setup(cpu, mem);
    })
}

/// NIST's first SHA-512 case without additional input (CAVS 14.3,
/// Hash_DRBG without prediction resistance): the entropy input with the
/// nonce, the reseed's entropy input, and the second generate's bytes.
const NIST_SEED: &str = "3144e17a10c856129764f58fd8e4231020546996c0bf6cff8e91c24ee09be333\
                         b16fcb1cf0c010f31feab733588b8e04";
const NIST_RESEED: &str = "a0b3584c2c8412f618406834404d1eb0ce999ba28966054d7e497e0db608b967";
const NIST_BITS: &str = "efa35dd0362adb7626456b36fac74d3c28d01d926420275a28bea9c9dd7547c1\
                         5e7931852ac1277076567535239c1f429c7f75cf74c2267deb6a3e596cf32615";

#[test]
fn prno_queries_and_special_conditions() {
    // The query: 0 and 3 with extension 5, 112 and 114 with 7 besides; the
    // registers' fields checked for it too, GR0's bit 24 and bits 0-23
    // ignored; the instruction's bits 16-23 ignored.
    for (trng, word) in [
        (false, "90000000 00000000 00000000 00000000"),
        (true, "90000000 00000000 00000000 0000A000"),
    ] {
        for gr0 in [0, 0x80, 0xFFFF_FF00] {
            let (cpu, mem, step) = run_6(&[0xB9, PRNO, 0xFF, 0x24], trng, 1, |cpu, _| {
                cpu.gpr[0] = gr0
            });
            assert_eq!((step, cpu.psw.cc), (Step::Executed, 0), "{gr0:X}");
            assert_eq!(bytes(&mem, 0x800, 16), hex(word));
        }
    }
    let spec = Step::ProgramInterruption(P::Specification);
    for (code, r1, r2) in [
        (0u32, 3u8, 4u8),
        (0, 0, 4),
        (0, 2, 5),
        (0, 2, 0),
        (3, 1, 4),
        (0x83, 2, 7),
        (114, 2, 0),
        (112, 5, 4),
    ] {
        let (_, _, step) = run_6(&rre(PRNO, r1, r2), true, 1, |cpu, _| cpu.gpr[0] = code);
        assert_eq!(step, spec, "{code} {r1},{r2}");
    }
    for code in [1, 2, 4, 111, 113, 115, 127] {
        let (_, _, step) = run_6(&rre(PRNO, 2, 4), true, 1, |cpu, _| cpu.gpr[0] = code);
        assert_eq!(step, spec, "{code}");
    }
    // Without extension 7 its codes are uninstalled; without extension 5
    // PRNO is an operation exception.
    for code in [112, 114] {
        let (_, _, step) = run_6(&rre(PRNO, 2, 4), false, 1, |cpu, _| cpu.gpr[0] = code);
        assert_eq!(step, spec, "{code}");
    }
    let (_, _, step) = run_4(&rre(PRNO, 2, 4), 3, 1, |cpu, _| cpu.gpr[0] = 0);
    assert_eq!(step, Step::ProgramInterruption(P::Operation));
    // The seed's second operand: 512 bytes at most; bit 24 with the other
    // codes is no modifier, and their R2 + 1 no seed length.
    let (cpu, _, step) = run_6(&rre(PRNO, 2, 4), true, 1, |cpu, _| {
        cpu.gpr[0] = 0x83;
        cpu.gpr[5] = 512;
    });
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 0));
    let (_, _, step) = run_6(&rre(PRNO, 2, 4), true, 1, |cpu, _| {
        cpu.gpr[0] = 0x83;
        cpu.gpr[5] = 513;
    });
    assert_eq!(step, spec);
    // The generate's R2 + 1 is no seed length: a block that is not
    // instantiated is its data exception.
    let (_, _, step) = run_6(&rre(PRNO, 2, 4), true, 1, |cpu, _| {
        cpu.gpr[0] = 3;
        cpu.gpr[5] = 600;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Data));
    for code in [0x80 | 112, 0x80 | 114] {
        let (cpu, _, step) = run_6(&rre(PRNO, 2, 4), true, 1, |cpu, _| {
            cpu.gpr[0] = code;
            cpu.gpr[3] = 0;
            cpu.gpr[5] = 600;
        });
        assert_eq!((step, cpu.psw.cc), (Step::Executed, 0), "{code:X}");
    }
    // The ratio: 192 to 32, as on the oracle.
    let (_, mem, _) = run_6(&rre(PRNO, 2, 4), true, 1, |cpu, _| cpu.gpr[0] = 112);
    assert_eq!(bytes(&mem, 0x800, 8), hex("000000C0 00000020"));
}

#[test]
fn prno_drng_by_nist() {
    // Seed (instantiate) with the entropy input and the nonce, seed again
    // (reseed), generate 256 bytes twice: the second's are NIST's (its
    // first 64 bytes here). The reserved bytes 0-3 kept, 16 and 128 zero;
    // R2 and R2 + 1 as they were; R1 kept, R1 + 1 zero.
    let text = [
        &rre(PRNO, 2, 4)[..],
        &[0x41, 0x40, 0x41, 0x00], // LA 4,X'4100'
        &[0x41, 0x50, 0x00, 0x20], // LA 5,32
        &rre(PRNO, 2, 4),
        &[0x41, 0x00, 0x00, 0x03], // LA 0,3
        &rre(PRNO, 2, 4),
        &[0x41, 0x30, 0x01, 0x00], // LA 3,256
        &rre(PRNO, 2, 4),
    ]
    .concat();
    let (cpu, mem, step) = run_6(&text, false, 8, |cpu, mem| {
        let mut block = vec![0u8; 240];
        block[..4].copy_from_slice(&[0xFF; 4]);
        block[16] = 0xFF;
        block[128] = 0xFF;
        mem.write(0x800, &block).unwrap();
        mem.write(0x4000, &hex(NIST_SEED)).unwrap();
        mem.write(0x4100, &hex(NIST_RESEED)).unwrap();
        cpu.gpr[0] = 0x83;
        cpu.gpr[3] = 256;
        cpu.gpr[5] = 48;
    });
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 0));
    assert_eq!(bytes(&mem, 0x3000, 64), hex(NIST_BITS));
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]),
        (0x3000, 0, 0x4100, 32)
    );
    let block = bytes(&mem, 0x800, 240);
    assert_eq!(
        &block[..16],
        &hex("FFFFFFFF 00000003 00000000 00000200")[..]
    );
    assert_eq!((block[16], block[128]), (0, 0));
}

/// An instantiated parameter block: the reseed counter 1, the stream
/// bytes 5, V and C of bytes.
fn drng_block() -> Vec<u8> {
    let mut b = vec![0u8; 240];
    b[7] = 1;
    b[15] = 5;
    for (i, byte) in b.iter_mut().enumerate().take(128).skip(17) {
        *byte = i as u8;
    }
    for (i, byte) in b.iter_mut().enumerate().skip(129) {
        *byte = (i as u8).wrapping_mul(3);
    }
    b
}

#[test]
fn prno_generate() {
    use ferrite_arch::msa::drng::State;
    let block: [u8; 240] = drng_block().try_into().unwrap();
    let state = State::from_block(&block);
    // 100 bytes: blocks 0 and 1, the second's leftmost 36 bytes; V and
    // the counter after it; the stream bytes 105.
    let (cpu, mem, step) = run_6(&rre(PRNO, 2, 4), false, 1, |cpu, mem| {
        mem.write(0x800, &block).unwrap();
        cpu.gpr[0] = 3;
        cpu.gpr[3] = 100;
    });
    assert_eq!((step, cpu.psw.cc, cpu.gpr[3]), (Step::Executed, 0, 0));
    assert_eq!(bytes(&mem, 0x3000, 64), state.output(0));
    assert_eq!(bytes(&mem, 0x3040, 36), state.output(1)[..36]);
    let mut want = state;
    want.stream = 105;
    want.finish();
    assert_eq!(
        State::from_block(&bytes(&mem, 0x800, 240).try_into().unwrap()),
        want
    );
    // The length zero: V and the counter all the same, nothing stored.
    let (cpu, mem, _) = run_6(&rre(PRNO, 2, 4), false, 1, |cpu, mem| {
        mem.write(0x800, &block).unwrap();
        cpu.gpr[0] = 3;
        cpu.gpr[3] = 0;
    });
    let mut want = state;
    want.finish();
    assert_eq!(cpu.psw.cc, 0);
    assert_eq!(
        State::from_block(&bytes(&mem, 0x800, 240).try_into().unwrap()),
        want
    );
    assert_eq!(bytes(&mem, 0x3000, 4), [0; 4]);
    // Not instantiated: the general-operand data exception, suppressed,
    // the length zero too.
    for len in [64, 0] {
        let (cpu, mem, step) = run_6(&rre(PRNO, 2, 4), false, 1, |cpu, _| {
            cpu.gpr[0] = 3;
            cpu.gpr[3] = len;
        });
        assert_eq!(step, Step::ProgramInterruption(P::Data), "{len}");
        assert_eq!((cpu.gpr[3], bytes(&mem, 0x800, 16)), (len, vec![0; 16]));
    }
    // PER storage alteration over the first operand's rightmost window of
    // 8K bytes: the execution ends after it, condition code 3, the stream
    // bytes counted, V and the counter not.
    let (cpu, mem, step) = run_6(&rre(PRNO, 2, 4), false, 1, |cpu, mem| {
        mem.write(0x800, &block).unwrap();
        cpu.gpr[0] = 3;
        cpu.gpr[2] = 0x10000;
        cpu.gpr[3] = 0x2000;
        cpu.psw = Psw::from_bytes([0x40, 0x08, 0x30, 0, 0, 0, 0x10, 0x00]);
        cpu.cr[9] = 0x2000_0000;
        (cpu.cr[10], cpu.cr[11]) = (0x11000, 0x11FFF);
    });
    assert_eq!(step, Step::ProgramInterruption(P::Per));
    assert_eq!((old_cc(&mem), cpu.gpr[3]), (3, 0x1000));
    let mut want = state;
    want.stream = 5 + 0x1000;
    assert_eq!(
        State::from_block(&bytes(&mem, 0x800, 240).try_into().unwrap()),
        want
    );
    // Its left window store-protected: the right one stored, then the
    // protection exception, the registers and the stream bytes past it.
    let (cpu, mem, step) = run_6(&rre(PRNO, 2, 4), false, 1, |cpu, mem| {
        protected(cpu, mem, 0x10000, 1, 0x90);
        mem.write(0x800, &block).unwrap();
        cpu.gpr[0] = 3;
        cpu.gpr[2] = 0x10000;
        cpu.gpr[3] = 0x2000;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Protection));
    assert_eq!(cpu.gpr[3], 0x1000);
    assert_eq!(bytes(&mem, 0x11000, 64), state.output(64));
    let mut want = state;
    want.stream = 5 + 0x1000;
    assert_eq!(
        State::from_block(&bytes(&mem, 0x800, 240).try_into().unwrap()),
        want
    );
    // The parameter block store-protected: protection before anything,
    // the first operand as it was.
    let (cpu, mem, step) = run_6(&rre(PRNO, 2, 4), false, 1, |cpu, mem| {
        protected(cpu, mem, 0x800, 1, 0x90);
        mem.write(0x800, &block).unwrap();
        cpu.gpr[0] = 3;
        cpu.gpr[3] = 64;
    });
    assert_eq!(
        (step, cpu.gpr[3]),
        (Step::ProgramInterruption(P::Protection), 64)
    );
    assert_eq!(bytes(&mem, 0x3000, 64), [0; 64]);
    // DAT with page 11 (X'5800') invalid: in the rightmost window the
    // page-translation exception, nothing changed (the block's byte 16
    // as it was); in the window left of one stored, the end of the
    // execution with condition code 3, R1 + 1 and the stream bytes past
    // the stored window, V and the counter as they were.
    let mut marked = block;
    marked[16] = 0xFF;
    let (cpu, mem, step) = run_6(&rre(PRNO, 2, 4), false, 1, |cpu, mem| {
        translation(cpu, mem);
        mem.write(0x800, &marked).unwrap();
        cpu.gpr[0] = 3;
        cpu.gpr[2] = 0x5800;
        cpu.gpr[3] = 64;
    });
    assert_eq!(
        (step, cpu.gpr[3]),
        (Step::ProgramInterruption(P::PageTranslation), 64)
    );
    assert_eq!(bytes(&mem, 0x800, 240), marked);
    let (cpu, mem, step) = run_6(&rre(PRNO, 2, 4), false, 1, |cpu, mem| {
        translation(cpu, mem);
        mem.write(0x800, &block).unwrap();
        cpu.gpr[0] = 3;
        cpu.gpr[2] = 0x5800;
        cpu.gpr[3] = 0x1800;
    });
    assert_eq!((step, cpu.psw.cc, cpu.gpr[3]), (Step::Executed, 3, 0x800));
    assert_eq!(bytes(&mem, 0x6000, 64), state.output(32));
    let mut want = state;
    want.stream = 5 + 0x1000;
    assert_eq!(
        State::from_block(&bytes(&mem, 0x800, 240).try_into().unwrap()),
        want
    );
}

#[test]
fn prno_trng() {
    // Both operands, left to right; the address registers' bits 0-7 as
    // they were; the bytes the configuration's, the same on a second
    // machine with the same seed.
    let run = || {
        run_6(&rre(PRNO, 2, 4), true, 1, |cpu, _| {
            cpu.gpr[0] = 114;
            cpu.gpr[2] = 0xAB00_3000;
            cpu.gpr[3] = 300;
            cpu.gpr[4] = 0xCD00_4000;
            cpu.gpr[5] = 50;
        })
    };
    let (cpu, mem, step) = run();
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 0));
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]),
        (0xAB00_312C, 0, 0xCD00_4032, 0)
    );
    let raw = bytes(&mem, 0x3000, 300);
    assert_ne!(raw, vec![0; 300]);
    assert_ne!(bytes(&mem, 0x4000, 50), vec![0; 50]);
    let (_, mem2, _) = run();
    assert_eq!(bytes(&mem2, 0x3000, 300), raw);
    // In the ratio: PER over the first operand's second unit of 192 bytes
    // ends the execution after it, with condition code 3: 384 raw bytes
    // and 64 conditioned stored.
    let (cpu, mem, step) = run_6(&rre(PRNO, 2, 4), true, 1, |cpu, _| {
        cpu.gpr[0] = 114;
        cpu.gpr[3] = 1000;
        cpu.gpr[5] = 1000;
        cpu.psw = Psw::from_bytes([0x40, 0x08, 0x30, 0, 0, 0, 0x10, 0x00]);
        cpu.cr[9] = 0x2000_0000;
        (cpu.cr[10], cpu.cr[11]) = (0x3100, 0x3100);
    });
    assert_eq!(step, Step::ProgramInterruption(P::Per));
    assert_eq!(old_cc(&mem), 3);
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]),
        (0x3180, 1000 - 384, 0x4040, 1000 - 64)
    );
    // An operand store-protected from X'3800': the units before it
    // stored, the registers past them, the protection exception.
    let (cpu, _, step) = run_6(&rre(PRNO, 2, 4), true, 1, |cpu, mem| {
        protected(cpu, mem, 0x3800, 1, 0x90);
        cpu.gpr[0] = 114;
        cpu.gpr[3] = 0x1000;
        cpu.gpr[5] = 0;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Protection));
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3]),
        (0x3000 + 192 * 10, 0x1000 - 192 * 10)
    );
    // Store-protected from its first byte: the protection exception and
    // nothing else, the registers not written (no PER event for them).
    let (cpu, mem, step) = run_6(&rre(PRNO, 2, 4), true, 1, |cpu, mem| {
        protected(cpu, mem, 0x3000, 1, 0x90);
        cpu.psw = Psw::from_bytes([0x40, 0x88, 0x30, 0, 0, 0, 0x10, 0x00]);
        cpu.gpr[0] = 114;
        cpu.gpr[3] = 64;
        cpu.gpr[5] = 0;
        cpu.cr[9] = 0x1000_FFFF;
    });
    assert_eq!(step, Step::ProgramInterruption(P::Protection));
    assert_eq!(mem.read_u16(142).unwrap(), 0x0004);
    assert_eq!((cpu.gpr[2], cpu.gpr[3]), (0x3000, 64));
    // DAT with page 11 (X'5800') invalid, PER storage alteration over the
    // second operand's bytes before it: the first operand's unit stored,
    // then the second's page-translation exception, which ends the
    // execution with condition code 3 and no PER event, for nothing in
    // the area was stored.
    let (cpu, _, step) = run_6(&rre(PRNO, 2, 4), true, 1, |cpu, mem| {
        translation(cpu, mem);
        cpu.psw = Psw::from_bytes([0x44, 0x08, 0x20, 0, 0, 0, 0x10, 0x00]);
        cpu.gpr[0] = 114;
        (cpu.gpr[2], cpu.gpr[3]) = (0x3000, 192);
        (cpu.gpr[4], cpu.gpr[5]) = (0x57F0, 32);
        cpu.cr[9] = 0x2000_0000;
        (cpu.cr[10], cpu.cr[11]) = (0x57F0, 0x57FF);
    });
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 3));
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]),
        (0x30C0, 0, 0x57F0, 32)
    );
    // The lengths zero: condition code 0, nothing accessed.
    let (cpu, _, step) = run_6(&rre(PRNO, 2, 4), true, 1, |cpu, _| {
        cpu.gpr[0] = 114;
        cpu.gpr[2] = 0xFF_FFF0;
        cpu.gpr[3] = 0;
        cpu.gpr[5] = 0;
    });
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 0));
}

#[test]
fn prno_wraps_at_16m() {
    // With 16M bytes of storage: operands that cross the top of the
    // 24-bit addresses go on at zero; TRNG's address registers keep their
    // bits 0-7, the generate's R1 is not changed.
    use ferrite_arch::msa::drng::State;
    let mem = MainStorage::new(16 * 1024 * 1024);
    mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    for f in [MSA, EXTENSION_1, EXTENSION_2, EXTENSION_5, EXTENSION_7] {
        cpu.facilities.insert(facility(f));
    }
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0x00, 0x08, 0x30, 0, 0, 0, 0x10, 0x00]);
    (cpu.gpr[2], cpu.gpr[3]) = (0xABFF_FFF0, 32);
    (cpu.gpr[4], cpu.gpr[5]) = (0xCD00_3FC0, 0x80);
    let step = exec_on(&mut cpu, &mem, &rre(PRNO, 2, 4), 114, 0x800);
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 0));
    assert_eq!(
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]),
        (0xAB00_0010, 0, 0xCD00_4040, 0)
    );
    assert_ne!(bytes(&mem, 0xFF_FFF0, 16), [0; 16]);
    assert_ne!(bytes(&mem, 0, 16), [0; 16]);
    let block: [u8; 240] = drng_block().try_into().unwrap();
    let state = State::from_block(&block);
    mem.write(0x800, &block).unwrap();
    (cpu.gpr[2], cpu.gpr[3]) = (0x12FF_FFC0, 128);
    let step = exec_on(&mut cpu, &mem, &rre(PRNO, 2, 4), 3, 0x800);
    assert_eq!((step, cpu.psw.cc), (Step::Executed, 0));
    assert_eq!((cpu.gpr[2], cpu.gpr[3]), (0x12FF_FFC0, 0));
    assert_eq!(bytes(&mem, 0xFF_FFC0, 64), state.output(0));
    assert_eq!(bytes(&mem, 0, 64), state.output(1));
}
