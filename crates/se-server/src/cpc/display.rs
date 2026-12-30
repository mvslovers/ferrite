//! The image's displays (D229 step 3b): a CPU with its registers, storage
//! and the storage keys, as `ferrite run`'s `display` gives them (D63),
//! `alter storage` (D75), `alter key` (D268) and the alter of a stopped CPU's registers
//! (D244), carried out by the CPC process over the control connection.
//!
//! For a display the CPC pauses its CPUs at an instruction boundary, so
//! that storage and registers belong together, and changes nothing: no
//! reference or change bit, no TLB entry. Storage is shown from the
//! address asked, as far as it goes: a virtual address without a real
//! one, or storage's end, ends the bytes, and none at all is 422. An
//! alter of storage needs every CPU stopped (409 `not-stopped`), stores
//! at most X'1000' bytes and maps every address before it stores a
//! byte, so that one it cannot map changes nothing (422). An alter of the
//! storage keys needs the same and sets all or none. An alter of
//! registers needs its CPU stopped and takes the whole set, as the
//! display gives it.

use ferrite_control::{
    self as control, Altered, KeyLine, Order, OrderKind, Refused, ReplyKind, Shown, StorageLine,
};
use ferrite_se_api::{
    self as api, CpuAddress, CpuDisplay, CpuStateName, Extra, FieldError, Hex, KeysQuery, Pointer,
    Problem, ProblemType, RegisterSet, RegisterSetName, StorageBlock, StorageKeys, StorageQuery,
};

use super::image::{no_cpu, refusal};
use super::{psw, state_words};
use crate::{Se, problem};

/// The bytes shown without a length: the API's default.
const LENGTH: u32 = 256;
/// The most bytes one alter stores (D75).
const ALTER_MOST: usize = 0x1000;
/// The size of the block a storage key protects.
const KEY_BLOCK: u32 = 2048;
/// The most keys one alter sets.
const KEYS_MOST: usize = 32;
/// The version of the control connection from which on a CPC process has
/// [`OrderKind::AlterKeys`].
const ALTER_KEYS_FROM: u32 = 6;
/// `ferrite run`'s message for storage altered (docs/messages.md,
/// FE0315I): the SE says it as the console does.
const ALTERED: u16 = 315;
/// `ferrite run`'s message for registers altered (FE0322I, D244), which
/// the SE says for `alterRegisters`.
const ALTERED_REGISTERS: u16 = ferrite_command::message::number::ALTER_REGISTERS;
/// `ferrite run`'s message for storage keys altered (FE0323I, D268), which
/// the SE says for `alterKeys`, one for each block.
const ALTERED_KEYS: u16 = ferrite_command::message::number::ALTER_KEY;

/// A query's parameter refused.
fn parameter(name: &str, detail: impl Into<String>) -> Problem {
    Problem::invalid(vec![FieldError::parameter(name, detail.into())])
}

/// A body's member refused.
fn member(name: &str, detail: impl Into<String>) -> Problem {
    Problem::invalid(vec![FieldError::member(
        &Pointer::root().child(name),
        detail.into(),
    )])
}

/// An address of 32 bits at most.
fn address(hex: &Hex) -> Option<u32> {
    hex.to_u64().and_then(|a| u32::try_from(a).ok())
}

/// The space as the control connection names it.
fn space(s: &api::Space) -> control::Space {
    match s {
        api::Space::Absolute => control::Space::Absolute,
        api::Space::Real => control::Space::Real,
        api::Space::Virtual => control::Space::Virtual,
        api::Space::Unknown(_) => unreachable!("checked as the request"),
    }
}

/// A CPU of the path that the image does not have: 404.
fn no_such_cpu(cpu: CpuAddress, cpus: usize) -> Problem {
    problem(
        ProblemType::NotFound,
        404,
        format!(
            "the image has no CPU {:X} (0 to {:X})",
            cpu.0,
            cpus.saturating_sub(1)
        ),
    )
}

/// A reply that does not answer the order.
fn unexpected(reply: &ReplyKind) -> Problem {
    crate::failed(format!("the CPC replied to a display with {reply:?}"))
}

fn word(w: u32) -> Hex {
    Hex::new(format!("{w:08X}"))
}

fn doubleword(d: u64) -> Hex {
    Hex::new(format!("{d:016X}"))
}

