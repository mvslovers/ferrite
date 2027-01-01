//! A 3278 display on a 3274 control unit, local non-SNA (GA23-0061-2,
//! "3274 Control Unit Description and Programmer's Guide", cited as
//! [CU]; the data stream in [`crate::ds3270`]).
//!
//! The control unit is a B unit (model 1B, 21B) or a D unit (1D, 21D,
//! 31D, 41D); they differ here in Sense ID and Select. The display is a
//! [`Terminal`]: for tests a [`Screen`] shared with the test, later a
//! TN3270 session.
//!
//! An operation check in the data stream of a write command is ending
//! status on a B unit and asynchronous status on a D unit, device end
//! and unit check after channel end ([CU] p. 1-77; Figs. 3-5, 3-6).
//! Model choice: both execute the data stream as it arrives, so the
//! buffer may have changed before the check, as the D unit's may (Fig.
//! 3-6, note 3). The D unit takes Write Structured Field with the
//! structured fields 3270DS, Erase/Reset, Set Reply Mode and Read
//! Partition Query, whose replies are its own, with the display's size, its
//! client's (D167), for a display with an extended attribute buffer or
//! without one, as the client's query reply has it (D253); an invalid structured field is reported
//! with device end ([CU] pp. 1-25 to 1-58). The D unit's Select RB, RMP,
//! RBP and WRT record the command they expect next in the chain; another
//! is not accepted ([CU] pp. 1-71, 1-72, 1-74; D166). Load Programmed
//! Symbols is not modelled.

use std::sync::{Arc, Mutex};

use ferrite_ccw::{DataTransfer, Device, unit};

use crate::MILLISECOND;
use crate::ds3270::{
    Attributes, Model, OperationCheck, ReplyMode, Screen, Start, WriteCommand, aid,
};

/// Sense bit 0 ([CU] p. 1-73, Figure 1-19): command reject.
pub const COMMAND_REJECT: u8 = 0x80;
/// Sense bit 1: intervention required.
pub const INTERVENTION_REQUIRED: u8 = 0x40;
/// The write control character a B unit refuses with operation check
/// ([CU] pp. 1-74, 1-77).
pub(crate) const WCC_88: u8 = 0x88;
/// Sense bit 7: operation check.
pub const OPERATION_CHECK: u8 = 0x01;

/// The control unit type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlUnit {
    /// A B unit: local non-SNA, compatible with the 3272.
    B,
    /// A D unit: local non-SNA with structured fields.
    D,
}

/// What a display shows and what its operator does.
pub trait Terminal {
    /// A display is attached, powered on and ready.
    fn ready(&self) -> bool;
    /// A write command with its data.
    fn write(
        &mut self,
        command: WriteCommand,
        start: Start,
        data: &[u8],
    ) -> Result<(), OperationCheck>;
    /// Erase All Unprotected.
    fn erase_all_unprotected(&mut self);
    /// Read Buffer.
    fn read_buffer(&mut self, start: Start) -> Vec<u8>;
    /// Read Modified.
    fn read_modified(&mut self) -> Vec<u8>;
    /// Read Modified from a position (Select RMP, D166).
    fn read_modified_from(&mut self, start: Start) -> Vec<u8>;
    /// An operator action with an AID not yet reported, taken.
    fn take_attention(&mut self) -> bool;
    /// The display's alternate size, rows and columns, for the query
    /// replies of a D unit: its client's (D167).
    fn alternate_size(&self) -> (u16, u16) {
        (24, 80)
    }
    /// What the client of a display with an extended attribute buffer can
    /// show, for the query replies of a D unit; `None` for a display
    /// without one (D253).
    fn attributes(&self) -> Option<Attributes> {
        None
    }
    /// Set Reply Mode with its mode and attribute types, on a D unit.
    fn set_reply_mode(&mut self, _mode: u8, _types: &[u8]) -> Result<(), OperationCheck> {
        Ok(())
    }
    /// A command begins: what came for the display meanwhile holds from now
    /// on.
    fn begin(&mut self) {}
    /// The I/O-system reset: the default size ([CU] p. 1-20) and field mode
    /// (N127) again.
    fn reset(&mut self) {}
    /// Load PS on a D unit, the structured field with its length: an
    /// operation check without loadable symbol sets (D254).
    fn load_symbols(&mut self, _field: &[u8]) -> Result<(), OperationCheck> {
        Err(OperationCheck)
    }
    /// The display was powered on (a new session) since last asked,
    /// taken: device end is presented even if it was ready before, as
    /// when it was switched off and on between two looks.
    fn take_powered_on(&mut self) -> bool {
        false
    }
}

/// The test backend: a screen that the test operates.
#[derive(Clone, Debug)]
pub struct Shared {
    /// The screen.
    pub screen: Arc<Mutex<Screen>>,
    /// An AID key was pressed and not yet reported.
    pub attention: Arc<Mutex<bool>>,
}

impl Shared {
    /// A test backend for `screen`.
    pub fn new(screen: Screen) -> Self {
        Self {
            screen: Arc::new(Mutex::new(screen)),
            attention: Arc::new(Mutex::new(false)),
        }
    }

    /// The operator presses an AID key; the program learns of it by
    /// attention once the channel is signalled.
    pub fn press(&self, key: u8) -> bool {
        let accepted = self.screen.lock().unwrap().press(key);
        if accepted {
            *self.attention.lock().unwrap() = true;
        }
        accepted
    }
}

impl Terminal for Shared {
    fn ready(&self) -> bool {
        true
    }

    fn alternate_size(&self) -> (u16, u16) {
        self.screen.lock().unwrap().alternate_size()
    }

    fn attributes(&self) -> Option<Attributes> {
        self.screen.lock().unwrap().attributes().cloned()
    }

    fn set_reply_mode(&mut self, mode: u8, types: &[u8]) -> Result<(), OperationCheck> {
        self.screen.lock().unwrap().set_reply_mode(mode, types)
    }

    fn reset(&mut self) {
        let mut screen = self.screen.lock().unwrap();
        screen.default_size();
        screen.reset_reply_mode();
    }

    fn load_symbols(&mut self, field: &[u8]) -> Result<(), OperationCheck> {
        let (_, complete) = self.screen.lock().unwrap().load_symbols(field)?;
        if complete {
            Ok(())
        } else {
            Err(OperationCheck)
        }
    }

    fn write(
        &mut self,
        command: WriteCommand,
        start: Start,
        data: &[u8],
    ) -> Result<(), OperationCheck> {
        self.screen.lock().unwrap().write(command, start, data)
    }

    fn erase_all_unprotected(&mut self) {
        self.screen.lock().unwrap().erase_all_unprotected();
    }

    fn read_buffer(&mut self, start: Start) -> Vec<u8> {
        self.screen.lock().unwrap().read_buffer(start)
    }

    fn read_modified(&mut self) -> Vec<u8> {
        self.screen.lock().unwrap().read_modified()
    }

    fn read_modified_from(&mut self, start: Start) -> Vec<u8> {
        self.screen.lock().unwrap().read_modified_from(start)
    }

    fn take_attention(&mut self) -> bool {
        std::mem::take(&mut *self.attention.lock().unwrap())
    }
}

/// A display whose screen is kept by a client elsewhere, such as a
/// TN3270 session: the data stream is executed on a shadow buffer, so that
/// reads are answered at once, and passed on as outbound records with the
/// SNA command codes (Write X'F1', Erase/Write X'F5', Erase/Write
/// Alternate X'7E', Erase All Unprotected X'6F'). The client's inbound
/// records update the shadow buffer.
///
/// Set Reply Mode is passed on too, to a client with extended attributes
/// (Write Structured Field, X'F3'), so that its records bring the character
/// attributes that the reads then give (D253). So is Load PS, to a client
/// that takes it, at once, as only a power-on resets the sets (D254).
///
/// A client may be shown a screen of Ferrite's own when it connects (the
/// connect screen): it covers the display until the program first writes
/// to it, and the program never sees it. The program's first write is
/// preceded by the power-on state for the client; an AID key pressed while
/// the screen covers the display reaches the program as on a clear screen
/// after power-on: the AID and the cursor at address 0, or the AID alone
/// for a short read (GA23-0061-2 pp. 1-45, 1-48).
#[derive(Debug)]
pub struct RemoteState {
    /// The shadow buffer.
    pub screen: Screen,
    /// The control unit: a display on a B unit, which takes no structured
    /// fields, has no extended attribute buffer to a program (D253).
    unit: ControlUnit,
    /// The IOCP's model: what the system was generated for (D167).
    model: Model,
    connected: bool,
    powered_on: bool,
    outbound: Vec<Vec<u8>>,
    attention: bool,
    /// The connect screen covers the display at the client.
    covered: bool,
    /// Extended attributes that the client gave late, from the next command
    /// on (D280).
    late: Option<Attributes>,
}

/// The power-on state for a client: Erase/Write that only restores the
/// keyboard (WCC X'C3').
const POWER_ON: [u8; 2] = [0xF5, 0xC3];

impl RemoteState {
    /// A display of the IOCP's `model` on a 3274 of type `unit`, not
    /// connected.
    pub fn new(unit: ControlUnit, model: Model) -> Self {
        Self {
            screen: Screen::new(model),
            unit,
            model,
            connected: false,
            powered_on: false,
            outbound: Vec::new(),
            attention: false,
            covered: false,
            late: None,
        }
    }

    /// The type of its control unit.
    pub fn unit(&self) -> ControlUnit {
        self.unit
    }

    /// The IOCP's model of the display.
    pub fn model(&self) -> Model {
        self.model
    }

    /// A client of the IOCP's model connects: a display after power-on,
    /// its screen clear and its keyboard not inhibited. The client is
    /// told so by an Erase/Write that only restores the keyboard (WCC
    /// X'C3'), as a TN3270 client otherwise keeps its keyboard locked
    /// until the program writes.
    pub fn connect(&mut self) {
        self.connect_with(None, self.model.alternate(), None);
    }

    /// A client connects, shown the outbound record `screen` (a connect
    /// screen) instead of the power-on state, until the program writes.
    /// The display takes the client's `alternate` size, rows and columns
    /// (D167); its default size is 24x80. With the client's extended
    /// `attributes` it has, on a D unit, an extended attribute buffer
    /// (D253).
    pub fn connect_with(
        &mut self,
        screen: Option<Vec<u8>>,
        alternate: (u16, u16),
        attributes: Option<Attributes>,
    ) {
        self.screen = Screen::with_sizes((24, 80), alternate);
        if let Some(a) = attributes
            && self.unit == ControlUnit::D
        {
            self.screen = self.screen.clone().with_attributes(a);
        }
        self.late = None;
        self.outbound.clear();
        self.covered = screen.is_some();
        self.outbound
            .push(screen.unwrap_or_else(|| POWER_ON.to_vec()));
        self.attention = false;
        self.connected = true;
        self.powered_on = true;
    }

