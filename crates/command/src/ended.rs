//! What became of a CPU, in the operator's words: `ferrite run` says it on
//! its screen, the Support Element as its event and in its log.

use ferrite_control::Ended;

use crate::message::{Message, number};

/// Why a CPU no longer runs, for the operator, and the state it leaves;
/// with more than one CPU (`cpus`), naming it. A stop at the
/// instruction-step position has the PSW (D218 Q6).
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
        Ended::Stopped { psw: Some(psw), .. } => {
            let psw = hex(psw);
            (
                Message::info(
                    number::STOPPED,
                    format!(
                        "{the_cpu} stopped, instruction step, PSW {} {}",
                        &psw[..8],
                        &psw[8..]
                    ),
                ),
                "stopped",
            )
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

#[cfg(test)]
mod tests {
    use super::*;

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