/// The floating-point registers: S/370's 0, 2, 4 and 6; with the basic
/// floating-point extensions all sixteen, in order.
fn fprs(d: &control::CpuState) -> Vec<Hex> {
    match &d.afp {
        None => d.fpr.iter().copied().map(doubleword).collect(),
        Some(afp) => (0..16)
            .map(|n| match n {
                0 | 2 | 4 | 6 => d.fpr[n / 2],
                1 | 3 | 5 | 7 => afp[n / 2],
                _ => afp[n - 4],
            })
            .map(doubleword)
            .collect(),
    }
}

/// The set as the control connection names it.
fn set_of(set: &RegisterSetName) -> control::RegisterSet {
    match set {
        RegisterSetName::Psw => control::RegisterSet::Psw,
        RegisterSetName::Gpr => control::RegisterSet::Gpr,
        RegisterSetName::Cr => control::RegisterSet::Cr,
        RegisterSetName::Fpr => control::RegisterSet::Fpr,
        RegisterSetName::Prefix => control::RegisterSet::Prefix,
        RegisterSetName::Timer => control::RegisterSet::Timer,
        RegisterSetName::Ckc => control::RegisterSet::Ckc,
        RegisterSetName::Unknown(_) => unreachable!("checked as the path"),
    }
}

/// The registers of the set `set`.
fn values(d: &control::CpuState, set: &RegisterSetName) -> Vec<Hex> {
    match set {
        RegisterSetName::Psw => vec![psw(&d.psw)],
        RegisterSetName::Gpr => d.gpr.iter().copied().map(word).collect(),
        RegisterSetName::Cr => d.cr.iter().copied().map(word).collect(),
        RegisterSetName::Fpr => fprs(d),
        RegisterSetName::Prefix => vec![word(d.prefix)],
        RegisterSetName::Timer => vec![doubleword(d.cpu_timer)],
        RegisterSetName::Ckc => vec![doubleword(d.clock_comparator)],
        RegisterSetName::Unknown(_) => unreachable!("checked as the path"),
    }
}

/// The `length` bytes from `address` of the lines, which begin with the
/// line that holds it: fewer where the lines end or one lies beyond
/// storage.
fn cut(address: u32, length: u32, lines: &[StorageLine]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(lines.len() * 16);
    for line in lines {
        match line.bytes {
            Some(b) => bytes.extend_from_slice(&b),
            None => break,
        }
    }
    bytes
        .into_iter()
        .skip((address % 16) as usize)
        .take(length as usize)
        .collect()
}

/// The keys from the first block, as far as storage goes.
fn keys(lines: &[KeyLine]) -> Vec<Hex> {
    lines
        .iter()
        .map_while(|l| l.key)
        .map(|k| Hex::from_bytes(&[k]))
        .collect()
}

/// The problem of an alter that the CPC refused: 409 `not-stopped` for a
/// CPU that was started after the SE looked, else as [`refusal`] has it.
/// The CPC's words tell it ("is not stopped: ", `all_stopped` and
/// `alter_registers` in bin/ferrite/src/inspect.rs).
fn alter_refused(r: Refused) -> Problem {
    if r.text.contains(" is not stopped: ") {
        problem(ProblemType::NotStopped, 409, r.text)
    } else {
        refusal(&r)
    }
}

/// 409 `not-stopped` unless every CPU of `cpus` is stopped.
fn all_stopped(cpus: &[api::CpuState]) -> Result<(), Problem> {
    match cpus.iter().find(|c| c.state != CpuStateName::Stopped) {
        None => Ok(()),
        Some(c) => Err(problem(
            ProblemType::NotStopped,
            409,
            format!(
                "CPU {:X} is not stopped: alter needs every CPU stopped",
                c.address.0
            ),
        )),
    }
}

/// How FE0315I names a piece: with its real address for a virtual one,
/// and with its absolute address but for an absolute one (as the
/// console's `alter storage`).
fn altered_text(space: control::Space, p: &Altered) -> String {
    let at = match space {
        control::Space::Absolute => format!("{:06X}", p.address),
        control::Space::Real => format!("{:06X} (absolute {:06X})", p.address, p.absolute),
        control::Space::Virtual => format!(
            "{:06X} (real {:06X}, absolute {:06X})",
            p.address,
            p.real.unwrap_or(0),
            p.absolute
        ),
    };
    format!(
        "{at}  {}",
        ferrite_command::inspect::count_altered(p.count as usize)
    )
}

