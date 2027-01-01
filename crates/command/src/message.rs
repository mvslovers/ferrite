//! The messages of `ferrite`: each has an identifier `FEnnnnS`, the
//! number `nnnn` and the severity `S`, followed by its text, such as
//! `FE0201I CPC MVSCE up`. The first two digits of the number give the
//! part of Ferrite the message comes from, the last two the message; the
//! numbers are listed in `docs/messages.md`.
//!
//! | Numbers | From |
//! |---|---|
//! | 00nn | the command line |
//! | 01nn | the power-on reset: the IOCDS and the devices attached |
//! | 02nn | the run of the CPC |
//! | 03nn | the operator's commands |
//! | 04nn | the media: decks and tapes |
//! | 05nn | the consoles |
//! | 06nn | `ferrite import`: a CPC directory from another emulator's configuration |
//! | 07nn | the control connection between a Support Element and its CPC process (`ferrite_control::number`) |

// The message itself is part of the CPC's control interface (D224): the
// CPC issues messages too. Their numbers and texts stay here.
pub use ferrite_control::{Message, Severity};

/// Whether `text` is a message already, with its identifier: an error
/// that has a number of its own is printed as it is, not as FE0001E's
/// text (D223).
pub fn is_message(text: &str) -> bool {
    let b = text.as_bytes();
    b.len() > 8
        && b.starts_with(b"FE")
        && b[2..6].iter().all(u8::is_ascii_digit)
        && b"TDIWEF".contains(&b[6])
        && b[7] == b' '
}

/// The numbers of the messages (`docs/messages.md`).
pub mod number {
    /// An error that ends the command `ferrite` (E), or its usage.
    pub const FAILED: u16 = 1;
    // 2 and 3 stay unassigned: those of the personalized builds before
    // 1.0 (D72, removed by D252).
    /// The build: the version, the commit, the target and the compiler
    /// (`ferrite::version`), at the start of the run and of the CPC
    /// process (I).
    pub const BUILD: u16 = 4;
    // 5 stays unassigned: `ferrite hmc`'s, removed with the HMC's
    // window (D250).

    /// A message of the IOCP compiler (W, E).
    pub const IOCP: u16 = 101;
    /// A device without a path with a channel number (W).
    pub const NO_PATH: u16 = 102;
    /// A device of a type that is not modelled yet (W).
    pub const NOT_MODELLED: u16 = 103;
    /// A device without its backend in `emio.toml` (W): not attached, or a
    /// punch, a printer or a 2703 line that is attached all the same; or
    /// one whose entry is for a reader or a punch, which it is not.
    pub const NO_BACKEND: u16 = 104;
    /// A device with paths in channel sets 0 and 1, attached in set 0 (W).
    pub const BOTH_SETS: u16 = 105;
    /// Devices in a channel set without a CPU (W).
    pub const NO_CPU_FOR_SET: u16 = 106;
    /// An installed facility that Ferrite does not do completely by its
    /// manual, by decision, and the issues for the rest (I).
    pub const FACILITY_LIMITS: u16 = 107;
    /// An optional facility installed because an installed one requires
    /// it or has it as a member (I).
    pub const FACILITY_WITH: u16 = 108;
    /// A member of an installed facility that is not modelled yet (W).
    pub const FACILITY_MISSING: u16 = 109;
    /// A DASD image with shadow files: the file written (I, D133).
    pub const SHADOW: u16 = 110;
    /// The device server of this CPC's drives: its address and the drives
    /// it serves (I, D135).
    pub const DEVICE_SERVER: u16 = 111;
    /// A standard facility that the configuration removes (I, D137).
    pub const FACILITY_REMOVED: u16 = 112;
    /// A disk on several channels: its alternate addresses, further
    /// channel paths to the drive (I, D211).
    pub const ALTERNATE_PATHS: u16 = 113;
    /// A device on several channels whose alternate addresses are not
    /// attached, and why (W, D211).
    pub const PATHS_NOT_ATTACHED: u16 = 114;
    /// A disk on several channels whose device number is one of its
    /// alternate addresses: its primary address, and that a load of the
    /// number loads from it (W, D211).
    pub const NUMBER_ALTERNATE: u16 = 115;
    /// A slot's IOCDS built by `ferrite run` before the power-on reset,
    /// and why: there was none, it had no header, or its source changed
    /// since its last build (I, D223).
    pub const IOCDS_BUILT: u16 = 116;
    /// An IOCDS built that could not be written to its slot: the
    /// power-on reset uses it as built (W, D223).
    pub const IOCDS_NOT_WRITTEN: u16 = 117;
    /// A slot's IOCDS edited by hand: refused (E, D223).
    pub const IOCDS_EDITED: u16 = 118;
    /// A slot's IOCDS that cannot be read, or is of a newer format:
    /// refused (E, D223).
    pub const IOCDS_UNREADABLE: u16 = 119;
    /// A slot's IOCDS without its source: used as it is (I, D223).
    pub const IOCDS_NO_SOURCE: u16 = 120;
    /// Entries of `emio.toml` for devices that no IOCDS of the CPC has, or
    /// that the IOCDS as built lacks and its source has (W).
    pub const ENTRY_LEFT_OVER: u16 = 121;
    /// A drive that `devices` of `[device-server]` lists and the device
    /// server does not serve, and why (W, D274).
    pub const NOT_SERVED: u16 = 122;