    /// The client gives its extended attributes only now: the display has an
    /// extended attribute buffer from its next command on, as a command does
    /// not see it change. Its contents, with the default attributes, and its
    /// size stay, and it is in field mode (D280; the manuals do not have such
    /// a change). Not on a B unit, whose display has no such buffer.
    pub fn attributes_came(&mut self, attributes: Attributes) {
        if self.unit == ControlUnit::D && self.connected {
            self.late = Some(attributes);
        }
    }

    /// Before the program's first record: the power-on state for the
    /// client, in place of the connect screen, and the reply mode set
    /// meanwhile, which that Erase/Write would reset.
    fn uncover(&mut self) {
        if std::mem::take(&mut self.covered) {
            self.outbound.push(POWER_ON.to_vec());
            if *self.screen.reply_mode() != ReplyMode::Field {
                self.pass_reply_mode();
            }
        }
    }

    /// Passes the display's reply mode on to the client: a Write
    /// Structured Field with Set Reply Mode ([CU] p. 1-34).
    fn pass_reply_mode(&mut self) {
        let (mode, types) = match self.screen.reply_mode() {
            ReplyMode::Field => (0x00, Vec::new()),
            ReplyMode::ExtendedField => (0x01, Vec::new()),
            ReplyMode::Character(types) => (0x02, types.list()),
        };
        // Three types at most.
        let length = 5 + types.len() as u8;
        let mut record = vec![0xF3, 0x00, length, 0x09, 0x00, mode];
        record.extend(types);
        self.outbound.push(record);
    }

    /// The client disconnects: the last records for it, which free the
    /// symbol sets that programs loaded. It may go to the session menu and
    /// take another display, whose storages are free (D254).
    pub fn disconnect(&mut self) -> Vec<Vec<u8>> {
        self.connected = false;
        self.outbound.clear();
        self.attention = false;
        self.covered = false;
        self.late = None;
        let fields = self.screen.free_symbols();
        fields.iter().map(|f| [&[0xF3], &f[..]].concat()).collect()
    }

    /// Whether a client is connected.
    pub fn connected(&self) -> bool {
        self.connected
    }

    /// An inbound record from the client: the operator pressed an AID
    /// key.
    pub fn inbound(&mut self, record: &[u8]) {
        if !self.connected {
            return;
        }
        match record.first() {
            // The connect screen's own contents and cursor stay with it.
            Some(&key) if self.covered => {
                let reduced: &[u8] = if crate::ds3270::aid::short(key) {
                    &[key]
                } else {
                    &[key, 0x40, 0x40]
                };
                self.screen.apply_inbound(reduced);
            }
            _ => self.screen.apply_inbound(record),
        }
        self.attention = true;
    }

    /// The outbound records to send, taken.
    pub fn take_outbound(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.outbound)
    }
}

/// The shared [`RemoteState`] of a display as its terminal.
#[derive(Clone, Debug)]
pub struct Remote(pub Arc<Mutex<RemoteState>>);

impl Terminal for Remote {
    fn ready(&self) -> bool {
        self.0.lock().unwrap().connected
    }

    fn alternate_size(&self) -> (u16, u16) {
        self.0.lock().unwrap().screen.alternate_size()
    }

    fn attributes(&self) -> Option<Attributes> {
        self.0.lock().unwrap().screen.attributes().cloned()
    }

    fn set_reply_mode(&mut self, mode: u8, types: &[u8]) -> Result<(), OperationCheck> {
        let mut state = self.0.lock().unwrap();
        state.screen.set_reply_mode(mode, types)?;
        if !state.covered && state.screen.attributes().is_some() {
            state.pass_reply_mode();
        }
        Ok(())
    }

    fn begin(&mut self) {
        let mut state = self.0.lock().unwrap();
        if let Some(a) = state.late.take() {
            state.screen = state.screen.clone().with_attributes(a);
        }
    }

    fn reset(&mut self) {
        let mut state = self.0.lock().unwrap();
        let mode = state.screen.reset_reply_mode();
        let size = state.screen.default_size();
        if !state.connected {
            return;
        }
        if size {
            // An Erase/Write without data gives the client the default size
            // and field mode; the keyboard stays as it is.
            state.outbound.push(vec![0xF5, 0x40]);
        } else if mode && !state.covered {
            state.pass_reply_mode();
        }
    }

    fn load_symbols(&mut self, field: &[u8]) -> Result<(), OperationCheck> {
        let mut state = self.0.lock().unwrap();
        let (field, complete) = state.screen.load_symbols(field)?;
        let mut record = vec![0xF3];
        record.extend(field);
        state.outbound.push(record);
        if complete {
            Ok(())
        } else {
            Err(OperationCheck)
        }
    }

    fn write(
        &mut self,
        command: WriteCommand,
        start: Start,
        data: &[u8],
    ) -> Result<(), OperationCheck> {
        let mut state = self.0.lock().unwrap();
        state.screen.write(command, start, data)?;
        state.uncover();
        let code = match command {
            WriteCommand::Write => 0xF1,
            WriteCommand::EraseWrite => 0xF5,
            WriteCommand::EraseWriteAlternate => 0x7E,
        };
        let mut record = vec![code];
        record.extend_from_slice(data);
        state.outbound.push(record);
        Ok(())
    }

    fn erase_all_unprotected(&mut self) {
        let mut state = self.0.lock().unwrap();
        state.screen.erase_all_unprotected();
        state.uncover();
        state.outbound.push(vec![0x6F]);
    }

    fn read_buffer(&mut self, start: Start) -> Vec<u8> {
        self.0.lock().unwrap().screen.read_buffer(start)
    }

    fn read_modified(&mut self) -> Vec<u8> {
        self.0.lock().unwrap().screen.read_modified()
    }

    fn read_modified_from(&mut self, start: Start) -> Vec<u8> {
        self.0.lock().unwrap().screen.read_modified_from(start)
    }

    fn take_attention(&mut self) -> bool {
        std::mem::take(&mut self.0.lock().unwrap().attention)
    }

    fn take_powered_on(&mut self) -> bool {
        std::mem::take(&mut self.0.lock().unwrap().powered_on)
    }
}

/// No display on the port, or one that is powered off.
#[derive(Clone, Copy, Debug, Default)]
pub struct Absent;

impl Terminal for Absent {
    fn ready(&self) -> bool {
        false
    }
    fn write(&mut self, _: WriteCommand, _: Start, _: &[u8]) -> Result<(), OperationCheck> {
        Ok(())
    }
    fn erase_all_unprotected(&mut self) {}
    fn read_buffer(&mut self, _: Start) -> Vec<u8> {
        Vec::new()
    }
    fn read_modified(&mut self) -> Vec<u8> {
        Vec::new()
    }
    fn read_modified_from(&mut self, _: Start) -> Vec<u8> {
        Vec::new()
    }
    fn take_attention(&mut self) -> bool {
        false
    }
}

/// The command before, in the chain, for where a write or read starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Before {
    /// No command, or Select, EAU, No-op or Sense: at the cursor or 0.
    Other,
    /// A read or a write: at the current buffer address.
    Transfer,
}

/// The state of a read partition query on a D unit ([CU] pp. 1-36, 1-60
/// to 1-66).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Query {
    /// The query replies are ready: attention is still to be presented.
    Attention,
    /// Attention presented: a Read Modified gets the replies.
    DataPending,
    /// The replies were read: a Read Modified gets them again.
    Retry,
}

/// The read of a D unit's Select RMP or RBP.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Read {
    Modified,
    Buffer,
}

/// What a D unit's Select RB, RMP, RBP or WRT expects as the next command
/// of its chain ([CU] pp. 1-71, 1-72; D166).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Expect {
    /// Select RB: a Read Buffer.
    ReadBuffer,
    /// Select RMP or RBP: a Write of four bytes (WCC, SBA xx), then the
    /// read.
    Position(Read),
    /// After that Write: Read Modified (RMP) or Read Buffer (RBP) from
    /// the position.
    Read(Read),
    /// Select WRT: a Write or Write Structured Field.
    Write,
}

/// A display at a port of a 3274.
#[derive(Debug)]
pub struct Display<T> {
    unit: ControlUnit,
    terminal: T,
    sense: u8,
    before: Before,
    later: Option<(u64, u8)>,
    /// Whether the display was ready when last seen: a change to ready
    /// is presented as device end.
    was_ready: bool,
    query: Option<Query>,
    /// The command a Select of the D unit expects next in the chain.
    expect: Option<Expect>,
}

impl<T: Terminal> Display<T> {
    /// A display on a control unit of the type `unit`.
    pub fn new(unit: ControlUnit, terminal: T) -> Self {
        let was_ready = terminal.ready();
        Self {
            unit,
            terminal,
            sense: 0,
            before: Before::Other,
            later: None,
            was_ready,
            query: None,
            expect: None,
        }
    }

    /// The terminal.
    pub fn terminal(&mut self) -> &mut T {
        &mut self.terminal
    }

    /// The query replies of the control unit ([CU] pp. 1-49 to 1-58) with
    /// the display's alternate size (its client's, D167): AID X'88', then
    /// for a display without an extended attribute buffer, a 3278, Usable
    /// Area and Implicit Partition (`ds3270::usable_area` and
    /// `ds3270::implicit_partition`, which the HMC's terminal gives too);
    /// for one with it those of `ds3270::attribute_replies` (D253).
    fn query_replies(size: (u16, u16), attributes: Option<&Attributes>) -> Vec<u8> {
        let mut r = vec![aid::STRUCTURED_FIELD];
        if let Some(a) = attributes {
            r.extend(crate::ds3270::attribute_replies(size, a));
        } else {
            r.extend(crate::ds3270::usable_area(size, false));
            r.extend(crate::ds3270::implicit_partition(size));
        }
        r
    }

