//! The IBM 3505 card reader (GA21-9124-5, "Programming Considerations",
//! pp. 64-95), unformatted, without the read-column-eliminate and
//! optical-mark-read features.
//!
//! The read station keeps the card read last in a buffer. READ, FEED,
//! SELECT STACKER transfers the buffer, presenting channel end, then feeds
//! the next card into the buffer and presents device end when the buffer
//! is full. Data mode 1 transfers 80 bytes of EBCDIC per card. Data mode 2
//! (card image, 160 bytes) is not modelled: those commands are rejected.
//!
//! With the hopper empty, a read command gets unit exception at initial
//! selection when the End of File key has been pressed, otherwise unit
//! check with intervention required (p. 90). When cards are loaded into
//! a reader without a card in its buffer, it becomes ready and presents
//! device end alone (p. 89).

use std::collections::VecDeque;

use ferrite_ccw::{DataTransfer, Device, unit};

use crate::MILLISECOND;

/// Sense byte 0, bit 0 (p. 92): command reject.
pub const COMMAND_REJECT: u8 = 0x80;
/// Sense byte 0, bit 1 (p. 92): intervention required.
pub const INTERVENTION_REQUIRED: u8 = 0x40;

/// A card of 80 columns in EBCDIC.
pub type Card = [u8; 80];

/// The card reader.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardReader {
    /// The cards in the hopper.
    pub hopper: VecDeque<Card>,
    /// The card in the read buffer.
    buffer: Option<Card>,
    /// The cards in the stackers, with the stacker number (1 or 2).
    pub stacked: Vec<(Card, u8)>,
    /// The End of File key has been pressed.
    pub end_of_file: bool,
    /// Sense bytes 0 and 1.
    sense: [u8; 2],
    /// The device end to present after channel end.
    later: Option<(u64, u8)>,
    /// The time of a feed cycle (1200 cards per minute).
    pub feed_time: u64,
    /// Became ready since the status was last asked for.
    became_ready: bool,
}

impl Default for CardReader {
    fn default() -> Self {
        Self {
            hopper: VecDeque::new(),
            buffer: None,
            stacked: Vec::new(),
            end_of_file: false,
            sense: [0; 2],
            later: None,
            feed_time: 50 * MILLISECOND,
            became_ready: false,
        }
    }
}

impl CardReader {
    /// A reader with `cards` in the hopper; the first card is fed into the
    /// buffer, as by the Start key.
    pub fn with_cards(cards: impl IntoIterator<Item = Card>) -> Self {
        let mut r = Self::default();
        r.load(cards);
        r.became_ready = false;
        r
    }

    /// The operator places cards in the hopper; if the buffer is empty,
    /// the first is fed into it.
    pub fn load(&mut self, cards: impl IntoIterator<Item = Card>) {
        self.hopper.extend(cards);
        if self.buffer.is_none() {
            self.buffer = self.hopper.pop_front();
            self.became_ready |= self.buffer.is_some();
        }
        if self.buffer.is_some() {
            self.sense[0] &= !INTERVENTION_REQUIRED;
        }
    }

    /// Whether cards are left to read, in the read buffer or the hopper:
    /// the reader is ready (D242 Q5).
    pub fn has_cards(&self) -> bool {
        self.buffer.is_some() || !self.hopper.is_empty()
    }

    /// A feed cycle: the card in the buffer goes to the stacker, the next
    /// card from the hopper into the buffer.
    fn feed(&mut self, stacker: u8) {
        if let Some(card) = self.buffer.take() {
            self.stacked.push((card, stacker));
        }
        self.buffer = self.hopper.pop_front();
    }

    /// Unit check at initial selection with a sense bit.
    fn reject(&mut self, sense: u8) -> u8 {
        self.sense = [sense, 0];
        unit::UNIT_CHECK
    }

    /// The status at initial selection of a read with an empty buffer.
    fn empty(&mut self) -> u8 {
        if self.end_of_file {
            unit::UNIT_EXCEPTION
        } else {
            self.reject(INTERVENTION_REQUIRED)
        }
    }
}

/// The stacker selected by modifier bits 0-1: 00 stacker 1, 01 and 10
/// stacker 2 (p. 67).
fn stacker(command: u8) -> u8 {
    if command >> 6 == 0 { 1 } else { 2 }
}

impl Device for CardReader {
    fn execute(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
        const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;
        // Sense and no-op keep the sense bytes.
        if !matches!(command, 0x03 | 0x04) {
            self.sense = [self.sense[0] & INTERVENTION_REQUIRED, 0];
        }
        match command {
            // Sense: four bytes; bytes 2-3 (error codes) are zero.
            0x04 => {
                data.store(&[self.sense[0], self.sense[1], 0, 0]);
                END
            }
            // No-op: immediate; unit check while intervention is required.
            0x03 if self.buffer.is_none() && !self.end_of_file => {
                self.reject(INTERVENTION_REQUIRED)
            }
            0x03 => END,
            // Read only (bits 0-1 = 11), and read, feed, select stacker,
            // data mode 1, unformatted: SSD0 F010 with D = F = 0 (pp. 68,
            // 70).
            0x02 | 0x42 | 0x82 | 0xC2 => {
                let Some(card) = self.buffer else {
                    return self.empty();
                };
                data.store(&card);
                if command == 0xC2 {
                    return END;
                }
                self.feed(stacker(command));
                self.later = Some((self.feed_time, unit::DEVICE_END));
                unit::CHANNEL_END
            }
            // Feed, select stacker: SS10 0011 (p. 67); channel end at
            // initial selection, device end when the buffer is full.
            0x23 | 0x63 | 0xA3 => {
                if self.buffer.is_none() && self.hopper.is_empty() {
                    return self.reject(INTERVENTION_REQUIRED);
                }
                self.feed(stacker(command));
                self.later = Some((self.feed_time, unit::DEVICE_END));
                unit::CHANNEL_END
            }
            // Data mode 2, formatted commands, diagnostic read, write RCE
            // format and all others.
            _ => self.reject(COMMAND_REJECT),
        }
    }