    /// The CPC is up, with its TN3270 port and displays (I).
    pub const UP: u16 = 201;
    /// A card reader takes decks from a socket (I).
    pub const SOCKET_READER: u16 = 202;
    /// The integrated console (I).
    pub const INTEGRATED: u16 = 203;
    /// The CPC was reset and not loaded: the operator loads (I; D62).
    pub const NOT_LOADED: u16 = 204;
    /// 2703 lines take calls by telnet on a port (I; D69).
    pub const LINES: u16 = 205;
    /// A 2703 BSC line's other end: where it takes calls, what it calls
    /// (I; D69).
    pub const BSC_LINE: u16 = 206;
    /// A network of CTCI devices: its devices, addresses and forwarded
    /// ports (I; D73).
    pub const NETWORK: u16 = 207;
    /// A port of a network the host did not let Ferrite forward (W; D73).
    pub const NOT_FORWARDED: u16 = 208;
    /// Where a card punch sends its cards, or where they are taken (I;
    /// D270).
    pub const SOCKET_PUNCH: u16 = 209;
    /// The CPU entered a disabled wait (W).
    pub const DISABLED_WAIT: u16 = 210;
    /// The CPU stopped (I).
    pub const STOPPED: u16 = 211;
    /// Something not implemented yet ended the run (E).
    pub const UNIMPLEMENTED: u16 = 212;
    /// The first instruction of a facility that is not installed (I).
    pub const NOT_INSTALLED: u16 = 213;
    /// A dump taken at a disabled wait (I; D63).
    pub const DUMP_AT_WAIT: u16 = 214;
    /// A dump at a disabled wait that could not be written (E; D63).
    pub const DUMP_AT_WAIT_FAILED: u16 = 215;
    /// A CTCI or CTCT Write's block that is not valid: the Write ended with
    /// unit check (W; D73, D76).
    pub const BAD_BLOCK: u16 = 216;
    /// A CTCT address or a CTCE side connected, or listening for its
    /// partner (I; D76, D77).
    pub const CONNECTION: u16 = 217;
    /// A CTCT address's or a CTCE side's connection lost, or a connection
    /// not its partner's closed, or its port not listened on (W; D76,
    /// D77).
    pub const CONNECTION_LOST: u16 = 218;
    /// To a telnet client: the console printer-keyboard it has (I; D163).
    pub const TELNET_CONSOLE: u16 = 219;
    /// The steps of the run and their rate, at the end (I).
    pub const STEPS: u16 = 220;
    /// A `quit` typed while a system is up asks once (W; D183).
    pub const QUIT_ASKS: u16 = 221;
    /// Ctrl-C while a system is up: the run goes on (W; D183).
    pub const CTRL_C_UP: u16 = 222;
    /// A Ctrl-C or a signal begins the end of the run (I; D183).
    pub const ENDING: u16 = 223;
    /// A Ctrl-C or a signal during the end: the disk images not closed
    /// yet; the end goes on (W; D183).
    pub const END_GOES_ON: u16 = 224;
    /// Another during the end: the run ends at once, the disk images
    /// named not closed (E; D183).
    pub const ENDED_AT_ONCE: u16 = 225;
    /// The CPU entered the check-stop state (W; D118).
    pub const CHECK_STOP: u16 = 226;
    /// A disk's Diagnostic Control inhibited writes on its storage director
    /// (W; D194).
    pub const WRITES_INHIBITED: u16 = 227;
    /// A disk's Diagnostic Control enabled the writes of its storage
    /// director again (I; D194).
    pub const WRITES_ENABLED: u16 = 228;
    /// `offload`: a disk owes an offload of its usage counts (I; D197).
    pub const OFFLOAD: u16 = 229;
    /// `offload` refused: no usage counts there (W; D197).
    pub const OFFLOAD_REFUSED: u16 = 230;
    /// A system reset kept usage counts that owe an offload or come near
    /// their width (W; D197).
    pub const USAGE_KEPT: u16 = 231;
    /// `fault`: a fault set on a disk's medium (I; D199 Q4).
    pub const FAULT_SET: u16 = 232;
    /// `fault <device>`: a disk's faults listed (I; D199 Q4).
    pub const FAULTS_LISTED: u16 = 233;
    /// `fault <device> clear`: faults cleared (I; D199 Q4).
    pub const FAULTS_CLEARED: u16 = 234;
    /// `fault` refused, with the reason (W; D199 Q4).
    pub const FAULT_REFUSED: u16 = 235;
    /// A CPU stopped by an address compare: the compare, the reference,
    /// the PSW at it and at the stop (I; D218 Q5).
    pub const COMPARE_STOP: u16 = 236;
    /// A channel program's reference matched an io compare that stops
    /// CPUs: the compare, the device, the address, the CPUs it stops (I;
    /// D218 Q4).
    pub const IO_COMPARE_STOP: u16 = 237;
    /// The file of the run's log (I).
    pub const RUN_LOG: u16 = 238;
    /// The run has no log, or goes on without it from here: its file cannot
    /// be written, or another run writes it (W).
    pub const NO_RUN_LOG: u16 = 239;
    /// A system was up when a signal ended the run (W; D266).
    pub const STILL_UP: u16 = 240;
    /// The load at power-on waits for a client (I).
    pub const LOAD_WAITS: u16 = 241;
    /// The load at power-on no longer waits, and why (I).
    pub const LOAD_WAIT_ENDED: u16 = 242;
    /// The load at power-on cannot wait for the device its reset profile
    /// names (E).
    pub const LOAD_CANNOT_WAIT: u16 = 243;
    /// A TCP port of the CPC closed a connection to make room for another, or
    /// can take none (W; D281).
    pub const PORT: u16 = 244;

