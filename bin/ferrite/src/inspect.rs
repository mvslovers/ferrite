//! The operator's look into the machine (D63): `display` of storage,
//! storage keys and a CPU's registers, `store status`, and `dump` of all
//! of storage with the CPUs' states. As the 370 consoles and the SE have
//! it (GA22-7011-4, p. 21; GC38-0607-01, pp. 12-2 to 12-8): one verb with
//! facility words. `display` and `dump` pause every CPU at an instruction
//! boundary, so that storage and registers belong together, and change
//! nothing: no reference or change bit, no TLB entry. `alter storage`
//! (D75) stores bytes and `alter key` (D268) sets storage keys, with every
//! CPU stopped.

use std::io::Write;
use std::path::Path;

use ferrite_arch_s370::display::{Snapshot, prefixed, real_of_virtual};
use ferrite_arch_s370::{RegisterSet, RunState};
use ferrite_command::inspect::{STORAGE_MOST, shown};
use ferrite_control::{Altered, CpuState, KeyLine, Space, StorageEnd, StorageLine};
use ferrite_mem::{MainStorage, StorageKey};
use ferrite_se::config::CpcDirectory;

use crate::PoweredOn;
use crate::message::{Message, number};
use crate::orders::{self, Wait};

/// The most bytes one display of storage gives an order of the control
/// connection: the SE API's `displayStorage` (D229 step 3b), in one pause
/// of the CPUs.
const ORDER_MOST: u32 = 0x10000;
/// The most bytes whose keys one `display key` shows.
const KEY_MOST: u32 = 0x10000;
/// The size of the block a storage key protects (S/370, also with 4K
/// pages).
const KEY_BLOCK: u64 = 2048;

/// Refused unless every CPU of `cpus` is stopped, as an alter of what they
/// share needs it. The SE knows the refusal by "is not stopped: "
/// (`alter_refused` in crates/se-server/src/cpc/display.rs).
fn all_stopped(cpus: &[Snapshot]) -> Result<(), String> {
    match cpus.iter().find(|s| s.state != RunState::Stopped) {
        None => Ok(()),
        Some(s) => Err(format!(
            "CPU {:X} is not stopped: alter needs every CPU stopped ({})",
            s.address,
            how_to_stop(s.state)
        )),
    }
}

/// The CPU's state in one word: operating, wait, disabled_wait, stopped,
/// load (an IPL in progress or failed), check_stop (D118).
pub fn state_word(s: &Snapshot) -> &'static str {
    orders::state(s.state, &s.psw).word()
}

/// How the operator stops a CPU in the state `state`: `stop`, or out of
/// the check-stop state, where the stop key is not effective, a CPU reset
/// (GA22-7000-10 pp. 4-3, 11-11; D118).
fn how_to_stop(state: RunState) -> &'static str {
    match state {
        RunState::CheckStop => "it is in the check-stop state: reset normal",
        _ => "stop",
    }
}

/// A CPU's state as the control interface gives it (D224).
pub fn cpu_state(s: &Snapshot) -> CpuState {
    CpuState {
        address: s.address,
        state: orders::state(s.state, &s.psw),
        psw: s.psw.to_bytes(),
        prefix: s.prefix,
        gpr: s.gpr,
        cr: s.cr,
        fpr: s.fpr,
        afp: s.afp,
        fpc: s.fpc,
        cpu_timer: s.cpu_timer,
        clock_comparator: s.clock_comparator,
        tod: s.tod,
        cpu_id: s.cpu_id,
    }
}

/// The real and absolute address of `at` in `space`, by the CPU `s`.
fn translated(
    mem: &MainStorage,
    s: &Snapshot,
    space: Space,
    at: u32,
) -> Result<(Option<u32>, u64), String> {
    Ok(match space {
        Space::Absolute => (None, u64::from(at)),
        Space::Real => (None, prefixed(s.prefix, at)),
        Space::Virtual => {
            let real = real_of_virtual(
                mem,
                s.cr[0],
                s.cr[1],
                s.prefix,
                at,
                s.extended_real_addressing,
            )
            .map_err(|e| e.to_string())?;
            (Some(real), prefixed(s.prefix, real))
        }
    })
}