impl Se {
    /// The CPC that serves, for a display, and the number of its CPUs.
    fn displaying(&self) -> Result<(std::sync::Arc<dyn super::Link>, usize), Problem> {
        let s = self.state();
        Ok((self.serving(&s)?, s.cpus.len()))
    }

    /// The registers of the CPU `cpu`, the CPUs paused.
    fn cpu_shown(&self, cpu: CpuAddress) -> Result<control::CpuState, Problem> {
        let (cpc, cpus) = self.displaying()?;
        if usize::from(cpu.0) >= cpus {
            return Err(no_such_cpu(cpu, cpus));
        }
        let kind = OrderKind::Display(Shown::Cpus {
            cpu: Some(u16::from(cpu.0)),
        });
        match self.give(&*cpc, self.next_order(), kind)? {
            ReplyKind::Cpus(mut states) if states.len() == 1 => Ok(states.remove(0)),
            other => Err(unexpected(&other)),
        }
    }

    /// All of the CPU `cpu` (`getCpu`): its state as `listCpus` shows it,
    /// with the PSW and the state of the moment its registers were taken.
    pub fn cpu_display(&self, cpu: CpuAddress) -> Result<CpuDisplay, Problem> {
        self.refresh();
        let d = self.cpu_shown(cpu)?;
        // As the image shows it, with the sampler's utilization (D249).
        let mut state = Self::cpus_of(&self.state())
            .get(usize::from(cpu.0))
            .cloned()
            .ok_or_else(|| no_such_cpu(cpu, 0))?;
        let (name, wait, disabled) = state_words(d.state);
        if name != CpuStateName::Stopped {
            state.stopped_by = None;
            state.step = None;
        }
        state.state = name;
        state.wait = Some(wait);
        state.disabled_wait = Some(disabled);
        state.psw = Some(psw(&d.psw));
        Ok(CpuDisplay {
            cpu: state,
            gpr: values(&d, &RegisterSetName::Gpr),
            cr: values(&d, &RegisterSetName::Cr),
            fpr: fprs(&d),
            prefix: word(d.prefix),
            timer: doubleword(d.cpu_timer),
            ckc: doubleword(d.clock_comparator),
            channel_set: None,
        })
    }

    /// A set of the CPU `cpu`'s registers (`displayRegisters`).
    pub fn registers(
        &self,
        cpu: CpuAddress,
        set: &RegisterSetName,
    ) -> Result<RegisterSet, Problem> {
        let d = self.cpu_shown(cpu)?;
        Ok(RegisterSet {
            set: set.clone(),
            values: values(&d, set),
            extra: Extra::default(),
        })
    }