    /// A command that failed (E).
    pub const COMMAND: u16 = 300;
    /// The CPU started, stopped, restarted, or the interrupt key (I).
    pub const CPU: u16 = 301;
    /// A load (I).
    pub const LOAD: u16 = 302;
    /// A system reset (I).
    pub const RESET: u16 = 303;
    /// The CPU's state (I).
    pub const STATUS: u16 = 304;
    /// The commands (I).
    pub const HELP: u16 = 305;
    /// Storage, storage keys or registers displayed (I; D63).
    pub const DISPLAY: u16 = 306;
    /// Status stored (I; D63).
    pub const STORE_STATUS: u16 = 307;
    /// A dump written (I; D63).
    pub const DUMP: u16 = 308;
    /// A command a program gave by DIAGNOSE X'008' (I).
    pub const DIAGNOSE: u16 = 309;
    /// A command DIAGNOSE X'008' may not give (E).
    pub const REFUSED: u16 = 310;
    /// A script started, its steps, its end (I).
    pub const SCRIPT: u16 = 311;
    /// A script ended early: a wait timed out (E).
    pub const SCRIPT_FAILED: u16 = 312;
    /// A host shell command ended: its exit status and output (I).
    pub const SHELL: u16 = 313;
    /// `sh` is off, or the shell could not be started (E).
    pub const SHELL_FAILED: u16 = 314;
    /// Storage altered (I; D75).
    pub const ALTER: u16 = 315;
    /// A load script ended early: a new load, a system reset, the end of
    /// the run (W; D185).
    pub const LOAD_SCRIPT_ENDED: u16 = 316;
    /// `compare`: a compare set, ended or listed (I; D218 Q7).
    pub const COMPARE: u16 = 317;
    /// `rate`: the rate control set (I; D218 Q6).
    pub const RATE: u16 = 318;
    /// A CPU has not done its part of an order within the bound: the
    /// commands of standard input and of scripts wait for it (I; D224
    /// step 2).
    pub const PENDING: u16 = 319;
    /// A CPU has done its part of an order late (I; D224 step 2).
    pub const ANSWERED: u16 = 320;
    /// For tests: `FERRITE_TEST_HOLD` holds a CPU (I; D224 step 2).
    pub const TEST_HOLD: u16 = 321;
    /// A stopped CPU's registers altered (I; D244 Q3).
    pub const ALTER_REGISTERS: u16 = 322;
    /// Storage keys altered (I; D268).
    pub const ALTER_KEY: u16 = 323;
    /// `maxrates`: the highest rates since the power-on reset (I; D277).
    pub const MAX_RATES: u16 = 324;

