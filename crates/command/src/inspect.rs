//! The operator's look into the machine (D63) as commands: `display` of
//! storage, storage keys and a CPU's registers, `alter storage` (D75),
//! `alter key` (D268),
//! `alter` of a stopped CPU's registers (D244), `store status` and
//! `dump`, each an order of the CPC's, whose replies they show. The
//! CPC's side, which pauses the CPUs and reads storage, is `ferrite`'s.

use ferrite_control::{
    Altered, CpuState, KeyLine, OrderKind, RegisterSet, ReplyKind, Shown, Space, StorageEnd,
    StorageLine,
};
use ferrite_media::ebcdic;
use ferrite_mem::StorageKey;

use crate::console::Orders;
use crate::help::{
    ALTER_KEY, ALTER_REGISTERS, ALTER_STORAGE, DISPLAY_CPU, DISPLAY_KEY, DISPLAY_STORAGE, DUMP,
    STORE_STATUS,
};

/// The bytes of `display storage` without a length.
const STORAGE_LENGTH: u32 = 0x40;
/// The most bytes one `display storage` shows.
pub const STORAGE_MOST: u32 = 0x1000;
/// The bytes of `display key` without a length: one 4K page.
const KEY_LENGTH: u32 = 0x1000;

fn hex(text: &str, what: &str) -> Result<u32, String> {
    u32::from_str_radix(text, 16).map_err(|_| format!("{what} {text:?} is not hexadecimal"))
}

/// The address and the length that the words of `display storage` and
/// `display key` name: `ADDR`, `ADDR.LEN` or `ADDR LEN`, both hexadecimal,
/// the length `without` where none is given; `usage` for other words, an
/// empty length and one given twice among them.
fn range(args: &[&str], without: u32, usage: &str) -> Result<(u32, u32), String> {
    let (address, length) = match args {
        [one] => match one.split_once('.') {
            Some((address, length)) => (address, Some(length)),
            None => (*one, None),
        },
        [address, length] if !address.contains('.') => (*address, Some(*length)),
        _ => return Err(usage.into()),
    };
    if address.is_empty() || length.is_some_and(str::is_empty) {
        return Err(usage.into());
    }
    let address = hex(address, "address")?;
    Ok((address, length.map_or(Ok(without), |l| hex(l, "length"))?))
}

/// The address space a word of `display storage` and `alter storage`
/// names, by the SE's names.
fn space(word: &str) -> Result<Space, String> {
    match word.to_ascii_lowercase().as_str() {
        "abs" | "absolute" => Ok(Space::Absolute),
        "real" => Ok(Space::Real),
        "virt" | "virtual" => Ok(Space::Virtual),
        _ => Err(format!("{word:?}: absolute, real or virtual")),
    }
}