    /// Alters the CPU `cpu`'s registers of the set `set` (`alterRegisters`,
    /// D244 Q3): the whole set, as `displayRegisters` gives it, the body's
    /// `set` the path's (else 422 at `/set`), one value for each register
    /// (else 422 at `/values`: 16 general or control registers, the
    /// floating-point registers the CPU has, 4 or 16, one of the others),
    /// each of its register's width (else 422 at `/values/n`). The CPC
    /// sets them as the instructions that set them do, only in the
    /// stopped state (409 `not-stopped`); a prefix area beyond storage is
    /// 422 at `/values/0`; nothing is altered unless all is. A CPC
    /// process of version 3 has no alter (409 `wrong-state`). The set as
    /// displayed after it, and FE0322I with the registers' values.
    pub fn alter_registers(
        &self,
        cpu: CpuAddress,
        set: &RegisterSetName,
        body: &RegisterSet,
    ) -> Result<RegisterSet, Problem> {
        if body.set != *set {
            return Err(member(
                "set",
                format!("{}: the path's set is {}", body.set.name(), set.name()),
            ));
        }
        let wide = matches!(
            set,
            RegisterSetName::Gpr | RegisterSetName::Cr | RegisterSetName::Prefix
        );
        let mut given = Vec::with_capacity(body.values.len());
        for (n, hex) in body.values.iter().enumerate() {
            let at = Pointer::root().child("values").child(&n.to_string());
            let refused = |detail: &str| Problem::invalid(vec![FieldError::member(&at, detail)]);
            let v = hex
                .to_u64()
                .ok_or_else(|| refused("hexadecimal digits, at most 16"))?;
            if wide && v > u64::from(u32::MAX) {
                return Err(refused("wider than its register's 32 bits"));
            }
            given.push(v);
        }
        self.refresh();
        // Every version the SE speaks has `AlterRegisters` (D244).
        let cpc = {
            let s = self.state();
            let cpc = self.serving(&s)?;
            if usize::from(cpu.0) >= s.cpus.len() {
                return Err(no_such_cpu(cpu, s.cpus.len()));
            }
            cpc
        };
        let count = match set {
            RegisterSetName::Gpr | RegisterSetName::Cr => 16,
            // The CPU's: 4, or 16 with the basic floating-point
            // extensions, as its display shows them.
            RegisterSetName::Fpr => fprs(&self.cpu_shown(cpu)?).len(),
            _ => 1,
        };
        if given.len() != count {
            return Err(member(
                "values",
                format!(
                    "{} values: the set has {count} registers, each given, as displayRegisters \
                     gives them",
                    given.len()
                ),
            ));
        }
        let kind = OrderKind::AlterRegisters {
            cpu: u16::from(cpu.0),
            set: set_of(set),
            first: 0,
            values: given,
        };
        let state = match cpc.order(Order::new(self.next_order(), kind)) {
            Ok(reply) => match reply.kind {
                ReplyKind::Cpus(mut states) if states.len() == 1 => states.remove(0),
                other => return Err(unexpected(&other)),
            },
            // A value the CPU refused before it set one: of the values
            // checked here, only a prefix area beyond storage.
            Err(r) if r.text.ends_with("nothing altered") => {
                let at = Pointer::root().child("values");
                let at = if *set == RegisterSetName::Prefix {
                    at.child("0")
                } else {
                    at
                };
                return Err(Problem::invalid(vec![FieldError::member(&at, r.text)]));
            }
            Err(r) => return Err(alter_refused(r)),
        };
        self.say(api::Message {
            id: format!("FE{ALTERED_REGISTERS:04}I"),
            severity: api::Severity::Info,
            text: ferrite_command::inspect::registers_altered_text(&state, set_of(set), 0, count),
            time: Some(crate::now()),
            cpu: Some(cpu),
            device: None,
            acting_user: None,
            request_id: None,
            line: None,
        });
        Ok(RegisterSet {
            set: set.clone(),
            values: values(&state, set),
            extra: Extra::default(),
        })
    }

    /// Storage (`displayStorage`): the bytes from the address, real and
    /// virtual addresses by the CPU's prefix and its CR0 and CR1 (CPU 0
    /// without one); fewer where a virtual address has no real address or
    /// storage ends, none at all 422.
    pub fn storage(&self, q: &StorageQuery) -> Result<StorageBlock, Problem> {
        let at = address(&q.address).ok_or_else(|| parameter("address", "above X'FFFFFFFF'"))?;
        let length = q.length.unwrap_or(LENGTH);
        if at.checked_add(length - 1).is_none() {
            return Err(parameter(
                "length",
                "the bytes go past the end of the address space",
            ));
        }
        let cpu = q.cpu.unwrap_or_default();
        let (cpc, cpus) = self.displaying()?;
        if usize::from(cpu.0) >= cpus {
            return Err(parameter(
                "cpu",
                format!(
                    "the image has no CPU {:X} (0 to {:X})",
                    cpu.0,
                    cpus.saturating_sub(1)
                ),
            ));
        }
        let kind = OrderKind::Display(Shown::Storage {
            space: space(&q.space),
            address: at,
            length,
            cpu: u16::from(cpu.0),
        });
        let (lines, ended) = match self.give(&*cpc, self.next_order(), kind)? {
            ReplyKind::Storage { lines, ended } => (lines, ended),
            other => return Err(unexpected(&other)),
        };
        let bytes = cut(at, length, &lines);
        if bytes.is_empty() {
            return Err(parameter(
                "address",
                match ended {
                    Some(e) => format!("{at:X} has no real address: {}", e.reason),
                    None => format!("{at:X} is beyond storage"),
                },
            ));
        }
        Ok(StorageBlock {
            space: q.space.clone(),
            address: Hex::from_u64(u64::from(at)),
            cpu: (q.space != api::Space::Absolute).then_some(cpu),
            data: Hex::from_bytes(&bytes),
            extra: Extra::default(),
        })
    }

