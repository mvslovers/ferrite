//! Card punches, the punch function only: the IBM 2540 punch on the 2821
//! control unit (GA24-3312-9, cited as [2821]; A21-9033-1) and the IBM
//! 3525 card punch (GA21-9124-5, "Programming Considerations", cited as
//! [3525]).
//!
//! WRITE, FEED, SELECT STACKER transfers up to 80 bytes into the punch
//! buffer, presenting channel end; the card is punched and fed to the
//! stacker the command selects, and device end follows. A short count
//! punches the columns not transferred blank. With the punch not ready
//! (hopper empty, stacker full, ...) every command but Sense gets unit
//! check alone at initial selection with intervention required; when it
//! becomes ready again, the punch presents device end alone ([2821]
//! pp. 13-14, 24; [3525] p. 89).
//!
//! 2540 ([2821] pp. 13-27): the sense is one byte. The punch-feed-read
//! write (X'09' and its variants) acts as the plain write, as without the
//! punch-feed-read feature; data mode 2 (column binary) runs as data mode
//! 1, as without the column-binary feature. Read, no feed (X'C2', X'E2')
//! reads back the card punched last. Control commands but No-op are
//! rejected: there is no feed without data, a blank card is punched by a
//! write with a short count. Device end follows channel end by 175 ms,
//! the minimum at 300 cards a minute (pp. 29-30).
//!
//! 3525 ([3525] pp. 64-95): the sense is four bytes. Stacker bits 10
//! select stacker 2, 11 are rejected. Data mode 2 is not modelled and
//! rejected, as on the 3505 reader model; so are the commands of the read
//! and print features and Feed, Select Stacker, which needs them. Device
//! end ends the feed cycle of the model P3, 300 cards a minute.
//!
//! Model choices: Sense ID is not defined for either and gets command
//! reject, as undefined commands do ([2821] p. 22; [3525] p. 93). The
//! diagnostic commands of the 2540 (diagnostic write, check read) are not
//! modelled and get command reject. The sequence rule of the 2540 (p. 14)
//! never applies without the punch-feed-read feature. Punch checks are not
//! modelled. The sense bits other than intervention required are reset by
//! every command but Sense and No-op ([2821] p. 22; the same for the 3525,
//! where the manual leaves it open).

use ferrite_ccw::{DataTransfer, Device, unit};

use crate::MILLISECOND;
use crate::reader::Card;

/// Sense byte 0, bit 0: command reject.
pub const COMMAND_REJECT: u8 = 0x80;
/// Sense byte 0, bit 1: intervention required.
pub const INTERVENTION_REQUIRED: u8 = 0x40;

/// The kind of punch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Model {
    /// The punch side of a 2540 on a 2821; its stackers P1, P2 and RP3
    /// are numbered 1, 2 and 3.
    Ibm2540,
    /// A 3525 model P3 (stackers 1 and 2).
    Ibm3525,
}

/// A card punch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardPunch {
    model: Model,
    /// The cards punched and not yet taken, with their stackers.
    pub punched: Vec<(Card, u8)>,
    /// The punch buffer: the card punched last.
    buffer: Card,
    /// The punch is ready: cards in the hopper, room in the stackers.
    ready: bool,
    /// The punch became ready: to be presented as device end
    /// ([`Device::status`]).
    became_ready: bool,
    sense: [u8; 4],
    later: Option<(u64, u8)>,
}

impl CardPunch {
    /// A punch of `model`, ready.
    pub fn new(model: Model) -> Self {
        Self {
            model,
            punched: Vec::new(),
            buffer: [0x40; 80],
            ready: true,
            became_ready: false,
            sense: [0; 4],
            later: None,
        }
    }

    /// The model.
    pub fn model(&self) -> Model {
        self.model
    }

    /// The operator makes the punch ready or not ready (empties the
    /// stacker, loads blank cards, or the punch runs out of them).
    pub fn set_ready(&mut self, ready: bool) {
        self.became_ready |= ready && !self.ready;
        self.ready = ready;
        if ready {
            self.sense[0] &= !INTERVENTION_REQUIRED;
        }
    }

    /// The cards punched since last taken, with their stackers.
    pub fn take_cards(&mut self) -> Vec<(Card, u8)> {
        std::mem::take(&mut self.punched)
    }

    /// Unit check at initial selection with a sense bit.
    fn reject(&mut self, sense: u8) -> u8 {
        self.sense = [sense, 0, 0, 0];
        unit::UNIT_CHECK
    }

