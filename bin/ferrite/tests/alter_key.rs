//! `alter key` (D268), the counterpart of `display key`: the operator sets
//! the storage keys of 2K blocks with every CPU stopped, the reference and
//! change bits too (GA22-7000-10 p. 12-2), and a CPU that used the blocks
//! before finds the new keys when it is started again.

#[path = "common/scratch.rs"]
mod scratch;

use scratch::Scratch;
use std::path::Path;
use std::sync::mpsc::channel;
use std::thread;
use std::time::{Duration, Instant};

use ferrite::console::{Action, execute, load_by};
use ferrite::inprocess::Direct;
use ferrite::{PoweredOn, power_on_reset};
use ferrite_arch_s370::RunState;
use ferrite_se::config::CpcDirectory;

/// The word that the program counts in, in the block at X'800'.
const COUNT: u64 = 0x800;
/// The interruption code of the program old PSW, in the BC mode.
const PROGRAM_CODE: u64 = 0x2A;
const PROTECTION: u16 = 4;

/// A CPC directory: `cpus` CPUs, 1 MiB, `more` lines of `cpc.toml`, and a
/// program with the PSW key 1 that counts in storage at X'800'. The
/// program new PSW is a disabled wait.
fn cpc(name: &str, cpus: u16, more: &str) -> (Scratch, CpcDirectory) {
    let d = Scratch::new(&format!("alter-key-{name}"));
    std::fs::create_dir_all(d.join("iocds")).unwrap();
    std::fs::create_dir_all(d.join("profiles/load")).unwrap();
    let write = |path: &str, text: &[u8]| std::fs::write(d.join(path), text).unwrap();
    write(
        "cpc.toml",
        format!(
            "name = \"ALTERKEY\"\nmodel = \"3033\"\nstorage = 1\ncpus = {cpus}\n{more}\n\
             [tn3270]\nport = 0\nbind = \"127.0.0.1\"\n"
        )
        .as_bytes(),
    );
    write(
        "iocds/A0.iocp",
        b"         ID    MSG1='ALTER KEY'\n\
          \x20        CHPID PATH=((00,0,0)),TYPE=BY\n\
          \x20        CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X\n\
          \x20              UNITADD=((0C,1))\n\
          \x20        IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000\n",
    );
    write("profiles/load/default.toml", b"ldipl = \"prog.txt\"\n");
    write("prog.txt", b"psw.bin 0x0\nnew.bin 0x68\ncode.bin 0x200\n");
    // BC mode, disabled, the key 1, X'200'.
    write("psw.bin", &[0x00, 0x10, 0, 0, 0, 0, 0x02, 0x00]);
    write("new.bin", &[0x00, 0x02, 0, 0, 0, 0, 0x0F, 0xFF]);
    #[rustfmt::skip]
    write("code.bin", &[
        0x41, 0x11, 0x00, 0x01, // LA 1,1(1)
        0x50, 0x10, 0x08, 0x00, // ST 1,X'800'
        0x47, 0xF0, 0x02, 0x00, // B  X'200'
    ]);
    let dir = CpcDirectory::open(Path::new(&d)).unwrap();
    (d, dir)
}

/// A command at the prompt: its message.
fn command(on: &mut PoweredOn, dir: &CpcDirectory, line: &str) -> Result<String, String> {
    let mut cpc = Direct::new(on, dir);
    match execute(&mut cpc, dir, "default", line)? {
        Action::Continue(Some(m)) => Ok(m.to_string()),
        Action::Load(order) => Ok(load_by(&mut cpc, &order)?.0.to_string()),
        other => panic!("{line}: {other:?}"),
    }
}

/// Waits until `there` holds of the CPC.
fn until(on: &PoweredOn, what: &str, there: impl Fn(&PoweredOn) -> bool) {
    let end = Instant::now() + Duration::from_secs(30);
    while !there(on) {
        assert!(Instant::now() < end, "{what}");
        thread::sleep(Duration::from_millis(1));
    }
}