    /// The storage keys of the 2K blocks (`displayKeys`), from the block
    /// that holds the address, as far as storage goes; none at all 422.
    pub fn keys(&self, q: &KeysQuery) -> Result<StorageKeys, Problem> {
        let at = address(&q.address).ok_or_else(|| parameter("address", "above X'FFFFFFFF'"))?;
        let length = q.length.unwrap_or(LENGTH);
        let (cpc, _) = self.displaying()?;
        let kind = OrderKind::Display(Shown::Keys {
            address: at,
            length,
        });
        let lines = match self.give(&*cpc, self.next_order(), kind)? {
            ReplyKind::Keys(lines) => lines,
            other => return Err(unexpected(&other)),
        };
        let keys = keys(&lines);
        if keys.is_empty() {
            return Err(parameter("address", format!("{at:X} is beyond storage")));
        }
        Ok(StorageKeys {
            address: Hex::from_u64(u64::from(at & !(KEY_BLOCK - 1))),
            block_size: KEY_BLOCK,
            keys,
            extra: Extra::default(),
        })
    }

    /// Sets the storage keys of the 2K blocks (`alterKeys`, D268) from the
    /// block that holds the address, all or none: every CPU stopped, else
    /// 409 `not-stopped`; the keys after it, with FE0323I for each.
    pub fn alter_keys(&self, body: &StorageKeys) -> Result<StorageKeys, Problem> {
        let at = address(&body.address).ok_or_else(|| member("address", "above X'FFFFFFFF'"))?;
        if body.block_size != KEY_BLOCK {
            return Err(member("block_size", "2048: a key for each 2K block"));
        }
        if body.keys.is_empty() || body.keys.len() > KEYS_MOST {
            return Err(member("keys", format!("1 to {KEYS_MOST} keys")));
        }
        let mut given = Vec::with_capacity(body.keys.len());
        for (n, key) in body.keys.iter().enumerate() {
            match key.to_bytes().as_deref() {
                Some(&[k]) if k & 1 == 0 => given.push(k),
                _ => {
                    let at = Pointer::root().child("keys").child(&n.to_string());
                    return Err(Problem::invalid(vec![FieldError::member(
                        &at,
                        "a key: two hexadecimal digits, bit 7 off",
                    )]));
                }
            }
        }
        self.refresh();
        let cpc = {
            let s = self.state();
            let cpc = self.serving(&s)?;
            all_stopped(&s.cpus)?;
            if s.held
                .as_ref()
                .and_then(|h| h.protocol)
                .is_some_and(|p| p < ALTER_KEYS_FROM)
            {
                return Err(problem(
                    ProblemType::WrongState,
                    409,
                    "the CPC process is of an older version of Ferrite, which cannot alter \
                     storage keys; one started by a power-on reset can",
                ));
            }
            cpc
        };
        let kind = OrderKind::AlterKeys {
            address: at,
            keys: given,
        };
        let lines = match cpc.order(Order::new(self.next_order(), kind)) {
            Ok(reply) => match reply.kind {
                ReplyKind::Keys(lines) => lines,
                other => return Err(unexpected(&other)),
            },
            // Refused before a key was set: a block beyond storage, or two
            // keys for one 4K block (the words of `alter_keys` in
            // bin/ferrite/src/inspect.rs).
            Err(r) if r.text.ends_with("beyond storage; nothing altered") => {
                return Err(member("address", r.text));
            }
            Err(r) if r.text.ends_with("nothing altered") => return Err(member("keys", r.text)),
            Err(r) => return Err(alter_refused(r)),
        };
        for line in &lines {
            self.say(api::Message {
                id: format!("FE{ALTERED_KEYS:04}I"),
                severity: api::Severity::Info,
                text: ferrite_command::inspect::keys_text(std::slice::from_ref(line)),
                time: Some(crate::now()),
                cpu: None,
                device: None,
                acting_user: None,
                request_id: None,
                line: None,
            });
        }
        Ok(StorageKeys {
            address: Hex::from_u64(lines.first().map_or(u64::from(at), |l| l.address)),
            block_size: KEY_BLOCK,
            keys: keys(&lines),
            extra: Extra::default(),
        })
    }

