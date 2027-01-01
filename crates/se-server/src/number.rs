//! The numbers of the Support Element's own messages, `FE08nn`
//! (docs/messages.md, section 08).

/// Where the SE API listens, and that a client presents its token (D248):
/// information on a loopback address.
pub const LISTENS: u16 = 801;
/// The same on any other address, where the token crosses the network in
/// clear: a warning.
pub const LISTENS_OPEN: u16 = 802;
/// The SE API cannot listen where `[se] listen` says.
pub const NOT_LISTENING: u16 = 803;
/// The SE found its CPC's process running at its start and took it over.
pub const FOUND: u16 = 804;
/// The SE started the CPC process for a power-on reset.
pub const STARTED: u16 = 805;
/// The CPC process ended before it served its CPC.
pub const NOT_SERVING: u16 = 806;
/// The CPC process did not end within its bound: it was killed.
pub const KILLED: u16 = 807;
/// The CPC process speaks a version of the control connection this SE
/// does not know.
pub const INCOMPATIBLE: u16 = 808;
/// A new CPC process did not take a console setting the SE keeps (the
/// rate control's position, the compares).
pub const SETTING_LOST: u16 = 809;
/// A program's command by DIAGNOSE X'008' that failed; as the CPU's return
/// code, one that the SE does not carry out or a script it cannot start.
pub const PROGRAM_COMMANDS: u16 = 810;
/// The SE powered off the CPC of `ferrite run --api`: the run ends (D229
/// step 3e).
pub const POWERED_OFF: u16 = 811;
/// The SE's settings for the CPC (`run/settings.toml`) cannot be read:
/// the defaults hold until they are changed (D241 Q1).
pub const SETTINGS_IGNORED: u16 = 812;
/// The source of the power-on reset's IOCDS slot has changed since its
/// build: the IOCDS as built is used (D242 Q4).
pub const IOCDS_AS_BUILT: u16 = 813;
/// The SE built an IOCDS slot: by buildIocds, or before a power-on reset
/// for a slot that had only its source (D242 Q4).
pub const IOCDS_BUILT: u16 = 814;
/// A message of the IOCP compiler in the SE's build of a slot (W, E), with
/// its own identifier, as FE0101 is `ferrite run`'s.
pub const IOCP: u16 = 815;
/// An operation of the SE API, in the SE's log alone: no event and no
/// hardware message (D244 Q1).
pub const OPERATION: u16 = 816;
/// `logs/` of the CPC directory cannot be written: the log and the
/// hardware messages are kept in memory (D244 Q1, Q2).
pub const LOG_IN_MEMORY: u16 = 817;
/// `logs/hardware-messages.json` cannot be read at the SE's start: none
/// are kept (D244 Q2).
pub const HARDWARE_UNREAD: u16 = 818;

/// The file that holds the SE API's token (D248 Q4); with the token
/// itself only where standard error is a terminal, and never in the log.
pub const TOKEN: u16 = 840;
/// The token's file does not hold a token, lets others read or write it,
/// or is another user's: the SE does not start (D248 Q2).
pub const TOKEN_FILE: u16 = 841;
/// An image of the CPC became unavailable: its directory in `images/`
/// cannot be read (D247 step 5a).
pub const IMAGE_UNAVAILABLE: u16 = 842;
/// Another SE holds the CPC directory's `run/se.lock`: this one does not
/// start (D251 Q4).
pub const RUNS_ALREADY: u16 = 843;
/// The SE has no lock or no record, so that the user's programs do not
/// find it by themselves (D251 Q4).
pub const UNRECORDED: u16 = 844;
/// A CPC process that the SE took over did not end at its power-off; the
/// SE cannot kill it.
pub const NOT_ENDED: u16 = 846;
/// The SE can take no connection (W; D281).
pub const NOT_ACCEPTED: u16 = 848;

/// A new media file's path is too long for Windows' programs bound by
/// `MAX_PATH` (D231).
pub const LONG_PATH: u16 = 820;

/// A line of what a DASD job's tool did (D231 step 4).
pub const DASD_SAID: u16 = 821;
/// A warning of a DASD check.
pub const DASD_WARNING: u16 = 822;
/// An error of a DASD check.
pub const DASD_ERROR: u16 = 823;
/// A DASD job's tool failed: the job's problem.
pub const DASD_FAILED: u16 = 824;
/// A temporary file of an upload that never ended, removed at the SE's
/// start (D231).
pub const UPLOAD_SWEPT: u16 = 825;

/// All numbers, for the test that they differ.
pub const ALL: [u16; 31] = [
    LISTENS,
    LISTENS_OPEN,
    NOT_LISTENING,
    FOUND,
    STARTED,
    NOT_SERVING,
    KILLED,
    INCOMPATIBLE,
    SETTING_LOST,
    PROGRAM_COMMANDS,
    POWERED_OFF,
    SETTINGS_IGNORED,
    IOCDS_AS_BUILT,
    IOCDS_BUILT,
    IOCP,
    OPERATION,
    LOG_IN_MEMORY,
    HARDWARE_UNREAD,
    LONG_PATH,
    DASD_SAID,
    DASD_WARNING,
    DASD_ERROR,
    DASD_FAILED,
    UPLOAD_SWEPT,
    TOKEN,
    TOKEN_FILE,
    IMAGE_UNAVAILABLE,
    RUNS_ALREADY,
    UNRECORDED,
    NOT_ENDED,
    NOT_ACCEPTED,
];

#[cfg(test)]
mod tests {
    #[test]
    fn the_numbers_differ_and_are_of_section_08() {
        let mut seen = super::ALL.to_vec();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), super::ALL.len());
        assert!(super::ALL.iter().all(|n| (801..900).contains(n)));
    }
}