    /// A deck placed in a card reader (I).
    pub const DECK: u16 = 401;
    /// A tape mounted or unloaded (I).
    pub const TAPE: u16 = 402;
    /// A deck from a socket that could not be placed (E).
    pub const DECK_FAILED: u16 = 403;
    /// A tape drive's message display, as the program's Load Display set
    /// it (I; the 3480, D136).
    pub const DRIVE_DISPLAY: u16 = 404;
    /// The system unloaded a tape: a program's Rewind Unload, not the
    /// operator's `unmount` (I).
    pub const TAPE_UNLOADED: u16 = 405;
    /// A deck of a card punch was taken by the other end of its connection
    /// (I; D270).
    pub const DECK_SENT: u16 = 406;

    /// A read of the integrated console waits for the operator (I).
    pub const PROCEED: u16 = 501;
    /// A line typed while no read waits: REQUEST pressed (I).
    pub const REQUEST: u16 = 502;
    /// The audible alarm of the integrated console (I).
    pub const ALARM: u16 = 503;
    /// A TN3270 client smaller than the IOCP's model of its display, or a
    /// dynamic one without a usable size (W, D167).
    pub const CLIENT_SIZE: u16 = 504;
    /// Writes to a device's medium fail: its commands end with equipment
    /// check (E).
    pub const MEDIUM_FAILED: u16 = 505;
    /// Writes to a device's medium work again (I).
    pub const MEDIUM_WORKS: u16 = 506;
    /// Packing the tracks of a device's image fails: they stay in the
    /// file unpacked (W).
    pub const PACKING_FAILED: u16 = 507;
    /// The file of a device's image could not be synchronized with the
    /// host's disk at its interval, or a compressed one before its first
    /// write (E).
    pub const UNSYNCED: u16 = 508;
    /// Bytes the program wrote to a device's connection that were not
    /// sent to the partner when the run ended (W).
    pub const UNSENT: u16 = 509;
    /// A line or CANCEL typed at the integrated console while one typed
    /// before has not been read: REQUEST pressed again, it waits behind
    /// it, or CANCEL takes the place of the line held (I; D117).
    pub const REQUEST_AGAIN: u16 = 510;
    /// A TN3270 client's display has no extended attributes, and why (I,
    /// D256).
    pub const NO_ATTRIBUTES: u16 = 511;
    /// The session of a display's or a telnet console's client is ended, as
    /// the client does not read (W; D267).
    pub const CLIENT_UNREAD: u16 = 512;
    /// A deck from a socket was not taken (W; D267).
    pub const DECK_REFUSED: u16 = 513;
    /// The connection of a card punch broke while a deck was sent, or the
    /// other end does not take or confirm it (W; D270).
    pub const DECK_WAITS: u16 = 514;

    /// `ferrite import`: the CPC directory written (I).
    pub const IMPORTED: u16 = 601;
    /// A statement or argument of the configuration that is not mapped
    /// (W).
    pub const IMPORT_NOT_MAPPED: u16 = 602;
    /// A statement or argument without effect on the machine, not mapped
    /// (I).
    pub const IMPORT_NO_EFFECT: u16 = 603;
    /// A device of a type that Ferrite does not model (W).
    pub const IMPORT_NOT_MODELLED: u16 = 604;
    /// A device whose host side Ferrite does not take (yet): not
    /// attached (W).
    pub const IMPORT_NO_HOST_SIDE: u16 = 605;
    /// A value mapped otherwise than the configuration has it (W).
    pub const IMPORT_CHANGED: u16 = 606;
    /// A port taken, by another device of the import or on this host
    /// (W).
    pub const IMPORT_PORT_TAKEN: u16 = 607;
    /// A file the configuration names that is not there or not usable
    /// (W).
    pub const IMPORT_NO_FILE: u16 = 608;
    /// A choice of the import that the configuration does not settle
    /// (I).
    pub const IMPORT_CHOICE: u16 = 609;