/// Storage of `space` from `address` for `length` bytes, at most
/// `ORDER_MOST`, in whole lines of sixteen bytes, real and virtual
/// addresses by the CPU at `cpu` (D63): the CPUs paused, nothing changed.
/// A virtual address without a real one ends the lines.
pub fn storage(
    on: &PoweredOn,
    wait: &Wait,
    space: Space,
    address: u32,
    length: u32,
    cpu: u16,
) -> Result<(Vec<StorageLine>, Option<StorageEnd>), String> {
    let cpu = orders::cpu_address(on, cpu)?;
    if length == 0 || length > ORDER_MOST {
        return Err(format!("the length is 1 to {ORDER_MOST:X}"));
    }
    // Whole lines of sixteen bytes; a line is within one page.
    let first = address & !15;
    let end = address.saturating_add(length).saturating_add(15) & !15;
    wait.paused(&on.machine, |cpus, mem| {
        let s = &cpus[usize::from(cpu)];
        let mut lines = Vec::new();
        let mut at = first;
        while at < end {
            let (real, absolute) = match translated(mem, s, space, at) {
                Ok(t) => t,
                Err(reason) => {
                    return (
                        lines,
                        Some(StorageEnd {
                            address: at,
                            reason,
                        }),
                    );
                }
            };
            let mut b = [0u8; 16];
            lines.push(StorageLine {
                address: at,
                real,
                absolute,
                bytes: mem.read(absolute, &mut b).is_ok().then_some(b),
            });
            at += 16;
        }
        (lines, None)
    })
}

/// The smallest page of S/370 (2K): within it a real or virtual address
/// maps to consecutive absolute addresses, as the prefix area (4K) and
/// both page sizes are multiples of it.
const ALTER_PIECE: u32 = 2048;

/// Stores `data` from `address` of `space` (D63's grammar), real
/// addresses by the prefix of the CPU at `cpu`, virtual ones by
/// its CR0 and CR1, as `display storage`. Only with every CPU stopped;
/// not subject to key or low-address protection. Every address is mapped
/// before a byte is stored, so an alter that fails changes nothing. The
/// manual leaves the rest to the model (GA22-7000-10 p. 12-2 names the
/// stopped state and the addresses only): the keys stay as they are, the
/// writes reach the CPUs' decoded instructions as any store does, and
/// every CPU's TLB is cleared after it, so that the CPUs see storage as
/// altered when they start. The pieces stored, each within a 2K page.
pub fn alter_storage(
    on: &PoweredOn,
    wait: &Wait,
    space: Space,
    address: u32,
    data: &[u8],
    cpu: u16,
) -> Result<Vec<Altered>, String> {
    let cpu = orders::cpu_address(on, cpu)?;
    if data.is_empty() {
        return Err("no bytes to alter".into());
    }
    if data.len() as u32 > STORAGE_MOST {
        return Err(format!("at most {STORAGE_MOST:X} bytes"));
    }
    let Some(last) = address.checked_add(data.len() as u32 - 1) else {
        return Err("the bytes go past the end of the address space".into());
    };
    let altered = wait.paused(&on.machine, |cpus, mem| {
        all_stopped(cpus)?;
        let s = &cpus[usize::from(cpu)];
        let mut pieces = Vec::new();
        let mut at = address;
        while at <= last {
            let n = (ALTER_PIECE - at % ALTER_PIECE).min(last - at + 1);
            let (real, absolute) = translated(mem, s, space, at)
                .map_err(|e| format!("{at:06X}: {e}; nothing altered"))?;
            if absolute + u64::from(n) > mem.size() {
                return Err(format!(
                    "{}: beyond storage; nothing altered",
                    shown(space, at, real, absolute)
                ));
            }
            pieces.push(Altered {
                address: at,
                real,
                absolute,
                count: n,
            });
            match at.checked_add(n) {
                Some(next) => at = next,
                None => break,
            }
        }
        let mut from = 0usize;
        for p in &pieces {
            let n = p.count as usize;
            mem.write(p.absolute, &data[from..from + n])
                .map_err(|e| format!("{}: {e}", shown(space, p.address, p.real, p.absolute)))?;
            from += n;
        }
        Ok(pieces)
    })??;
    // After the pause: the CPUs, all stopped, take it at once.
    for cpu in 0..on.machine.cpus() {
        on.machine.with_cpu(cpu, |c, _| c.purge_tlb());
    }
    Ok(altered)
}

/// The storage keys of the 2K blocks from `address` for `length` bytes,
/// the CPUs paused; a block beyond storage ends them.
pub fn keys(
    on: &PoweredOn,
    wait: &Wait,
    address: u32,
    length: u32,
) -> Result<Vec<KeyLine>, String> {
    if length == 0 || length > KEY_MOST {
        return Err(format!("the length is 1 to {KEY_MOST:X}"));
    }
    let first = u64::from(address) & !(KEY_BLOCK - 1);
    let end = u64::from(address) + u64::from(length);
    wait.paused(&on.machine, |_, mem| {
        let mut lines = Vec::new();
        let mut at = first;
        while at < end {
            let key = mem.key(at).ok().map(StorageKey::to_byte);
            lines.push(KeyLine { address: at, key });
            if key.is_none() {
                break;
            }
            at += KEY_BLOCK;
        }
        lines
    })
}

