//! What became of a CPU, in the operator's words: `ferrite run` says it on
//! its screen, the Support Element as its event and in its log.

use ferrite_control::{
    Ended, InterruptionClass, NoInstruction, RegisterKind, StepInterruption, StepRecord,
    StepRegister,
};
use ferrite_isa::{FacilitySet, S370_FACILITIES, S370_TABLES, disassemble_for};

use crate::message::{Message, number};

/// Why a CPU no longer runs, for the operator, and the state it leaves;
/// with more than one CPU (`cpus`), naming it. A stop at the
/// instruction-step position has the PSW (D218 Q6), and where it ended a
/// step the lines of [`step_lines`] after the first (D263).
pub fn reason(ended: &Ended, cpu: u16, cpus: u16) -> (Message, &'static str) {
    let the_cpu = if cpus > 1 {
        format!("CPU {cpu:X}")
    } else {
        "the CPU".to_string()
    };
    let on = if cpus > 1 {
        format!("CPU {cpu:X}: ")
    } else {
        String::new()
    };
    let hex = |psw: &[u8; 8]| psw.iter().map(|b| format!("{b:02X}")).collect::<String>();
    match ended {
        Ended::DisabledWait { psw } => (
            Message::warning(
                number::DISABLED_WAIT,
                format!("{on}disabled wait, PSW {}", hex(psw)),
            ),
            "disabled wait",
        ),
        Ended::Stopped { psw: None, .. } => (
            Message::info(number::STOPPED, format!("{the_cpu} stopped")),
            "stopped",
        ),
        // FE0211I at the instruction-step position, as every start ends
        // there (D218 Q6).
        Ended::Stopped {
            psw: Some(psw),
            step,
            ..
        } => {
            let mut lines = vec![format!(
                "{the_cpu} stopped, instruction step, PSW {}",
                words(psw)
            )];
            lines.extend(step.iter().flat_map(|s| step_lines(s)));
            (Message::info(number::STOPPED, lines.join("\n")), "stopped")
        }
        Ended::CheckStop => (
            Message::warning(number::CHECK_STOP, format!("{the_cpu}: check stop")),
            "check stop",
        ),
        Ended::Unimplemented(what) => (
            Message::error(
                number::UNIMPLEMENTED,
                format!("{on}not implemented yet: {what}"),
            ),
            "not implemented",
        ),
    }
}

/// A PSW as two words.
fn words(psw: &[u8; 8]) -> String {
    let word = |b: &[u8]| b.iter().map(|b| format!("{b:02X}")).collect::<String>();
    format!("{} {}", word(&psw[..4]), word(&psw[4..]))
}

/// The width of a line of registers: with the eight columns by which the
/// lines after a message's first are indented, a screen's 80.
const WIDTH: usize = 72;

/// The registers to a line at most.
const TO_A_LINE: usize = 4;

/// What a CPU did in a step, a line each (D263): the interruptions before
/// the instruction, the instruction with its address and image, after
/// EXECUTE its target, or why there is none, the registers it used or
/// changed, and the interruptions after it. The contents of storage
/// operands are not among them.
pub fn step_lines(step: &StepRecord) -> Vec<String> {
    let mut lines: Vec<String> = step.before.iter().map(interruption).collect();
    for i in &step.executed {
        let image: String = i.bytes.iter().map(|b| format!("{b:02X}")).collect();
        let mut installed = FacilitySet::default();
        for f in S370_FACILITIES.iter().filter(|_| i.relative) {
            if f.id == "immediate-and-relative" {
                installed.insert(f.index);
            }
        }
        let text =
            disassemble_for(&S370_TABLES, &i.bytes, &installed).unwrap_or_else(|| "?".into());
        lines.push(format!(
            "{:06X}  {image:<12}  {}",
            i.address,
            text.trim_end()
        ));
    }
    let begun = !step.executed.is_empty();
    if let Some(why) = step.none.filter(|_| !begun) {
        let why = match why {
            NoInstruction::Wait => "wait state",
            NoInstruction::Fetch => "program interruption at its fetch",
            NoInstruction::Reflected => "page fault reflected to the virtual machine",
            NoInstruction::Stopped => "stopped before it",
        };
        lines.push(format!("no instruction executed, {why}"));
    }
    for (kind, name, digits) in [
        (RegisterKind::General, "GPR", 8),
        (RegisterKind::Control, "CR", 8),
        (RegisterKind::FloatingPoint, "FPR", 16),
    ] {
        let of_kind = step.registers.iter().filter(|r| r.kind == kind);
        registers(&mut lines, name, of_kind.map(|r| register(r, digits)));
    }
    if begun && step.none == Some(NoInstruction::Reflected) {
        lines.push("not completed, page fault reflected to the virtual machine".into());
    }
    lines.extend(step.after.iter().map(interruption));
    lines
}