    /// A base whose stamp or SHA-256 is not the one its record has: the
    /// drive is not attached (E; D246 Q6). Also a shared base that a
    /// system with bases of its own does not copy (W; D247).
    pub const BASE_CHANGED: u16 = 819;

    /// `ferrite cpc new --from`: a release file or a placed base checked
    /// by its SHA-256 (I; D234).
    pub const RECIPE_CHECKED: u16 = 826;
    /// `ferrite cpc new --from`: a release file placed as a read-only base
    /// of the shared media library (I; D234).
    pub const RECIPE_PLACED: u16 = 827;
    /// `ferrite cpc new --from`: how much of a large file is hashed (I;
    /// D234).
    pub const RECIPE_PROGRESS: u16 = 828;
    /// `ferrite cpc new`: the CPC directory written (I; D234, D247).
    pub const RECIPE_WRITTEN: u16 = 829;
    /// The download of a system's release: what is fetched and from which
    /// host, how much of it, and where it was unpacked (I; D247 Q8).
    pub const RELEASE_FETCH: u16 = 830;
    /// `ferrite cpc new --from`: an error of the check of a system
    /// against the CPC's hardware, which refuses the system (E; D247 Q3).
    pub const CHECK_ERROR: u16 = 831;
    /// `ferrite cpc new --from`: a warning of the check of a system
    /// against the CPC's hardware (W; D247 Q3).
    pub const CHECK_WARNING: u16 = 832;
    /// `ferrite cpc new --from`: the check's result, its errors and
    /// warnings counted (I; D247 Q3).
    pub const CHECK_RESULT: u16 = 833;
    /// `ferrite image new`: a system put on a CPC as its image (I; D247
    /// Q4).
    pub const IMAGE_ADDED: u16 = 834;
    /// `ferrite image remove`: an image taken off its CPC (I; D247 Q4).
    pub const IMAGE_REMOVED: u16 = 835;
    /// A base's stamp that could not be written: the next process hashes
    /// the base again (W; D246 Q7).
    pub const STAMP_NOT_WRITTEN: u16 = 836;
    /// `ferrite cpc check`: the bases of a CPC's drives checked in full,
    /// counted (I; D246 Q8).
    pub const BASES_CHECKED: u16 = 837;
    /// `ferrite cpc new`, and an import whose ports are moved (D251 Q8):
    /// a port of the new CPC that another CPC under
    /// `$FERRITE_HOME/cpcs/` names or that is in use now, or a moved port
    /// whose partner outside the CPC names it (W; D247 N2).
    pub const PORT_HELD: u16 = 838;
    /// `--port-offset` or `--free-ports` of `ferrite cpc new` or `ferrite
    /// import hercules`: the new CPC's
    /// ports moved by the offset (I; D247 N2).
    pub const PORTS_MOVED: u16 = 839;
    /// `ferrite run`, `ferrite se` or `ferrite cpc` with a CPC's name: the directory in
    /// `$FERRITE_HOME/cpcs/` taken (I; D251 Q5).
    pub const DIRECTORY_TAKEN: u16 = 845;
    /// A listener on `localhost` whose port ::1 does not give: it listens
    /// on 127.0.0.1 alone (W; D257).
    pub const NOT_ON_IPV6: u16 = 847;