/// Sets the storage key of the 2K block that holds the absolute `address`
/// and those of the blocks after it, each to its value of `keys` in turn,
/// the reference and change bits too: the operator alters the contents of
/// the storage keys (GA22-7000-10 p. 12-2; on the 4341 "the entire key",
/// GA24-3763-1 p. 16). Only with every CPU stopped, as `alter storage`;
/// one that fails changes nothing. What a CPU keeps of a key it keeps by
/// the count of their changes, and looks at when it starts, so that it
/// finds the new ones as after its own SET STORAGE KEY.
///
/// With the storage-key 4K-byte block a value is the key of its 4K block
/// (p. 3-7), which is kept in both halves (D189). Two values for one block
/// are its halves as `display key` shows them: the access key and the fetch
/// protection the same, the reference and change bits each half's own.
///
/// The keys altered, as [`keys`] gives them.
pub fn alter_keys(
    on: &PoweredOn,
    wait: &Wait,
    address: u32,
    keys: &[u8],
) -> Result<Vec<KeyLine>, String> {
    let most = (u64::from(KEY_MOST) / KEY_BLOCK) as usize;
    if keys.is_empty() || keys.len() > most {
        return Err(format!("1 to {most} keys"));
    }
    if let Some(k) = keys.iter().find(|&&k| k & 1 != 0) {
        return Err(format!("{k:02X}: bit 7 is no part of a storage key"));
    }
    let first = u64::from(address) & !(KEY_BLOCK - 1);
    wait.paused(&on.machine, |cpus, mem| {
        all_stopped(cpus)?;
        let mut blocks: Vec<(u64, u8)> = (first..)
            .step_by(KEY_BLOCK as usize)
            .zip(keys.iter().copied())
            .collect();
        // The SE tells the two refusals apart by how they end (`alter_keys`
        // in crates/se-server/src/cpc/display.rs).
        if let Some((at, _)) = blocks.iter().find(|(at, _)| *at >= mem.size()) {
            return Err(format!("{at:06X}: beyond storage; nothing altered"));
        }
        if cpus.iter().any(|s| s.single_key) {
            for (at, key) in blocks.clone() {
                let half = at ^ KEY_BLOCK;
                match blocks.iter().find(|(at, _)| *at == half) {
                    None => blocks.push((half, key)),
                    Some((_, other)) if (other ^ key) & 0xF8 != 0 => {
                        return Err(format!(
                            "{:06X}: {key:02X} and {other:02X} for one 4K block, which has one key; nothing altered",
                            at & half
                        ));
                    }
                    Some(_) => {}
                }
            }
            blocks.sort_unstable();
        }
        let mut lines = Vec::new();
        for (address, key) in blocks {
            mem.set_key(address, StorageKey::from_byte(key))
                .map_err(|e| format!("{address:06X}: {e}"))?;
            lines.push(KeyLine {
                address,
                key: mem.key(address).ok().map(StorageKey::to_byte),
            });
        }
        Ok(lines)
    })?
}

/// The state of the CPU at `cpu`, or of each CPU, the CPUs paused.
pub fn cpus(on: &PoweredOn, wait: &Wait, cpu: Option<u16>) -> Result<Vec<CpuState>, String> {
    if let Some(cpu) = cpu {
        orders::cpu_address(on, cpu)?;
    }
    wait.paused(&on.machine, |states, _| {
        states
            .iter()
            .filter(|s| cpu.is_none_or(|c| c == s.address))
            .map(cpu_state)
            .collect()
    })
}

/// The register set of the CPU for the control interface's.
fn register_set(set: ferrite_control::RegisterSet) -> RegisterSet {
    use ferrite_control::RegisterSet as R;
    match set {
        R::Psw => RegisterSet::Psw,
        R::Gpr => RegisterSet::Gpr,
        R::Cr => RegisterSet::Cr,
        R::Fpr => RegisterSet::Fpr,
        R::Prefix => RegisterSet::Prefix,
        R::Timer => RegisterSet::Timer,
        R::Ckc => RegisterSet::Ckc,
    }
}