/// The CPU an operand list names with `cpu N` at its end, CPU 0 without:
/// the operands before it, and the CPU.
fn cpu_operand<'a>(args: &'a [&'a str], cpus: u16) -> Result<(&'a [&'a str], u16), String> {
    match args {
        [rest @ .., c, n] if c.eq_ignore_ascii_case("cpu") => {
            let cpu = u16::from_str_radix(n, 16).map_err(|_| format!("CPU address {n:?}"))?;
            if cpu >= cpus {
                return Err(format!("no CPU {cpu:X}: the CPC has {cpus}"));
            }
            Ok((rest, cpu))
        }
        _ => Ok((args, 0)),
    }
}

fn psw_text(psw: &[u8; 8]) -> String {
    let b = psw;
    format!(
        "{:02X}{:02X}{:02X}{:02X} {:02X}{:02X}{:02X}{:02X}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]
    )
}

/// Sixteen registers in four lines, `name 0-3 …`, as `display gpr` and
/// `display cr` show them.
pub fn sixteen(name: &str, r: &[u32; 16]) -> Vec<String> {
    (0..4)
        .map(|row| {
            let words: Vec<String> = r[row * 4..row * 4 + 4]
                .iter()
                .map(|w| format!("{w:08X}"))
                .collect();
            format!("{name} {:X}-{:X} {}", row * 4, row * 4 + 3, words.join(" "))
        })
        .collect()
}

/// The floating-point registers: S/370's four in one line, and with
/// the basic floating-point extensions the additional twelve in three
/// more, each register behind its number; with the binary floating
/// point the floating-point-control register in a line of its own.
pub fn fprs(s: &CpuState) -> Vec<String> {
    let mut lines = vec![format!(
        "FPR 0 {:016X} 2 {:016X} 4 {:016X} 6 {:016X}",
        s.fpr[0], s.fpr[1], s.fpr[2], s.fpr[3]
    )];
    if let Some(afp) = &s.afp {
        const NUMBERS: [usize; 12] = [1, 3, 5, 7, 8, 9, 10, 11, 12, 13, 14, 15];
        for (numbers, values) in NUMBERS.chunks(4).zip(afp.chunks(4)) {
            let fields: Vec<String> = numbers
                .iter()
                .zip(values)
                .map(|(n, v)| format!("{n} {v:016X}"))
                .collect();
            lines.push(format!("FPR {}", fields.join(" ")));
        }
    }
    if let Some(fpc) = s.fpc {
        lines.push(format!("FPC {fpc:08X}"));
    }
    lines
}

/// All of a CPU, for `display cpu`.
fn cpu_text(s: &CpuState) -> Vec<String> {
    let mut lines = vec![format!(
        "CPU {:X} {}, PSW {}, prefix {:08X}",
        s.address,
        s.state.word(),
        psw_text(&s.psw),
        s.prefix
    )];
    lines.extend(sixteen("GPR", &s.gpr));
    lines.extend(sixteen("CR ", &s.cr));
    lines.extend(fprs(s));
    lines.push(format!(
        "CPU timer {:016X}, clock comparator {:016X}, TOD {:016X}, CPU id {:016X}",
        s.cpu_timer, s.clock_comparator, s.tod, s.cpu_id
    ));
    lines
}

/// How a line names an address of `space`: with its real address for a
/// virtual one, and with its absolute address but for an absolute one.
pub fn shown(space: Space, address: u32, real: Option<u32>, absolute: u64) -> String {
    match space {
        Space::Absolute => format!("{address:06X}"),
        Space::Real => format!("{address:06X} (absolute {absolute:06X})"),
        Space::Virtual => format!(
            "{address:06X} (real {:06X}, absolute {absolute:06X})",
            real.unwrap_or(0)
        ),
    }
}

/// A line of `display storage`: the address as `at` names it, then the
/// bytes (sixteen, fewer at the end) in words of hex and as EBCDIC
/// between asterisks, a byte without a graphic as a dot. `ferritectl do`
/// shows the SE's storage by it as well.
pub fn bytes_line(at: &str, bytes: &[u8]) -> String {
    let words: Vec<String> = bytes
        .chunks(4)
        .map(|w| w.iter().map(|x| format!("{x:02X}")).collect())
        .collect();
    let chars: String = bytes
        .iter()
        .map(|&x| {
            let c = ebcdic::to_ascii(x);
            if c.is_ascii_graphic() || c == b' ' {
                char::from(c)
            } else {
                '.'
            }
        })
        .collect();
    format!("{at}  {}  *{chars}*", words.join(" "))
}

/// The lines of `display storage`: the address shown, sixteen bytes in
/// hex and as EBCDIC.
pub fn storage_text(space: Space, lines: &[StorageLine], ended: Option<&StorageEnd>) -> String {
    let mut text: Vec<String> = lines
        .iter()
        .map(|l| {
            let at = shown(space, l.address, l.real, l.absolute);
            match &l.bytes {
                Some(b) => bytes_line(&at, b),
                None => format!("{at}  beyond storage"),
            }
        })
        .collect();
    if let Some(e) = ended {
        text.push(format!("{:06X}  {}", e.address, e.reason));
    }
    text.join("\n")
}

/// A reply the command did not expect.
fn unexpected(what: &str, reply: &ReplyKind) -> String {
    format!("{what}: the CPC replied {reply:?}")
}

fn display_storage(cpc: &mut dyn Orders, args: &[&str]) -> Result<String, String> {
    let (args, cpu) = cpu_operand(args, cpc.cpus())?;
    let (word, rest) = match args {
        [word, rest @ ..] if !rest.is_empty() => (word, rest),
        _ => return Err(DISPLAY_STORAGE.into()),
    };
    let space = space(word)?;
    let (address, length) = range(rest, STORAGE_LENGTH, DISPLAY_STORAGE)?;
    if length == 0 || length > STORAGE_MOST {
        return Err(format!("the length is 1 to {STORAGE_MOST:X}"));
    }
    match cpc.order(OrderKind::Display(Shown::Storage {
        space,
        address,
        length,
        cpu,
    }))? {
        ReplyKind::Storage { lines, ended } => Ok(storage_text(space, &lines, ended.as_ref())),
        other => Err(unexpected("display storage", &other)),
    }
}

/// `alter storage absolute|real|virtual ADDR HEX ... [cpu N]`: the bytes
/// HEX (one or more words of hex digits, an even number in all) from ADDR
/// (the CPC's `alter_storage`).
fn alter_command(cpc: &mut dyn Orders, args: &[&str]) -> Result<String, String> {
    let (args, cpu) = cpu_operand(args, cpc.cpus())?;
    let [word, address, words @ ..] = args else {
        return Err(ALTER_STORAGE.into());
    };
    if words.is_empty() {
        return Err(ALTER_STORAGE.into());
    }
    let space = space(word)?;
    let address = hex(address, "address")?;
    let digits: String = words.concat();
    if !digits.len().is_multiple_of(2) || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!(
            "{digits:?}: the bytes as an even number of hex digits"
        ));
    }
    let data: Vec<u8> = (0..digits.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&digits[i..i + 2], 16).unwrap_or(0))
        .collect();
    match cpc.order(OrderKind::Alter {
        space,
        address,
        bytes: data,
        cpu,
    })? {
        ReplyKind::Altered(pieces) => Ok(altered_text(space, &pieces)),
        other => Err(unexpected("alter storage", &other)),
    }
}