    /// The stacker of a write: bits 0-1, or none if they are invalid.
    fn stacker(&self, command: u8) -> Option<u8> {
        match (self.model, command >> 6) {
            (_, 0) => Some(1),
            (_, 1) => Some(2),
            (Model::Ibm2540, 2) => Some(3),
            (Model::Ibm3525, 2) => Some(2),
            _ => None,
        }
    }

    /// Whether a command is a write, feed, select stacker of the model.
    fn is_write(&self, command: u8) -> bool {
        match self.model {
            // SSC0 0001 and the punch-feed-read form SSC0 1001.
            Model::Ibm2540 => command & 0x17 == 0x01,
            // SS00 0001: data mode 2 (bit 2) is not modelled.
            Model::Ibm3525 => command & 0x3F == 0x01,
        }
    }

    /// The time from channel end to device end of a write.
    fn cycle(&self) -> u64 {
        match self.model {
            Model::Ibm2540 => 175 * MILLISECOND,
            Model::Ibm3525 => 200 * MILLISECOND,
        }
    }
}

impl Device for CardPunch {
    fn execute(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
        const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;
        if !matches!(command, 0x03 | 0x04) {
            self.sense = [self.sense[0] & INTERVENTION_REQUIRED, 0, 0, 0];
        }
        if command == 0x04 {
            let n = match self.model {
                Model::Ibm2540 => 1,
                Model::Ibm3525 => 4,
            };
            data.store(&self.sense[..n]);
            return END;
        }
        if !self.ready {
            return self.reject(INTERVENTION_REQUIRED);
        }
        match command {
            0x03 => END,
            // Read, no feed: the punch buffer (2540 only).
            0xC2 | 0xE2 if self.model == Model::Ibm2540 => {
                data.store(&self.buffer);
                END
            }
            c if self.is_write(c) => {
                let Some(stacker) = self.stacker(c) else {
                    return self.reject(COMMAND_REJECT);
                };
                let mut card = [0x40u8; 80];
                data.fetch(&mut card);
                self.buffer = card;
                self.punched.push((card, stacker));
                self.later = Some((self.cycle(), unit::DEVICE_END));
                unit::CHANNEL_END
            }
            _ => self.reject(COMMAND_REJECT),
        }
    }

    fn deferred(&mut self) -> Option<(u64, u8)> {
        self.later.take()
    }

    /// Device end alone when the punch becomes ready; with unit check and
    /// intervention required if it is not ready again by then
    /// ([2821] p. 24).
    fn status(&mut self) -> Option<u8> {
        if !std::mem::take(&mut self.became_ready) {
            return None;
        }
        if self.ready {
            return Some(unit::DEVICE_END);
        }
        self.sense = [INTERVENTION_REQUIRED, 0, 0, 0];
        Some(unit::DEVICE_END | unit::UNIT_CHECK)
    }