    /// Write Structured Field on a D unit ([CU] pp. 1-25 to 1-36, Figs.
    /// 3-5 and 3-6): the structured fields 3270DS (X'40'), Erase/Reset
    /// (X'03'), Load PS (X'06'), Set Reply Mode (X'09') and Read Partition
    /// Query (X'01', the last one only). Channel end after the data; device end when
    /// the display has it, with unit check and operation check if a
    /// structured field is invalid (fields before it are executed). A
    /// query makes the replies ready: attention follows device end. A
    /// display without an extended attribute buffer stays in field mode.
    fn write_structured_field(&mut self, data: &mut dyn DataTransfer) -> u8 {
        let stream = fetch_all(data);
        let time = transfer_time(stream.len());
        let terminal = &mut self.terminal;
        let result = structured_fields(&stream, true, &mut |sf| match sf {
            Structured::Write(command, data) => {
                terminal.write(command, Start::Cursor, data).is_ok()
            }
            Structured::EraseAllUnprotected => {
                terminal.erase_all_unprotected();
                true
            }
            Structured::ReplyMode(mode, types) => terminal.set_reply_mode(mode, types).is_ok(),
            Structured::LoadSymbols(field) => terminal.load_symbols(field).is_ok(),
        });
        match result {
            Ok(query) => {
                self.later = Some((time, unit::DEVICE_END));
                if query {
                    self.query = Some(Query::Attention);
                }
            }
            Err(OperationCheck) => {
                self.sense = OPERATION_CHECK;
                self.later = Some((time, unit::DEVICE_END | unit::UNIT_CHECK));
            }
        }
        unit::CHANNEL_END
    }
}

/// An operation check in the data stream of a write command of `bytes`,
/// the sense byte set ([CU] p. 1-77; Figs. 3-5, 3-6): a B unit reports
/// it in the ending status; a D unit, which does not execute the data
/// stream as it is received, as asynchronous status, device end and unit
/// check after channel end.
pub(crate) fn write_check(unit: ControlUnit, bytes: usize, later: &mut Option<(u64, u8)>) -> u8 {
    match unit {
        ControlUnit::B => unit::CHANNEL_END | unit::DEVICE_END | unit::UNIT_CHECK,
        ControlUnit::D => {
            *later = Some((transfer_time(bytes), unit::DEVICE_END | unit::UNIT_CHECK));
            unit::CHANNEL_END
        }
    }
}

/// The time the control unit takes to pass `bytes` to a device: 650,000
/// bytes a second ([CU] p. 1-3).
pub(crate) fn transfer_time(bytes: usize) -> u64 {
    (bytes as u64 * MILLISECOND / 650).max(MILLISECOND / 10)
}

/// All the data of a write command.
pub(crate) fn fetch_all(data: &mut dyn DataTransfer) -> Vec<u8> {
    let mut all = Vec::new();
    let mut buf = [0u8; 256];
    loop {
        let n = data.fetch_up_to(&mut buf);
        all.extend_from_slice(&buf[..n]);
        if n < buf.len() {
            return all;
        }
    }
}