/// An interruption in a line.
fn interruption(i: &StepInterruption) -> String {
    let what = match i.class {
        InterruptionClass::Program => format!("program interruption {:04X}", i.code),
        InterruptionClass::SupervisorCall => {
            format!("supervisor-call interruption {:04X}", i.code)
        }
        InterruptionClass::External => format!("external interruption {:04X}", i.code),
        InterruptionClass::Io => format!("I/O interruption {:03X}", i.code),
        InterruptionClass::Restart => "restart interruption".to_string(),
    };
    format!("{what}, new PSW {}", words(&i.psw))
}

/// A register: its number, in decimal as in the instruction, and its
/// value; of one that changed the old and the new one.
fn register(r: &StepRegister, digits: usize) -> String {
    if r.before == r.after {
        format!("{} {:0digits$X}", r.number, r.after)
    } else {
        format!(
            "{} {:0digits$X} -> {:0digits$X}",
            r.number, r.before, r.after
        )
    }
}

/// The lines of the registers of one kind, each with its name.
fn registers(lines: &mut Vec<String>, name: &str, all: impl Iterator<Item = String>) {
    let mut on_line = TO_A_LINE;
    for r in all {
        match lines.last_mut() {
            Some(line) if on_line < TO_A_LINE && line.len() + 2 + r.len() <= WIDTH => {
                line.push_str("  ");
                line.push_str(&r);
                on_line += 1;
            }
            _ => {
                lines.push(format!("{name} {r}"));
                on_line = 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use ferrite_control::{StepInstruction, StoppedBy};

    use super::*;

    const PSW: [u8; 8] = [0x07, 0x0C, 0x20, 0, 0, 0x20, 0x1F, 0x0C];

    fn at(address: u32, bytes: &[u8]) -> StepInstruction {
        StepInstruction {
            address,
            bytes: bytes.to_vec(),
            relative: false,
        }
    }

    fn general(number: u8, before: u64, after: u64) -> StepRegister {
        StepRegister {
            kind: RegisterKind::General,
            number,
            before,
            after,
        }
    }

    fn record() -> StepRecord {
        StepRecord {
            before: Vec::new(),
            executed: Vec::new(),
            none: None,
            registers: Vec::new(),
            after: Vec::new(),
        }
    }

    /// The message of a step: its first line as before D263, then what
    /// was executed, below the text.
    #[test]
    fn a_step_shows_its_instruction() {
        let step = StepRecord {
            executed: vec![at(0x20_1F08, &[0x58, 0x20, 0xC0, 0x10])],
            registers: vec![general(2, 0, 0x1_2340), general(12, 0x20_5000, 0x20_5000)],
            ..record()
        };
        let mut ended = Ended::Stopped {
            by: StoppedBy::Step,
            psw: Some(PSW),
            step: Some(Box::new(step)),
        };
        assert_eq!(
            reason(&ended, 0, 1).0.to_string(),
            "FE0211I the CPU stopped, instruction step, PSW 070C2000 00201F0C\n        \
             201F08  5820C010      L     2,16(0,12)\n        \
             GPR 2 00000000 -> 00012340  12 00205000"
        );
        assert!(
            reason(&ended, 1, 2)
                .0
                .text
                .starts_with("CPU 1 stopped, instruction step, PSW 070C2000 00201F0C\n201F08  58")
        );
        // The stop of a compare, which ends no step: the line alone.
        if let Ended::Stopped { step, .. } = &mut ended {
            *step = None;
        }
        assert_eq!(
            reason(&ended, 0, 1).0.to_string(),
            "FE0211I the CPU stopped, instruction step, PSW 070C2000 00201F0C"
        );
    }

    /// A record without an instruction's bytes, or with too few, as from
    /// another version: its line all the same.
    #[test]
    fn an_image_that_is_not_whole() {
        let step = StepRecord {
            executed: vec![at(0x1000, &[]), at(0x2000, &[0x58, 0x20])],
            ..record()
        };
        let empty = " ".repeat(12);
        assert_eq!(
            step_lines(&step),
            [
                format!("001000  {empty}  ?"),
                "002000  5820          ?".to_string()
            ]
        );
    }

    /// EXECUTE and its target, images of two, four and six bytes, an
    /// operation code that is not in the tables; control and
    /// floating-point registers on lines of their own.
    #[test]
    fn the_lines_of_instructions() {
        let mut fpr = general(2, 0, 0x4110_0000_0000_0000);
        fpr.kind = RegisterKind::FloatingPoint;
        let mut cr = general(6, 0, 0xFF00_0000);
        cr.kind = RegisterKind::Control;
        let step = StepRecord {
            executed: vec![
                at(0x1000, &[0x44, 0x10, 0xC0, 0x20]),
                at(0x2020, &[0xD2, 0x07, 0x10, 0x00, 0x20, 0x04]),
                at(0x2030, &[0x18, 0x12]),
                at(0x2032, &[0xFF, 0x07, 0x10, 0x00, 0x20, 0x04]),
            ],
            registers: vec![general(1, 7, 7), cr, fpr],
            ..record()
        };
        assert_eq!(
            step_lines(&step),
            [
                "001000  4410C020      EX    1,32(0,12)",
                "002020  D20710002004  MVC   0(8,1),4(2)",
                "002030  1812          LR    1,2",
                "002032  FF0710002004  ?",
                "GPR 1 00000007",
                "CR 6 00000000 -> FF000000",
                "FPR 2 0000000000000000 -> 4110000000000000",
            ]
        );
    }

    /// An instruction whose operand's page fault the VM assist reflected.
    #[test]
    fn an_instruction_not_completed() {
        let step = StepRecord {
            executed: vec![at(0x1000, &[0x58, 0x20, 0xC0, 0x10])],
            none: Some(NoInstruction::Reflected),
            registers: vec![general(12, 0x5000, 0x5000)],
            ..record()
        };
        assert_eq!(
            step_lines(&step),
            [
                "001000  5820C010      L     2,16(0,12)",
                "GPR 12 00005000",
                "not completed, page fault reflected to the virtual machine",
            ]
        );
    }

    /// X'84' is S/370's WRITE DIRECT, but on a CPU with the
    /// immediate-and-relative-instruction facility BRXH.
    #[test]
    fn a_code_that_a_facility_gives_another_meaning() {
        for (relative, text) in [
            (false, "001000  84240010      WRD   16(0),X'24'"),
            (true, "001000  84240010      BRXH  2,4,16"),
        ] {
            let mut i = at(0x1000, &[0x84, 0x24, 0x00, 0x10]);
            i.relative = relative;
            let step = StepRecord {
                executed: vec![i],
                ..record()
            };
            assert_eq!(step_lines(&step), [text]);
        }
    }

    /// At most four registers to a line, fewer where 80 columns with the
    /// indentation have no room for them.
    #[test]
    fn registers_fill_lines() {
        let step = StepRecord {
            registers: vec![
                general(9, 0, 1),
                general(10, 0, 1),
                general(11, 0, 1),
                general(12, 0, 1),
                general(1, 1, 1),
                general(2, 1, 1),
                general(3, 1, 1),
                general(4, 1, 1),
                general(5, 1, 1),
            ],
            ..record()
        };
        let lines = step_lines(&step);
        assert_eq!(
            lines,
            [
                "GPR 9 00000000 -> 00000001  10 00000000 -> 00000001",
                "GPR 11 00000000 -> 00000001  12 00000000 -> 00000001  1 00000001",
                "GPR 2 00000001  3 00000001  4 00000001  5 00000001",
            ]
        );
        assert!(lines.iter().all(|l| l.len() <= WIDTH));
    }

    /// The interruptions in their order, before and after; without an
    /// instruction why there is none.
    #[test]
    fn the_lines_of_interruptions() {
        let taken = |class, code| StepInterruption {
            class,
            code,
            psw: PSW,
        };
        let new = "new PSW 070C2000 00201F0C";
        let step = StepRecord {
            before: vec![
                taken(InterruptionClass::External, 0x1004),
                taken(InterruptionClass::Io, 0x00E),
                taken(InterruptionClass::Restart, 0),
            ],
            executed: vec![at(0x1000, &[0x0A, 0x05])],
            after: vec![
                taken(InterruptionClass::SupervisorCall, 5),
                taken(InterruptionClass::Program, 6),
            ],
            ..record()
        };
        assert_eq!(
            step_lines(&step),
            [
                format!("external interruption 1004, {new}"),
                format!("I/O interruption 00E, {new}"),
                format!("restart interruption, {new}"),
                "001000  0A05          SVC   5".to_string(),
                format!("supervisor-call interruption 0005, {new}"),
                format!("program interruption 0006, {new}"),
            ]
        );
        for (none, line) in [
            (NoInstruction::Wait, "wait state"),
            (NoInstruction::Fetch, "program interruption at its fetch"),
            (
                NoInstruction::Reflected,
                "page fault reflected to the virtual machine",
            ),
            (NoInstruction::Stopped, "stopped before it"),
        ] {
            let step = StepRecord {
                before: vec![taken(InterruptionClass::External, 0x40)],
                none: Some(none),
                ..record()
            };
            assert_eq!(
                step_lines(&step),
                [
                    format!("external interruption 0040, {new}"),
                    format!("no instruction executed, {line}"),
                ]
            );
        }
    }

    #[test]
    fn a_cpu_is_named_where_there_are_more() {
        let wait = Ended::DisabledWait {
            psw: [0, 2, 0, 0, 0, 0, 0, 0x0F],
        };
        assert_eq!(
            reason(&wait, 0, 1).0.to_string(),
            "FE0210W disabled wait, PSW 000200000000000F"
        );
        assert_eq!(
            reason(&wait, 1, 2).0.to_string(),
            "FE0210W CPU 1: disabled wait, PSW 000200000000000F"
        );
        assert_eq!(
            reason(&Ended::CheckStop, 0, 1).0.to_string(),
            "FE0226W the CPU: check stop"
        );
        assert_eq!(
            reason(&Ended::CheckStop, 1, 2).0.to_string(),
            "FE0226W CPU 1: check stop"
        );
    }
}