/// Alters registers of the stopped CPU at `cpu` (D244): the set `set`
/// from register `first`, each to its value of `values` in turn, as
/// `Cpu::alter_registers` sets them, on the CPU's own thread, behind the
/// orders given to it before. The CPU's state after it, as `display cpu`
/// shows it. Refused, with nothing altered, as the CPU refuses it, with
/// the text ending in "nothing altered" for what the values ask (a
/// register the set does not have, too many values, a value too wide, a
/// prefix area beyond storage); and for a CPU late with it, which then
/// drops it.
pub fn alter_registers(
    on: &PoweredOn,
    wait: &Wait,
    cpu: u16,
    set: ferrite_control::RegisterSet,
    first: u8,
    values: Vec<u64>,
) -> Result<CpuState, String> {
    let cpu = orders::cpu_address(on, cpu)?;
    let set = register_set(set);
    let altered = wait.one_or_nothing(&on.machine, cpu, move |c, mem| {
        if c.state != RunState::Stopped {
            return Err(format!(
                "CPU {cpu:X} is not stopped: registers are altered in the stopped state ({})",
                match c.state {
                    RunState::CheckStop => how_to_stop(c.state).to_string(),
                    _ => format!("stop {cpu:X}"),
                }
            ));
        }
        c.alter_registers(mem, set, usize::from(first), &values)
            .map_err(|e| format!("CPU {cpu:X} {set}: {e}; nothing altered"))?;
        Ok(cpu_state(&c.snapshot()))
    });
    altered.unwrap_or_else(|| {
        Err(format!(
            "CPU {cpu:X} did not answer within {} s, and alters nothing",
            ferrite_control::BOUND.as_secs()
        ))
    })
}

/// Store status of the stopped CPU at `cpu`, the SE's task: the CPU's
/// status at its assigned locations (GA22-7000-10, pp. 3-43 to 3-45). As
/// the store-status key, only in the stopped state (p. 12-5); a CPU late
/// to do it is pending, and does it later if it is stopped then.
pub fn store_status_of(on: &PoweredOn, wait: &Wait, cpu: u16) -> Result<orders::Done, String> {
    let cpu = orders::cpu_address(on, cpu)?;
    let stored = wait.one(
        &on.machine,
        cpu,
        move |c, mem| {
            if c.state != RunState::Stopped {
                let how = match c.state {
                    RunState::CheckStop => how_to_stop(c.state).to_string(),
                    _ => format!("stop {cpu:X}"),
                };
                return Err(format!(
                    "CPU {cpu:X} is not stopped: store status needs the stopped state ({how})"
                ));
            }
            c.store_status(mem)
                .map(|()| format!("CPU {cpu:X}: status stored at absolute X'D8' to X'1FF'"))
        },
        true,
    );
    let mut done = orders::Done::default();
    match stored {
        Some(text) => done
            .messages
            .push(Message::info(number::STORE_STATUS, text?)),
        None => done.pending.push(cpu),
    }
    Ok(done)
}

/// The lines of the dump's text file (format 1): a version line, how to
/// read the files, then the machine and each CPU. The CPUs' lines are the
/// prototype's (`CPU n state PSW … PREFIX …`, `GPR …`, `CR …`), with the
/// fields store status stores, named by its areas.
pub fn dump_text(cpus: &[Snapshot], storage: u64, file: &str) -> String {
    let mut lines = vec![
        "FERRITE DUMP 1".to_string(),
        format!("# Storage: {file}, absolute, from 0. Keys: {file}.keys, one byte per 2K block, as ISK gives it (key, F, R, C)."),
        "# The CPU fields are those store status stores (GA22-7000-10, pp. 3-43 to 3-45): TIMER at X'D8', CKC X'E0', PSW X'100', PREFIX X'108', FPR X'160', GPR X'180', CR X'1C0'.".to_string(),
        format!("STORAGE {storage:08X}"),
        format!("TOD {:016X}", cpus.first().map_or(0, |s| s.tod)),
    ];
    for s in cpus {
        let psw: String = s
            .psw
            .to_bytes()
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect();
        lines.push(format!(
            "CPU {:X} {} PSW {psw} PREFIX {:08X}",
            s.address,
            state_word(s),
            s.prefix
        ));
        let words = |r: &[u32; 16]| {
            r.iter()
                .map(|w| format!("{w:08X}"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        lines.push(format!("GPR {}", words(&s.gpr)));
        lines.push(format!("CR {}", words(&s.cr)));
        lines.push(format!(
            "FPR {}",
            s.fpr
                .iter()
                .map(|f| format!("{f:016X}"))
                .collect::<Vec<_>>()
                .join(" ")
        ));
        lines.push(format!("TIMER {:016X}", s.cpu_timer));
        lines.push(format!("CKC {:016X}", s.clock_comparator));
        lines.push(format!("CPUID {:016X}", s.cpu_id));
    }
    lines.join("\n") + "\n"
}

/// Writes the dump: `path` all of storage, `path.txt` the machine and the
/// CPUs, `path.keys` the storage keys. Nothing in storage changes.
pub fn write_dump(cpus: &[Snapshot], mem: &MainStorage, path: &Path) -> std::io::Result<u64> {
    let size = mem.size();
    let mut out = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut buf = vec![0u8; 64 * 1024];
    let mut at = 0;
    while at < size {
        let n = (size - at).min(buf.len() as u64) as usize;
        mem.read(at, &mut buf[..n])
            .map_err(|_| std::io::Error::other("storage read"))?;
        out.write_all(&buf[..n])?;
        at += n as u64;
    }
    out.flush()?;
    let keys: Vec<u8> = (0..size.div_ceil(KEY_BLOCK))
        .map(|b| mem.key(b * KEY_BLOCK).map_or(0, |k| k.to_byte()))
        .collect();
    std::fs::write(sibling(path, "keys"), keys)?;
    let name = path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().to_string(),
    );
    std::fs::write(sibling(path, "txt"), dump_text(cpus, size, &name))?;
    Ok(size)
}

/// `path` with `.ext` appended to its name.
fn sibling(path: &Path, ext: &str) -> std::path::PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".");
    name.push(ext);
    name.into()
}