    fn deferred(&mut self) -> Option<(u64, u8)> {
        self.later.take()
    }

    /// Device end alone when the reader becomes ready.
    fn status(&mut self) -> Option<u8> {
        std::mem::take(&mut self.became_ready).then_some(unit::DEVICE_END)
    }

    fn reset(&mut self) {
        self.later = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrite_ccw::{Ccw, Completion, Start, channel, start};
    use ferrite_mem::MainStorage;

    fn card(text: &str) -> Card {
        let mut c = [0x40; 80];
        let e = ferrite_media::ebcdic::encode(text);
        c[..e.len()].copy_from_slice(&e);
        c
    }

    /// Runs one CCW at X'100' on the reader.
    fn run(reader: &mut CardReader, command: u8, flags: u8, count: u16) -> (Start, MainStorage) {
        let mem = MainStorage::new(64 * 1024);
        let ccw =
            u64::from(command) << 56 | 0x2000u64 << 32 | u64::from(flags) << 24 | u64::from(count);
        mem.write(0x100, &ccw.to_be_bytes()).unwrap();
        (start(&mem, 0x100, reader), mem)
    }

    fn completed(s: Start) -> Completion {
        match s {
            Start::Completed(c) => c,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn reads_a_deck() {
        let mut r = CardReader::with_cards([card("ONE"), card("TWO")]);
        let (s, mem) = run(&mut r, 0x02, 0, 80);
        let c = completed(s);
        // Channel end at the end of transfer, device end after the feed.
        assert_eq!((c.unit, c.channel, c.count), (unit::CHANNEL_END, 0, 0));
        assert_eq!(c.deferred, Some((r.feed_time, unit::DEVICE_END)));
        assert_eq!(
            ferrite_media::ebcdic::decode(&{
                let mut b = [0u8; 3];
                mem.read(0x2000, &mut b).unwrap();
                b
            }),
            "ONE"
        );
        // Read with stacker 2, then the hopper is empty.
        completed(run(&mut r, 0x42, 0, 80).0);
        assert_eq!(
            r.stacked.iter().map(|(_, s)| *s).collect::<Vec<_>>(),
            [1, 2]
        );
        let (s, _) = run(&mut r, 0x02, 0, 80);
        assert_eq!(
            s,
            Start::Rejected {
                unit: unit::UNIT_CHECK,
                channel: 0
            }
        );
        // Sense: intervention required.
        let (s, mem) = run(&mut r, 0x04, 0, 4);
        completed(s);
        assert_eq!(mem.read_u32(0x2000).unwrap(), 0x4000_0000);
        // Cards loaded: ready again, with device end alone.
        assert_eq!(r.status(), None);
        r.load([card("THREE")]);
        assert_eq!(r.status(), Some(unit::DEVICE_END));
        assert_eq!(r.status(), None);
        r.load([card("FOUR")]);
        assert_eq!(r.status(), None);
        completed(run(&mut r, 0x02, 0, 80).0);
        completed(run(&mut r, 0x02, 0, 80).0);
        // With End of File: unit exception at initial selection.
        r.end_of_file = true;
        let (s, _) = run(&mut r, 0x02, 0, 80);
        assert_eq!(
            s,
            Start::Rejected {
                unit: unit::UNIT_EXCEPTION,
                channel: 0
            }
        );
    }

    #[test]
    fn lengths_and_commands() {
        let mut r = CardReader::with_cards([card("A"), card("B"), card("C")]);
        // A short count: incorrect length unless SLI.
        let c = completed(run(&mut r, 0xC2, 0, 40).0);
        assert_eq!(
            (c.unit, c.channel),
            (
                unit::CHANNEL_END | unit::DEVICE_END,
                channel::INCORRECT_LENGTH
            )
        );
        let c = completed(run(&mut r, 0xC2, Ccw::SLI, 100).0);
        assert_eq!((c.channel, c.count), (0, 20));
        // Feed: immediate channel end, device end later.
        assert_eq!(
            run(&mut r, 0x23, 0, 1).0,
            Start::Immediate {
                unit: unit::CHANNEL_END,
                channel: 0,
                deferred: Some((r.feed_time, unit::DEVICE_END))
            }
        );
        // Data mode 2 and formatted commands are rejected.
        for command in [0x22, 0x0A, 0xE3, 0x11] {
            assert_eq!(
                run(&mut r, command, 0, 80).0,
                Start::Rejected {
                    unit: unit::UNIT_CHECK,
                    channel: 0
                }
            );
        }
    }
}
