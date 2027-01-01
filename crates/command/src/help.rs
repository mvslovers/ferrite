//! `help`: the operator's commands, a line each, and `help COMMAND`, one
//! command with its operands and examples.
//!
//! The syntax of each command is here once: the errors that show a usage
//! take it from here, and the tests go through [`TOPICS`], so that a
//! command, a short form or an operand without its help fails them.
//!
//! The texts are ASCII, as DIAGNOSE X'008' gives them to a program in
//! EBCDIC, and at most 72 columns wide.

use crate::short;

/// The operands that a syntax names in lowercase, as the commands' own
/// words: a value stands in their place.
const VALUES: [&str; 2] = ["[cpu]", "[profile]"];

/// `display storage`.
pub const DISPLAY_STORAGE: &str = "display storage absolute|real|virtual ADDR[.LEN] [cpu N]";
/// `display key`.
pub const DISPLAY_KEY: &str = "display key ADDR[.LEN]";
/// `display` of registers.
pub const DISPLAY_REGISTERS: &str = "display psw|gpr|cr|fpr|prefix|timer|ckc [cpu N]";
/// `display cpu`.
pub const DISPLAY_CPU: &str = "display cpu [N]";
/// `display trace`.
pub const DISPLAY_TRACE: &str = "display trace [N]";
/// `alter storage`.
pub const ALTER_STORAGE: &str = "alter storage absolute|real|virtual ADDR HEX [cpu N]";
/// `alter key`.
pub const ALTER_KEY: &str = "alter key ADDR KEY ...";
/// `alter` of registers.
pub const ALTER_REGISTERS: &str = "alter psw|gpr|cr|fpr|prefix|timer|ckc [R] HEX ... [cpu N]";
/// `store status`.
pub const STORE_STATUS: &str = "store status [cpu N]";
/// `dump`.
pub const DUMP: &str = "dump FILE";
/// `compare`, which sets a compare.
pub const COMPARE: &str = "compare instruction|store|fetch|any|io ADDR [logical|real|absolute] [stop [all]|trace] [cpu N]";
/// `compare off`.
pub const COMPARE_OFF: &str = "compare off [N|all]";
/// `rate`.
pub const RATE: &str = "rate step|process [cpu N]";

/// The columns of a line: with the message's number before it, it fits a
/// terminal of 80.
const WIDTH: usize = 72;
/// Where the text begins beside a command of the list.
const LIST: usize = 27;
/// Where the text begins beside an operand or an example.
const DETAIL: usize = 28;

/// One command of the operator's.
pub struct Topic {
    /// The words that name it; of a word `a|b`, either.
    pub words: &'static [&'static str],
    /// How the list names it: its syntax, cut where that is long.
    label: &'static str,
    /// What it does, for the list.
    summary: &'static str,
    /// Its forms, each with its full syntax and what it does.
    pub forms: &'static [(&'static str, &'static str)],
    /// The operands, each with its meaning and what holds without it.
    operands: &'static [(&'static str, &'static str)],
    /// Lines that work as they stand, each with what it does.
    pub examples: &'static [(&'static str, &'static str)],
}

/// The address of a CPU, of the commands for one CPU.
const CPU: (&str, &str) = (
    "cpu",
    "the CPU's address, in hexadecimal; CPU 0 without one",
);
/// `cpu N` of the commands that look at a CPU's storage or registers.
const CPU_N: (&str, &str) = ("cpu N", "the CPU, by its address; CPU 0 without it");
/// The kind of address of `display storage` and `alter storage`.
const SPACE: (&str, &str) = (
    "absolute|real|virtual",
    "the kind of address, also a, r or v: real by the CPU's prefix, virtual by its CR0 and CR1",
);
/// The registers of `display` and `alter`.
const REGISTERS: (&str, &str) = (
    "psw|gpr|cr|fpr|prefix|timer|ckc",
    "the PSW, the general, control or floating-point registers, the prefix, the CPU timer or the clock comparator",
);