/// What a structured field of a Write Structured Field does to the
/// buffer.
pub(crate) enum Structured<'a> {
    /// A write command of 3270DS, or of Erase/Reset (the WCC X'40' after
    /// the erase), with its WCC and orders.
    Write(WriteCommand, &'a [u8]),
    /// Erase All Unprotected of 3270DS.
    EraseAllUnprotected,
    /// Set Reply Mode: the mode and the attribute types of character mode.
    ReplyMode(u8, &'a [u8]),
    /// Load PS, the whole structured field.
    LoadSymbols(&'a [u8]),
}

/// The structured fields of a Write Structured Field on a D unit ([CU]
/// pp. 1-25 to 1-36): 3270DS (X'40'), Erase/Reset (X'03'), Load PS
/// (X'06'), Set Reply Mode (X'09') and, where `query` allows it, Read Partition Query (X'01',
/// the last one only). `apply` performs a write and tells whether it was
/// valid. The fields before an invalid one are performed: operation
/// check. Ok(true) when a query was asked for.
pub(crate) fn structured_fields(
    stream: &[u8],
    query: bool,
    apply: &mut dyn FnMut(Structured) -> bool,
) -> Result<bool, OperationCheck> {
    let mut at = 0;
    let mut asked = false;
    loop {
        if at >= stream.len() {
            return Ok(asked);
        }
        if stream.len() - at < 3 {
            return Err(OperationCheck);
        }
        let length = usize::from(u16::from_be_bytes([stream[at], stream[at + 1]]));
        let end = if length == 0 {
            stream.len()
        } else {
            at + length
        };
        if length != 0 && (length < 3 || end > stream.len()) {
            return Err(OperationCheck);
        }
        let sf = &stream[at..end];
        let ok = match sf[2] {
            0x40 if sf.len() >= 5 && sf[3] == 0 => {
                let command = match sf[4] {
                    0xF1 => Some(WriteCommand::Write),
                    0xF5 => Some(WriteCommand::EraseWrite),
                    0x7E => Some(WriteCommand::EraseWriteAlternate),
                    _ => None,
                };
                match (command, sf[4]) {
                    (Some(c), _) => apply(Structured::Write(c, &sf[5..])),
                    (None, 0x6F) => apply(Structured::EraseAllUnprotected),
                    _ => false,
                }
            }
            0x03 if sf.len() == 4 && sf[3] & 0x7F == 0 => {
                let command = if sf[3] & 0x80 != 0 {
                    WriteCommand::EraseWriteAlternate
                } else {
                    WriteCommand::EraseWrite
                };
                apply(Structured::Write(command, &[0x40]))
            }
            0x06 => apply(Structured::LoadSymbols(sf)),
            0x09 => {
                sf.len() >= 5
                    && sf[3] == 0
                    && sf[4] <= 2
                    && (sf[4] == 2 || sf.len() == 5)
                    && apply(Structured::ReplyMode(sf[4], &sf[5..]))
            }
            0x01 if query
                && sf.len() == 5
                && sf[3] == 0xFF
                && sf[4] == 0x02
                && end == stream.len() =>
            {
                asked = true;
                true
            }
            _ => false,
        };
        if !ok {
            return Err(OperationCheck);
        }
        at = end;
    }
}

impl<T: Terminal + Send> Device for Display<T> {
    fn execute(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
        const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;
        self.terminal.begin();
        // Sense keeps the sense byte for itself; No-op keeps it too
        // ([CU] p. 1-73).
        if !matches!(command, 0x04 | 0x03) {
            self.sense = 0;
        }
        // Not ready: intervention required for all but Sense ([CU] Figure
        // 3-4).
        if !self.terminal.ready() && command != 0x04 {
            self.sense = INTERVENTION_REQUIRED;
            return unit::UNIT_CHECK;
        }
        let start = match self.before {
            Before::Other => Start::Cursor,
            Before::Transfer => Start::Current,
        };
        self.before = Before::Other;
        // The command chained to a D unit's Select RB, RMP, RBP or WRT:
        // another than it expects is not accepted, channel end, device
        // end and unit check with operation check, no data moved ([CU]
        // pp. 1-71, 1-72, p. 1-74 item 5; D166, N77). So is a Write after
        // RMP or RBP whose count is not 4.
        let expected = self.expect.take();
        if let Some(e) = expected {
            let accepted = match e {
                Expect::ReadBuffer | Expect::Read(Read::Buffer) => command == 0x02,
                Expect::Read(Read::Modified) => command == 0x06,
                Expect::Position(_) => command == 0x01 && data.count() == Some(4),
                Expect::Write => matches!(command, 0x01 | 0x11),
            };
            if !accepted {
                self.sense = OPERATION_CHECK;
                return END | unit::UNIT_CHECK;
            }
            if let Expect::Position(read) = e {
                self.expect = Some(Expect::Read(read));
            }
        }
        let from_position = expected == Some(Expect::Read(Read::Modified));
        match command {
            // Write, Erase/Write, Erase/Write Alternate: channel end, device
            // end when the display has the data ([CU] Figure 3-5).
            0x01 | 0x05 | 0x0D => {
                // A write acknowledges the query replies ([CU] p. 1-62).
                self.query = None;
                let stream = fetch_all(data);
                let write = match command {
                    0x01 => WriteCommand::Write,
                    0x05 => WriteCommand::EraseWrite,
                    _ => WriteCommand::EraseWriteAlternate,
                };
                self.before = Before::Transfer;
                // A B unit checks the WCC X'88', a D unit does not ([CU]
                // pp. 1-74, 1-77, 3-8).
                if self.unit == ControlUnit::B && stream.first() == Some(&WCC_88) {
                    self.sense = OPERATION_CHECK;
                    return END | unit::UNIT_CHECK;
                }
                match self.terminal.write(write, start, &stream) {
                    Ok(()) => {
                        self.later = Some((transfer_time(stream.len()), unit::DEVICE_END));
                        unit::CHANNEL_END
                    }
                    Err(OperationCheck) => {
                        self.sense = OPERATION_CHECK;
                        write_check(self.unit, stream.len(), &mut self.later)
                    }
                }
            }
            // Erase All Unprotected: immediate, device end later.
            0x0F => {
                self.query = None;
                self.terminal.erase_all_unprotected();
                self.later = Some((transfer_time(0), unit::DEVICE_END));
                unit::CHANNEL_END
            }
            // Read Buffer, Read Modified: a short count truncates the data
            // without other status ([CU] Figure 3-5).
            0x02 | 0x06 => {
                let replies = command == 0x06
                    && matches!(self.query, Some(Query::DataPending | Query::Retry));
                if self.query.is_some() {
                    self.query = Some(Query::Retry);
                }
                let bytes = if replies {
                    Self::query_replies(
                        self.terminal.alternate_size(),
                        self.terminal.attributes().as_ref(),
                    )
                } else if command == 0x02 {
                    self.terminal.read_buffer(start)
                } else if from_position {
                    self.terminal.read_modified_from(start)
                } else {
                    self.terminal.read_modified()
                };
                self.before = Before::Transfer;
                data.store(&bytes);
                END
            }
            // No-op.
            0x03 => END,
            // Select (B unit), Select RM (D unit): immediate, device end
            // later ([CU] pp. 1-70 to 1-72).
            0x0B => {
                self.later = Some((transfer_time(0), unit::DEVICE_END));
                unit::CHANNEL_END
            }
            // Select RB, RMP, RBP, WRT (D unit): immediate, channel end and
            // device end later, as Select RM (Fig. 3-4); the command
            // expected next is recorded ([CU] pp. 1-71, 1-72; D166).
            0x1B | 0x2B | 0x3B | 0x4B if self.unit == ControlUnit::D => {
                self.expect = Some(match command {
                    0x1B => Expect::ReadBuffer,
                    0x2B => Expect::Position(Read::Modified),
                    0x3B => Expect::Position(Read::Buffer),
                    _ => Expect::Write,
                });
                self.later = Some((transfer_time(0), unit::DEVICE_END));
                unit::CHANNEL_END
            }
            // Sense: one byte, then reset.
            0x04 => {
                data.store(&[self.sense]);
                self.sense = 0;
                END
            }
            0x11 if self.unit == ControlUnit::D => {
                self.query = None;
                self.write_structured_field(data)
            }
            // Sense ID ([CU] pp. 1-73, 1-74).
            0xE4 => {
                let model = match self.unit {
                    ControlUnit::B => 0x1B,
                    ControlUnit::D => 0x1D,
                };
                data.store(&[0xFF, 0x32, 0x74, model]);
                END
            }
            _ => {
                self.sense = COMMAND_REJECT;
                unit::UNIT_CHECK
            }
        }
    }

    fn deferred(&mut self) -> Option<(u64, u8)> {
        self.later.take()
    }

    fn chain_end(&mut self) {
        self.before = Before::Other;
        // A Select's expectation ends with its chain (D166).
        self.expect = None;
    }

    /// Attention after an operator's AID action; device end when the
    /// display becomes ready ([CU] Figure 3-6).
    fn status(&mut self) -> Option<u8> {
        let ready = self.terminal.ready();
        let powered_on = self.terminal.take_powered_on();
        if ready && (powered_on || !self.was_ready) {
            self.was_ready = true;
            return Some(unit::DEVICE_END);
        }
        self.was_ready = ready;
        if ready && self.query == Some(Query::Attention) {
            self.query = Some(Query::DataPending);
            return Some(unit::ATTENTION);
        }
        if ready && self.terminal.take_attention() {
            return Some(unit::ATTENTION);
        }
        None
    }

    /// The I/O-system reset clears the display's interruption conditions
    /// (GA22-7000-10, pp. 4-34, 4-43): a change to ready (a client's new
    /// session) or an operator's attention from before the reset is not
    /// presented after it, as the 3215's typed-ahead request is not. A
    /// session that begins after the reset presents device end. The display
    /// has its default size ([CU] p. 1-20) and field mode (N127) again.
    fn reset(&mut self) {
        self.later = None;
        self.before = Before::Other;
        self.sense = 0;
        self.query = None;
        self.expect = None;
        self.terminal.reset();
        self.terminal.take_powered_on();
        self.was_ready = self.terminal.ready();
        self.terminal.take_attention();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ds3270::{Model, aid};
    use ferrite_ccw::{Ccw, Start as Started, start};
    use ferrite_mem::MainStorage;

    fn run(d: &mut dyn Device, ccws: &[[u8; 8]], data: &[(u64, &[u8])]) -> (Started, MainStorage) {
        let mem = MainStorage::new(64 * 1024);
        mem.write(0x100, &ccws.concat()).unwrap();
        for (a, b) in data {
            mem.write(*a, b).unwrap();
        }
        (start(&mem, 0x100, d), mem)
    }

    fn ccw(command: u8, address: u32, flags: u8, count: u16) -> [u8; 8] {
        let [_, a1, a2, a3] = address.to_be_bytes();
        let [c0, c1] = count.to_be_bytes();
        [command, a1, a2, a3, flags, 0, c0, c1]
    }

    #[test]
    fn the_connect_screen_covers_the_display_until_the_program_writes() {
        let state = Arc::new(Mutex::new(RemoteState::new(ControlUnit::B, Model::M2)));
        let mut d = Display::new(ControlUnit::B, Remote(Arc::clone(&state)));
        // The client is shown the connect screen, not the power-on state.
        let cover = vec![0xF5, 0xC3, 0x11, 0x40, 0x40, 0x1D, 0x60, 0xC1];
        state
            .lock()
            .unwrap()
            .connect_with(Some(cover.clone()), (24, 80), None);
        assert_eq!(state.lock().unwrap().take_outbound(), [cover]);
        // ENTER on it, with the connect screen's text and cursor: the
        // program gets the AID and the cursor at 0, no data.
        let mut typed = vec![aid::ENTER, 0xC1, 0x50, 0x11, 0x40, 0x41];
        typed.extend(ferrite_media::ebcdic::encode("XYZ"));
        state.lock().unwrap().inbound(&typed);
        let (s, mem) = run(&mut d, &[ccw(0x06, 0x2000, Ccw::SLI, 100)], &[]);
        assert!(matches!(s, Started::Completed(c) if c.count == 97), "{s:?}");
        let mut read = [0u8; 3];
        mem.read(0x2000, &mut read).unwrap();
        assert_eq!(read, [aid::ENTER, 0x40, 0x40]);
        // CLEAR: the AID alone.
        state.lock().unwrap().inbound(&[aid::CLEAR]);
        let (s, mem) = run(&mut d, &[ccw(0x06, 0x2000, Ccw::SLI, 100)], &[]);
        assert!(matches!(s, Started::Completed(c) if c.count == 99), "{s:?}");
        assert_eq!(mem.read_u8(0x2000).unwrap(), aid::CLEAR);
        // The program's first write: the power-on state first, then its
        // record; the second write alone.
        for _ in 0..2 {
            run(
                &mut d,
                &[ccw(0x01, 0x1000, 0, 2)],
                &[(0x1000, &[0xC3, 0xC1])],
            );
        }
        assert_eq!(
            state.lock().unwrap().take_outbound(),
            [
                vec![0xF5, 0xC3],
                vec![0xF1, 0xC3, 0xC1],
                vec![0xF1, 0xC3, 0xC1]
            ]
        );
        // Without a connect screen, the power-on state at once.
        state.lock().unwrap().connect_with(None, (24, 80), None);
        assert_eq!(state.lock().unwrap().take_outbound(), [vec![0xF5, 0xC3]]);
    }

    #[test]
    fn write_attention_read_modified() {
        let shared = Shared::new(Screen::new(Model::M2));
        let mut d = Display::new(ControlUnit::B, shared.clone());
        // Erase/Write with keyboard restore: channel end, device end later.
        let mut stream = vec![0x02, 0x11, 0x40, 0x40, 0x1D, 0x60];
        stream.extend(ferrite_media::ebcdic::encode("NAME:"));
        stream.extend_from_slice(&[0x1D, 0x40, 0x13]);
        let (s, _) = run(
            &mut d,
            &[ccw(0x05, 0x1000, 0, stream.len() as u16)],
            &[(0x1000, &stream)],
        );
        match s {
            Started::Completed(c) => {
                assert_eq!(c.unit, unit::CHANNEL_END);
                assert_eq!(c.deferred.map(|(_, u)| u), Some(unit::DEVICE_END));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            shared.screen.lock().unwrap().text().lines().next(),
            Some(" NAME:")
        );
        // No status of its own until the operator presses ENTER.
        assert_eq!(d.status(), None);
        shared.screen.lock().unwrap().type_text("IBMUSER").unwrap();
        assert!(shared.press(aid::ENTER));
        assert_eq!(d.status(), Some(unit::ATTENTION));
        assert_eq!(d.status(), None);
        // Read Modified.
        let (s, mem) = run(&mut d, &[ccw(0x06, 0x2000, Ccw::SLI, 100)], &[]);
        assert!(
            matches!(s, Started::Completed(c) if c.unit == unit::CHANNEL_END | unit::DEVICE_END)
        );
        let mut got = [0u8; 13];
        mem.read(0x2000, &mut got).unwrap();
        let mut expected = vec![aid::ENTER, 0x40, 0x4E, 0x11, 0x40, 0xC7];
        expected.extend(ferrite_media::ebcdic::encode("IBMUSER"));
        assert_eq!(got.to_vec(), expected);
    }

    /// The status of a chain that a D unit did not accept: channel end,
    /// device end and unit check at the CCW at `at`, and the sense
    /// operation check (D166, N77).
    fn not_accepted(d: &mut Display<Shared>, s: Started, at: u32) {
        assert!(
            matches!(s, Started::Completed(c)
                if c.unit == unit::CHANNEL_END | unit::DEVICE_END | unit::UNIT_CHECK
                    && c.ccw_address == at + 8),
            "{s:?}"
        );
        let (_, mem) = run(d, &[ccw(0x04, 0x2000, 0, 1)], &[]);
        assert_eq!(mem.read_u8(0x2000).unwrap(), OPERATION_CHECK);
    }

    /// A program ended normally, the last command's device end included.
    fn ended(s: Started) {
        assert!(
            matches!(s, Started::Completed(c)
                if c.unit & !unit::DEVICE_END == unit::CHANNEL_END
                    && (c.unit & unit::DEVICE_END != 0
                        || c.deferred.map(|(_, u)| u) == Some(unit::DEVICE_END))),
            "{s:?}"
        );
    }

    #[test]
    fn select_rb_and_wrt_take_their_chained_command() {
        const CC: u8 = Ccw::CC;
        let shared = Shared::new(Screen::new(Model::M2));
        let mut d = Display::new(ControlUnit::D, shared.clone());
        let mut text = vec![0x00];
        text.extend(ferrite_media::ebcdic::encode("HELLO"));
        let (s, _) = run(
            &mut d,
            &[ccw(0x05, 0x1000, 0, text.len() as u16)],
            &[(0x1000, &text)],
        );
        ended(s);
        // Select RB chained to Read Buffer: the read of today.
        let (_, plain) = run(&mut d, &[ccw(0x02, 0x2000, Ccw::SLI, 100)], &[]);
        let (s, mem) = run(
            &mut d,
            &[
                ccw(0x1B, 0x2000, CC | Ccw::SLI, 1),
                ccw(0x02, 0x2000, Ccw::SLI, 100),
            ],
            &[],
        );
        ended(s);
        let (mut a, mut b) = ([0u8; 100], [0u8; 100]);
        plain.read(0x2000, &mut a).unwrap();
        mem.read(0x2000, &mut b).unwrap();
        assert_eq!(a, b);
        // Select RB chained to Read Modified: not accepted, nothing stored.
        let (s, mem) = run(
            &mut d,
            &[
                ccw(0x1B, 0x2000, CC | Ccw::SLI, 1),
                ccw(0x06, 0x2000, Ccw::SLI, 100),
            ],
            &[],
        );
        assert_eq!(mem.read_u8(0x2000).unwrap(), 0);
        not_accepted(&mut d, s, 0x108);
        // Select WRT chained to Write and to Write Structured Field.
        let mut write = vec![0x00, 0x11, 0x40, 0x40];
        write.extend(ferrite_media::ebcdic::encode("WRT"));
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x4B, 0x2000, CC | Ccw::SLI, 1),
                ccw(0x01, 0x1000, 0, write.len() as u16),
            ],
            &[(0x1000, &write)],
        );
        ended(s);
        assert!(shared.screen.lock().unwrap().text().starts_with("WRT"));
        let erase_reset = [0x00, 0x03, 0x03];
        let (s, _) = run(
            &mut d,
            &[ccw(0x4B, 0x2000, CC | Ccw::SLI, 1), ccw(0x11, 0x1000, 0, 3)],
            &[(0x1000, &erase_reset)],
        );
        assert!(
            matches!(s, Started::Completed(c) if c.unit & unit::UNIT_CHECK == 0),
            "{s:?}"
        );
        // Select WRT chained to Erase/Write: not accepted (p. 1-72 names
        // Write and WSF).
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x4B, 0x2000, CC | Ccw::SLI, 1),
                ccw(0x05, 0x1000, 0, write.len() as u16),
            ],
            &[(0x1000, &write)],
        );
        not_accepted(&mut d, s, 0x108);
        // A Select alone: channel end, device end later; its expectation
        // ends with its chain, and the next program reads as before.
        let (s, _) = run(&mut d, &[ccw(0x4B, 0x2000, Ccw::SLI, 1)], &[]);
        assert!(
            matches!(
                s,
                Started::Immediate {
                    unit: unit::CHANNEL_END,
                    deferred: Some((_, unit::DEVICE_END)),
                    ..
                }
            ),
            "{s:?}"
        );
        let (s, _) = run(&mut d, &[ccw(0x02, 0x2000, Ccw::SLI, 100)], &[]);
        ended(s);
        // On a B unit the four are command reject (Fig. 1-8).
        let mut b = Display::new(ControlUnit::B, Shared::new(Screen::new(Model::M2)));
        for code in [0x1B, 0x2B, 0x3B, 0x4B] {
            let (s, _) = run(&mut b, &[ccw(code, 0x2000, Ccw::SLI, 1)], &[]);
            assert!(
                matches!(
                    s,
                    Started::Rejected {
                        unit: unit::UNIT_CHECK,
                        ..
                    }
                ),
                "{s:?}"
            );
            let (_, mem) = run(&mut b, &[ccw(0x04, 0x2000, 0, 1)], &[]);
            assert_eq!(mem.read_u8(0x2000).unwrap(), COMMAND_REJECT);
        }
    }

    #[test]
    fn select_rmp_and_rbp_read_from_the_position() {
        use crate::ds3270::encode_address;
        const CC: u8 = Ccw::CC;
        let shared = Shared::new(Screen::new(Model::M2));
        let mut d = Display::new(ControlUnit::D, shared.clone());
        // Three fields: AAA (modified) at 1, BBB (modified) at 161, CCC
        // (not modified) at 321.
        let mut stream = vec![0x00];
        for (at, attr, t) in [
            (0u16, 0xC1u8, "AAA"),
            (160, 0xC1, "BBB"),
            (320, 0x40, "CCC"),
        ] {
            stream.push(0x11);
            stream.extend_from_slice(&encode_address(at));
            stream.extend_from_slice(&[0x1D, attr]);
            stream.extend(ferrite_media::ebcdic::encode(t));
        }
        let (s, _) = run(
            &mut d,
            &[ccw(0x05, 0x1000, 0, stream.len() as u16)],
            &[(0x1000, &stream)],
        );
        ended(s);
        let mut position = vec![0x00, 0x11];
        position.extend_from_slice(&encode_address(100));
        // Select RMP, the Write of WCC and SBA 100, Read Modified: the
        // modified fields from 100 on, BBB only (N76).
        let program = |select: u8, read: u8, count: u16| {
            [
                ccw(select, 0x2000, CC | Ccw::SLI, 1),
                ccw(0x01, 0x1000, CC | Ccw::SLI, count),
                ccw(read, 0x2000, Ccw::SLI, 100),
            ]
        };
        let (s, mem) = run(&mut d, &program(0x2B, 0x06, 4), &[(0x1000, &position)]);
        ended(s);
        let mut expected = vec![0x60];
        expected.extend_from_slice(&encode_address(0));
        expected.push(0x11);
        expected.extend_from_slice(&encode_address(161));
        expected.extend(ferrite_media::ebcdic::encode("BBB"));
        let mut got = vec![0u8; expected.len() + 1];
        mem.read(0x2000, &mut got).unwrap();
        assert_eq!(&got[..expected.len()], &expected[..], "{got:02X?}");
        assert_eq!(got[expected.len()], 0);
        // Read Modified without the Select: both modified fields.
        let (_, mem) = run(&mut d, &[ccw(0x06, 0x2000, Ccw::SLI, 100)], &[]);
        assert_eq!(mem.read_u8(0x2003).unwrap(), 0x11);
        assert_eq!(
            &mem.read_u16(0x2004).unwrap().to_be_bytes(),
            &encode_address(1)
        );
        // Select RBP: the Read Buffer from 100, its first position a null.
        let (s, mem) = run(&mut d, &program(0x3B, 0x02, 4), &[(0x1000, &position)]);
        ended(s);
        assert_eq!(mem.read_u8(0x2003).unwrap(), 0x00);
        // The Write after RMP or RBP of three or five bytes, and the read
        // that is not the one expected: not accepted.
        for (select, read, count, at) in [
            (0x2B, 0x06, 3, 0x108),
            (0x3B, 0x02, 5, 0x108),
            (0x2B, 0x02, 4, 0x110),
            (0x3B, 0x06, 4, 0x110),
        ] {
            let mut data = position.clone();
            data.push(0x40);
            let (s, _) = run(&mut d, &program(select, read, count), &[(0x1000, &data)]);
            not_accepted(&mut d, s, at);
        }
    }

    #[test]
    fn commands_and_sense() {
        let mut d = Display::new(ControlUnit::D, Shared::new(Screen::new(Model::M2)));
        // Sense ID of a D unit.
        let (_, mem) = run(&mut d, &[ccw(0xE4, 0x2000, 0, 4)], &[]);
        assert_eq!(mem.read_u32(0x2000).unwrap(), 0xFF32_741D);
        // An invalid command, then Sense: command reject.
        let (s, _) = run(&mut d, &[ccw(0x07, 0x2000, 0, 1)], &[]);
        assert!(matches!(
            s,
            Started::Rejected {
                unit: unit::UNIT_CHECK,
                ..
            }
        ));
        let (_, mem) = run(&mut d, &[ccw(0x04, 0x2000, 0, 1)], &[]);
        assert_eq!(mem.read_u8(0x2000).unwrap(), COMMAND_REJECT);
        // An operation check, an SBA beyond the buffer: on the D unit
        // channel end, then device end and unit check (Fig. 3-6); on a B
        // unit all in the ending status (Fig. 3-5).
        let (s, _) = run(
            &mut d,
            &[ccw(0x01, 0x1000, 0, 3)],
            &[(0x1000, &[0x00, 0x11, 0x7F])],
        );
        assert!(
            matches!(
                s,
                Started::Completed(c) if c.unit == unit::CHANNEL_END
                    && c.deferred.map(|(_, s)| s) == Some(unit::DEVICE_END | unit::UNIT_CHECK)
            ),
            "{s:?}"
        );
        let (_, mem) = run(&mut d, &[ccw(0x04, 0x2000, 0, 1)], &[]);
        assert_eq!(mem.read_u8(0x2000).unwrap(), OPERATION_CHECK);
        let mut b = Display::new(ControlUnit::B, Shared::new(Screen::new(Model::M2)));
        let (s, _) = run(
            &mut b,
            &[ccw(0x01, 0x1000, 0, 3)],
            &[(0x1000, &[0x00, 0x11, 0x7F])],
        );
        assert!(
            matches!(
                s,
                Started::Completed(c) if c.unit
                    == unit::CHANNEL_END | unit::DEVICE_END | unit::UNIT_CHECK
                    && c.deferred.is_none()
            ),
            "{s:?}"
        );
        let (_, mem) = run(&mut b, &[ccw(0x04, 0x2000, 0, 1)], &[]);
        assert_eq!(mem.read_u8(0x2000).unwrap(), OPERATION_CHECK);
        // No display: intervention required, except for Sense.
        let mut d = Display::new(ControlUnit::B, Absent);
        let (s, _) = run(&mut d, &[ccw(0x03, 0, 0, 1)], &[]);
        assert!(matches!(
            s,
            Started::Rejected {
                unit: unit::UNIT_CHECK,
                ..
            }
        ));
        let (_, mem) = run(&mut d, &[ccw(0x04, 0x2000, 0, 1)], &[]);
        assert_eq!(mem.read_u8(0x2000).unwrap(), INTERVENTION_REQUIRED);
    }

    #[test]
    fn sessions_present_device_end() {
        let state = Arc::new(Mutex::new(RemoteState::new(ControlUnit::B, Model::M2)));
        let mut d = Display::new(ControlUnit::B, Remote(Arc::clone(&state)));
        assert_eq!(d.status(), None);
        // A client connects: device end once.
        state.lock().unwrap().connect();
        assert_eq!(d.status(), Some(unit::DEVICE_END));
        assert_eq!(d.status(), None);
        // An AID: attention; nothing after a disconnect.
        state.lock().unwrap().inbound(&[aid::ENTER, 0x40, 0x40]);
        assert_eq!(d.status(), Some(unit::ATTENTION));
        state.lock().unwrap().disconnect();
        assert_eq!(d.status(), None);
        state.lock().unwrap().inbound(&[aid::ENTER, 0x40, 0x40]);
        assert_eq!(d.status(), None);
        // A disconnect and a new client between two looks: device end.
        state.lock().unwrap().connect();
        assert_eq!(d.status(), Some(unit::DEVICE_END));
        state.lock().unwrap().disconnect();
        state.lock().unwrap().connect();
        assert_eq!(d.status(), Some(unit::DEVICE_END));
        assert_eq!(d.status(), None);
    }

    /// A system reset clears the device end of a session that began before
    /// it and an attention not yet presented (MVT's NIP takes the console
    /// offline when its Test I/O finds status); a session that begins
    /// after the reset presents device end.
    #[test]
    fn reset_clears_device_end_and_attention() {
        let state = Arc::new(Mutex::new(RemoteState::new(ControlUnit::B, Model::M2)));
        let mut d = Display::new(ControlUnit::B, Remote(Arc::clone(&state)));
        state.lock().unwrap().connect();
        d.reset();
        assert_eq!(d.status(), None);
        // An AID before the reset: no attention after it.
        state.lock().unwrap().inbound(&[aid::ENTER, 0x40, 0x40]);
        d.reset();
        assert_eq!(d.status(), None);
        // A new session after the reset: device end.
        state.lock().unwrap().disconnect();
        d.reset();
        state.lock().unwrap().connect();
        assert_eq!(d.status(), Some(unit::DEVICE_END));
        assert_eq!(d.status(), None);
    }

    /// A read partition query on a D unit ([CU] pp. 1-36, 1-49 to 1-58):
    /// channel end, device end, attention, then the replies on Read
    /// Modified, again on a second; a write acknowledges them.
    #[test]
    fn structured_fields() {
        let mut d = Display::new(ControlUnit::D, Shared::new(Screen::new(Model::M4)));
        let query = [0x00, 0x05, 0x01, 0xFF, 0x02];
        let (s, _) = run(&mut d, &[ccw(0x11, 0x1000, 0, 5)], &[(0x1000, &query)]);
        assert!(matches!(
            s,
            Started::Completed(c) if c.unit == unit::CHANNEL_END
                && c.deferred.is_some_and(|(_, u)| u == unit::DEVICE_END)
        ));
        assert_eq!(d.status(), Some(unit::ATTENTION));
        assert_eq!(d.status(), None);
        let replies = Display::<Shared>::query_replies(Model::M4.alternate(), None);
        for _ in 0..2 {
            let (s, mem) = run(&mut d, &[ccw(0x06, 0x2000, 0x20, 100)], &[]);
            assert!(matches!(s, Started::Completed(_)));
            let mut b = vec![0u8; replies.len()];
            mem.read(0x2000, &mut b).unwrap();
            assert_eq!(b, replies);
        }
        // AID, Usable Area (23 bytes, 80 x 43), Implicit Partition.
        assert_eq!(replies.len(), 1 + 23 + 17);
        assert_eq!(
            &replies[..11],
            &[
                0x88, 0x00, 0x17, 0x81, 0x81, 0x01, 0x00, 0x00, 0x50, 0x00, 0x2B
            ]
        );
        assert_eq!(&replies[24..28], &[0x00, 0x11, 0x81, 0xA6]);
        // A write acknowledges: Read Modified reads the screen again.
        run(&mut d, &[ccw(0x01, 0x1000, 0, 1)], &[(0x1000, &[0xC3])]);
        let (_, mem) = run(&mut d, &[ccw(0x06, 0x2000, 0x20, 100)], &[]);
        assert_eq!(mem.read_u8(0x2000).unwrap(), 0x60);
        // 3270DS: an Erase/Write in a structured field.
        let ds: Vec<u8> = [
            &[0x00, 0x0A, 0x40, 0x00, 0xF5, 0xC3][..],
            &[0xC1, 0xC2, 0xC3, 0xC4],
        ]
        .concat();
        let (s, _) = run(&mut d, &[ccw(0x11, 0x1000, 0, 10)], &[(0x1000, &ds)]);
        assert!(matches!(s, Started::Completed(c) if c.unit == unit::CHANNEL_END));
        assert!(
            d.terminal()
                .screen
                .lock()
                .unwrap()
                .text()
                .starts_with("ABCD")
        );
        // An unknown structured field and a query not last: device end
        // with unit check, operation check.
        for bad in [
            &[0x00, 0x04, 0x0C, 0x00][..],
            &[0x00, 0x05, 0x01, 0xFF, 0x02, 0x00, 0x04, 0x03, 0x00],
        ] {
            let (s, _) = run(
                &mut d,
                &[ccw(0x11, 0x1000, 0, bad.len() as u16)],
                &[(0x1000, bad)],
            );
            assert!(matches!(
                s,
                Started::Completed(c)
                    if c.deferred.is_some_and(|(_, u)| u == unit::DEVICE_END | unit::UNIT_CHECK)
            ));
            let (_, mem) = run(&mut d, &[ccw(0x04, 0x2000, 0, 1)], &[]);
            assert_eq!(mem.read_u8(0x2000).unwrap(), OPERATION_CHECK);
        }
        // A B unit rejects Write Structured Field.
        let mut b = Display::new(ControlUnit::B, Shared::new(Screen::new(Model::M2)));
        let (s, _) = run(&mut b, &[ccw(0x11, 0x1000, 0, 5)], &[(0x1000, &query)]);
        assert!(matches!(
            s,
            Started::Rejected {
                unit: unit::UNIT_CHECK,
                ..
            }
        ));
    }

    /// The query replies' sizes and physical values ([CU] p. 1-54) for
    /// the models 2 to 5, and for another size by N78 (D167 Q3).
    #[test]
    fn query_replies_give_the_client_size() {
        // (alternate size, Xr, AH): Yr X'00020085' and AW X'09' for all.
        for (size, xr, ah) in [
            ((24, 80), 0x0002_0089u32, 0x10),
            ((32, 80), 0x0002_0089, 0x10),
            ((43, 80), 0x0002_0089, 0x0C),
            ((27, 132), 0x0001_0071, 0x0C),
            ((40, 100), 0x0001_0071, 0x0C),
            ((62, 160), 0x0001_0071, 0x0C),
            ((50, 80), 0x0002_0089, 0x0C),
        ] {
            let (rows, columns): (u16, u16) = size;
            let r = Display::<Shared>::query_replies(size, None);
            let mut usable = vec![0x88, 0x00, 0x17, 0x81, 0x81, 0x01, 0x00];
            usable.extend_from_slice(&columns.to_be_bytes());
            usable.extend_from_slice(&rows.to_be_bytes());
            usable.push(0x00);
            usable.extend_from_slice(&xr.to_be_bytes());
            usable.extend_from_slice(&0x0002_0085u32.to_be_bytes());
            usable.extend_from_slice(&[0x09, ah]);
            usable.extend_from_slice(&(rows * columns).to_be_bytes());
            assert_eq!(r[..24], usable[..], "{size:?}");
            let mut implicit = vec![0x00, 0x11, 0x81, 0xA6, 0x00, 0x00, 0x0B, 0x01, 0x00];
            for v in [80u16, 24, columns, rows] {
                implicit.extend_from_slice(&v.to_be_bytes());
            }
            assert_eq!(r[24..], implicit[..], "{size:?}");
            assert_eq!(crate::ds3270::reply_size(&r), Some(size));
        }
    }

    /// The replies for a display with an extended attribute buffer ([CU]
    /// pp. 1-49 to 1-56; D253), the client's reply s3270's: of a 3279 of
    /// model 2 and of model 4, and a 3278, whose colours have no action.
    #[test]
    fn query_replies_name_the_client_attributes() {
        use crate::ds3270::reply_attributes;
        let client = |color: &str, sets: &str| {
            reply_attributes(&hex(&format!(
                "88 0016 8186 0008 00F4 {color} 000D 8187 04 00F0 F1F1 F2F2 F4F4 {sets}"
            )))
            .unwrap()
        };
        let all = "F1F1F2F2F3F3F4F4F5F5F6F6F7F7";
        let none = "F100F200F300F400F500F600F700";
        let s3270 = "001B8185 8200090C000000000700100002B900250100F103C30136";
        for (size, color, sets, expected) in [
            (
                (24, 80),
                all,
                s3270,
                "88 0016 8186 0008 00F4 F1F1F2F2F3F3F4F4F5F5F6F6F7F7
                 000D 8187 04 00F0F1F1F2F2F4F4
                 0017 8181 0100 0050 0018 00 000A02E5 0002006F 09 0C 0780
                 0007 8188 000102
                 0013 8185 80 00 0910 00000000 03 000000 0100F1
                 0011 81A6 0000 0B01 00 0050 0018 0050 0018",
            ),
            (
                (43, 80),
                all,
                s3270,
                "88 0016 8186 0008 00F4 F1F1F2F2F3F3F4F4F5F5F6F6F7F7
                 000D 8187 04 00F0F1F1F2F2F4F4
                 0017 8181 0100 0050 002B 00 000A02E5 0002006F 09 0C 0D70
                 0007 8188 000102
                 0013 8185 80 00 0910 00000000 03 000000 0100F1
                 0011 81A6 0000 0B01 00 0050 0018 0050 002B",
            ),
            (
                (24, 80),
                none,
                "",
                "88 0016 8186 0008 00F4 F100F200F300F400F500F600F700
                 000D 8187 04 00F0F1F1F2F2F4F4
                 0017 8181 0100 0050 0018 00 00020089 00020085 09 10 0780
                 0007 8188 000102
                 0010 8185 00 00 0910 00000000 03 000000
                 0011 81A6 0000 0B01 00 0050 0018 0050 0018",
            ),
        ] {
            let a = client(color, sets);
            assert_eq!(
                Display::<Shared>::query_replies(size, Some(&a)),
                hex(expected),
                "{size:?} {color}"
            );
        }
    }

    /// The bytes of `text` in hexadecimal, its white space ignored.
    fn hex(text: &str) -> Vec<u8> {
        let digits: String = text.split_whitespace().collect();
        (0..digits.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&digits[i..i + 2], 16).unwrap())
            .collect()
    }

    /// The first `count` bytes that a read `command` stores.
    fn read(d: &mut dyn Device, command: u8, count: usize) -> Vec<u8> {
        let (s, mem) = run(d, &[ccw(command, 0x2000, Ccw::SLI, count as u16)], &[]);
        ended(s);
        let mut got = vec![0u8; count];
        mem.read(0x2000, &mut got).unwrap();
        got
    }

    /// A late query reply's attributes (D280): from the next command on, on
    /// a D unit alone, the contents and the size as they were.
    #[test]
    fn attributes_that_come_late_hold_from_the_next_command_on() {
        use crate::ds3270::reply_attributes;
        let attributes =
            reply_attributes(&hex("88 00168186 0008 00F4F1F1F2F2F3F3F4F4F5F5F6F6F7F7"));
        for unit in [ControlUnit::D, ControlUnit::B] {
            let state = Arc::new(Mutex::new(RemoteState::new(unit, Model::M2)));
            let mut d = Display::new(unit, Remote(Arc::clone(&state)));
            state.lock().unwrap().connect_with(None, (43, 80), None);
            assert_eq!(d.status(), Some(unit::DEVICE_END));
            // Erase/Write Alternate: an attribute with a color, and "A".
            let data = hex("C3 2902C0F042F2 C1");
            let erase_write = ccw(0x0D, 0x1000, 0, data.len() as u16);
            ended(run(&mut d, &[erase_write], &[(0x1000, &data)]).0);
            let no_op = |d: &mut Display<Remote>| {
                let (s, _) = run(d, &[ccw(0x03, 0x1000, Ccw::SLI, 1)], &[]);
                assert!(matches!(s, Started::Immediate { unit: 0x0C, .. }), "{s:?}");
            };
            let before = state.lock().unwrap().screen.clone();
            state.lock().unwrap().take_outbound();
            state
                .lock()
                .unwrap()
                .attributes_came(attributes.clone().unwrap());
            // Not before a command begins; then nothing goes to the client,
            // no device end comes, and the contents and the size stay.
            assert_eq!(state.lock().unwrap().screen, before);
            no_op(&mut d);
            assert_eq!(d.status(), None);
            let mut s = state.lock().unwrap();
            assert!(s.take_outbound().is_empty());
            assert_eq!(s.screen.attributes().is_some(), unit == ControlUnit::D);
            assert_eq!(s.screen.size(), (43, 80));
            assert_eq!(*s.screen.reply_mode(), crate::ds3270::ReplyMode::Field);
            for at in 0..4 {
                assert_eq!(s.screen.cell(at), before.cell(at));
                assert_eq!(s.screen.extended(at), before.extended(at));
            }
            // A new client has its own, or none.
            s.attributes_came(attributes.clone().unwrap());
            s.connect_with(None, (24, 80), None);
            drop(s);
            no_op(&mut d);
            assert_eq!(state.lock().unwrap().screen.attributes(), None);
        }
    }

    /// Attribute orders with types and values that a 3274 does not know
    /// (D255), as two programs of MVS/CE's ISPF send them: the write ends
    /// without a check, and the client gets its bytes as they are, on a B
    /// and a D unit, with and without an extended attribute buffer, by a
    /// write command and by Outbound 3270DS. No read gives them.
    #[test]
    fn unknown_attributes_reach_the_client_as_they_are() {
        use crate::ds3270::reply_attributes;
        let attributes = reply_attributes(&hex(
            "88 00168186 0008 00F4F1F1F2F2F3F3F4F4F5F5F6F6F7F7 000D8187 0400F0F1F1F2F2F4F4",
        ));
        assert!(attributes.is_some());
        let field = "28".repeat(19);
        let data = hex(&format!(
            "C3 114040 1DE8 284140 E4E3 11C150 2903 C0C1 42C1 4401 {field} 11C1E5 1D60 C5
             11C150 2C02 41F3 FE00"
        ));
        for (unit, with) in [
            (ControlUnit::B, false),
            (ControlUnit::D, false),
            (ControlUnit::D, true),
        ] {
            let state = Arc::new(Mutex::new(RemoteState::new(unit, Model::M2)));
            let mut d = Display::new(unit, Remote(Arc::clone(&state)));
            state
                .lock()
                .unwrap()
                .connect_with(None, (24, 80), attributes.clone().filter(|_| with));
            assert_eq!(state.lock().unwrap().screen.attributes().is_some(), with);
            assert_eq!(d.status(), Some(unit::DEVICE_END));
            let _ = state.lock().unwrap().take_outbound();
            let structured = [
                &(data.len() as u16 + 5).to_be_bytes()[..],
                &[0x40, 0x00, 0xF5],
                &data[..],
            ]
            .concat();
            for (command, stream) in [(0x05, &data), (0x11, &structured)] {
                if command == 0x11 && unit == ControlUnit::B {
                    continue;
                }
                let (s, _) = run(
                    &mut d,
                    &[ccw(command, 0x1000, 0, stream.len() as u16)],
                    &[(0x1000, stream)],
                );
                ended(s);
                assert_eq!(
                    state.lock().unwrap().take_outbound(),
                    [[&[0xF5][..], &data[..]].concat()],
                    "{unit:?} {with} {command:02X}"
                );
                // The field's order, then the SBA's second address byte, a
                // character for the display as for the client.
                let mode = hex("0008 09 00 02 414243");
                let field = if with {
                    let (s, _) = run(&mut d, &[ccw(0x11, 0x1000, 0, 8)], &[(0x1000, &mode)]);
                    ended(s);
                    let _ = state.lock().unwrap().take_outbound();
                    hex("2901C0C1 E5 2901C060 C5 00")
                } else {
                    hex("1DC1 E5 1D60 C5 00")
                };
                let buffer = read(&mut d, 0x02, 2000);
                assert!(
                    buffer.windows(field.len()).any(|w| w == field),
                    "{unit:?} {with} {command:02X}"
                );
                assert!(!buffer.contains(&0x28));
            }
        }
    }

    /// Set Reply Mode on a D unit (D253): it reaches the client, after the
    /// connect screen has gone, and takes effect in Read Buffer, in Read
    /// Modified, which gives what the client's record brings, and after
    /// the Selects; an attribute type a 3274 does not have is an operation
    /// check. A display without an extended attribute buffer passes
    /// nothing on and stays in field mode.
    #[test]
    fn set_reply_mode_reaches_the_client_and_the_reads() {
        use crate::ds3270::reply_attributes;
        let attributes = reply_attributes(&hex(
            "88 00168186 0008 00F4F1F1F2F2F3F3F4F4F5F5F6F6F7F7 000D8187 0400F0F1F1F2F2F4F4",
        ));
        let wsf = |d: &mut Display<Remote>, sf: &[u8]| {
            let (s, _) = run(d, &[ccw(0x11, 0x1000, 0, sf.len() as u16)], &[(0x1000, sf)]);
            matches!(s, Started::Completed(c)
                if c.deferred.is_some_and(|(_, u)| u & unit::UNIT_CHECK == 0))
        };
        let write = |d: &mut Display<Remote>, command: u8, data: &[u8]| {
            let (s, _) = run(
                d,
                &[ccw(command, 0x1000, 0, data.len() as u16)],
                &[(0x1000, data)],
            );
            ended(s);
        };
        // A modified field in green, `A` in red, `B` reversed as well.
        let text = hex("02 114040 2902C0C142F4 2842F2C1 2841F2C2");
        let character = hex("0008 09 00 02 414243");
        // On a B unit the client's attributes are not the display's.
        let mut b = RemoteState::new(ControlUnit::B, Model::M2);
        b.connect_with(None, (24, 80), attributes.clone());
        assert_eq!(b.screen, Screen::new(Model::M2));
        for with in [true, false] {
            let state = Arc::new(Mutex::new(RemoteState::new(ControlUnit::D, Model::M2)));
            let mut d = Display::new(ControlUnit::D, Remote(Arc::clone(&state)));
            let cover = vec![0xF5, 0xC3, 0xC1];
            state.lock().unwrap().connect_with(
                Some(cover.clone()),
                (24, 80),
                attributes.clone().filter(|_| with),
            );
            let out = || state.lock().unwrap().take_outbound();
            assert_eq!(out(), [cover]);
            assert_eq!(d.status(), Some(unit::DEVICE_END));
            // Under the connect screen: held back.
            assert!(wsf(&mut d, &character));
            assert!(out().is_empty());
            write(&mut d, 0x01, &text);
            let mode = [&[0xF3], &character[..]].concat();
            let record = [&[0xF1], &text[..]].concat();
            if with {
                assert_eq!(out(), [POWER_ON.to_vec(), mode.clone(), record]);
            } else {
                assert_eq!(out(), [POWER_ON.to_vec(), record]);
                assert_eq!(read(&mut d, 0x02, 8), hex("60 4040 1DC1 C1C2 00"));
                assert!(wsf(&mut d, &character));
                assert!(wsf(&mut d, &hex("0006 09 00 02 45")));
                assert!(out().is_empty());
                continue;
            }
            let buffer = hex("60 4040 2902C0C142F4 2842F2C1 2841F2C2 284100 284200 00");
            assert_eq!(read(&mut d, 0x02, buffer.len()), buffer);
            // The client's record with its SA orders, `X` typed over `A`.
            state
                .lock()
                .unwrap()
                .inbound(&hex("7D 40C2 1140C1 E7 2842F2 2841F2 C2"));
            assert_eq!(d.status(), Some(unit::ATTENTION));
            let modified = hex("7D 40C2 1140C1 E7 2841F2 2842F2 C2");
            assert_eq!(
                read(&mut d, 0x06, modified.len() + 1)[..modified.len()],
                modified
            );
            // Select RMP and its position.
            let position = hex("00 114040");
            let (s, mem) = run(
                &mut d,
                &[
                    ccw(0x2B, 0x2000, Ccw::CC | Ccw::SLI, 1),
                    ccw(0x01, 0x1000, Ccw::CC | Ccw::SLI, 4),
                    ccw(0x06, 0x2000, Ccw::SLI, 100),
                ],
                &[(0x1000, &position)],
            );
            ended(s);
            let mut got = vec![0u8; modified.len()];
            mem.read(0x2000, &mut got).unwrap();
            assert_eq!(got, modified);
            out();
            // Extended field mode, and field mode by the WCC's reset bit.
            assert!(wsf(&mut d, &hex("0005 09 00 01")));
            assert_eq!(out(), [hex("F3 0005 09 00 01")]);
            assert_eq!(read(&mut d, 0x02, 11), hex("7D 40C2 2902C0C142F4 E7C2"));
            write(&mut d, 0x05, &[&[0xC2], &text[1..]].concat());
            assert_eq!(read(&mut d, 0x02, 8), hex("60 4040 1DC1 C1C2 00"));
            out();
            // Erase/Reset sets field mode too.
            assert!(wsf(&mut d, &hex("0005 09 00 01")));
            assert!(wsf(&mut d, &hex("0004 03 00")));
            write(&mut d, 0x01, &text);
            assert_eq!(read(&mut d, 0x02, 8), hex("60 4040 1DC1 C1C2 00"));
            out();
            // A type the 3274 does not have: operation check, not passed.
            assert!(!wsf(&mut d, &hex("0006 09 00 02 45")));
            assert!(out().is_empty());
            assert_eq!(read(&mut d, 0x04, 1), [OPERATION_CHECK]);
        }
    }

    /// A Set Reply Mode longer than its length can say, by data chaining
    /// and a length of 0, goes to the client with each type once.
    #[test]
    fn a_long_set_reply_mode_is_short_for_the_client() {
        use crate::ds3270::reply_attributes;
        let state = Arc::new(Mutex::new(RemoteState::new(ControlUnit::D, Model::M2)));
        let mut d = Display::new(ControlUnit::D, Remote(Arc::clone(&state)));
        state.lock().unwrap().connect_with(
            None,
            (24, 80),
            reply_attributes(&hex("88 00168186 0008 00F4F1F1F2F2F3F3F4F4F5F5F6F6F7F7")),
        );
        let out = || state.lock().unwrap().take_outbound();
        out();
        let types = [0x43, 0x42, 0x41, 0x43].repeat(8750);
        for rest in [30_526, 30_531, 35_000] {
            let (s, _) = run(
                &mut d,
                &[
                    ccw(0x11, 0x0F00, Ccw::CD, 5),
                    ccw(0, 0x1000, Ccw::CD, 35_000),
                    ccw(0, 0x1000, 0, rest),
                ],
                &[(0x0F00, &hex("0000 09 00 02")), (0x1000, &types)],
            );
            assert!(matches!(s, Started::Completed(c)
                if c.deferred.is_some_and(|(_, u)| u & unit::UNIT_CHECK == 0)));
            assert_eq!(out(), [hex("F3 0008 09 00 02 414243")]);
        }
    }

    /// The I/O-system reset sets field mode, and tells the client if it was
    /// another and the display is not under the connect screen.
    #[test]
    fn a_reset_sets_field_mode() {
        use crate::ds3270::reply_attributes;
        let attributes =
            reply_attributes(&hex("88 00168186 0008 00F4F1F1F2F2F3F3F4F4F5F5F6F6F7F7"));
        let state = Arc::new(Mutex::new(RemoteState::new(ControlUnit::D, Model::M2)));
        let mut d = Display::new(ControlUnit::D, Remote(Arc::clone(&state)));
        let out = || state.lock().unwrap().take_outbound();
        let character = hex("0006 09 00 02 42");
        for covered in [false, true] {
            let cover = covered.then(|| vec![0xF5, 0xC3, 0xC1]);
            state
                .lock()
                .unwrap()
                .connect_with(cover, (24, 80), attributes.clone());
            out();
            run(&mut d, &[ccw(0x11, 0x1000, 0, 6)], &[(0x1000, &character)]);
            assert_eq!(out().len(), usize::from(!covered));
            d.reset();
            if !covered {
                assert_eq!(out(), [hex("F3 0005 09 00 00")]);
            }
            // Again: field mode already.
            d.reset();
            assert!(out().is_empty());
            let text = hex("C2 114040 2842F2 C1");
            run(&mut d, &[ccw(0x05, 0x1000, 0, 8)], &[(0x1000, &text)]);
            assert_eq!(out().len(), 1 + usize::from(covered));
            assert_eq!(read(&mut d, 0x02, 5), hex("60 4040 C100"));
        }
        // A client gone: nothing for the next one.
        run(&mut d, &[ccw(0x11, 0x1000, 0, 6)], &[(0x1000, &character)]);
        state.lock().unwrap().disconnect();
        d.reset();
        assert!(out().is_empty());
    }

    /// The I/O-system reset returns the display to its default size ([CU]
    /// p. 1-20), and the client with it: the buffer is empty, the reply mode
    /// field mode, the keyboard as it was. In the default size already, the
    /// display keeps its contents and the client gets nothing.
    #[test]
    fn a_reset_returns_to_the_default_size() {
        use crate::ds3270::reply_attributes;
        let attributes =
            reply_attributes(&hex("88 00168186 0008 00F4F1F1F2F2F3F3F4F4F5F5F6F6F7F7"));
        for unit in [ControlUnit::D, ControlUnit::B] {
            let state = Arc::new(Mutex::new(RemoteState::new(unit, Model::M2)));
            let mut d = Display::new(unit, Remote(Arc::clone(&state)));
            state
                .lock()
                .unwrap()
                .connect_with(None, (43, 80), attributes.clone());
            let out = || state.lock().unwrap().take_outbound();
            let size = || state.lock().unwrap().screen.size();
            let text = hex("C3 C1C2");
            let mem = &[(0x1000, &text[..])];

            // The default size: as before the reset.
            run(&mut d, &[ccw(0x05, 0x1000, 0, 3)], mem);
            out();
            d.reset();
            assert!(out().is_empty());
            assert_eq!(read(&mut d, 0x02, 5), hex("60 4040 C1C2"));

            // The alternate size, in character mode on the D unit, the
            // keyboard locked by the operator's ENTER.
            run(&mut d, &[ccw(0x0D, 0x1000, 0, 3)], mem);
            assert_eq!(size(), (43, 80));
            if unit == ControlUnit::D {
                let character = hex("0006 09 00 02 42");
                run(&mut d, &[ccw(0x11, 0x1000, 0, 6)], &[(0x1000, &character)]);
            }
            state.lock().unwrap().inbound(&hex("7D 40C2"));
            out();
            d.reset();
            assert_eq!(out(), [hex("F5 40")]);
            assert_eq!(size(), (24, 80));
            assert!(state.lock().unwrap().screen.keyboard_locked);
            assert_eq!(read(&mut d, 0x02, 5)[1..], hex("4040 0000"));
            // Again: nothing more.
            d.reset();
            assert!(out().is_empty());

            // A Write without erase finds the empty screen of 24 by 80.
            run(&mut d, &[ccw(0x01, 0x1000, 0, 3)], mem);
            assert_eq!(out(), [hex("F1 C3 C1C2")]);
            assert_eq!(size(), (24, 80));
            assert_eq!(read(&mut d, 0x02, 5), hex("60 4040 C1C2"));

            // A client gone: nothing for the next one.
            run(&mut d, &[ccw(0x0D, 0x1000, 0, 3)], mem);
            state.lock().unwrap().disconnect();
            d.reset();
            assert!(out().is_empty());
        }
    }

    /// One Write Structured Field full of Erase All Unprotected, and one
    /// Write full of Erase Unprotected to Address over the whole buffer, on
    /// the largest display: the time grows with the positions, not with
    /// their square, on which the 500 of each took more than a minute.
    #[test]
    fn many_erasures_take_a_bounded_time() {
        let state = Arc::new(Mutex::new(RemoteState::new(ControlUnit::D, Model::M2)));
        let mut d = Display::new(ControlUnit::D, Remote(Arc::clone(&state)));
        state.lock().unwrap().connect_with(None, (128, 128), None);
        let fields = hex("0005 40 00 6F").repeat(500);
        // From address 0 up to 0, which is everything.
        let orders = [hex("40"), hex("12 0000").repeat(500)].concat();
        run(&mut d, &[ccw(0x0D, 0x1000, 0, 1)], &[(0x1000, &[0x40])]);
        let begin = std::time::Instant::now();
        for (command, data) in [(0x11, fields), (0x01, orders)] {
            let count = data.len() as u16;
            let (s, _) = run(
                &mut d,
                &[ccw(command, 0x1000, 0, count)],
                &[(0x1000, &data)],
            );
            assert!(matches!(s, Started::Completed(c)
                if c.deferred.is_none_or(|(_, u)| u & unit::UNIT_CHECK == 0)));
        }
        let time = begin.elapsed();
        assert!(time.as_secs() < 30, "{time:?}");
    }

    /// A display takes its client's size at each connect (D167 Q1, Q4):
    /// its query replies, Erase/Write Alternate to the last position and
    /// operation check beyond; a reconnect of another size clears it.
    #[test]
    fn a_display_takes_its_client_size() {
        use crate::ds3270::encode_address;
        for unit in [ControlUnit::D, ControlUnit::B] {
            let state = Arc::new(Mutex::new(RemoteState::new(unit, Model::M2)));
            let mut d = Display::new(unit, Remote(Arc::clone(&state)));
            state.lock().unwrap().connect_with(None, (40, 100), None);
            assert_eq!(state.lock().unwrap().model(), Model::M2);
            assert_eq!(d.status(), Some(unit::DEVICE_END));
            if unit == ControlUnit::D {
                let query = [0x00, 0x05, 0x01, 0xFF, 0x02];
                run(&mut d, &[ccw(0x11, 0x1000, 0, 5)], &[(0x1000, &query)]);
                assert_eq!(d.status(), Some(unit::ATTENTION));
                let (_, mem) = run(&mut d, &[ccw(0x06, 0x2000, Ccw::SLI, 100)], &[]);
                let mut got = vec![0u8; 41];
                mem.read(0x2000, &mut got).unwrap();
                assert_eq!(got, Display::<Shared>::query_replies((40, 100), None));
            }
            let ewa = |at: u16| [&[0xC3, 0x11][..], &encode_address(at), &[0xC1]].concat();
            let (s, _) = run(&mut d, &[ccw(0x0D, 0x1000, 0, 4)], &[(0x1000, &ewa(3999))]);
            assert!(
                matches!(s, Started::Completed(c) if c.unit == unit::CHANNEL_END
                    && c.deferred.is_some_and(|(_, u)| u == unit::DEVICE_END)),
                "{s:?}"
            );
            assert_eq!(state.lock().unwrap().screen.size(), (40, 100));
            run(&mut d, &[ccw(0x0D, 0x1000, 0, 4)], &[(0x1000, &ewa(4000))]);
            let (_, mem) = run(&mut d, &[ccw(0x04, 0x2000, 0, 1)], &[]);
            assert_eq!(mem.read_u8(0x2000).unwrap(), OPERATION_CHECK, "{unit:?}");
            // A client of model 2 next: 24x80, the buffer cleared.
            state.lock().unwrap().disconnect();
            state.lock().unwrap().connect_with(None, (24, 80), None);
            let state_now = state.lock().unwrap();
            assert_eq!(state_now.screen.alternate_size(), (24, 80));
            assert_eq!(state_now.screen.size(), (24, 80));
            assert!(state_now.screen.text().trim().is_empty());
            drop(state_now);
            run(&mut d, &[ccw(0x0D, 0x1000, 0, 4)], &[(0x1000, &ewa(1920))]);
            let (_, mem) = run(&mut d, &[ccw(0x04, 0x2000, 0, 1)], &[]);
            assert_eq!(mem.read_u8(0x2000).unwrap(), OPERATION_CHECK, "{unit:?}");
            state.lock().unwrap().disconnect();
        }
    }
}