/// All of storage to `file` (relative to the CPC directory), the keys to
/// `file.keys`, the CPUs' states to `file.txt`, the CPUs paused; the
/// compares' trace to `file.trace` when it has entries (D218 Q7). What
/// was written, for the operator.
pub fn dump_to(
    on: &PoweredOn,
    wait: &Wait,
    dir: &CpcDirectory,
    file: &str,
) -> Result<String, String> {
    let path = dir.resolve(file);
    let size = wait
        .paused(&on.machine, |cpus, mem| write_dump(cpus, mem, &path))?
        .map_err(|e| format!("dump to {file}: {e}"))?;
    let config = on.machine.configuration();
    let trace = if config.trace(Some(1)).is_empty() {
        String::new()
    } else {
        let n = crate::compare::write_trace(config, &sibling(&path, "trace"))
            .map_err(|e| format!("dump to {file}: {file}.trace: {e}"))?;
        format!(
            ", {file}.trace ({n} {})",
            if n == 1 { "entry" } else { "entries" }
        )
    };
    Ok(format!(
        "dump to {file}: {size} bytes of storage, {file}.keys, {file}.txt{trace}"
    ))
}

#[cfg(test)]
mod tests {
    use ferrite_arch_s370::{Cpu, S370_FACILITIES};

    use ferrite_command::inspect::fprs;

    use super::cpu_state;

    #[test]
    fn display_fpr_shows_the_additional_registers_with_their_facility() {
        let mut cpu = Cpu::new();
        for r in 0..16 {
            cpu.set_fp_reg(r, 0x1111_1111_1111_1111 * r as u64);
        }
        const FOUR: &str =
            "FPR 0 0000000000000000 2 2222222222222222 4 4444444444444444 6 6666666666666666";
        assert_eq!(fprs(&cpu_state(&cpu.snapshot())), [FOUR]);
        let facility = S370_FACILITIES
            .iter()
            .find(|f| f.id == "basic-floating-point-extensions")
            .unwrap();
        cpu.facilities.insert(facility.index);
        assert_eq!(
            fprs(&cpu_state(&cpu.snapshot())),
            [
                FOUR,
                "FPR 1 1111111111111111 3 3333333333333333 5 5555555555555555 7 7777777777777777",
                "FPR 8 8888888888888888 9 9999999999999999 10 AAAAAAAAAAAAAAAA 11 BBBBBBBBBBBBBBBB",
                "FPR 12 CCCCCCCCCCCCCCCC 13 DDDDDDDDDDDDDDDD 14 EEEEEEEEEEEEEEEE 15 FFFFFFFFFFFFFFFF",
            ]
        );
        // The floating-point-control register with its facility.
        let facility = S370_FACILITIES
            .iter()
            .find(|f| f.id == "binary-floating-point")
            .unwrap();
        cpu.facilities.insert(facility.index);
        cpu.fpc = 0xF8F8_5503;
        assert_eq!(
            fprs(&cpu_state(&cpu.snapshot())).last().unwrap(),
            "FPC F8F85503"
        );
    }
}