    fn reset(&mut self) {
        self.later = None;
        self.became_ready = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrite_ccw::{Ccw, Completion, Start, channel, start};
    use ferrite_mem::MainStorage;

    /// Runs one CCW at X'100' with data at X'2000'.
    fn run(
        p: &mut CardPunch,
        command: u8,
        flags: u8,
        count: u16,
        data: &[u8],
    ) -> (Start, MainStorage) {
        let mem = MainStorage::new(64 * 1024);
        let ccw =
            u64::from(command) << 56 | 0x2000u64 << 32 | u64::from(flags) << 24 | u64::from(count);
        mem.write(0x100, &ccw.to_be_bytes()).unwrap();
        mem.write(0x2000, data).unwrap();
        (start(&mem, 0x100, p), mem)
    }

    fn completed(s: Start) -> Completion {
        match s {
            Start::Completed(c) => c,
            other => panic!("{other:?}"),
        }
    }

    fn rejected(s: Start) -> u8 {
        match s {
            Start::Rejected { unit, .. } => unit,
            other => panic!("{other:?}"),
        }
    }

    fn sense(p: &mut CardPunch) -> u8 {
        let (s, mem) = run(p, 0x04, Ccw::SLI, 4, &[]);
        completed(s);
        mem.read_u8(0x2000).unwrap()
    }

    #[test]
    fn punches_cards_2540() {
        let mut p = CardPunch::new(Model::Ibm2540);
        let text = ferrite_media::ebcdic::encode("//JOB");
        let mut card = [0x40u8; 80];
        card[..5].copy_from_slice(&text);
        // A full card to P1: channel end, device end after punching.
        let c = completed(run(&mut p, 0x01, 0, 80, &card).0);
        assert_eq!((c.unit, c.channel, c.count), (unit::CHANNEL_END, 0, 0));
        assert_eq!(c.deferred, Some((175 * MILLISECOND, unit::DEVICE_END)));
        // A short count: the rest blank, incorrect length unless SLI.
        let c = completed(run(&mut p, 0x41, 0, 5, &text).0);
        assert_eq!(c.channel, channel::INCORRECT_LENGTH);
        let c = completed(run(&mut p, 0x81, Ccw::SLI, 5, &text).0);
        assert_eq!(c.channel, 0);
        // The punch-feed-read and data-mode-2 forms act as the write.
        completed(run(&mut p, 0x29, Ccw::SLI, 5, &text).0);
        let cards = p.take_cards();
        assert_eq!(
            cards.iter().map(|(_, s)| *s).collect::<Vec<_>>(),
            [1, 2, 3, 1]
        );
        assert!(cards.iter().all(|(c, _)| *c == card));
        // Read, no feed: the card punched last.
        let (s, mem) = run(&mut p, 0xC2, 0, 80, &[]);
        completed(s);
        let mut back = [0u8; 80];
        mem.read(0x2000, &mut back).unwrap();
        assert_eq!(back, card);
        // Feed without data, Sense ID, stacker bits 11: command reject.
        for command in [0x23, 0xE4, 0xC1, 0x02, 0x25] {
            assert_eq!(
                rejected(run(&mut p, command, 0, 80, &[]).0),
                unit::UNIT_CHECK
            );
            assert_eq!(sense(&mut p), COMMAND_REJECT);
        }
        // No-op resets nothing; a write resets command reject.
        assert_eq!(rejected(run(&mut p, 0x23, 0, 1, &[]).0), unit::UNIT_CHECK);
        assert_eq!(
            run(&mut p, 0x03, 0, 1, &[]).0,
            Start::Immediate {
                unit: unit::CHANNEL_END | unit::DEVICE_END,
                channel: 0,
                deferred: None
            }
        );
        assert_eq!(sense(&mut p), COMMAND_REJECT);
        completed(run(&mut p, 0x01, Ccw::SLI, 1, &[0xF1]).0);
        assert_eq!(sense(&mut p), 0);
    }

    #[test]
    fn not_ready_and_ready_again() {
        for model in [Model::Ibm2540, Model::Ibm3525] {
            let mut p = CardPunch::new(model);
            assert_eq!(p.status(), None);
            p.set_ready(false);
            assert_eq!(p.status(), None);
            assert_eq!(rejected(run(&mut p, 0x01, 0, 80, &[]).0), unit::UNIT_CHECK);
            assert_eq!(rejected(run(&mut p, 0x03, 0, 1, &[]).0), unit::UNIT_CHECK);
            assert_eq!(sense(&mut p), INTERVENTION_REQUIRED);
            // Intervention required stays until the punch is ready.
            assert_eq!(rejected(run(&mut p, 0x23, 0, 1, &[]).0), unit::UNIT_CHECK);
            assert_eq!(sense(&mut p), INTERVENTION_REQUIRED);
            p.set_ready(true);
            assert_eq!(p.status(), Some(unit::DEVICE_END));
            assert_eq!(p.status(), None);
            assert_eq!(sense(&mut p), 0);
            // Not ready and ready again before the channel asks, and not
            // ready once more: device end with unit check.
            p.set_ready(false);
            p.set_ready(true);
            p.set_ready(false);
            assert_eq!(p.status(), Some(unit::DEVICE_END | unit::UNIT_CHECK));
            assert_eq!(p.status(), None);
            assert_eq!(sense(&mut p), INTERVENTION_REQUIRED);
            // A reset takes it away.
            p.set_ready(true);
            p.reset();
            assert_eq!(p.status(), None);
        }
    }

    #[test]
    fn the_3525() {
        let mut p = CardPunch::new(Model::Ibm3525);
        // Four sense bytes.
        let (s, _) = run(&mut p, 0x04, 0, 4, &[]);
        assert_eq!(completed(s).channel, 0);
        let c = completed(run(&mut p, 0x81, Ccw::SLI, 3, b"ABC").0);
        assert_eq!(c.deferred, Some((200 * MILLISECOND, unit::DEVICE_END)));
        assert_eq!(p.take_cards()[0].1, 2);
        // Stacker bits 11, data mode 2, punch-feed-read, read and feed:
        // command reject.
        for command in [0xC1, 0x21, 0x09, 0xC2, 0x23] {
            assert_eq!(
                rejected(run(&mut p, command, 0, 80, &[]).0),
                unit::UNIT_CHECK
            );
            assert_eq!(sense(&mut p), COMMAND_REJECT);
        }
    }
}