/// Every command, in the order of the list.
pub const TOPICS: &[Topic] = &[
    Topic {
        words: &["/"],
        label: "/<text>",
        summary: "type a line at the integrated console",
        forms: &[(
            "/<text>",
            "type a line at the integrated console (a 3215) and press END",
        )],
        operands: &[(
            "<text>",
            "the line for the system, as typed; without one, END alone",
        )],
        examples: &[
            ("/d a,l", "the command d a,l for MVS"),
            ("/", "an empty line"),
        ],
    },
    Topic {
        words: &["cancel"],
        label: "cancel",
        summary: "press CANCEL at the integrated console",
        forms: &[(
            "cancel",
            "press CANCEL at the integrated console: the read that waits ends with unit exception",
        )],
        operands: &[],
        examples: &[("cancel", "end the line the system waits for, unsent")],
    },
    Topic {
        words: &["start"],
        label: "start [cpu]",
        summary: "start a CPU, or those stopped",
        forms: &[("start [cpu]", "start the CPU")],
        operands: &[(
            "cpu",
            "the CPU's address, in hexadecimal; without one, the CPUs that the operator or a compare stopped, else CPU 0",
        )],
        examples: &[
            ("start", "go on after stop, or execute one step"),
            ("start 1", "start CPU 1"),
        ],
    },
    Topic {
        words: &["stop"],
        label: "stop [cpu]",
        summary: "stop a CPU, or all",
        forms: &[("stop [cpu]", "stop the CPU")],
        operands: &[(
            "cpu",
            "the CPU's address, in hexadecimal; without one, all CPUs",
        )],
        examples: &[("stop", "stop all CPUs"), ("stop 1", "stop CPU 1")],
    },
    Topic {
        words: &["restart"],
        label: "restart [cpu]",
        summary: "PSW restart",
        forms: &[(
            "restart [cpu]",
            "PSW restart: the CPU goes on with the restart new PSW",
        )],
        operands: &[CPU],
        examples: &[("restart", "PSW restart of CPU 0")],
    },
    Topic {
        words: &["interrupt"],
        label: "interrupt [cpu]",
        summary: "the interrupt key",
        forms: &[(
            "interrupt [cpu]",
            "the interrupt key: an external interruption",
        )],
        operands: &[CPU],
        examples: &[("interrupt", "press CPU 0's interrupt key")],
    },
    Topic {
        words: &["checkstop"],
        label: "checkstop [cpu]",
        summary: "put a CPU into the check-stop state",
        forms: &[(
            "checkstop [cpu]",
            "the CPU enters the check-stop state, as by a machine malfunction; a CPU reset (reset normal) leaves it",
        )],
        operands: &[CPU],
        examples: &[("checkstop 1", "a malfunction of CPU 1")],
    },
    Topic {
        words: &["load"],
        label: "load [profile] ...",
        summary: "load (IPL) by a load profile",
        forms: &[(
            "load [profile] [clear|normal] [stop] [noscript]",
            "load (IPL) by a load profile; the words after its name in any order",
        )],
        operands: &[
            (
                "profile",
                "the load profile, a file of profiles/load/ without .toml; without one, that of the activation, else default",
            ),
            (
                "clear|normal",
                "with or without clearing storage, instead of the profile's type",
            ),
            ("stop", "CPU 0 stops after the PSW is loaded"),
            ("noscript", "without the profile's script"),
        ],
        examples: &[
            ("load", "load as at the activation"),
            ("load clear stop", "clear storage, load, and stop there"),
            ("load default noscript", "by the profile default, no script"),
        ],
    },
    Topic {
        words: &["reset"],
        label: "reset normal|clear",
        summary: "system reset",
        forms: &[("reset normal|clear", "system reset")],
        operands: &[
            ("normal", "storage and its keys stay"),
            ("clear", "storage, its keys and the registers are cleared"),
        ],
        examples: &[("reset normal", "system reset, storage as it is")],
    },
    Topic {
        words: &["mount"],
        label: "mount <device> <file> ...",
        summary: "place a deck in a reader, or mount a tape",
        forms: &[
            (
                "mount <device> <file> [binary] [noeof]",
                "place a deck in a card reader and press End of File",
            ),
            ("mount <device> <file> [ro]", "mount a tape"),
        ],
        operands: &[
            ("<device>", "the device's address"),
            ("<file>", "the deck or tape, relative to the CPC directory"),
            ("binary", "cards of 80 bytes as they are; else text"),
            ("noeof", "End of File not pressed: more decks follow"),
            ("ro", "without a write ring; else the tape can be written"),
        ],
        examples: &[
            ("mount 00C hello.jcl", "a deck of text into the reader 00C"),
            ("mount 480 backup.aws ro", "a tape, not to be written"),
        ],
    },
    Topic {
        words: &["unmount"],
        label: "unmount <device>",
        summary: "unload a tape",
        forms: &[("unmount <device>", "unload a tape")],
        operands: &[("<device>", "the tape drive's address")],
        examples: &[("unmount 480", "take the tape off drive 480")],
    },
    Topic {
        words: &["offload"],
        label: "offload <device>",
        summary: "a disk's usage counts owe an offload",
        forms: &[(
            "offload <device>",
            "the disk's usage counts owe an offload on that path, as if a count had reached its width: a simulation, not an operator action of the 3830 or 3880; the next Start I/O there meets unit check",
        )],
        operands: &[("<device>", "the disk's address on that path")],
        examples: &[("offload 190", "for the disk 190")],
    },
    Topic {
        words: &["fault"],
        label: "fault <device> ...",
        summary: "errors of a disk's medium: set, list, clear",
        forms: &[
            (
                "fault <device> [clear [PLACE]]",
                "list the disk's errors of the medium, or clear them",
            ),
            (
                "fault <device> <cyl> <head> ha|<record> count|key|data KIND [times N] [at D] [pattern HEX]",
                "an error of the medium on a track",
            ),
            (
                "fault <device> block <n> id|data KIND [times N] [at D] [pattern HEX]",
                "an error in a block of a 3370",
            ),
        ],
        operands: &[
            ("<device>", "the disk's address"),
            (
                "clear PLACE",
                "only the errors there: <cyl> <head> or block <n>, also with what follows them; without a PLACE, all",
            ),
            ("<cyl> <head>", "the track, in decimal"),
            (
                "ha|<record>",
                "its home address or a record: 0 is R0, 1 the first after it; id HH, those numbered X'HH'",
            ),
            ("count|key|data", "the area of the record; none with ha"),
            ("block <n>", "the block, in decimal, from 0"),
            ("id|data", "the block's ID field or its data"),
            ("KIND", "correctable, temporary or permanent"),
            ("times N", "it acts N times; without it, until cleared"),
            (
                "at D",
                "a correctable one's first byte in error, 0 without it",
            ),
            ("pattern HEX", "its bits in error, 80 without it"),
        ],
        examples: &[
            (
                "fault 190 0 1 1 data permanent",
                "record 1 of cylinder 0, head 1 cannot be read",
            ),
            ("fault 190", "the errors set on the disk 190"),
            ("fault 190 clear", "clear them all"),
        ],
    },
    Topic {
        words: &["status"],
        label: "status [cpu]",
        summary: "each CPU's state, PSW and rate control",
        forms: &[(
            "status [cpu]",
            "each CPU's state, PSW and rate control, the test indicator, and the steps",
        )],
        operands: &[(
            "cpu",
            "the CPU's address, in hexadecimal; without one, every CPU",
        )],
        examples: &[("status", "every CPU")],
    },
    Topic {
        words: &["maxrates"],
        label: "maxrates",
        summary: "the highest rates since the power-on reset",
        forms: &[(
            "maxrates",
            "the highest instruction rate, of all CPUs together, and the highest I/O rate since the power-on reset, each over one second and with the time it was reached; a load and a system reset keep them",
        )],
        operands: &[],
        examples: &[("maxrates", "both, with their times")],
    },
    Topic {
        words: &["compare"],
        label: "compare ...",
        summary: "address compares: set, list, end",
        forms: &[
            (
                COMPARE,
                "an address compare: stop or trace when a reference of that type is made at ADDR",
            ),
            (COMPARE_OFF, "end a compare, or all"),
            ("compare", "list the compares, numbered, with their matches"),
        ],
        operands: &[
            (
                "instruction|store|fetch|any|io",
                "the reference: an instruction executed, storage changed or read by a CPU, any of these, or a channel's; also i, s, f",
            ),
            ("ADDR", "the address, in hexadecimal"),
            (
                "logical|real|absolute",
                "the kind of address, also l, r or a; logical without it, for io absolute",
            ),
            (
                "stop [all]",
                "stop the CPU, or every CPU; so without a word here",
            ),
            ("trace", "add an entry to display trace, and go on"),
            (
                "cpu N",
                "only that CPU's references (io: the CPU it stops); every CPU's without it",
            ),
            ("off [N|all]", "the compare's number; without one, all"),
        ],
        examples: &[
            ("c i 201f08", "stop before the instruction at 201F08"),
            (
                "compare store 1000 real trace",
                "trace who changes real storage at 1000",
            ),
            ("compare off 1", "end compare 1"),
        ],
    },
    Topic {
        words: &["rate"],
        label: RATE,
        summary: "execute step by step, or run",
        forms: &[(RATE, "the rate control")],
        operands: &[
            ("step", "each start executes one instruction and shows it"),
            ("process", "the CPU runs"),
            ("cpu N", "the CPU, by its address; every CPU without it"),
        ],
        examples: &[
            ("rate step", "from now on, start executes one instruction"),
            ("rate process", "back to normal; start then runs"),
        ],
    },
    Topic {
        words: &["display", "storage"],
        label: "display storage ...",
        summary: "storage in hex and EBCDIC",
        forms: &[(DISPLAY_STORAGE, "storage in hex and EBCDIC")],
        operands: &[
            SPACE,
            ("ADDR", "the first byte's address, in hexadecimal"),
            (
                "LEN",
                "the bytes, in hexadecimal: 40 without it, at most 1000; also after a blank, ADDR LEN",
            ),
            CPU_N,
        ],
        examples: &[
            ("dr 412ac.20", "X'20' bytes at the real address 412AC"),
            ("dv 201f0", "X'40' bytes at the virtual address 201F0"),
            ("display storage absolute 0.100", "the first X'100' bytes"),
        ],
    },
    Topic {
        words: &["display", "key"],
        label: DISPLAY_KEY,
        summary: "storage keys",
        forms: &[(DISPLAY_KEY, "the storage keys of the 2K blocks")],
        operands: &[
            ("ADDR", "an absolute address, in hexadecimal"),
            (
                "LEN",
                "the bytes, in hexadecimal: 1000 without it; also after a blank, ADDR LEN",
            ),
        ],
        examples: &[("dk 20000.4000", "the keys of the 16K at 20000")],
    },
    Topic {
        words: &["display", "psw|gpr|cr|fpr|prefix|timer|ckc"],
        label: DISPLAY_REGISTERS,
        summary: "a CPU's registers",
        forms: &[(DISPLAY_REGISTERS, "a CPU's registers")],
        operands: &[REGISTERS, CPU_N],
        examples: &[
            ("dp", "CPU 0's PSW"),
            ("display gpr cpu 1", "CPU 1's general registers"),
        ],
    },
    Topic {
        words: &["display", "cpu"],
        label: DISPLAY_CPU,
        summary: "all of a CPU, or of each",
        forms: &[(DISPLAY_CPU, "the state and all registers of a CPU")],
        operands: &[(
            "N",
            "the CPU's address, in hexadecimal; without one, each CPU",
        )],
        examples: &[("display cpu 0", "all of CPU 0")],
    },
    Topic {
        words: &["display", "trace"],
        label: DISPLAY_TRACE,
        summary: "the trace of the compares",
        forms: &[(DISPLAY_TRACE, "the last entries of the compares' trace")],
        operands: &[("N", "how many, in decimal; 20 without it")],
        examples: &[("display trace 5", "the last five entries")],
    },
    Topic {
        words: &["alter", "storage"],
        label: "alter storage ...",
        summary: "change storage, CPUs stopped",
        forms: &[(
            ALTER_STORAGE,
            "store the bytes HEX from ADDR, every CPU stopped",
        )],
        operands: &[
            SPACE,
            ("ADDR", "the first byte's address, in hexadecimal"),
            (
                "HEX",
                "the bytes, two hex digits each, at most X'1000' of them; blanks may stand between them",
            ),
            CPU_N,
        ],
        examples: &[
            ("ar 54B200 4040c1d900", "five bytes at the real address"),
            (
                "alter storage virtual 201f0 4700",
                "two bytes at the virtual address",
            ),
        ],
    },
    Topic {
        words: &["alter", "key"],
        label: ALTER_KEY,
        summary: "change storage keys, CPUs stopped",
        forms: &[(
            ALTER_KEY,
            "set the storage key of the 2K block at ADDR, and those of the blocks after it, every CPU stopped",
        )],
        operands: &[
            (
                "ADDR",
                "an absolute address in the first block, in hexadecimal",
            ),
            (
                "KEY",
                "two hex digits, a KEY for each block, 32 at most: the access key, then the sum of 8 fetch protection, 4 reference and 2 change",
            ),
        ],
        examples: &[
            ("ak 20000 80", "key 8 for the 2K at 20000, all bits off"),
            (
                "ak 20000 F8 F8",
                "key F with fetch protection for the 4K at 20000",
            ),
        ],
    },
    Topic {
        words: &["alter", "psw|gpr|cr|fpr|prefix|timer|ckc"],
        label: "alter psw|gpr|cr|fpr|prefix|timer|ckc ...",
        summary: "change a stopped CPU's registers",
        forms: &[(ALTER_REGISTERS, "change a stopped CPU's registers")],
        operands: &[
            REGISTERS,
            (
                "R",
                "the first register to change, 0 without it: 0 to F for gpr and cr, in decimal for fpr",
            ),
            (
                "HEX",
                "a value for each register from there on: 8 hex digits for gpr, cr and the prefix, 16 for the others",
            ),
            CPU_N,
        ],
        examples: &[
            ("alter gpr 5 0000000A", "general register 5"),
            ("alter gpr 0 00000001 00000002", "general registers 0 and 1"),
            ("alter psw 00080000 00201F08", "the PSW"),
        ],
    },
    Topic {
        words: &["store", "status"],
        label: STORE_STATUS,
        summary: "store a stopped CPU's status",
        forms: &[(STORE_STATUS, "store a stopped CPU's status at X'D8'-X'1FF'")],
        operands: &[CPU_N],
        examples: &[("store status", "CPU 0's status")],
    },
    Topic {
        words: &["dump"],
        label: DUMP,
        summary: "write all of storage to files",
        forms: &[(
            DUMP,
            "all of storage to FILE, the keys to FILE.keys, the CPUs' states to FILE.txt, the compares' trace to FILE.trace",
        )],
        operands: &[(
            "FILE",
            "relative to the CPC directory; ferritectl do writes the files where it runs",
        )],
        examples: &[("dump hang1", "hang1, hang1.keys and hang1.txt")],
    },
    Topic {
        words: &["script"],
        label: "script FILE",
        summary: "run the commands of a file",
        forms: &[("script FILE", "run the steps of FILE in the background")],
        operands: &[(
            "FILE",
            "relative to the CPC directory, a step a line: a command, /text, pause N, wait TEXT [SECONDS], reply TEXT ANSWER, or # and a comment",
        )],
        examples: &[("script evening.txt", "run the steps of evening.txt")],
    },
    Topic {
        words: &["sh"],
        label: "sh COMMAND",
        summary: "a host shell command",
        forms: &[(
            "sh COMMAND",
            "a host shell command in the CPC directory, with [diag8] shell = true in cpc.toml; not with ferritectl do",
        )],
        operands: &[("COMMAND", "the rest of the line, as typed")],
        examples: &[("sh ls -l", "list the CPC directory")],
    },
    Topic {
        words: &["help"],
        label: "help [COMMAND]",
        summary: "the commands, or one with examples",
        forms: &[(
            "help [COMMAND]",
            "the commands, or one of them with its operands and examples",
        )],
        operands: &[(
            "COMMAND",
            "a command or a short form; what follows it is ignored, so that a line that was refused can stand there",
        )],
        examples: &[
            ("help compare", "how to set an address compare"),
            ("help dr", "display storage, by its short form"),
        ],
    },
    Topic {
        words: &["quit"],
        label: "quit [force]",
        summary: "end, closing all media",
        forms: &[("quit [force]", "end, closing all media")],
        operands: &[(
            "force",
            "also while a system is up: without it a quit that is typed asks once then, and one by ferritectl do is refused",
        )],
        examples: &[("quit", "end; type it again if it asks")],
    },
];