    /// All numbers, for the test that they differ.
    pub const ALL: [u16; 138] = [
        FAILED,
        IOCP,
        NO_PATH,
        NOT_MODELLED,
        NO_BACKEND,
        BOTH_SETS,
        NO_CPU_FOR_SET,
        FACILITY_LIMITS,
        FACILITY_WITH,
        FACILITY_MISSING,
        SHADOW,
        DEVICE_SERVER,
        FACILITY_REMOVED,
        ALTERNATE_PATHS,
        PATHS_NOT_ATTACHED,
        NUMBER_ALTERNATE,
        IOCDS_BUILT,
        IOCDS_NOT_WRITTEN,
        IOCDS_EDITED,
        IOCDS_UNREADABLE,
        IOCDS_NO_SOURCE,
        ENTRY_LEFT_OVER,
        NOT_SERVED,
        UP,
        SOCKET_READER,
        INTEGRATED,
        NOT_LOADED,
        LINES,
        BSC_LINE,
        NETWORK,
        NOT_FORWARDED,
        SOCKET_PUNCH,
        DISABLED_WAIT,
        STOPPED,
        UNIMPLEMENTED,
        NOT_INSTALLED,
        DUMP_AT_WAIT,
        DUMP_AT_WAIT_FAILED,
        BAD_BLOCK,
        CONNECTION,
        CONNECTION_LOST,
        TELNET_CONSOLE,
        STEPS,
        QUIT_ASKS,
        CTRL_C_UP,
        ENDING,
        END_GOES_ON,
        ENDED_AT_ONCE,
        CHECK_STOP,
        WRITES_INHIBITED,
        WRITES_ENABLED,
        OFFLOAD,
        OFFLOAD_REFUSED,
        USAGE_KEPT,
        FAULT_SET,
        FAULTS_LISTED,
        FAULTS_CLEARED,
        FAULT_REFUSED,
        COMPARE_STOP,
        IO_COMPARE_STOP,
        RUN_LOG,
        NO_RUN_LOG,
        STILL_UP,
        LOAD_WAITS,
        LOAD_WAIT_ENDED,
        LOAD_CANNOT_WAIT,
        PORT,
        COMMAND,
        CPU,
        LOAD,
        RESET,
        STATUS,
        HELP,
        DISPLAY,
        STORE_STATUS,
        DUMP,
        DIAGNOSE,
        REFUSED,
        SCRIPT,
        SCRIPT_FAILED,
        SHELL,
        SHELL_FAILED,
        ALTER,
        LOAD_SCRIPT_ENDED,
        COMPARE,
        RATE,
        PENDING,
        ANSWERED,
        TEST_HOLD,
        ALTER_REGISTERS,
        ALTER_KEY,
        MAX_RATES,
        DECK,
        TAPE,
        DECK_FAILED,
        DRIVE_DISPLAY,
        TAPE_UNLOADED,
        DECK_SENT,
        PROCEED,
        REQUEST,
        ALARM,
        CLIENT_SIZE,
        MEDIUM_FAILED,
        MEDIUM_WORKS,
        PACKING_FAILED,
        UNSYNCED,
        UNSENT,
        REQUEST_AGAIN,
        NO_ATTRIBUTES,
        CLIENT_UNREAD,
        DECK_REFUSED,
        DECK_WAITS,
        IMPORTED,
        IMPORT_NOT_MAPPED,
        IMPORT_NO_EFFECT,
        IMPORT_NOT_MODELLED,
        IMPORT_NO_HOST_SIDE,
        IMPORT_CHANGED,
        IMPORT_PORT_TAKEN,
        IMPORT_NO_FILE,
        IMPORT_CHOICE,
        BASE_CHANGED,
        RECIPE_CHECKED,
        RECIPE_PLACED,
        RECIPE_PROGRESS,
        RECIPE_WRITTEN,
        RELEASE_FETCH,
        CHECK_ERROR,
        CHECK_WARNING,
        CHECK_RESULT,
        IMAGE_ADDED,
        IMAGE_REMOVED,
        STAMP_NOT_WRITTEN,
        BASES_CHECKED,
        PORT_HELD,
        PORTS_MOVED,
        DIRECTORY_TAKEN,
        NOT_ON_IPV6,
    ];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers() {
        let m = Message::info(number::UP, "CPC MVSCE up");
        assert_eq!(m.to_string(), "FE0201I CPC MVSCE up");
        let m = Message::new(number::FAILED, Severity::Fatal, "a\nb");
        assert_eq!(m.to_string(), "FE0001F a\n        b");
        let mut all = number::ALL.to_vec();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), number::ALL.len());
    }

    #[test]
    fn messages_already() {
        let m = Message::error(number::IOCDS_EDITED, "IOCDS A0 edited");
        assert!(is_message(&m.to_string()));
        assert!(!is_message("FE0118E"));
        assert!(!is_message("FE01X8E text"));
        assert!(!is_message("FE0118X text"));
        assert!(!is_message("cpc.toml: storage must be 1 to 16 MiB"));
    }
}
