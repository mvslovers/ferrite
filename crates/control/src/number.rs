//! The numbers of the control connection's messages, `FE07nn`
//! (docs/messages.md, section 07): the CPC's end ([`crate::serve`]) puts
//! its own into the events it serves, as it does the CPC's other messages
//! (D220 Q14); the service element's end ([`crate::remote`]) puts its own
//! into its events' receiver, or into an order's refusal.

/// A connection closed without an answer: a wrong token, none within 5
/// seconds, or a first frame that is not the opening (D229 Q3).
pub const NOT_OPENED: u16 = 701;
/// A service element connected.
pub const CONNECTED: u16 = 702;
/// A service element took the CPC over from the one connected (D229 Q4).
pub const TAKEN_OVER: u16 = 703;
/// The service element closed its connection without a power-off: the
/// CPC runs on (D229 Q10).
pub const CLOSED: u16 = 704;
/// The service element does not read: more than 64 MiB wait for it, and
/// its connection is ended (D229 Q9).
pub const NOT_READING: u16 = 705;
/// A frame of the other end that is not a frame of its kind: the
/// connection ends (D229 Q2).
pub const NOT_A_FRAME: u16 = 706;
/// An order or its reply longer than the connection takes (D229 Q2).
pub const TOO_LONG: u16 = 707;
/// An order or a reply the other end cannot read, of a newer Ferrite:
/// refused (D229 Q2).
pub const UNREADABLE: u16 = 708;
/// Events the CPC dropped while no service element was connected (D229
/// Q5).
pub const LOST: u16 = 709;
/// An event the service element cannot read, skipped; said once per
/// connection (D229 Q2).
pub const EVENT_SKIPPED: u16 = 710;
/// The connection to the CPC ended while an order was out: whether it was
/// carried out is not known (D229 Q6).
pub const OUTCOME_UNKNOWN: u16 = 711;
/// The connection to the CPC ended without a power-off (D229 Q6).
pub const ENDED: u16 = 712;
/// No CPC answers: no files, the connection refused, or no opening within
/// 5 seconds (D229 Q6).
pub const NO_CPC: u16 = 713;
/// The CPC process (`ferrite cpc`, D229 step 2) has powered its CPC on and
/// serves it: its port and token are written.
pub const CPC_SERVES: u16 = 714;
/// The CPC process ends after its power-off, its files removed.
pub const CPC_ENDS: u16 = 715;
/// A Ctrl-C or a signal has begun the CPC process's end: the CPC is
/// powered off as by its service element (D183, D229 step 2).
pub const CPC_SIGNAL: u16 = 716;
/// The CPC process's power-off goes on: said every 10 seconds while it
/// lasts, with the disk images not closed yet, so that its service
/// element waits for it rather than kill it (D240 B3).
pub const CPC_POWERING_OFF: u16 = 717;

/// All numbers, for the test that they differ.
pub const ALL: [u16; 17] = [
    NOT_OPENED,
    CONNECTED,
    TAKEN_OVER,
    CLOSED,
    NOT_READING,
    NOT_A_FRAME,
    TOO_LONG,
    UNREADABLE,
    LOST,
    EVENT_SKIPPED,
    OUTCOME_UNKNOWN,
    ENDED,
    NO_CPC,
    CPC_SERVES,
    CPC_ENDS,
    CPC_SIGNAL,
    CPC_POWERING_OFF,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_numbers_differ_and_are_the_connection_s() {
        let mut all = ALL.to_vec();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), ALL.len());
        assert!(ALL.iter().all(|n| (701..800).contains(n)));
    }
}