/// How many bytes were altered, in decimal: `1 byte altered`.
pub fn count_altered(count: usize) -> String {
    let bytes = if count == 1 { "byte" } else { "bytes" };
    format!("{count} {bytes} altered")
}

/// The lines of `alter storage`: each piece stored.
pub fn altered_text(space: Space, pieces: &[Altered]) -> String {
    pieces
        .iter()
        .map(|p| {
            format!(
                "{}  {}",
                shown(space, p.address, p.real, p.absolute),
                count_altered(p.count as usize)
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `alter storage …`, the counterpart of `display storage` (D63).
pub fn alter(cpc: &mut dyn Orders, args: &[&str]) -> Result<String, String> {
    match args.split_first() {
        Some((what, rest)) if what.eq_ignore_ascii_case("storage") => alter_command(cpc, rest),
        _ => Err(format!("{ALTER_STORAGE}; {ALTER_KEY}; {ALTER_REGISTERS}")),
    }
}

/// The register set a word of `alter` names, as `display` names it.
pub fn register_set(word: &str) -> Option<RegisterSet> {
    Some(match word.to_ascii_lowercase().as_str() {
        "psw" => RegisterSet::Psw,
        "gpr" => RegisterSet::Gpr,
        "cr" => RegisterSet::Cr,
        "fpr" => RegisterSet::Fpr,
        "prefix" => RegisterSet::Prefix,
        "timer" => RegisterSet::Timer,
        "ckc" => RegisterSet::Ckc,
        _ => return None,
    })
}

/// The floating-point registers of S/370.
const FOUR: [usize; 4] = [0, 2, 4, 6];
/// Sixteen registers.
const SIXTEEN: [usize; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];

/// The numbers of the floating-point registers the CPU of `s` has, in
/// their order: 0, 2, 4 and 6, or 0 to 15 with the basic floating-point
/// extensions, as `display fpr` shows them.
pub fn fpr_numbers(s: &CpuState) -> &'static [usize] {
    if s.afp.is_some() { &SIXTEEN } else { &FOUR }
}

/// Floating-point register `n` of `s`: 0, 2, 4 and 6 of S/370's four,
/// the others of the basic floating-point extensions' twelve.
pub fn fpr_value(s: &CpuState, n: usize) -> u64 {
    match (n, &s.afp) {
        (0 | 2 | 4 | 6, _) => s.fpr[n / 2],
        (1 | 3 | 5 | 7, Some(afp)) => afp[n / 2],
        (8..=15, Some(afp)) => afp[n - 4],
        _ => 0,
    }
}

/// FE0322I's text (D244): `count` registers of `set` altered from
/// register `first`, each with its value in `s`, the CPU's state after
/// the alter, so that it says what the CPU holds (the prefix masked, the
/// CPU timer and the clock comparator to the model's resolution, the PSW
/// as `display psw` shows it). General and control registers are
/// numbered in hex and floating-point registers in decimal, as the
/// display numbers them.
pub fn registers_altered_text(
    s: &CpuState,
    set: RegisterSet,
    first: usize,
    count: usize,
) -> String {
    let words = match set {
        RegisterSet::Psw => format!("PSW {}", psw_text(&s.psw)),
        RegisterSet::Gpr | RegisterSet::Cr => {
            let (name, r) = if set == RegisterSet::Gpr {
                ("GPR", &s.gpr)
            } else {
                ("CR", &s.cr)
            };
            let fields: Vec<String> = (first..16)
                .take(count)
                .map(|n| format!("{n:X} {:08X}", r[n]))
                .collect();
            format!("{name} {}", fields.join(" "))
        }
        RegisterSet::Fpr => {
            let numbers = fpr_numbers(s);
            let start = numbers.iter().position(|&n| n == first).unwrap_or(0);
            let fields: Vec<String> = numbers[start..]
                .iter()
                .take(count)
                .map(|&n| format!("{n} {:016X}", fpr_value(s, n)))
                .collect();
            format!("FPR {}", fields.join(" "))
        }
        RegisterSet::Prefix => format!("prefix {:08X}", s.prefix),
        RegisterSet::Timer => format!("CPU timer {:016X}", s.cpu_timer),
        RegisterSet::Ckc => format!("clock comparator {:016X}", s.clock_comparator),
    };
    format!("CPU {:X} altered: {words}", s.address)
}

/// A value of `digits` hex digits.
fn value(text: &str, digits: usize) -> Result<u64, String> {
    if text.len() != digits || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("{text:?}: a value is {digits} hex digits"));
    }
    u64::from_str_radix(text, 16).map_err(|_| format!("{text:?} is not hexadecimal"))
}

/// The register number R of `alter gpr|cr|fpr`: one hex digit for the
/// general and control registers, 0 to 15 in decimal for the
/// floating-point registers, as the display numbers them.
fn register_number(set: RegisterSet, text: &str) -> Result<u8, String> {
    let n = if set == RegisterSet::Fpr {
        text.parse::<u8>().ok()
    } else if text.len() == 1 {
        u8::from_str_radix(text, 16).ok()
    } else {
        None
    };
    n.filter(|&n| n < 16).ok_or_else(|| {
        format!(
            "register {text:?}: {}",
            if set == RegisterSet::Fpr {
                "0 to 15"
            } else {
                "0 to F"
            }
        )
    })
}

/// `alter psw|gpr|cr|fpr|prefix|timer|ckc [R] HEX ... [cpu N]` (D244 Q3):
/// registers of a stopped CPU, as the CPC's `alter_registers` sets them.
/// `psw` takes 16 hex digits, also as `display psw` shows them, in two
/// words of 8; `gpr` and `cr` 8 digits for each register from R (0
/// without); `fpr` 16 digits for each register from R, among those the
/// CPU has; `prefix` 8 digits; `timer` and `ckc` 16, also in two words.
/// FE0322I's text: the registers altered with what they hold.
pub fn alter_registers(cpc: &mut dyn Orders, args: &[&str]) -> Result<String, String> {
    let (args, cpu) = cpu_operand(args, cpc.cpus())?;
    let Some((word, rest)) = args.split_first() else {
        return Err(ALTER_REGISTERS.into());
    };
    let set = register_set(word).ok_or_else(|| {
        format!("alter {word}: storage, key, psw, gpr, cr, fpr, prefix, timer or ckc")
    })?;
    let (first, words) = match (set, rest) {
        (RegisterSet::Gpr | RegisterSet::Cr | RegisterSet::Fpr, [r, words @ ..])
            if r.len() <= 2 =>
        {
            (register_number(set, r)?, words)
        }
        _ => (0, rest),
    };
    if words.is_empty() {
        return Err(ALTER_REGISTERS.into());
    }
    let values = match set {
        RegisterSet::Gpr | RegisterSet::Cr => words
            .iter()
            .map(|w| value(w, 8))
            .collect::<Result<Vec<_>, _>>()?,
        RegisterSet::Fpr => words
            .iter()
            .map(|w| value(w, 16))
            .collect::<Result<Vec<_>, _>>()?,
        RegisterSet::Prefix => match words {
            [w] => vec![value(w, 8)?],
            _ => return Err("alter prefix HEX: one value of 8 hex digits".into()),
        },
        RegisterSet::Psw | RegisterSet::Timer | RegisterSet::Ckc => match words {
            [w] => vec![value(w, 16)?],
            [high, low] if high.len() == 8 => vec![value(&format!("{high}{low}"), 16)?],
            _ => return Err(format!("alter {word} HEX: one value of 16 hex digits")),
        },
    };
    let count = values.len();
    match cpc.order(OrderKind::AlterRegisters {
        cpu,
        set,
        first,
        values,
    })? {
        ReplyKind::Cpus(states) if states.len() == 1 => Ok(registers_altered_text(
            &states[0],
            set,
            usize::from(first),
            count,
        )),
        other => Err(unexpected("alter", &other)),
    }
}

/// The lines of `display key`.
pub fn keys_text(lines: &[KeyLine]) -> String {
    lines
        .iter()
        .map(|l| match l.key.map(StorageKey::from_byte) {
            Some(k) => format!(
                "{:06X} key {:X}, fetch protection {}, reference {}, change {}",
                l.address,
                k.access(),
                u8::from(k.fetch_protected()),
                u8::from(k.referenced()),
                u8::from(k.changed())
            ),
            None => format!("{:06X} beyond storage", l.address),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn display_keys(cpc: &mut dyn Orders, args: &[&str]) -> Result<String, String> {
    let (address, length) = range(args, KEY_LENGTH, DISPLAY_KEY)?;
    match cpc.order(OrderKind::Display(Shown::Keys { address, length }))? {
        ReplyKind::Keys(lines) => Ok(keys_text(&lines)),
        other => Err(unexpected("display key", &other)),
    }
}

/// A key of `alter key`: two hex digits, as SET STORAGE KEY takes it.
/// Bit 7 is no part of a key; on, it is more likely a typing error than
/// meant.
fn key(text: &str) -> Result<u8, String> {
    if text.len() != 2 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("{text:?}: a key is two hex digits"));
    }
    match u8::from_str_radix(text, 16) {
        Ok(key) if key & 1 == 0 => Ok(key),
        _ => Err(format!(
            "{text:?}: a key's second digit is even, the sum of 8 fetch protection, 4 reference and 2 change"
        )),
    }
}

/// `alter key ADDR KEY ...` (D268), the counterpart of `display key`: the
/// key of the 2K block that holds ADDR, and with more than one KEY those
/// of the blocks after it, as the CPC's `alter_keys` sets them. The whole
/// key, as the 4341's console asks for it (GA24-3763-1, p. 16). FE0323I's
/// text: the keys altered, as `display key` shows them.
pub fn alter_keys(cpc: &mut dyn Orders, args: &[&str]) -> Result<String, String> {
    let [address, words @ ..] = args else {
        return Err(ALTER_KEY.into());
    };
    if words.is_empty() {
        return Err(ALTER_KEY.into());
    }
    let address = hex(address, "address")?;
    let keys = words
        .iter()
        .map(|w| key(w))
        .collect::<Result<Vec<_>, _>>()?;
    match cpc.order(OrderKind::AlterKeys { address, keys })? {
        ReplyKind::Keys(lines) => Ok(keys_text(&lines)),
        other => Err(unexpected("alter key", &other)),
    }
}

/// The CPU at `cpu`, or each, as `display` shows them.
fn shown_cpus(cpc: &mut dyn Orders, cpu: Option<u16>) -> Result<Vec<CpuState>, String> {
    match cpc.order(OrderKind::Display(Shown::Cpus { cpu }))? {
        ReplyKind::Cpus(states) => Ok(states),
        other => Err(unexpected("display", &other)),
    }
}

/// `display storage|key|psw|gpr|cr|fpr|prefix|timer|ckc|cpu ...`.
pub fn display(cpc: &mut dyn Orders, args: &[&str]) -> Result<String, String> {
    let Some((what, rest)) = args.split_first() else {
        return Err("display storage|key|psw|gpr|cr|fpr|prefix|timer|ckc|cpu|trace ...".into());
    };
    let what = what.to_ascii_lowercase();
    match what.as_str() {
        "storage" => return display_storage(cpc, rest),
        "key" => return display_keys(cpc, rest),
        "cpu" => {
            let cpus = cpc.cpus();
            let only = match rest {
                [] => None,
                [n] => {
                    let cpu =
                        u16::from_str_radix(n, 16).map_err(|_| format!("CPU address {n:?}"))?;
                    if cpu >= cpus {
                        return Err(format!("no CPU {cpu:X}: the CPC has {cpus}"));
                    }
                    Some(cpu)
                }
                _ => return Err(DISPLAY_CPU.into()),
            };
            return Ok(shown_cpus(cpc, only)?
                .iter()
                .flat_map(cpu_text)
                .collect::<Vec<_>>()
                .join("\n"));
        }
        _ => {}
    }
    let (rest, cpu) = cpu_operand(rest, cpc.cpus())?;
    if !rest.is_empty() {
        return Err(format!("display {what} [cpu N]"));
    }
    // Not a CPU order: the operand is known before the CPC is asked.
    let Some(set) = register_set(&what) else {
        return Err(format!(
            "display {what}: storage, key, psw, gpr, cr, fpr, prefix, timer, ckc or cpu"
        ));
    };
    let s = shown_cpus(cpc, Some(cpu))?.remove(0);
    Ok(set_text(cpu, set, &s).join("\n"))
}

/// The lines of `display psw|gpr|cr|fpr|prefix|timer|ckc`: the set `set`
/// of the CPU at `cpu`, whose state `s` is. `ferritectl do` shows the
/// SE's registers by it as well.
pub fn set_text(cpu: u16, set: RegisterSet, s: &CpuState) -> Vec<String> {
    match set {
        RegisterSet::Psw => vec![format!("CPU {cpu:X} PSW {}", psw_text(&s.psw))],
        RegisterSet::Gpr => sixteen("GPR", &s.gpr),
        RegisterSet::Cr => sixteen("CR", &s.cr),
        RegisterSet::Fpr => fprs(s),
        RegisterSet::Prefix => vec![format!("CPU {cpu:X} prefix {:08X}", s.prefix)],
        RegisterSet::Timer => vec![format!("CPU {cpu:X} CPU timer {:016X}", s.cpu_timer)],
        RegisterSet::Ckc => vec![format!(
            "CPU {cpu:X} clock comparator {:016X}",
            s.clock_comparator
        )],
    }
}

/// `store status [cpu N]` (the CPC's `store_status_of`).
pub fn store_status(cpc: &mut dyn Orders, args: &[&str]) -> Result<String, String> {
    let (rest, cpu) = cpu_operand(args, cpc.cpus())?;
    if !rest.is_empty() {
        return Err(STORE_STATUS.into());
    }
    match cpc.order(OrderKind::StoreStatus { cpu })? {
        ReplyKind::Done { mut messages, .. } => {
            Ok(messages.pop().map(|m| m.text).unwrap_or_default())
        }
        other => Err(unexpected("store status", &other)),
    }
}

/// `dump FILE` (the CPC's `dump_to`); FILE relative to the CPC directory,
/// as the other paths of the commands.
pub fn dump(cpc: &mut dyn Orders, args: &[&str]) -> Result<String, String> {
    let [file] = args else {
        return Err(DUMP.into());
    };
    match cpc.order(OrderKind::Dump {
        file: (*file).to_string(),
    })? {
        ReplyKind::Done { mut messages, .. } => {
            Ok(messages.pop().map(|m| m.text).unwrap_or_default())
        }
        other => Err(unexpected("dump", &other)),
    }
}