/// Every CPU of `cpus` counts, is stopped, and is started again after its
/// blocks have other keys, with no SET STORAGE KEY of any CPU: what it
/// kept of them is not used, neither for the store nor for the fetch of
/// its instructions.
fn new_keys_at_the_next_start(cpus: u16) {
    let (d, dir) = cpc(&format!("start-{cpus}"), cpus, "");
    let mut on = power_on_reset(&dir, "default", channel().0).unwrap();
    for (block, key, told) in [
        (
            "800",
            "20",
            "000800 key 2, fetch protection 0, reference 0, change 0",
        ),
        (
            "0",
            "28",
            "000000 key 2, fetch protection 1, reference 0, change 0",
        ),
    ] {
        command(&mut on, &dir, "load clear stop").unwrap();
        let m = command(&mut on, &dir, "ak 800 10").unwrap();
        assert_eq!(
            m,
            "FE0323I 000800 key 1, fetch protection 0, reference 0, change 0"
        );
        for cpu in 0..cpus {
            command(
                &mut on,
                &dir,
                &format!("alter psw 0010000000000200 cpu {cpu}"),
            )
            .unwrap();
            command(&mut on, &dir, &format!("start {cpu}")).unwrap();
        }
        let steps = |on: &PoweredOn, cpu| on.machine.with_cpu(cpu, |c, _| c.gpr[1]);
        for cpu in 0..cpus {
            until(&on, "the CPU counts", |on| steps(on, cpu) > 10_000);
        }
        let e = command(&mut on, &dir, "alter key 800 20").unwrap_err();
        assert_eq!(
            e,
            "CPU 0 is not stopped: alter needs every CPU stopped (stop)"
        );
        command(&mut on, &dir, "stop").unwrap();
        for cpu in 0..cpus {
            until(&on, "the CPU stops", |on| {
                on.machine.with_cpu(cpu, |c, _| c.state) == RunState::Stopped
            });
        }
        assert_eq!(
            on.machine.mem.key(COUNT).unwrap().to_byte(),
            0x16,
            "referenced and changed"
        );
        let m = command(&mut on, &dir, &format!("alter key {block} {key}")).unwrap();
        assert_eq!(m, format!("FE0323I {told}"));
        for cpu in 0..cpus {
            on.machine.mem.write_u16(PROGRAM_CODE, 0).unwrap();
            let count = on.machine.mem.read_u32(COUNT).unwrap();
            command(&mut on, &dir, &format!("start {cpu}")).unwrap();
            until(&on, "the CPU waits", |on| {
                on.machine.with_cpu(cpu, |c, _| c.psw.wait)
            });
            let code = on.machine.mem.read_u16(PROGRAM_CODE).unwrap();
            assert_eq!(code, PROTECTION, "CPU {cpu}, block {block}");
            assert_eq!(on.machine.mem.read_u32(COUNT).unwrap(), count);
        }
    }
    drop(on);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn one_cpu_finds_the_new_keys_at_its_next_start() {
    new_keys_at_the_next_start(1);
}

#[test]
fn two_cpus_find_the_new_keys_at_their_next_start() {
    new_keys_at_the_next_start(2);
}

/// The keys of the 2K blocks from `at`, as `display key` reads them.
fn keys(on: &PoweredOn, at: u64, n: u64) -> Vec<u8> {
    (0..n)
        .map(|i| on.machine.mem.key(at + 2048 * i).unwrap().to_byte())
        .collect()
}

/// A key for each block from the one that holds the address; one that is
/// refused alters none.
#[test]
fn a_key_for_each_block_or_none() {
    let (d, dir) = cpc("blocks", 1, "");
    let mut on = power_on_reset(&dir, "default", channel().0).unwrap();
    command(&mut on, &dir, "load clear stop").unwrap();
    let m = command(&mut on, &dir, "ak 20A01 f8 36 02").unwrap();
    assert_eq!(
        m,
        "FE0323I 020800 key F, fetch protection 1, reference 0, change 0\n        \
         021000 key 3, fetch protection 0, reference 1, change 1\n        \
         021800 key 0, fetch protection 0, reference 0, change 1"
    );
    assert_eq!(keys(&on, 0x20000, 5), [0, 0xF8, 0x36, 0x02, 0]);
    let shown = command(&mut on, &dir, "dk 20800.1800").unwrap();
    assert_eq!(
        shown.split_once(' ').unwrap().1,
        m.split_once(' ').unwrap().1
    );
    // The last block of the 1 MiB, and one beyond it.
    let e = command(&mut on, &dir, "ak FF800 50 60").unwrap_err();
    assert_eq!(e, "100000: beyond storage; nothing altered");
    let e = command(&mut on, &dir, "ak FFFFFFFF 50 60").unwrap_err();
    assert_eq!(e, "FFFFF800: beyond storage; nothing altered");
    assert_eq!(keys(&on, 0xFF800, 1), [0]);
    command(&mut on, &dir, "ak FF800 50").unwrap();
    assert_eq!(keys(&on, 0xFF800, 1), [0x50]);
    // 32 keys at most.
    command(&mut on, &dir, &format!("ak 40000{}", " 10".repeat(32))).unwrap();
    assert_eq!(keys(&on, 0x40000, 33)[31..], [0x10, 0]);
    let e = command(&mut on, &dir, &format!("ak 40000{}", " 20".repeat(33))).unwrap_err();
    assert_eq!(e, "1 to 32 keys");
    assert_eq!(keys(&on, 0x40000, 1), [0x10]);
    drop(on);
    let _ = std::fs::remove_dir_all(d);
}

/// With the storage-key 4K-byte block (GA22-7000-10 p. 3-7) one key sets
/// its whole 4K block; two for one block are its halves, whose access key
/// and fetch protection are the same.
#[test]
fn one_key_for_a_4k_block() {
    let more = "facilities = [\"storage-key-4k-byte-block\"]\n";
    let (d, dir) = cpc("single", 1, more);
    let mut on = power_on_reset(&dir, "default", channel().0).unwrap();
    command(&mut on, &dir, "load clear stop").unwrap();
    let m = command(&mut on, &dir, "ak 21800 F8").unwrap();
    assert!(m.starts_with("FE0323I 021000 key F, "), "{m}");
    assert!(m.contains("\n        021800 key F, "), "{m}");
    assert_eq!(keys(&on, 0x20800, 4), [0, 0xF8, 0xF8, 0]);
    // Blocks of their own on both sides of a boundary.
    command(&mut on, &dir, "ak 21800 10 20").unwrap();
    assert_eq!(keys(&on, 0x20800, 6), [0, 0x10, 0x10, 0x20, 0x20, 0]);
    // The halves as `display key` can show them.
    command(&mut on, &dir, "ak 21000 34 32").unwrap();
    assert_eq!(keys(&on, 0x21000, 2), [0x34, 0x32]);
    for (line, why) in [
        ("ak 21000 30 40", "30 and 40"),
        ("ak 20800 00 30 38", "30 and 38"),
    ] {
        let e = command(&mut on, &dir, line).unwrap_err();
        let why = format!("021000: {why} for one 4K block, which has one key; nothing altered");
        assert_eq!(e, why, "{line}");
    }
    assert_eq!(keys(&on, 0x20800, 3), [0, 0x34, 0x32]);
    drop(on);
    let _ = std::fs::remove_dir_all(d);
}