    /// Stores the block's bytes (`alterStorage`, D75), real and virtual
    /// addresses by the CPU's prefix and its CR0 and CR1 (CPU 0 without
    /// one): every CPU stopped, else 409 `not-stopped`; at most X'1000'
    /// bytes; an address the CPC cannot map is 422, nothing altered.
    pub fn alter_storage(&self, block: &StorageBlock) -> Result<(), Problem> {
        let at = address(&block.address).ok_or_else(|| member("address", "above X'FFFFFFFF'"))?;
        let bytes = block
            .data
            .to_bytes()
            .ok_or_else(|| member("data", "the bytes: an even number of hexadecimal digits"))?;
        if bytes.is_empty() || bytes.len() > ALTER_MOST {
            return Err(member("data", "1 to 4096 bytes"));
        }
        if at.checked_add(bytes.len() as u32 - 1).is_none() {
            return Err(member(
                "data",
                "the bytes go past the end of the address space",
            ));
        }
        self.refresh();
        let (cpc, cpu) = {
            let s = self.state();
            let cpc = self.serving(&s)?;
            let cpu = block.cpu.unwrap_or_default();
            if usize::from(cpu.0) >= s.cpus.len() {
                return Err(no_cpu(cpu, s.cpus.len()));
            }
            all_stopped(&s.cpus)?;
            (cpc, cpu)
        };
        let shown = space(&block.space);
        let order = Order::new(
            self.next_order(),
            OrderKind::Alter {
                space: shown,
                address: at,
                bytes,
                cpu: u16::from(cpu.0),
            },
        );
        let pieces = match cpc.order(order) {
            Ok(reply) => match reply.kind {
                ReplyKind::Altered(pieces) => pieces,
                other => return Err(unexpected(&other)),
            },
            // The CPC's words for an address it could not map, before it
            // stored a byte (`ferrite run`'s alter_storage).
            Err(r) if r.text.ends_with("nothing altered") => {
                return Err(member("address", r.text));
            }
            Err(r) => return Err(alter_refused(r)),
        };
        for p in &pieces {
            self.say(api::Message {
                id: format!("FE{ALTERED:04}I"),
                severity: api::Severity::Info,
                text: altered_text(shown, p),
                time: Some(crate::now()),
                cpu: None,
                device: None,
                acting_user: None,
                request_id: None,
                line: None,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(address: u32, first: u8) -> StorageLine {
        let mut b = [0u8; 16];
        for (i, x) in b.iter_mut().enumerate() {
            *x = first.wrapping_add(i as u8);
        }
        StorageLine {
            address,
            real: None,
            absolute: u64::from(address),
            bytes: Some(b),
        }
    }

    #[test]
    fn the_bytes_are_cut_from_the_address_asked() {
        let lines = [line(0x100, 0), line(0x110, 16)];
        assert_eq!(cut(0x104, 3, &lines), vec![4, 5, 6]);
        assert_eq!(cut(0x10E, 4, &lines), vec![14, 15, 16, 17]);
        // Storage ends: the bytes before it.
        let ended = [
            line(0x100, 0),
            StorageLine {
                bytes: None,
                ..line(0x110, 0)
            },
        ];
        assert_eq!(cut(0x10C, 8, &ended), vec![12, 13, 14, 15]);
        assert!(cut(0x110, 8, &ended[1..]).is_empty());
    }

    #[test]
    fn the_floating_point_registers_in_order() {
        let mut d = control::CpuState {
            address: 0,
            state: control::State::Stopped,
            psw: [0; 8],
            prefix: 0,
            gpr: [0; 16],
            cr: [0; 16],
            fpr: [0, 2, 4, 6],
            afp: None,
            fpc: None,
            cpu_timer: 0,
            clock_comparator: 0,
            tod: 0,
            cpu_id: 0,
        };
        let shown = |d: &control::CpuState| -> Vec<u64> {
            fprs(d).iter().map(|h| h.to_u64().unwrap()).collect()
        };
        assert_eq!(shown(&d), vec![0, 2, 4, 6]);
        d.afp = Some([1, 3, 5, 7, 8, 9, 10, 11, 12, 13, 14, 15]);
        assert_eq!(shown(&d), (0..16).collect::<Vec<u64>>());
        assert!(fprs(&d).iter().all(|h| h.0.len() == 16));
    }

    #[test]
    fn the_keys_end_with_storage() {
        let lines = [
            KeyLine {
                address: 0,
                key: Some(0xE6),
            },
            KeyLine {
                address: 0x800,
                key: None,
            },
        ];
        assert_eq!(keys(&lines), vec![Hex::new("E6")]);
        assert!(keys(&lines[1..]).is_empty());
    }
}