impl Topic {
    /// Whether `word` is written in the command's syntax as it is typed,
    /// not in place of a value: `real`, but not `ADDR`, `<file>` or the
    /// `[cpu]` of `start`.
    fn has_literal(&self, word: &str) -> bool {
        self.forms
            .iter()
            .flat_map(|(syntax, _)| syntax.split_whitespace())
            .filter(|part| !part.contains('<') && !VALUES.contains(part))
            .flat_map(|part| part.split(['[', ']', '|', '.']))
            .filter(|w| !w.is_empty() && w.bytes().all(|b| b.is_ascii_lowercase()))
            .any(|w| w.eq_ignore_ascii_case(word))
    }

    /// Whether the command's word at `at` is `word`.
    fn has(&self, at: usize, word: &str) -> bool {
        self.words
            .get(at)
            .is_some_and(|w| w.split('|').any(|w| w.eq_ignore_ascii_case(word)))
    }

    /// The short forms that stand for the command, each with its full words.
    fn short(&self) -> impl Iterator<Item = (&'static str, &'static [&'static str])> + '_ {
        short::COMMANDS.into_iter().filter(|(_, long)| {
            long.len() >= self.words.len()
                && self
                    .words
                    .iter()
                    .enumerate()
                    .all(|(n, _)| self.has(n, long[n]))
        })
    }

    /// The command with its operands, short forms and examples.
    fn text(&self) -> String {
        let mut lines = Vec::new();
        for (syntax, what) in self.forms {
            lines.extend(wrapped(syntax, WIDTH, "      "));
            lines.extend(
                wrapped(what, WIDTH - 2, "")
                    .iter()
                    .map(|l| format!("  {l}")),
            );
        }
        let mut part = |title: &str, rows: Vec<(&str, String)>| {
            if !rows.is_empty() {
                lines.push(title.to_owned());
            }
            for (label, text) in rows {
                lines.extend(row(&format!("  {label}"), &text, DETAIL));
            }
        };
        let owned = |rows: &[(&'static str, &'static str)]| -> Vec<(&'static str, String)> {
            rows.iter().map(|(l, t)| (*l, (*t).to_owned())).collect()
        };
        part("Operands:", owned(self.operands));
        part(
            "Short forms:",
            self.short().map(|(s, long)| (s, long.join(" "))).collect(),
        );
        part("Examples:", owned(self.examples));
        lines.join("\n")
    }
}

/// `text` in lines of at most `width` columns, broken at blanks; those after
/// the first begin with `indent`.
fn wrapped(text: &str, width: usize, indent: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        if !line.trim().is_empty() && line.len() + 1 + word.len() > width {
            lines.push(std::mem::replace(&mut line, indent.to_owned()));
        }
        if !line.trim().is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    lines.push(line);
    lines
}

/// `text` beside `label`, from the column `at` on; below it, where the label
/// leaves no room.
fn row(label: &str, text: &str, at: usize) -> Vec<String> {
    let mut text = wrapped(text, WIDTH - at, "").into_iter();
    let mut lines = Vec::new();
    if label.len() + 1 < at {
        lines.push(format!("{label:at$}{}", text.next().unwrap_or_default()));
    } else {
        lines.push(label.to_owned());
    }
    lines.extend(text.map(|l| format!("{:at$}{l}", "")));
    lines
}

/// The commands, a line each.
fn list() -> String {
    let mut lines = vec!["The commands, their short forms in parentheses:".to_owned()];
    for t in TOPICS {
        let short: Vec<&str> = t.short().map(|(s, _)| s).collect();
        let summary = if short.is_empty() {
            t.summary.to_owned()
        } else {
            format!("{} ({})", t.summary, short.join(", "))
        };
        lines.extend(row(t.label, &summary, LIST));
    }
    lines.push("d is display, and a is alter.".to_owned());
    lines.push("help COMMAND shows operands and examples: help compare, help dr".to_owned());
    lines.join("\n")
}

/// The commands that begin with the same word, `display` or `alter`: each
/// with its syntax and an example.
fn group(topics: &[&Topic]) -> String {
    let mut lines = Vec::new();
    for t in topics {
        for (syntax, _) in t.forms {
            lines.extend(wrapped(syntax, WIDTH, "      "));
        }
        lines.extend(row("", t.summary, 2));
        if let Some((line, what)) = t.examples.first() {
            lines.extend(row(&format!("  {line}"), what, DETAIL));
        }
    }
    let word = topics[0].words[0];
    let second = |t: &Topic| t.words[1].split('|').next().unwrap_or_default();
    let more: Vec<String> = topics
        .iter()
        .map(|t| format!("help {word} {}", second(t)))
        .collect();
    lines.extend(wrapped(
        &format!("More on each: {}", more.join(", ")),
        WIDTH,
        "  ",
    ));
    lines.join("\n")
}

/// Whether the words of `args` name a command and no more: one word, or a
/// command's own words and those of its syntax (`display storage real`,
/// `d s r`), with nothing that stands for an operand's value.
pub fn is_name(args: &[&str]) -> bool {
    let line = args.join(" ");
    if line.split_whitespace().count() < 2 {
        return true;
    }
    let words = short::words(&line);
    TOPICS.iter().any(|t| {
        let own = t.words.len();
        words.len() >= own
            && (0..own).all(|at| t.has(at, words[at]))
            && words[own..].iter().all(|w| t.has_literal(w))
    })
}

/// What `help` shows for the words after it: the commands without one, else
/// the command that they begin with, by its name or a short form. What
/// follows a command is ignored. A word that is no command is refused.
pub fn text(args: &[&str]) -> Result<String, String> {
    let line = args.join(" ");
    let words = short::words(&line);
    let Some(first) = words.first() else {
        return Ok(list());
    };
    // `/text` is one word.
    let first = if first.starts_with('/') { "/" } else { first };
    let same: Vec<&Topic> = TOPICS.iter().filter(|t| t.has(0, first)).collect();
    match (same.as_slice(), words.get(1)) {
        ([], _) => Err(format!("{first:?} is no command; help lists the commands")),
        ([one], None) => Ok(one.text()),
        (several, None) => Ok(group(several)),
        (several, Some(second)) => several
            .iter()
            .find(|t| t.words.len() == 1 || t.has(1, second))
            .map(|t| t.text())
            .ok_or_else(|| {
                let command = format!("{} {second}", several[0].words[0]);
                format!(
                    "{command:?} is no command; help {} shows what there is",
                    several[0].words[0]
                )
            }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The words of a syntax or a label, without its signs.
    fn names(text: &str) -> Vec<&str> {
        text.split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect()
    }

    fn help(line: &str) -> Result<String, String> {
        text(&line.split_whitespace().collect::<Vec<_>>())
    }

    /// Every command has its forms, each operand of theirs explained, one to
    /// three examples, and a line in the list.
    #[test]
    fn every_command_is_complete() {
        for t in TOPICS {
            let name = t.words.join(" ");
            let words: Vec<&str> = t.words.iter().flat_map(|w| names(w)).collect();
            assert!(!t.forms.is_empty(), "{name}");
            assert!((1..=3).contains(&t.examples.len()), "{name}");
            assert!(t.label.starts_with(t.words[0]), "{name}");
            assert!(list().contains(&format!("\n{}", t.label)), "{name}");
            let explained: Vec<&str> = t.operands.iter().flat_map(|(l, _)| names(l)).collect();
            for (syntax, what) in t.forms {
                assert!(!what.is_empty(), "{syntax}");
                assert!(syntax.starts_with(t.words[0]), "{syntax}");
                for operand in names(syntax) {
                    assert!(
                        words.contains(&operand) || explained.contains(&operand),
                        "{syntax}: {operand} is not explained"
                    );
                }
            }
        }
    }

    /// Each example is of its own command, short forms among them.
    #[test]
    fn an_example_is_of_its_command() {
        for t in TOPICS {
            for (line, _) in t.examples {
                assert_eq!(help(line), Ok(t.text()), "{line}");
            }
        }
    }

    /// Each short form has the help of its command, which names it, and the
    /// list has it.
    #[test]
    fn every_short_form_has_its_help() {
        for (short, long) in short::COMMANDS {
            let text = help(short).unwrap();
            assert_eq!(text, help(&long.join(" ")).unwrap(), "{short}");
            assert!(names(&list()).contains(&short), "{short}");
            // `d` and `a` are several commands.
            if !["d", "a"].contains(&short) {
                assert!(text.contains(&format!("\n  {short:26}{}", long.join(" "))));
            }
        }
    }

    #[test]
    fn what_follows_help() {
        assert_eq!(help(""), Ok(list()));
        let storage = help("display storage").unwrap();
        assert!(storage.starts_with(DISPLAY_STORAGE), "{storage}");
        for line in [
            "dr",
            "DR",
            "d s",
            "d s r 412ac.20",
            "Display Storage real 1 2 3",
        ] {
            assert_eq!(help(line).as_ref(), Ok(&storage), "{line}");
        }
        assert_eq!(help("store"), help("store status"));
        assert_eq!(help("/"), help("/d a,l"));
        assert_eq!(help("display ckc"), help("dp"));
        let display = help("display").unwrap();
        for t in TOPICS.iter().filter(|t| t.words[0] == "display") {
            assert!(display.contains(t.forms[0].0), "{display}");
            assert!(display.contains(t.examples[0].0), "{display}");
        }
        for (line, why) in [
            (
                "jobname",
                "\"jobname\" is no command; help lists the commands",
            ),
            ("q", "\"q\" is no command; help lists the commands"),
            (
                "d t",
                "\"display t\" is no command; help display shows what there is",
            ),
            (
                "store it",
                "\"store it\" is no command; help store shows what there is",
            ),
        ] {
            assert_eq!(help(line), Err(why.into()), "{line}");
        }
    }

    #[test]
    fn the_name_of_a_command() {
        for (line, name) in [
            ("", true),
            ("dr", true),
            ("d s", true),
            ("display psw", true),
            ("start 99", false),
            ("start cpu", false),
            ("load profile", false),
            ("load clear stop", true),
            ("display gpr cpu", true),
            ("dr 0", false),
            ("compare off", true),
            ("d s r", true),
            ("Display Storage REAL", true),
            ("d s r 0", false),
            ("d s eal", false),
            ("d s ADDR", false),
            ("display frobnicate", false),
            ("mount 480 file", false),
            ("mount <device>", false),
            ("sh ls", false),
        ] {
            let words: Vec<&str> = line.split_whitespace().collect();
            assert_eq!(is_name(&words), name, "{line:?}");
        }
    }

    /// ASCII, no line wider than [`WIDTH`], and short enough for a
    /// program's response buffer.
    #[test]
    fn the_texts_fit() {
        let mut texts = vec![list(), help("display").unwrap(), help("alter").unwrap()];
        texts.extend(TOPICS.iter().map(Topic::text));
        for text in texts {
            assert!(text.is_ascii(), "{text}");
            assert!(text.len() < 4096, "{text}");
            for line in text.lines() {
                assert!(line.len() <= WIDTH, "{line}");
                assert!(!line.trim().is_empty() && line == line.trim_end(), "{text}");
            }
        }
    }
}