#[cfg(test)]
mod wcc_tests {
    use super::*;
    use crate::ds3270::Model;
    use ferrite_ccw::{Ccw, Start as Started, start};
    use ferrite_mem::MainStorage;

    /// Erase/Write with the WCC X'88' and one character: the CSW's unit
    /// status, and the sense byte after it.
    fn wcc_88(unit: ControlUnit) -> (u8, u8) {
        let mut d = Display::new(unit, Shared::new(Screen::new(Model::M2)));
        let mem = MainStorage::new(64 * 1024);
        let ccws = [
            [0x05, 0, 0x20, 0x00, Ccw::SLI, 0, 0, 2],
            [0x04, 0, 0x30, 0x00, 0, 0, 0, 1],
        ];
        mem.write(0x100, &ccws[0]).unwrap();
        mem.write(0x108, &ccws[1]).unwrap();
        mem.write(0x2000, &[0x88, 0xC1]).unwrap();
        let status = match start(&mem, 0x100, &mut d) {
            Started::Completed(c) => c.unit | c.deferred.map_or(0, |(_, s)| s),
            other => panic!("{other:?}"),
        };
        start(&mem, 0x108, &mut d);
        (status, mem.read_u8(0x3000).unwrap())
    }

    /// A B unit checks the WCC X'88' with operation check, as ending
    /// status; a D unit does not ([CU] pp. 1-74, 1-77, 3-8).
    #[test]
    fn the_wcc_88() {
        const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;
        assert_eq!(
            wcc_88(ControlUnit::B),
            (END | unit::UNIT_CHECK, OPERATION_CHECK)
        );
        assert_eq!(wcc_88(ControlUnit::D), (END, 0));
    }
}
