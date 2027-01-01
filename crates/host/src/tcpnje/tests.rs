use super::station::*;
use super::wire::*;
use super::*;
use crate::free_port::free_port;
use crate::server::WAITING;
use ferrite_ccw::{DataTransfer, Device, unit};
use ferrite_devices::ibm2703::bsc::ebcdic::*;
use ferrite_devices::ibm2703::{FLOOR, Ibm2703, Pace, Signal, TerminalControl, Turned, Wrote};

const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;

fn n(s: &str) -> [u8; 8] {
    node(s).unwrap()
}

/// A transparent block of NJE: DLE STX, BCB, FCS, RCB, SRCB, then `rest`.
fn nje(bcb: u8, rcb: u8, srcb: u8, rest: &[u8]) -> Vec<u8> {
    let mut r = vec![DLE, STX, bcb, 0x8F, 0xCF, rcb, srcb];
    r.extend_from_slice(rest);
    r
}

fn i_record() -> Vec<u8> {
    nje(0x80, 0xF0, 0xC9, b"\x29I")
}

fn j_record() -> Vec<u8> {
    nje(0x80, 0xF0, 0xD1, b"\x29J")
}

fn line(r: &[u8]) -> Action {
    Action::Line(on_the_line(r))
}

/// What the guest had read at a Write: all before this place, and the last
/// Read not without a character.
fn read_to(received: u64) -> Turned {
    let empty = false;
    Turned { received, empty }
}

// The wire.

#[test]
fn a_control_record_and_its_answer() {
    let open = Control {
        kind: Kind::Open,
        rhost: n("MVSB"),
        rip: [127, 0, 0, 1],
        ohost: n("MVSA"),
        oip: [10, 0, 0, 2],
        reason: 0,
    };
    let b = open.encode();
    // As recorded: "OPEN    MVSB    " then the address.
    assert_eq!(
        b[..20],
        [
            0xD6, 0xD7, 0xC5, 0xD5, 0x40, 0x40, 0x40, 0x40, 0xD4, 0xE5, 0xE2, 0xC2, 0x40, 0x40,
            0x40, 0x40, 127, 0, 0, 1
        ]
    );
    assert_eq!(Control::decode(&b), Some(open));
    let ack = open.answer(Kind::Ack, 0);
    assert_eq!(
        (ack.rhost, ack.rip, ack.ohost, ack.oip),
        (n("MVSA"), [10, 0, 0, 2], n("MVSB"), [127, 0, 0, 1])
    );
    assert_eq!(
        &ack.encode()[..8],
        &[0xC1, 0xC3, 0xD2, 0x40, 0x40, 0x40, 0x40, 0x40]
    );
    let nak = open.answer(Kind::Nak, NAMES).encode();
    assert_eq!((&nak[..3], nak[32]), (&[0xD5, 0xC1, 0xD2][..], 1));
    let mut bad = b;
    bad[0] = 0xC2;
    assert_eq!(Control::decode(&bad), None);
}

#[test]
fn blocks_of_records() {
    // As recorded: an 18-byte block with the record SOH ENQ.
    assert_eq!(
        block(&[SOH_ENQ.to_vec()]),
        [0, 0, 0, 0x12, 0, 0, 0, 0, 0, 0, 0, 2, SOH, ENQ, 0, 0, 0, 0]
    );
    let b = block(&[vec![1, 2, 3], vec![4]]);
    let h: [u8; HEADER] = b[..HEADER].try_into().unwrap();
    assert_eq!(length(&h), b.len());
    assert_eq!(records(&b[HEADER..]), Some(vec![vec![1, 2, 3], vec![4]]));
    // Several records: a block for each, one after the other (D180).
    let both = wire::blocks(&[vec![1, 2, 3], vec![4]]);
    assert_eq!(both, [block(&[vec![1, 2, 3]]), block(&[vec![4]])].concat());
    let h: [u8; HEADER] = both[..HEADER].try_into().unwrap();
    assert_eq!(length(&h), 8 + 4 + 3 + 4);
    assert_eq!(wire::blocks(&[]), Vec::<u8>::new());
    // No end marker: what is there is taken; one that runs past is not.
    assert_eq!(records(&[0, 0, 0, 1, 9]), Some(vec![vec![9]]));
    assert_eq!(records(&[0, 0, 0, 5, 9]), None);
}

#[test]
fn node_names() {
    assert_eq!(n("mvsa"), [0xD4, 0xE5, 0xE2, 0xC1, 0x40, 0x40, 0x40, 0x40]);
    assert_eq!(
        node("A1@#$Z9").map(|b| name(&b)),
        Some("A1@#$Z9".to_string())
    );
    assert_eq!(node(""), None);
    assert_eq!(node("TOOLONGXX"), None);
    assert_eq!(node("A-B"), None);
    assert_eq!(
        name(&[0xC1, 0x00, 0x40, 0x40, 0x40, 0x40, 0x40, 0x40]),
        "A?"
    );
}

// The guest's turns.

#[test]
fn the_guests_line_in_turns() {
    let mut p = Parser::default();
    assert_eq!(p.feed(&[SOH, ENQ]), [Turn::SohEnq]);
    assert_eq!(p.feed(&[SYN, SYN, DLE]), []);
    assert_eq!(p.feed(&[ACK0]), [Turn::Ack0]);
    // Transparent text in pieces: DLE doubled, DLE SYN dropped.
    assert_eq!(p.feed(&[SYN, SYN, DLE, STX, 0x80, DLE]), []);
    assert_eq!(p.feed(&[DLE, 0x11, DLE, SYN, 0x22]), []);
    assert_eq!(
        p.feed(&[DLE, ETB]),
        [Turn::Block(vec![DLE, STX, 0x80, DLE, 0x11, 0x22])]
    );
    // DLE ENQ gives the block up.
    assert_eq!(p.feed(&[DLE, STX, 1, DLE, ENQ]), [Turn::Enq]);
    // Text from STX or SOH, ending at ETX.
    assert_eq!(
        p.feed(&[STX, 0xC1, SYN, 0xC2, ETX]),
        [Turn::Block(vec![STX, 0xC1, 0xC2])]
    );
    assert_eq!(
        p.feed(&[ENQ, NAK, EOT, DLE, EOT, 0x99]),
        [Turn::Enq, Turn::Nak, Turn::Eot, Turn::Eot]
    );
    assert_eq!(
        p.feed(&[DLE, ACK1, DLE, 0x99, NAK]),
        [Turn::Ack0, Turn::Nak]
    );
    p.feed(&[DLE, STX, 1]);
    p.clear();
    assert_eq!(p.feed(&[ENQ]), [Turn::Enq]);
}

#[test]
fn records_on_the_guests_line() {
    assert_eq!(
        on_the_line(&[DLE, STX, 1, DLE, 2]),
        [DLE, STX, 1, DLE, DLE, 2, DLE, ETB]
    );
    assert_eq!(
        on_the_line(&EMPTY),
        [DLE, STX, 0x90, 0x8F, 0xCF, 0, DLE, ETB]
    );
    assert_eq!(on_the_line(&SOH_ENQ), SOH_ENQ);
    assert_eq!(on_the_line(&DLE_ACK0), DLE_ACK0);
    assert_eq!(on_the_line(&[STX, 0xC1]), [STX, 0xC1, ETB]);
    // SYN NAK is DLE NAK for the guest; the other control sequences are
    // as they are.
    assert_eq!(on_the_line(&SYN_NAK), NO);
    assert_eq!(on_the_line(&SOH_ENQ), SOH_ENQ);
    assert_eq!(on_the_line(&DLE_ACK0), DLE_ACK0);
    assert!(is_j(&j_record()) && !is_j(&i_record()));
    assert!(is_signoff(&SIGNOFF) && !is_signoff(&EMPTY));
}

// The far station.

/// A station signed on as the side that connected: SOH ENQ, ACK 0, I, J,
/// the guest's ACK 0 after J.
fn signed_on() -> Station {
    let mut s = Station::new();
    assert_eq!(s.turn(Turn::SohEnq, 0), [Action::Connect]);
    assert_eq!(s.opened(true, 10), [Action::Send(vec![SOH_ENQ.to_vec()])]);
    assert_eq!(s.record(DLE_ACK0.to_vec()), [line(&DLE_ACK0)]);
    assert_eq!(
        s.turn(Turn::Block(i_record()), 20),
        [Action::Send(vec![i_record()])]
    );
    assert_eq!(s.record(j_record()), [line(&j_record())]);
    // Signed on once the guest has read J: its ACK 0 does not cross;
    // nothing comes, the empty transmission after IDLE.
    assert_eq!(s.turn(Turn::Ack0, 30), []);
    assert_eq!(s.due(30 + IDLE - 1), []);
    assert_eq!(s.due(30 + IDLE), [line(&EMPTY)]);
    s
}

#[test]
fn a_link_this_side_opens() {
    signed_on();
}

#[test]
fn before_the_signon_nothing_comes_nak() {
    let mut s = Station::new();
    s.turn(Turn::SohEnq, 0);
    s.opened(true, 100);
    // The station's answer is due IDLE after the connection.
    assert_eq!(s.deadline(), Some(100 + IDLE));
    assert_eq!(s.due(100 + IDLE), [Action::Line(NO.to_vec())]);
    assert_eq!(
        s.turn(Turn::Block(i_record()), 5_000),
        [Action::Send(vec![i_record()])]
    );
    assert_eq!(s.due(5_000 + IDLE), [Action::Line(NO.to_vec())]);
    assert_eq!(s.deadline(), None);
}

#[test]
fn a_partner_not_there() {
    let mut s = Station::new();
    assert_eq!(s.turn(Turn::SohEnq, 0), [Action::Connect]);
    assert!(s.connecting());
    // Refused: NAK at once; the next SOH ENQ connects again once the
    // wait is over.
    assert_eq!(s.refused(0), [Action::Line(NO.to_vec())]);
    assert_eq!(s.turn(Turn::SohEnq, REDIAL), [Action::Connect]);
    // A connect that takes too long: NAK after IDLE, and its SOH ENQ is not
    // sent when the connection comes.
    assert_eq!(s.due(REDIAL + IDLE), [Action::Line(NO.to_vec())]);
    assert_eq!(s.opened(true, REDIAL + 4_000), []);
    // A record before the link is up is dropped.
    let mut t = Station::new();
    assert_eq!(t.record(DLE_ACK0.to_vec()), []);
}

/// After a connect that failed the next one waits, twice as long after
/// each further failure up to the longest wait; a SOH ENQ meanwhile
/// connects nothing and gets NAK after IDLE (NJE38 writes the next SOH
/// ENQ as soon as it has read the NAK: 28 connects a second were seen
/// against a partner that refused).
#[test]
fn a_partner_not_there_is_not_dialled_at_once_again() {
    let mut s = Station::new();
    assert_eq!(s.turn(Turn::SohEnq, 1_000), [Action::Connect]);
    assert_eq!(s.refused(1_020), [Action::Line(NO.to_vec())]);
    // Within the wait: no connect, NAK after IDLE, again and again.
    for at in [1_021, 3_600, 1_020 + REDIAL - 1] {
        assert_eq!(s.turn(Turn::SohEnq, at), [], "at {at}");
        assert!(!s.connecting());
        assert_eq!(s.due(at + IDLE - 1), []);
        assert_eq!(s.due(at + IDLE), [Action::Line(NO.to_vec())]);
    }
    // The wait over: a connect; it fails, and the wait is twice as long.
    let mut at = 1_020 + REDIAL;
    let mut wait = REDIAL;
    let mut waits = Vec::new();
    for _ in 0..7 {
        assert_eq!(s.turn(Turn::SohEnq, at), [Action::Connect], "at {at}");
        assert_eq!(s.refused(at), [Action::Line(NO.to_vec())]);
        wait = (wait * 2).min(REDIAL_MAX);
        waits.push(wait);
        assert_eq!(s.turn(Turn::SohEnq, at + wait - 1), []);
        s.due(at + wait - 1 + IDLE);
        at += wait;
    }
    assert_eq!(
        waits,
        [10_000, 20_000, 40_000, 60_000, 60_000, 60_000, 60_000]
    );
    // A link that came up clears the wait: after its loss the next SOH
    // ENQ connects at once, and a failure waits the first wait again.
    assert_eq!(s.turn(Turn::SohEnq, at), [Action::Connect]);
    s.opened(true, at + 5);
    s.lost();
    assert_eq!(s.turn(Turn::SohEnq, at + 11), [Action::Connect]);
    assert_eq!(s.refused(at + 12), [Action::Line(NO.to_vec())]);
    assert_eq!(s.turn(Turn::SohEnq, at + 12 + REDIAL - 1), []);
    s.due(at + 12 + REDIAL - 1 + IDLE);
    assert_eq!(s.turn(Turn::SohEnq, at + 12 + REDIAL), [Action::Connect]);
    // So does a link the partner opened, and a new line.
    s.refused(at + 12 + REDIAL);
    s.opened(false, at + 20_000);
    s.lost();
    assert_eq!(s.turn(Turn::SohEnq, at + 20_002), [Action::Connect]);
    s.refused(at + 20_003);
    assert_eq!(s.reset(), []);
    assert_eq!(s.turn(Turn::SohEnq, at + 20_004), [Action::Connect]);
}

/// A partner that opens the link as RSCS does ([REC] 3): after the ACK
/// it sends SYN NAK and waits for this side's SOH ENQ. The guest's first
/// SOH ENQ gets the SYN NAK, as DLE NAK, and does not cross; its next
/// one crosses, and RSCS's DLE ACK 0 answers it.
#[test]
fn a_partner_that_opens_with_syn_nak() {
    // The SYN NAK is there before the guest's SOH ENQ.
    let mut s = Station::new();
    assert_eq!(s.opened(false, 0), []);
    assert_eq!(s.record(SYN_NAK.to_vec()), []);
    assert_eq!(s.turn(Turn::SohEnq, 5), [line(&NO)]);
    assert_eq!(
        s.turn(Turn::SohEnq, 6),
        [Action::Send(vec![SOH_ENQ.to_vec()])]
    );
    assert_eq!(s.record(DLE_ACK0.to_vec()), [line(&DLE_ACK0)]);
    // From here as on a link this side opened: I, J.
    assert_eq!(
        s.turn(Turn::Block(i_record()), 7),
        [Action::Send(vec![i_record()])]
    );
    assert_eq!(s.record(j_record()), [line(&j_record())]);
    assert_eq!(s.turn(Turn::Ack0, 8), []);
    assert_eq!(s.due(8 + IDLE), [line(&EMPTY)]);
    // No answer to the SOH ENQ: NAK after IDLE, and the next one crosses
    // too; with an answer there, it crosses and gets the answer.
    let mut s = Station::new();
    s.opened(false, 0);
    s.record(SYN_NAK.to_vec());
    s.turn(Turn::SohEnq, 5);
    for at in [6, 4_000] {
        assert_eq!(
            s.turn(Turn::SohEnq, at),
            [Action::Send(vec![SOH_ENQ.to_vec()])]
        );
        assert_eq!(s.due(at + IDLE), [line(&NO)]);
    }
    // An answer that came after the NAK waits: the next SOH ENQ does
    // not cross, the guest reads that answer.
    s.record(DLE_ACK0.to_vec());
    assert_eq!(s.turn(Turn::SohEnq, 9_000), [line(&DLE_ACK0)]);
    // The guest's SOH ENQ waits when the partner opens and sends SYN NAK.
    let mut s = Station::new();
    assert_eq!(s.turn(Turn::SohEnq, 0), [Action::Connect]);
    s.refused(1);
    assert_eq!(s.turn(Turn::SohEnq, 2), []);
    assert_eq!(s.opened(false, 3), []);
    assert_eq!(s.record(SYN_NAK.to_vec()), [line(&NO)]);
    assert_eq!(
        s.turn(Turn::SohEnq, 4),
        [Action::Send(vec![SOH_ENQ.to_vec()])]
    );
    // A partner that opens and says nothing gets no SOH ENQ.
    let mut s = Station::new();
    s.opened(false, 0);
    for at in [1, 3_000, 6_000] {
        assert_eq!(s.turn(Turn::SohEnq, at), []);
        assert_eq!(s.due(at + IDLE), [line(&NO)]);
    }
    // A new connection begins anew: its first SOH ENQ does not cross.
    let mut s = Station::new();
    s.opened(false, 0);
    s.record(SYN_NAK.to_vec());
    s.turn(Turn::SohEnq, 1);
    s.lost();
    s.opened(false, 10);
    assert_eq!(s.turn(Turn::SohEnq, 11), []);
}

/// The guest's SOH ENQ does not cross while a record of the partner
/// waits to be read: the guest reads that record. So a DLE ACK 0 that
/// comes after the station's NAK is followed by the guest's signon
/// record on the wire, not by a second SOH ENQ, at which RSCS
/// deactivates its link.
#[test]
fn no_soh_enq_while_a_record_of_the_partner_waits() {
    // A link this side opened: its SOH ENQ went with the connection.
    let mut s = Station::new();
    assert_eq!(s.turn(Turn::SohEnq, 0), [Action::Connect]);
    assert_eq!(s.opened(true, 10), [Action::Send(vec![SOH_ENQ.to_vec()])]);
    // No answer in time: NAK. The answer comes then, and waits.
    assert_eq!(s.due(10 + IDLE), [line(&NO)]);
    assert_eq!(s.record(DLE_ACK0.to_vec()), []);
    assert_eq!(s.turn(Turn::SohEnq, 3_000), [line(&DLE_ACK0)]);
    assert_eq!(
        s.turn(Turn::Block(i_record()), 3_001),
        [Action::Send(vec![i_record()])]
    );
    // Nothing waits: the SOH ENQ crosses.
    let mut s = Station::new();
    s.turn(Turn::SohEnq, 0);
    s.opened(true, 10);
    s.due(10 + IDLE);
    assert_eq!(
        s.turn(Turn::SohEnq, 3_000),
        [Action::Send(vec![SOH_ENQ.to_vec()])]
    );
    // Two records wait: neither SOH ENQ crosses, each reads one.
    let mut s = Station::new();
    s.opened(false, 0);
    s.record(SYN_NAK.to_vec());
    s.record(SYN_NAK.to_vec());
    assert_eq!(s.turn(Turn::SohEnq, 1), [line(&NO)]);
    assert_eq!(s.turn(Turn::SohEnq, 2), [line(&NO)]);
    assert_eq!(
        s.turn(Turn::SohEnq, 3),
        [Action::Send(vec![SOH_ENQ.to_vec()])]
    );
    // A SOH ENQ on a link past its signon begins again, whatever waits.
    let mut s = signed_on();
    s.record(DLE_ACK0.to_vec());
    assert_eq!(
        s.turn(Turn::SohEnq, 50_000),
        [Action::Close, Action::Connect]
    );
}

/// A program drives the line while a turn of it waits for its answer and
/// for [`DRIVEN`] after its last turn.
#[test]
fn a_program_drives_the_line() {
    let mut s = Station::new();
    assert!(!s.driven(0));
    assert!(!s.driven(1_000_000));
    // A turn that waits; answered after IDLE; then for DRIVEN from the
    // turn.
    s.turn(Turn::SohEnq, 1_000);
    s.refused(1_001);
    assert!(s.driven(1_001));
    assert!(s.driven(1_000 + DRIVEN - 1));
    assert!(!s.driven(1_000 + DRIVEN));
    // Any turn counts, also one without an answer.
    s.turn(Turn::Eot, 20_000);
    assert!(s.driven(20_000 + DRIVEN - 1));
    assert!(!s.driven(20_000 + DRIVEN));
    // A turn that waits drives the line whatever the time.
    let mut s = Station::new();
    s.opened(false, 0);
    s.turn(Turn::SohEnq, 5);
    assert!(s.driven(5 + 10 * DRIVEN));
    s.due(5 + IDLE);
    assert!(!s.driven(5 + DRIVEN));
    // A line that is new is driven by no one.
    s.turn(Turn::SohEnq, 30_000);
    s.reset();
    assert!(!s.driven(30_001));
    // A program that signs off stops: from its signoff the line is not
    // driven, whatever it writes after, until its next SOH ENQ.
    let mut s = signed_on();
    s.turn(Turn::Ack0, 40_000);
    assert!(s.driven(40_001));
    s.due(40_000 + IDLE);
    s.turn(Turn::Block(nje(0x81, 0xF0, 0xC2, &[0])), 43_000);
    assert!(!s.driven(43_000));
    s.turn(Turn::Ack0, 43_100);
    assert!(!s.driven(43_100));
    s.lost();
    s.turn(Turn::SohEnq, 50_000);
    assert!(s.driven(50_000));
    // So before the signon is complete.
    let mut s = Station::new();
    s.opened(false, 0);
    s.turn(Turn::SohEnq, 1);
    s.turn(Turn::Block(nje(0x80, 0xF0, 0xC2, &[0])), 2);
    s.due(2 + IDLE);
    assert!(!s.driven(3 + IDLE));
}

#[test]
fn a_link_the_partner_opens() {
    let mut s = Station::new();
    assert_eq!(s.opened(false, 0), []);
    assert!(s.connected());
    // The partner's SOH ENQ waits for the guest's, which is dropped.
    assert_eq!(s.record(SOH_ENQ.to_vec()), []);
    assert_eq!(s.turn(Turn::SohEnq, 5), [line(&SOH_ENQ)]);
    // The guest's ACK 0 crosses; the partner's I answers.
    assert_eq!(
        s.turn(Turn::Ack0, 6),
        [Action::Send(vec![DLE_ACK0.to_vec()])]
    );
    assert_eq!(s.record(i_record()), [line(&i_record())]);
    // The guest's J crosses, the partner's ACK 0 answers; without it the
    // empty transmission would (signed on).
    assert_eq!(
        s.turn(Turn::Block(j_record()), 7),
        [Action::Send(vec![j_record()])]
    );
    assert_eq!(s.deadline(), Some(7 + IDLE));
    assert_eq!(s.record(DLE_ACK0.to_vec()), [line(&DLE_ACK0)]);
    // Signed on: the guest's blocks cross at once, each in a block of its
    // own (D180, D184 Q1), where Hercules keeps them for its ACK 0 ([REC]
    // 1, H165); its ACK 0 does not cross.
    let a = nje(0x81, 0x9A, 0x80, b"A");
    let b = nje(0x82, 0x9A, 0x80, b"B");
    assert_eq!(
        s.turn(Turn::Block(a.clone()), 8),
        [Action::Send(vec![a]), line(&EMPTY)]
    );
    assert_eq!(
        s.turn(Turn::Block(b.clone()), 9),
        [Action::Send(vec![b]), line(&EMPTY)]
    );
    assert_eq!(s.turn(Turn::Ack0, 10), []);
    // A J that comes while no turn waits signs on when the guest reads it:
    // the ACK 0 before still crosses.
    let mut t = Station::new();
    t.opened(false, 0);
    t.record(j_record());
    assert_eq!(
        t.turn(Turn::Ack0, 1),
        [Action::Send(vec![DLE_ACK0.to_vec()]), line(&j_record())]
    );
    assert_eq!(t.turn(Turn::Ack0, 2), []);
    assert_eq!(t.due(2 + IDLE), [line(&EMPTY)]);
}

#[test]
fn signed_on_blocks_cross_at_once() {
    // The link's last turn, DLE ACK 0, got the empty transmission: the
    // line is idle.
    let mut s = signed_on();
    let a = nje(0x81, 0x9A, 0x80, b"A");
    let b = nje(0x82, 0x9A, 0x80, b"B");
    // The first block after it crosses at once (D184 Q1); its answer
    // waits REPLY_WAIT for the partner, then is the empty transmission
    // (D184 Q2, N86).
    assert_eq!(
        s.turn(Turn::Block(a.clone()), 3_000),
        [Action::Send(vec![a])]
    );
    assert_eq!(s.deadline(), Some(3_000 + REPLY_WAIT));
    assert_eq!(s.due(3_000 + REPLY_WAIT - 1), []);
    assert_eq!(s.due(3_000 + REPLY_WAIT), [line(&EMPTY)]);
    // The next one is of a stream: answered at once.
    assert_eq!(
        s.turn(Turn::Block(b.clone()), 3_300),
        [Action::Send(vec![b]), line(&EMPTY)]
    );
    // DLE ACK 0 does not cross; nothing came: empty after IDLE.
    assert_eq!(s.turn(Turn::Ack0, 3_302), []);
    assert_eq!(s.due(3_302 + IDLE), [line(&EMPTY)]);
    // ENQ and NAK do not cross.
    assert_eq!(s.turn(Turn::Enq, 6_000), []);
    assert_eq!(s.due(6_000 + IDLE), [line(&EMPTY)]);
    assert_eq!(s.turn(Turn::Nak, 9_000), []);
    // After ENQ the line was not idle: a block is answered at once.
    let c = nje(0x83, 0x9A, 0x80, b"C");
    assert_eq!(
        s.turn(Turn::Block(c.clone()), 9_001),
        [Action::Send(vec![c]), line(&EMPTY)]
    );
    // A signoff goes at once and is answered at once, after an idle turn
    // too.
    assert_eq!(s.turn(Turn::Ack0, 9_002), []);
    assert_eq!(s.due(9_002 + IDLE), [line(&EMPTY)]);
    let off = nje(0x84, 0xF0, 0xC2, &[0]);
    assert_eq!(
        s.turn(Turn::Block(off.clone()), 12_000),
        [Action::Send(vec![off]), line(&EMPTY)]
    );
    // EOT waits for nothing.
    assert_eq!(s.turn(Turn::Eot, 9_003), []);
    assert_eq!(s.deadline(), None);
}

#[test]
fn records_answer_the_guests_turns_one_each() {
    let mut s = signed_on();
    let a = nje(0x81, 0x9A, 0x80, b"A");
    let b = nje(0x82, 0x9A, 0x80, b"B");
    // Two records while no turn waits: one per turn, at once.
    assert_eq!(s.record(a.clone()), []);
    assert_eq!(s.record(b.clone()), []);
    assert_eq!(s.turn(Turn::Ack0, 5_000), [line(&a)]);
    // A record before the empty transmission, also after a block.
    assert_eq!(
        s.turn(Turn::Block(nje(0x81, 0, 0, &[])), 5_001),
        [Action::Send(vec![nje(0x81, 0, 0, &[])]), line(&b)]
    );
    // A record that comes while a turn waits answers it at once.
    assert_eq!(s.turn(Turn::Ack0, 5_002), []);
    assert_eq!(s.record(a.clone()), [line(&a)]);
    assert_eq!(s.due(10_000), []);
}

/// A command after a quiet time, as RSCS sends one: the line idles with
/// null blocks, each answered at once with the empty transmission; the
/// command crosses at once, and the partner's reply, which comes some
/// tens of milliseconds later, answers the command's own turn (D184 Q2),
/// not the turn after RSCS's next 2 seconds of rest.
#[test]
fn a_reply_answers_the_command_after_an_idle_turn() {
    let mut s = signed_on();
    assert_eq!(s.turn(Turn::Block(null(0x81)), 3_000), [line(&EMPTY)]);
    let cmd = nje(0x82, 0x9A, 0x80, b"Q SYS");
    // The null block was not sent: the command resets the count.
    let mut sent = cmd.clone();
    resync(&mut sent);
    assert_eq!(
        s.turn(Turn::Block(cmd.clone()), 5_000),
        [Action::Send(vec![sent])]
    );
    let reply = nje(0x81, 0x9A, 0x80, b"REPLY");
    assert_eq!(s.due(5_057), []);
    assert_eq!(s.record(reply.clone()), [line(&reply)]);
    assert_eq!(s.deadline(), None);
    // The partner's next record waits for the guest's next turn, which
    // is not idle: a block of it is answered at once.
    let next = nje(0x82, 0x9A, 0x80, b"MORE");
    assert_eq!(s.record(next.clone()), []);
    let a = nje(0x83, 0x9A, 0x80, b"A");
    assert_eq!(
        s.turn(Turn::Block(a.clone()), 5_100),
        [Action::Send(vec![a]), line(&next)]
    );
    // Idle with DLE ACK 0 as NJE38 idles: the same.
    assert_eq!(s.turn(Turn::Ack0, 5_200), []);
    assert_eq!(s.due(5_200 + IDLE), [line(&EMPTY)]);
    let b = nje(0x84, 0x9A, 0x80, b"B");
    assert_eq!(
        s.turn(Turn::Block(b.clone()), 8_000),
        [Action::Send(vec![b])]
    );
    assert_eq!(s.record(reply.clone()), [line(&reply)]);
}

/// A file crosses as a stream of blocks: only the first waits for the
/// partner, at most REPLY_WAIT (D184 Q2); the blocks after it are
/// answered at once, so a file is not slowed down.
#[test]
fn a_stream_of_blocks_is_answered_at_once_after_its_first() {
    let mut s = signed_on();
    let first = nje(0x81, 0x9A, 0x80, b"1");
    assert_eq!(
        s.turn(Turn::Block(first.clone()), 3_000),
        [Action::Send(vec![first])]
    );
    assert_eq!(s.due(3_000 + REPLY_WAIT), [line(&EMPTY)]);
    for (n, t) in (2u8..10).zip(3_300..) {
        let block = nje(0x80 | n, 0x9A, 0x80, &[n]);
        assert_eq!(
            s.turn(Turn::Block(block.clone()), t),
            [Action::Send(vec![block]), line(&EMPTY)]
        );
    }
    // A null block between blocks idles the line again.
    assert_eq!(s.turn(Turn::Block(null(0x8A)), 4_000), [line(&EMPTY)]);
    let after = nje(0x8B, 0x9A, 0x80, b"B");
    let mut sent = after.clone();
    resync(&mut sent);
    assert_eq!(
        s.turn(Turn::Block(after), 4_001),
        [Action::Send(vec![sent])]
    );
    assert_eq!(s.deadline(), Some(4_001 + REPLY_WAIT));
    // A turn of the guest before the wait is over replaces the waiting
    // one, as any turn does: its answer is that turn's.
    assert_eq!(s.turn(Turn::Ack0, 4_100), []);
    assert_eq!(s.deadline(), Some(4_100 + IDLE));
}

#[test]
fn a_lost_connection() {
    // A turn waits: NAK at once; the next turn gets the made-up signoff.
    let mut s = signed_on();
    s.turn(Turn::Ack0, 5_000);
    assert_eq!(s.lost(), [Action::Line(NO.to_vec())]);
    assert!(!s.connected());
    assert_eq!(s.turn(Turn::Ack0, 5_001), [line(&SIGNOFF)]);
    // Each turn after it gets the signoff again, at once, as Hercules
    // gives it (D181); the line counts as driven without turns.
    assert_eq!(s.turn(Turn::Ack0, 5_002), [line(&SIGNOFF)]);
    assert_eq!(s.turn(Turn::Enq, 5_003), [line(&SIGNOFF)]);
    assert!(s.driven(600_000));
    // SOH ENQ connects.
    assert_eq!(s.turn(Turn::SohEnq, 9_000), [Action::Connect]);
    // No turn waits at the loss: the next two get NAK and the signoff.
    let mut s = signed_on();
    assert_eq!(s.lost(), []);
    assert_eq!(s.turn(Turn::Ack0, 5_000), [Action::Line(NO.to_vec())]);
    assert_eq!(s.turn(Turn::Enq, 5_001), [line(&SIGNOFF)]);
}

/// What the guest gave up without a Read comes again, in its order and
/// before what came since; what it read, in whole or in part, does not,
/// nor what the station made up; nor a record of a connection that is
/// lost.
#[test]
#[allow(clippy::single_range_in_vec_init)] // a list of one place
fn a_record_the_guest_gave_up_is_the_next_answer_again() {
    let mut s = signed_on();
    let r = |k: u8| nje(0x80 | k, 0x9A, 0x80, &[k]);
    for k in 1..=5 {
        assert_eq!(s.record(r(k)), []);
    }
    // 1 read, 2 and 3 given up; 4 waits all the while.
    for k in 1..=3u8 {
        assert_eq!(s.turn(Turn::Ack0, 5_000), [line(&r(k))]);
        s.placed(u64::from(k) * 100..u64::from(k) * 100 + 10);
    }
    s.became(&[200..210, 300..310], read_to(310));
    for k in 2..=4 {
        assert_eq!(s.turn(Turn::Ack0, 5_001), [line(&r(k))]);
        s.placed(u64::from(k) * 1000..u64::from(k) * 1000 + 10);
    }
    // Of 2 a part was read; 3 was given after the place told; it is still
    // on the line, and is given up later.
    s.became(&[2005..2010], read_to(2010));
    s.became(&[3000..3010], read_to(3010));
    assert_eq!(s.turn(Turn::Ack0, 5_002), [line(&r(3))]);
    s.placed(5000..5010);
    // The line did not take it: it is the next answer.
    assert_eq!(s.turn(Turn::Ack0, 5_003), [line(&r(5))]);
    s.placed(5010..5010);
    assert_eq!(s.turn(Turn::Ack0, 5_004), [line(&r(5))]);
    s.placed(5010..5020);
    // The empty transmission is the station's own.
    assert_eq!(s.turn(Turn::Ack0, 5_005), []);
    assert_eq!(s.due(5_005 + IDLE), [line(&EMPTY)]);
    s.placed(6000..6010);
    s.became(&[6000..6010], read_to(6010));
    assert_eq!(s.turn(Turn::Ack0, 9_000), []);
    // A connection lost: its records are gone with it.
    assert_eq!(s.record(r(6)), [line(&r(6))]);
    s.placed(7000..7010);
    assert_eq!(s.lost(), []);
    s.became(&[7000..7010], read_to(7010));
    assert_eq!(s.turn(Turn::Ack0, 9_001), [line(&NO)]);
    assert_eq!(s.turn(Turn::Ack0, 9_002), [line(&SIGNOFF)]);
}

/// However many records are on the line, each that becomes void is given
/// again.
#[test]
#[allow(clippy::single_range_in_vec_init)] // a list of one place
fn all_records_given_up_come_again() {
    let mut s = signed_on();
    let r = |k: u8| nje(0x80 | k, 0x9A, 0x80, &[k]);
    for k in 1..=9u8 {
        s.record(r(k));
        assert_eq!(s.turn(Turn::Ack0, 5_000), [line(&r(k))]);
        s.placed(u64::from(k) * 10..u64::from(k) * 10 + 10);
    }
    s.became(&[10..100], read_to(100));
    for k in 1..=9u8 {
        assert_eq!(s.turn(Turn::Ack0, 5_001), [line(&r(k))]);
        s.placed(u64::from(k) * 100..u64::from(k) * 100 + 10);
    }
}

/// A record that has become void goes before a later one that the line has
/// not taken yet.
#[test]
#[allow(clippy::single_range_in_vec_init)] // a list of one place
fn a_record_given_again_comes_before_a_later_one() {
    let mut s = signed_on();
    let r = |k: u8| nje(0x80 | k, 0x9A, 0x80, &[k]);
    for k in 1..=3 {
        s.record(r(k));
    }
    assert_eq!(s.turn(Turn::Ack0, 5_000), [line(&r(1))]);
    s.placed(10..20);
    assert_eq!(s.turn(Turn::Ack0, 5_001), [line(&r(2))]);
    assert_eq!(
        s.overtaken(&[10..20], on_the_line(&r(2))),
        on_the_line(&r(1))
    );
    s.placed(20..30);
    for k in 2..=3 {
        assert_eq!(s.turn(Turn::Ack0, 5_002), [line(&r(k))]);
        s.placed(u64::from(k) * 100..u64::from(k) * 100 + 10);
    }
    // An answer of the station's own is given; the record comes at the
    // next turn.
    assert_eq!(s.turn(Turn::Ack0, 5_003), []);
    assert_eq!(s.due(5_003 + IDLE), [line(&EMPTY)]);
    let empty = on_the_line(&EMPTY);
    assert_eq!(s.overtaken(&[300..310], empty.clone()), empty);
    s.placed(400..408);
    assert_eq!(s.turn(Turn::Ack0, 9_000), [line(&r(3))]);
}

/// The guest's NAK to a transmission of the partner is told once, with
/// its length; not one to an answer of the station's own, to a control
/// sequence, or to a record it has not read.
#[test]
#[allow(clippy::single_range_in_vec_init)] // a list of one place
fn a_record_the_guest_refuses_is_told_once() {
    let mut s = signed_on();
    let r = |k: u8| nje(0x80 | k, 0x9A, 0x80, &vec![k; usize::from(k)]);
    s.record(r(1));
    s.record(r(2));
    assert_eq!(s.turn(Turn::Ack0, 5_000), [line(&r(1))]);
    s.placed(10..30);
    // Read in part, its Read too short.
    s.became(&[28..30], read_to(30));
    assert_eq!(
        s.turn(Turn::Nak, 5_001),
        [Action::Refused(r(1).len()), line(&r(2))]
    );
    s.placed(30..50);
    // The next one refused too; then nothing comes, and the NAK repeats.
    s.became(&[], read_to(50));
    assert_eq!(s.turn(Turn::Nak, 5_002), [Action::Refused(r(2).len())]);
    s.became(&[], read_to(50));
    assert_eq!(s.turn(Turn::Nak, 5_003), []);
    assert_eq!(s.due(5_003 + IDLE), [line(&EMPTY)]);
    s.placed(50..58);
    s.became(&[], read_to(58));
    assert_eq!(s.turn(Turn::Nak, 9_000), []);
    // One taken: a NAK later is none to it.
    assert_eq!(s.record(r(3)), [line(&r(3))]);
    s.placed(60..80);
    s.became(&[], read_to(80));
    assert_eq!(s.turn(Turn::Ack0, 9_001), []);
    s.became(&[], read_to(80));
    assert_eq!(s.turn(Turn::Nak, 9_002), []);
    // One given up, and one given after the NAK was written.
    assert_eq!(s.record(r(4)), [line(&r(4))]);
    s.placed(80..90);
    s.became(&[80..90], read_to(90));
    assert_eq!(s.turn(Turn::Nak, 9_003), [line(&r(4))]);
    s.placed(90..99);
    s.became(&[], read_to(90));
    assert_eq!(s.turn(Turn::Nak, 9_004), []);
    // A control sequence.
    let mut s = Station::new();
    s.opened(false, 0);
    s.record(SYN_NAK.to_vec());
    assert_eq!(s.turn(Turn::SohEnq, 5), [line(&NO)]);
    s.placed(0..2);
    s.became(&[], read_to(2));
    assert_eq!(s.turn(Turn::Nak, 6), []);
}

/// A NAK that answers a Read without a character refuses no record, also not
/// one that was read before it without a Write between.
#[test]
fn a_nak_to_an_empty_read_refuses_no_record() {
    let mut s = signed_on();
    let r = nje(0x81, 0x9A, 0x80, &[1]);
    s.record(r.clone());
    assert_eq!(s.turn(Turn::Ack0, 5_000), [line(&r)]);
    s.placed(10..30);
    let (received, empty) = (30, true);
    s.became(&[], Turned { received, empty });
    assert_eq!(s.turn(Turn::Nak, 5_001), []);
}

/// A station that comes late to two Writes of the guest knows for each what
/// the guest had read before it: `writes` are the characters and the end of
/// the place read by then, `told` the records that are lost.
#[test]
fn a_late_station_tells_of_the_records_refused_alone() {
    let r = nje(0x81, 0x9A, 0x80, &[1]);
    let n = on_the_line(&r).len() as u64;
    let refused = vec![Note::RecordRefused(r.len())];
    for (writes, told) in [
        // The Read before the NAK timed out; the record came then, and was
        // read and taken.
        ([(NAK, 0), (ENQ, n)], vec![]),
        // The Read before the first timed out; the record came then, was
        // read and refused.
        ([(ENQ, 0), (NAK, n)], refused.clone()),
        // Refused, and the NAK repeated after a Read with a character.
        ([(NAK, n), (NAK, n)], refused),
    ] {
        let l = Line::new(false, Pace::Host, Arc::new(|| {}));
        let (tx, _rx) = mpsc::channel();
        let (note, notes) = mpsc::channel();
        let at = "127.0.0.1:1".parse().unwrap();
        let endpoint = Endpoint {
            bind: "127.0.0.1".parse().unwrap(),
            lport: 1,
            partner: at,
            lnode: self::n("HERE"),
            rnode: self::n("THERE"),
        };
        let note = move |n| note.send(n).unwrap();
        let mut far = Far::new(endpoint, Arc::clone(&l), tx, note, SILENT);
        far.message(Message::Call(Arc::new(l.call().unwrap())));
        // A turn that waits, and the record as its answer on the line.
        far.station.opened(false, 0);
        far.station.turn(Turn::Enq, 0);
        let actions = far.station.record(r.clone());
        far.act(actions);
        let wrote = |(at, (_, received)): (usize, &(u8, u64))| Wrote {
            at,
            turned: read_to(*received),
        };
        far.message(Message::Line(
            writes.iter().map(|w| w.0).collect(),
            writes.iter().enumerate().map(wrote).collect(),
        ));
        assert_eq!(notes.try_iter().collect::<Vec<_>>(), told, "{writes:02X?}");
    }
}

/// A new connection the partner opens does not cancel what the loss
/// still owes the guest: the DLE NAK if the guest has not read it, then
/// one signoff if it has read none since; they come before the partner's
/// records, and the signoff is not repeated on the new connection (D182;
/// Hercules 4.9.1.1, [REC] 2).
#[test]
fn a_new_connection_after_a_loss_gives_what_the_loss_owes_first() {
    // A: the guest's Read at the close got DLE NAK; the partner opens
    // anew and sends SYN NAK. The guest's turns read the signoff, then the
    // SYN NAK (as DLE NAK), then wait.
    let mut s = signed_on();
    s.turn(Turn::Ack0, 5_000);
    assert_eq!(s.lost(), [Action::Line(NO.to_vec())]);
    assert_eq!(s.opened(false, 5_100), []);
    assert_eq!(s.record(SYN_NAK.to_vec()), []);
    // DLE ACK 0 crosses on the new connection, before the signon, as on
    // Hercules; its answer is the signoff, not the partner's record.
    assert_eq!(
        s.turn(Turn::Ack0, 5_200),
        [Action::Send(vec![DLE_ACK0.to_vec()]), line(&SIGNOFF)]
    );
    assert_eq!(
        s.turn(Turn::Ack0, 5_300),
        [Action::Send(vec![DLE_ACK0.to_vec()]), line(&SYN_NAK)]
    );
    assert_eq!(
        s.turn(Turn::Ack0, 5_400),
        [Action::Send(vec![DLE_ACK0.to_vec()])]
    );
    assert_eq!(s.due(5_400 + IDLE), [line(&NO)]);
    // A null block does not cross, and is answered as any turn: here the
    // made-up signoff the loss owes.
    let mut s = signed_on();
    s.turn(Turn::Ack0, 5_000);
    s.lost();
    s.opened(false, 5_100);
    s.record(SYN_NAK.to_vec());
    assert_eq!(s.turn(Turn::Block(null(0x8F)), 5_200), [line(&SIGNOFF)]);
    // RSCS then begins again: its SOH ENQ reads the SYN NAK, the next one
    // crosses.
    assert_eq!(s.turn(Turn::SohEnq, 5_300), [line(&SYN_NAK)]);
    assert_eq!(
        s.turn(Turn::SohEnq, 5_400),
        [Action::Send(vec![SOH_ENQ.to_vec()])]
    );
    // B: the guest had read a signoff before the new connection: the
    // partner's first record answers its next turn.
    let mut s = signed_on();
    s.turn(Turn::Ack0, 5_000);
    s.lost();
    assert_eq!(s.turn(Turn::Ack0, 5_001), [line(&SIGNOFF)]);
    s.opened(false, 5_100);
    s.record(SYN_NAK.to_vec());
    assert_eq!(s.turn(Turn::Enq, 5_200), [line(&SYN_NAK)]);
    // The close and the new connection both before the guest's next
    // turn: DLE NAK, then the signoff, then the partner's record, as after
    // a close with no new connection (no Hercules comparison: N85).
    let mut s = signed_on();
    assert_eq!(s.lost(), []);
    s.opened(false, 5_100);
    s.record(SYN_NAK.to_vec());
    assert_eq!(s.turn(Turn::Ack0, 5_200).last(), Some(&line(&NO)));
    assert_eq!(s.turn(Turn::Ack0, 5_300).last(), Some(&line(&SIGNOFF)));
    assert_eq!(s.turn(Turn::Ack0, 5_400).last(), Some(&line(&SYN_NAK)));
    // The guest's own SOH ENQ ends what is owed (D181 (3)).
    let mut s = signed_on();
    s.turn(Turn::Ack0, 5_000);
    s.lost();
    s.opened(false, 5_100);
    s.record(SYN_NAK.to_vec());
    assert_eq!(s.turn(Turn::SohEnq, 5_200), [line(&SYN_NAK)]);
}

#[test]
fn soh_enq_on_a_signed_on_link_begins_again() {
    let mut s = signed_on();
    assert_eq!(
        s.turn(Turn::SohEnq, 5_000),
        [Action::Close, Action::Connect]
    );
    assert!(s.connecting());
    assert_eq!(
        s.opened(true, 5_010),
        [Action::Send(vec![SOH_ENQ.to_vec()])]
    );
    // Before the signon a repeated SOH ENQ crosses again.
    assert_eq!(
        s.turn(Turn::SohEnq, 8_000),
        [Action::Send(vec![SOH_ENQ.to_vec()])]
    );
    // While connecting, another SOH ENQ waits for the connection.
    let mut t = Station::new();
    t.turn(Turn::SohEnq, 0);
    assert_eq!(t.turn(Turn::SohEnq, 1), []);
    assert_eq!(t.opened(true, 2), [Action::Send(vec![SOH_ENQ.to_vec()])]);
}

#[test]
fn a_reset_starts_over() {
    let mut s = signed_on();
    assert_eq!(s.reset(), [Action::Close]);
    assert!(!s.connected());
    assert_eq!(Station::new().reset(), []);
}

// The far station on a 2703 line, against a partner over TCP.

/// The data of one command, as the channel would move it.
struct Data {
    out: Vec<u8>,
    stored: Vec<u8>,
    count: usize,
}

impl DataTransfer for Data {
    fn fetch(&mut self, buf: &mut [u8]) -> usize {
        let n = self.peek(buf);
        self.out.drain(..n);
        n
    }
    fn store(&mut self, data: &[u8]) -> usize {
        self.stored.extend_from_slice(data);
        data.len()
    }
    fn count(&self) -> Option<usize> {
        Some(self.count)
    }
    fn peek(&self, buf: &mut [u8]) -> usize {
        let n = buf.len().min(self.out.len());
        buf[..n].copy_from_slice(&self.out[..n]);
        n
    }
}

/// Runs a command on the line as the channel does, waiting up to five
/// seconds: its status and what it stored.
fn command(d: &mut Ibm2703, code: u8, out: &[u8], count: usize) -> (u8, Vec<u8>) {
    let mut data = Data {
        out: out.to_vec(),
        stored: Vec::new(),
        count,
    };
    let mut status = d.execute(code, &mut data);
    if status == 0 {
        assert!(d.waiting());
        d.timer(0);
        // Long: a station that waits for its partner in a write answers
        // after it.
        let end = Instant::now() + Duration::from_secs(60);
        loop {
            d.timer(FLOOR);
            if !d.waiting() {
                break;
            }
            assert!(Instant::now() < end, "command {code:02X} still waits");
            thread::sleep(Duration::from_millis(5));
        }
        status = d.execute(code, &mut data);
    }
    (status, data.stored)
}

/// A Write's data from storage, with the guest's own SOH ENQ, a
/// transmission, and so on; its status.
fn write(d: &mut Ibm2703, bytes: &[u8]) -> u8 {
    command(d, 0x01, bytes, bytes.len()).0
}

fn read(d: &mut Ibm2703) -> (u8, Vec<u8>) {
    command(d, 0x02, &[], 1012)
}

/// The partner's side of the wire.
struct Partner {
    s: TcpStream,
}

impl Partner {
    fn control(&mut self) -> Control {
        let mut b = [0u8; CONTROL];
        self.s.read_exact(&mut b).unwrap();
        Control::decode(&b).unwrap()
    }
    fn send(&mut self, b: &[u8]) {
        self.s.write_all(b).unwrap();
    }
    fn records(&mut self) -> Vec<Vec<u8>> {
        let mut h = [0u8; HEADER];
        self.s.read_exact(&mut h).unwrap();
        let mut body = vec![0u8; length(&h) - HEADER];
        self.s.read_exact(&mut body).unwrap();
        records(&body).unwrap()
    }
}

fn far_station(partner: SocketAddr) -> (Arc<Line>, Ibm2703, u16, std::sync::mpsc::Receiver<Note>) {
    far_station_with(partner, Times::default(), || false)
}

/// [`far_station`], with the times after which a partner not heard has
/// given its connection up and a line not used has no program, and
/// whether every CPU is stopped.
fn far_station_with(
    partner: SocketAddr,
    times: Times,
    stopped: impl Fn() -> bool + Send + Sync + 'static,
) -> (Arc<Line>, Ibm2703, u16, std::sync::mpsc::Receiver<Note>) {
    let signal: Signal = Arc::new(|| {});
    let l = Line::new(false, Pace::Host, signal);
    let d = Ibm2703::new(Arc::clone(&l), TerminalControl::Bsc { autocall: false });
    let lport = free_port();
    let (tx, rx) = mpsc::channel();
    serve_with(
        Arc::clone(&l),
        Endpoint {
            bind: "127.0.0.1".parse().unwrap(),
            lport,
            partner,
            lnode: n("HERE"),
            rnode: n("THERE"),
        },
        stopped,
        move |note| {
            let _ = tx.send(note);
        },
        times,
    );
    (l, d, lport, rx)
}

/// Waits up to five seconds for `f`.
fn until(mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !f() {
        assert!(Instant::now() < end);
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn nje_over_tcp_both_ways() {
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let (l, mut d, _, notes) = far_station(other.local_addr().unwrap());
    until(|| l.connected());
    assert_eq!(command(&mut d, 0x27, &[], 1).0, END);
    // The guest's SOH ENQ opens the link; with a program on the line
    // this side listens.
    assert_eq!(write(&mut d, &[SOH, ENQ]), END);
    assert_eq!(notes.recv().unwrap(), Note::Listening);
    let (s, _) = other.accept().unwrap();
    let mut p = Partner { s };
    let open = p.control();
    assert_eq!(
        (open.kind, open.rhost, open.ohost),
        (Kind::Open, n("HERE"), n("THERE"))
    );
    p.send(&open.answer(Kind::Ack, 0).encode());
    assert_eq!(p.records(), [SOH_ENQ.to_vec()]);
    p.send(&block(&[DLE_ACK0.to_vec()]));
    assert_eq!(read(&mut d), (END, vec![DLE, ACK0]));
    assert_eq!(notes.recv().unwrap(), Note::Connected);
    // A transmission with a DLE in its data: the 2703 doubles it on the
    // line, the station takes it out again.
    let i = nje(0x80, 0xF0, 0xC9, &[DLE, 0x11]);
    let mut first = vec![SYN; 4];
    first.extend_from_slice(&i);
    assert_eq!(write(&mut d, &first), END);
    assert_eq!(write(&mut d, &[DLE, ETB]), END);
    assert_eq!(p.records(), [i]);
    // The partner's J: on the guest's line with the DLE doubled; the 2703
    // stores it once, and DLE ETB as ETB ([2703] Fig. 15).
    let j = nje(0x80, 0xF0, 0xD1, &[DLE, 0x12]);
    p.send(&block(std::slice::from_ref(&j)));
    let mut want = j.clone();
    want.push(ETB);
    assert_eq!(read(&mut d), (END, want));
    // Signed on: the guest's ACK 0 does not cross; nothing comes: the
    // empty transmission.
    assert_eq!(write(&mut d, &[SYN, SYN, DLE, ACK0]), END);
    let begun = Instant::now();
    assert_eq!(
        read(&mut d),
        (END, vec![DLE, STX, 0x90, 0x8F, 0xCF, 0, ETB])
    );
    assert!(begun.elapsed() >= Duration::from_millis(IDLE - 100));
    // A block crosses at once (D184 Q1). The line was idle: its answer
    // waits REPLY_WAIT for the partner, then is the empty transmission
    // (D184 Q2).
    let a = nje(0x81, 0x9A, 0x80, b"\xC1");
    let begun = Instant::now();
    assert_eq!(write(&mut d, &a), END);
    assert_eq!(write(&mut d, &[DLE, ETB]), END);
    assert_eq!(p.records(), [a]);
    assert_eq!(
        read(&mut d),
        (END, vec![DLE, STX, 0x90, 0x8F, 0xCF, 0, ETB])
    );
    // The station's clock counts whole milliseconds from its start, and
    // its thread wakes every POLL while it listens: the answer can come
    // up to a millisecond before REPLY_WAIT after the block.
    assert!(begun.elapsed() >= Duration::from_millis(REPLY_WAIT - 1));
    assert!(begun.elapsed() < Duration::from_millis(IDLE));
    // The next block is answered at once; the partner's reply to a block
    // after an idle turn answers that block's own turn.
    let b = nje(0x82, 0x9A, 0x80, b"\xC2");
    assert_eq!(write(&mut d, &b), END);
    assert_eq!(write(&mut d, &[DLE, ETB]), END);
    assert_eq!(p.records(), [b]);
    assert_eq!(
        read(&mut d),
        (END, vec![DLE, STX, 0x90, 0x8F, 0xCF, 0, ETB])
    );
    assert_eq!(write(&mut d, &[DLE, ACK0]), END);
    assert_eq!(
        read(&mut d),
        (END, vec![DLE, STX, 0x90, 0x8F, 0xCF, 0, ETB])
    );
    let c = nje(0x83, 0x9A, 0x80, b"\xC3");
    let reply = nje(0x81, 0x9A, 0x80, b"\xD9");
    assert_eq!(write(&mut d, &c), END);
    assert_eq!(write(&mut d, &[DLE, ETB]), END);
    assert_eq!(p.records(), [c]);
    thread::sleep(Duration::from_millis(50));
    let begun = Instant::now();
    p.send(&block(std::slice::from_ref(&reply)));
    let mut want = reply.clone();
    want.push(ETB);
    assert_eq!(read(&mut d), (END, want));
    assert!(begun.elapsed() < Duration::from_millis(REPLY_WAIT));
    assert_eq!(write(&mut d, &[DLE, ACK0]), END);
    // The partner closes while the guest reads: NAK, then the signoff.
    drop(p);
    assert_eq!(read(&mut d), (END, NO.to_vec()));
    assert!(matches!(notes.recv().unwrap(), Note::Lost(_)));
    assert_eq!(write(&mut d, &[DLE, ACK0]), END);
    assert_eq!(
        read(&mut d),
        (END, vec![DLE, STX, 0x90, 0x8F, 0xCF, 0xF0, 0xC2, 0, ETB])
    );
}

/// The end of a run right after the guest wrote: a block the station
/// decided to send has gone out to the partner when the end of the run
/// goes on. Each block of the guest crosses at once (D184).
#[test]
fn the_end_of_a_run_waits_for_the_blocks_the_station_sends() {
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let (l, mut d, _, notes) = far_station(other.local_addr().unwrap());
    until(|| l.connected());
    assert_eq!(command(&mut d, 0x27, &[], 1).0, END);
    // Signed on, on a link this side opened.
    assert_eq!(write(&mut d, &[SOH, ENQ]), END);
    assert_eq!(notes.recv().unwrap(), Note::Listening);
    let (s, _) = other.accept().unwrap();
    let mut p = Partner { s };
    let open = p.control();
    p.send(&open.answer(Kind::Ack, 0).encode());
    assert_eq!(p.records(), [SOH_ENQ.to_vec()]);
    p.send(&block(&[DLE_ACK0.to_vec()]));
    assert_eq!(read(&mut d), (END, vec![DLE, ACK0]));
    let i = i_record();
    assert_eq!(write(&mut d, &i), END);
    assert_eq!(write(&mut d, &[DLE, ETB]), END);
    assert_eq!(p.records(), [i]);
    let j = j_record();
    p.send(&block(std::slice::from_ref(&j)));
    let mut want = j.clone();
    want.push(ETB);
    assert_eq!(read(&mut d), (END, want));
    // Written before the end went on: the station's write has returned,
    // so the block is the kernel's to send. Linux's loopback delivers it
    // within that write, so there it is in the partner's queue without
    // waiting, which tells a drain that returns before the write from one
    // that waits for it. macOS's loopback delivers it from an input thread
    // of its own a moment later; there the partner waits for it, as long
    // as the drain may.
    let queued = |p: &mut Partner| {
        if cfg!(target_os = "linux") {
            p.s.set_nonblocking(true).unwrap();
            let mut h = [0u8; HEADER];
            assert_eq!(p.s.peek(&mut h).ok(), Some(HEADER));
            p.s.set_nonblocking(false).unwrap();
        } else {
            p.s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        }
    };
    // A block (the line was not idle: the guest's last turn read J). The
    // run ends right after the Write: the block has gone out.
    let a = nje(0x81, 0x9A, 0x80, b"\xC1");
    assert_eq!(write(&mut d, &a), END);
    assert_eq!(write(&mut d, &[DLE, ETB]), END);
    let begun = Instant::now();
    assert_eq!(d.drain(Instant::now() + Duration::from_secs(2)), 0);
    assert!(begun.elapsed() < Duration::from_millis(500));
    queued(&mut p);
    assert_eq!(p.records(), [a]);
    assert_eq!(
        read(&mut d),
        (END, vec![DLE, STX, 0x90, 0x8F, 0xCF, 0, ETB])
    );
    // So with the guest's signoff, whose answer the guest does not read.
    let signoff = nje(0x82, 0xF0, 0xC2, b"");
    assert_eq!(write(&mut d, &signoff), END);
    assert_eq!(write(&mut d, &[DLE, ETB]), END);
    assert_eq!(d.drain(Instant::now() + Duration::from_secs(2)), 0);
    queued(&mut p);
    assert_eq!(p.records(), [signoff]);
}

/// A record of the partner that the program did not read is not lost:
/// the program halts its Read, the record comes, and the program writes.
/// The 2703 has nothing for a Read then but what comes after the Write,
/// so the station gives the record again, as the answer to that Write.
/// Nothing is given twice, and the order stays.
#[test]
fn a_record_not_read_before_a_write_is_given_again() {
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let (l, mut d, _, notes) = far_station(other.local_addr().unwrap());
    until(|| l.connected());
    assert_eq!(command(&mut d, 0x27, &[], 1).0, END);
    // Signed on, on a link this side opened.
    assert_eq!(write(&mut d, &[SOH, ENQ]), END);
    assert_eq!(notes.recv().unwrap(), Note::Listening);
    let (s, _) = other.accept().unwrap();
    let mut p = Partner { s };
    let open = p.control();
    p.send(&open.answer(Kind::Ack, 0).encode());
    assert_eq!(p.records(), [SOH_ENQ.to_vec()]);
    p.send(&block(&[DLE_ACK0.to_vec()]));
    assert_eq!(read(&mut d), (END, vec![DLE, ACK0]));
    let i = i_record();
    assert_eq!(write(&mut d, &i), END);
    assert_eq!(write(&mut d, &[DLE, ETB]), END);
    assert_eq!(p.records(), [i]);
    p.send(&block(&[j_record()]));
    assert_eq!(read(&mut d).0, END);
    let records: Vec<Vec<u8>> = (1..=4u8)
        .map(|k| nje(0x80 | k, 0x9A, 0x80, &[0xC0 | k]))
        .collect();
    let given = |r: &[u8]| {
        let mut b = r.to_vec();
        b.push(ETB);
        (END, b)
    };
    // The program's turn waits for the partner, and its Read is halted.
    assert_eq!(write(&mut d, &[DLE, ACK0]), END);
    let mut data = Data {
        out: Vec::new(),
        stored: Vec::new(),
        count: 1012,
    };
    assert_eq!(d.execute(0x02, &mut data), 0);
    d.halt();
    // Now the partner's records come, the first of them as the answer to
    // that turn; the program writes a block of its own.
    p.send(&block(&records));
    thread::sleep(Duration::from_millis(100));
    let a = nje(0x81, 0x9A, 0x80, b"\xD1");
    assert_eq!(write(&mut d, &a), END);
    assert_eq!(write(&mut d, &[DLE, ETB]), END);
    assert_eq!(p.records(), [a]);
    assert_eq!(read(&mut d), given(&records[0]));
    // The same without a Read in between, two turns in a row.
    assert_eq!(write(&mut d, &[DLE, ACK0]), END);
    thread::sleep(Duration::from_millis(50));
    assert_eq!(write(&mut d, &[DLE, ACK0]), END);
    thread::sleep(Duration::from_millis(50));
    // A Halt I/O after the Read has the record gives up nothing: no
    // record comes twice.
    for r in &records[1..] {
        assert_eq!(write(&mut d, &[DLE, ACK0]), END);
        assert_eq!(read(&mut d), given(r));
        d.halt();
    }
    let a = nje(0x82, 0x9A, 0x80, b"\xD2");
    assert_eq!(write(&mut d, &a), END);
    assert_eq!(write(&mut d, &[DLE, ETB]), END);
    assert_eq!(p.records(), [a]);
    assert_eq!(
        read(&mut d),
        (END, vec![DLE, STX, 0x90, 0x8F, 0xCF, 0, ETB])
    );
}

/// A partner signed on with the guest, on a link this side opened.
fn partner_signed_on(
    other: &TcpListener,
    l: &Line,
    d: &mut Ibm2703,
    notes: &std::sync::mpsc::Receiver<Note>,
) -> Partner {
    until(|| l.connected());
    assert_eq!(command(d, 0x27, &[], 1).0, END);
    assert_eq!(write(d, &[SOH, ENQ]), END);
    let (s, _) = other.accept().unwrap();
    let mut p = Partner { s };
    let open = p.control();
    p.send(&open.answer(Kind::Ack, 0).encode());
    assert_eq!(p.records(), [SOH_ENQ.to_vec()]);
    p.send(&block(&[DLE_ACK0.to_vec()]));
    assert_eq!(read(d), (END, vec![DLE, ACK0]));
    let i = i_record();
    assert_eq!(write(d, &i), END);
    assert_eq!(write(d, &[DLE, ETB]), END);
    assert_eq!(p.records(), [i]);
    p.send(&block(&[j_record()]));
    assert_eq!(read(d).0, END);
    assert_eq!(notes.recv().unwrap(), Note::Listening);
    assert_eq!(notes.recv().unwrap(), Note::Connected);
    p
}

/// The port is closed while an open link idles, and opened again at the
/// program's next turn: the operator is not told of it each time.
#[test]
fn an_open_link_does_not_tell_again_that_it_listens() {
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let (l, mut d, lport, notes) = far_station(other.local_addr().unwrap());
    let p = partner_signed_on(&other, &l, &mut d, &notes);
    let listens = || TcpStream::connect(("127.0.0.1", lport)).is_ok();
    let within = |f: &dyn Fn() -> bool| {
        let end = Instant::now() + Duration::from_millis(DRIVEN + 5_000);
        while !f() {
            assert!(Instant::now() < end);
            thread::sleep(Duration::from_millis(20));
        }
    };
    within(&|| !listens());
    assert_eq!(write(&mut d, &DLE_ACK0), END);
    within(&listens);
    // The next message is the next thing that happens to the link.
    drop(p);
    let next = notes.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(matches!(next, Note::Lost(_)), "{next:?}");
}

/// A record one byte too long for the program's Read, as NJE38 had them:
/// its NAK is told, with the record's length, and the records after it go
/// on.
#[test]
fn a_refused_record_is_told() {
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let (l, mut d, _, notes) = far_station(other.local_addr().unwrap());
    let mut p = partner_signed_on(&other, &l, &mut d, &notes);
    // With its ETB the first fills the Read of 1012 bytes.
    let fits = nje(0x81, 0x9A, 0x80, &[0xC1; 1004]);
    let long = nje(0x82, 0x9A, 0x80, &[0xC2; 1005]);
    let next = nje(0x83, 0x9A, 0x80, &[0xC3]);
    p.send(&block(&[fits.clone(), long.clone(), next.clone()]));
    assert_eq!(write(&mut d, &[DLE, ACK0]), END);
    assert_eq!(read(&mut d), (END, [&fits[..], &[ETB]].concat()));
    assert_eq!(write(&mut d, &[DLE, ACK0]), END);
    assert_eq!(read(&mut d), (END | unit::UNIT_CHECK, long.clone()));
    assert_eq!(write(&mut d, &[NAK]), END);
    assert_eq!(read(&mut d), (END, [&next[..], &[ETB]].concat()));
    let note = notes.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(note, Note::RecordRefused(1012));
    assert!(note.warning());
    // Told once, and nothing else is.
    assert_eq!(write(&mut d, &[DLE, ACK0]), END);
    assert_eq!(read(&mut d).0, END);
    assert_eq!(notes.try_recv().ok(), None);
}

/// A record longer than what a line keeps of single characters reaches
/// the program whole.
#[test]
fn a_long_record_is_not_cut() {
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let (l, mut d, _, notes) = far_station(other.local_addr().unwrap());
    let mut p = partner_signed_on(&other, &l, &mut d, &notes);
    let long = nje(0x81, 0x9A, 0x80, &[DLE; 4000]);
    p.send(&block(std::slice::from_ref(&long)));
    assert_eq!(write(&mut d, &[DLE, ACK0]), END);
    assert_eq!(
        command(&mut d, 0x02, &[], 8192),
        (END, [&long[..], &[ETB]].concat())
    );
}

/// Two turns of the program are on their way to the station when a third
/// Write voids the answer to the first: the partner's records come in
/// their order all the same. The station here is the test's own, so that
/// it is as late as it takes.
#[test]
fn a_late_station_keeps_the_order_of_the_records() {
    let signal: Signal = Arc::new(|| {});
    let l = Line::new(false, Pace::Host, signal);
    let mut d = Ibm2703::new(Arc::clone(&l), TerminalControl::Bsc { autocall: false });
    let (tx, _rx) = mpsc::channel();
    let endpoint = Endpoint {
        bind: "127.0.0.1".parse().unwrap(),
        lport: 1,
        partner: "127.0.0.1:1".parse().unwrap(),
        lnode: n("HERE"),
        rnode: n("THERE"),
    };
    let mut far = Far::new(endpoint, Arc::clone(&l), tx, |_| {}, SILENT);
    far.message(Message::Call(Arc::new(l.call().unwrap())));
    far.station = signed_on();
    let r = |k: u8| nje(0x80 | k, 0x9A, 0x80, &[k]);
    for k in 1..=3 {
        far.station.record(r(k));
    }
    assert_eq!(command(&mut d, 0x27, &[], 1).0, END);
    let ack = || Message::Line(DLE_ACK0.to_vec(), vec![Wrote::default()]);
    // The first turn is answered with record 1, which the third Write
    // voids before the station comes to the second.
    far.message(ack());
    assert_eq!(write(&mut d, &DLE_ACK0), END);
    let actions = far.station.turn(Turn::Ack0, 1);
    far.act(actions);
    let read_one = |d: &mut Ibm2703, k: u8| {
        assert_eq!(read(d), (END, [&r(k)[..], &[ETB]].concat()));
    };
    read_one(&mut d, 1);
    for k in 2..=3 {
        assert_eq!(write(&mut d, &DLE_ACK0), END);
        far.message(ack());
        read_one(&mut d, k);
    }
}

/// The guest stops after its signoff and does not read the answer to it;
/// the partner closes and connects anew at once, as RSCS does; then the
/// guest starts over (seen on a live link: the partner's OPEN was taken
/// though no program was there, and when the guest started over, it read
/// the answer it had left, and two SOH ENQ crossed in a row). From the
/// signoff nothing listens, and the guest that starts over reads the
/// answer to its new SOH ENQ.
#[test]
fn a_guest_that_starts_over_reads_no_old_answer() {
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let (l, mut d, lport, notes) = far_station(other.local_addr().unwrap());
    until(|| l.connected());
    assert_eq!(command(&mut d, 0x27, &[], 1).0, END);
    // Signed on, on a link this side opened.
    assert_eq!(write(&mut d, &[SOH, ENQ]), END);
    assert_eq!(notes.recv().unwrap(), Note::Listening);
    let (s, _) = other.accept().unwrap();
    let mut p = Partner { s };
    let open = p.control();
    p.send(&open.answer(Kind::Ack, 0).encode());
    assert_eq!(p.records(), [SOH_ENQ.to_vec()]);
    p.send(&block(&[DLE_ACK0.to_vec()]));
    assert_eq!(read(&mut d), (END, vec![DLE, ACK0]));
    assert_eq!(notes.recv().unwrap(), Note::Connected);
    let i = i_record();
    assert_eq!(write(&mut d, &i), END);
    assert_eq!(write(&mut d, &[DLE, ETB]), END);
    assert_eq!(p.records(), [i]);
    p.send(&block(&[j_record()]));
    assert_eq!(read(&mut d).0, END);
    // The signoff crosses at once and is answered at once; the guest
    // does not read the answer.
    let signoff = nje(0x81, 0xF0, 0xC2, &[0]);
    assert_eq!(write(&mut d, &signoff), END);
    assert_eq!(write(&mut d, &[DLE, ETB]), END);
    assert_eq!(p.records(), [signoff]);
    thread::sleep(Duration::from_millis(50));
    // The partner closes. The guest signed off, so nothing listens: the
    // partner's connect is refused at once, not five seconds later.
    drop(p);
    assert!(matches!(notes.recv().unwrap(), Note::Lost(_)));
    until(|| TcpStream::connect(("127.0.0.1", lport)).is_err());
    assert!(TcpStream::connect(("127.0.0.1", lport)).is_err());
    // The guest starts over: Disable, Enable, SOH ENQ. This side opens
    // the link, and the guest's Read gets the partner's answer to that
    // SOH ENQ, not the answer it left.
    assert_eq!(command(&mut d, 0x2F, &[], 1).0, END);
    assert_eq!(command(&mut d, 0x27, &[], 1).0, END);
    assert_eq!(write(&mut d, &[SYN, SYN, SYN, SYN, SOH, ENQ]), END);
    assert_eq!(notes.recv().unwrap(), Note::Listening);
    let (s, _) = other.accept().unwrap();
    let mut p = Partner { s };
    let open = p.control();
    p.send(&open.answer(Kind::Ack, 0).encode());
    assert_eq!(p.records(), [SOH_ENQ.to_vec()]);
    p.send(&block(&[DLE_ACK0.to_vec()]));
    assert_eq!(read(&mut d), (END, vec![DLE, ACK0]));
    // The guest's I is next on the wire: no second SOH ENQ.
    let i = i_record();
    assert_eq!(write(&mut d, &i), END);
    assert_eq!(write(&mut d, &[DLE, ETB]), END);
    assert_eq!(p.records(), [i]);
}

/// Without a program that drives the line nothing listens: the host
/// refuses a partner that opens the link, and RSCS tries again later; a
/// partner that got an ACK and no answer to what it sends would
/// deactivate its link. Once the guest writes, the port is listened on;
/// some seconds after its last turn it is not.
#[test]
fn nothing_listens_without_a_program_on_the_line() {
    let nobody = SocketAddr::from(([127, 0, 0, 1], free_port()));
    let (l, mut d, lport, notes) = far_station(nobody);
    until(|| l.connected());
    let dial = || TcpStream::connect(("127.0.0.1", lport));
    thread::sleep(Duration::from_millis(200));
    assert!(dial().is_err());
    // Enable is no turn of the program.
    assert_eq!(command(&mut d, 0x27, &[], 1).0, END);
    thread::sleep(Duration::from_millis(200));
    assert!(dial().is_err());
    assert!(notes.try_recv().is_err());
    // Its SOH ENQ is one.
    assert_eq!(write(&mut d, &[SOH, ENQ]), END);
    assert_eq!(notes.recv().unwrap(), Note::Listening);
    assert_eq!(read(&mut d), (END, NO.to_vec()));
    assert!(matches!(notes.recv().unwrap(), Note::Unreachable(_)));
    let came = dial().unwrap();
    // The program stops: no longer.
    thread::sleep(Duration::from_millis(DRIVEN + 1_500));
    assert!(dial().is_err());
    // A connection that came before and sends its OPEN now gets no
    // answer.
    let mut late = Partner { s: came };
    late.send(
        &Control {
            kind: Kind::Open,
            rhost: n("THERE"),
            rip: [127, 0, 0, 1],
            ohost: n("HERE"),
            oip: [127, 0, 0, 1],
            reason: 0,
        }
        .encode(),
    );
    assert!(matches!(notes.recv().unwrap(), Note::Refused(..)));
    let mut b = [0u8; 1];
    assert_eq!(late.s.read(&mut b).unwrap_or(0), 0);
    // It starts again: listened on again, and told. A partner that
    // opens the link while the guest's SOH ENQ waits has its ACK without
    // delay: the port is looked at often, not only when the station has
    // something to do.
    assert_eq!(write(&mut d, &[SOH, ENQ]), END);
    assert_eq!(notes.recv().unwrap(), Note::Listening);
    assert_eq!(read(&mut d), (END, NO.to_vec()));
    assert_eq!(write(&mut d, &[SOH, ENQ]), END);
    thread::sleep(Duration::from_millis(100));
    let begun = Instant::now();
    let mut p = Partner { s: dial().unwrap() };
    p.send(
        &Control {
            kind: Kind::Open,
            rhost: n("THERE"),
            rip: [127, 0, 0, 1],
            ohost: n("HERE"),
            oip: [127, 0, 0, 1],
            reason: 0,
        }
        .encode(),
    );
    assert_eq!(p.control().kind, Kind::Ack);
    assert!(begun.elapsed() < Duration::from_millis(500));
}

#[test]
fn the_partner_opens_the_link() {
    // No one at rport: this side's SOH ENQ gets NAK.
    let nobody = SocketAddr::from(([127, 0, 0, 1], free_port()));
    let (l, mut d, lport, notes) = far_station(nobody);
    until(|| l.connected());
    assert_eq!(command(&mut d, 0x27, &[], 1).0, END);
    assert_eq!(write(&mut d, &[SOH, ENQ]), END);
    assert_eq!(read(&mut d), (END, NO.to_vec()));
    assert_eq!(notes.recv().unwrap(), Note::Listening);
    assert!(matches!(notes.recv().unwrap(), Note::Unreachable(_)));
    // Told once.
    assert_eq!(write(&mut d, &[SOH, ENQ]), END);
    assert_eq!(read(&mut d), (END, NO.to_vec()));
    // An OPEN for other nodes: NAK, reason 1.
    let open = |rhost: &str, ohost: &str| Control {
        kind: Kind::Open,
        rhost: n(rhost),
        rip: [127, 0, 0, 1],
        ohost: n(ohost),
        oip: [127, 0, 0, 1],
        reason: 0,
    };
    let mut wrong = Partner {
        s: TcpStream::connect(("127.0.0.1", lport)).unwrap(),
    };
    wrong.send(&open("OTHER", "HERE").encode());
    let nak = wrong.control();
    assert_eq!(
        (nak.kind, nak.reason, nak.rhost, nak.ohost),
        (Kind::Nak, NAMES, n("HERE"), n("OTHER"))
    );
    assert!(matches!(notes.recv().unwrap(), Note::Refused(..)));
    // The partner's OPEN: ACK; its SOH ENQ answers the guest's.
    let mut p = Partner {
        s: TcpStream::connect(("127.0.0.1", lport)).unwrap(),
    };
    p.send(&open("THERE", "HERE").encode());
    let ack = p.control();
    assert_eq!(
        (ack.kind, ack.rhost, ack.ohost),
        (Kind::Ack, n("HERE"), n("THERE"))
    );
    assert!(matches!(notes.recv().unwrap(), Note::Accepted(_)));
    p.send(&block(&[SOH_ENQ.to_vec()]));
    assert_eq!(write(&mut d, &[SOH, ENQ]), END);
    assert_eq!(read(&mut d), (END, vec![SOH, ENQ]));
    // A second OPEN while the link has its connection: NAK, reason 2; the
    // link stays.
    let mut second = Partner {
        s: TcpStream::connect(("127.0.0.1", lport)).unwrap(),
    };
    second.send(&open("THERE", "HERE").encode());
    assert_eq!(second.control().reason, ACTIVE);
    assert_eq!(write(&mut d, &[DLE, ACK0]), END);
    assert_eq!(p.records(), [DLE_ACK0.to_vec()]);
}

/// A partner that opens the link while it has a connection (D93). Heard
/// on that connection lately, its OPEN crossed this side's or the link is
/// in use: NAK reason 2, and the connection stays. Not heard for
/// [`SILENT`], it has given the connection up, as RSCS did on a live link
/// without closing it: the connection is closed, which the guest's
/// waiting Read has as a loss at once, and the OPEN is taken as on a
/// link without a connection.
#[test]
fn a_partner_that_opens_the_link_anew() {
    let nobody = SocketAddr::from(([127, 0, 0, 1], free_port()));
    let silent = Duration::from_millis(600);
    let times = Times {
        silent,
        ..Times::default()
    };
    let (l, mut d, lport, notes) = far_station_with(nobody, times, || false);
    until(|| l.connected());
    assert_eq!(command(&mut d, 0x27, &[], 1).0, END);
    assert_eq!(write(&mut d, &[SOH, ENQ]), END);
    assert_eq!(read(&mut d), (END, NO.to_vec()));
    assert_eq!(notes.recv().unwrap(), Note::Listening);
    assert!(matches!(notes.recv().unwrap(), Note::Unreachable(_)));
    let open = Control {
        kind: Kind::Open,
        rhost: n("THERE"),
        rip: [127, 0, 0, 1],
        ohost: n("HERE"),
        oip: [127, 0, 0, 1],
        reason: 0,
    };
    let opens = || {
        let s = TcpStream::connect(("127.0.0.1", lport)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut p = Partner { s };
        p.send(&open.encode());
        let answer = p.control();
        (p, answer.kind, answer.reason)
    };
    // The partner opens the link; its SOH ENQ answers the guest's.
    let (mut first, kind, _) = opens();
    assert_eq!(kind, Kind::Ack);
    assert!(matches!(notes.recv().unwrap(), Note::Accepted(_)));
    first.send(&block(&[SOH_ENQ.to_vec()]));
    assert_eq!(write(&mut d, &[SOH, ENQ]), END);
    assert_eq!(read(&mut d), (END, vec![SOH, ENQ]));
    // Heard just now: an OPEN gets NAK reason 2, and the link stays.
    let (_, kind, reason) = opens();
    assert_eq!((kind, reason), (Kind::Nak, ACTIVE));
    assert!(matches!(notes.recv().unwrap(), Note::Refused(..)));
    // Silent for the time, and then a record: heard again.
    thread::sleep(silent + Duration::from_millis(100));
    first.send(&block(&[DLE_ACK0.to_vec()]));
    thread::sleep(Duration::from_millis(100));
    let (_, kind, reason) = opens();
    assert_eq!((kind, reason), (Kind::Nak, ACTIVE));
    assert!(matches!(notes.recv().unwrap(), Note::Refused(..)));
    assert_eq!(write(&mut d, &[DLE, ACK0]), END);
    assert_eq!(first.records(), [DLE_ACK0.to_vec()]);
    assert_eq!(read(&mut d), (END, vec![DLE, ACK0]));
    // The guest's Read waits; the partner, silent for the time, opens
    // the link anew: ACK, the first connection closed, and the Read has
    // the loss at once, not after the station's wait.
    assert_eq!(write(&mut d, &[DLE, ACK0]), END);
    assert_eq!(first.records(), [DLE_ACK0.to_vec()]);
    let mut data = Data {
        out: Vec::new(),
        stored: Vec::new(),
        count: 1012,
    };
    assert_eq!(d.execute(0x02, &mut data), 0);
    assert!(d.waiting());
    d.timer(0);
    thread::sleep(silent + Duration::from_millis(100));
    d.timer(FLOOR);
    assert!(d.waiting());
    let begun = Instant::now();
    let (mut second, kind, _) = opens();
    assert_eq!(kind, Kind::Ack);
    assert!(matches!(notes.recv().unwrap(), Note::Lost(_)));
    assert!(matches!(notes.recv().unwrap(), Note::Accepted(_)));
    until(|| {
        d.timer(FLOOR);
        !d.waiting()
    });
    assert_eq!(d.execute(0x02, &mut data), END);
    assert_eq!(data.stored, NO.to_vec());
    assert!(begun.elapsed() < Duration::from_millis(1000));
    let mut b = [0u8; 1];
    assert_eq!(first.s.read(&mut b).unwrap(), 0);
    // The new connection was just made: an OPEN gets NAK reason 2.
    let (_, kind, reason) = opens();
    assert_eq!((kind, reason), (Kind::Nak, ACTIVE));
    assert!(matches!(notes.recv().unwrap(), Note::Refused(..)));
    // The signon begins again on it.
    second.send(&block(&[SOH_ENQ.to_vec()]));
    assert_eq!(write(&mut d, &[SOH, ENQ]), END);
    assert_eq!(read(&mut d), (END, vec![SOH, ENQ]));
    assert_eq!(write(&mut d, &[DLE, ACK0]), END);
    assert_eq!(second.records(), [DLE_ACK0.to_vec()]);
}

/// The host's TCP probes the link's connection while it idles, whichever
/// side opened it. Unix only, as it reads the options back through rustix
/// (D228 Q10); on Windows socket2 sets them by the same call
/// (`keepalive`, D228 Q4 (ii)), which every connection of the link's
/// other tests makes there too.
#[cfg(unix)]
#[test]
fn the_links_connection_is_probed_while_idle() {
    use rustix::net::sockopt;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = listener.local_addr().unwrap();
    let stream = TcpStream::connect(at).unwrap();
    let _partner = listener.accept().unwrap();
    assert!(!sockopt::socket_keepalive(&stream).unwrap());
    let (tx, _rx) = mpsc::channel();
    let endpoint = Endpoint {
        bind: "127.0.0.1".parse().unwrap(),
        lport: at.port(),
        partner: at,
        lnode: n("HERE"),
        rnode: n("THERE"),
    };
    let signal: Signal = Arc::new(|| {});
    let line = Line::new(false, Pace::Host, signal);
    let mut far = Far::new(endpoint, line, tx, |_| {}, SILENT);
    far.connect(stream);
    let (_, s) = far.connection.as_ref().unwrap();
    assert!(sockopt::socket_keepalive(s).unwrap());
    assert_eq!(sockopt::tcp_keepidle(s).unwrap(), KEEPALIVE_IDLE);
    assert_eq!(sockopt::tcp_keepintvl(s).unwrap(), KEEPALIVE_INTERVAL);
    assert_eq!(sockopt::tcp_keepcnt(s).unwrap(), KEEPALIVE_PROBES);
}

/// A null block of NJE: DLE STX, BCB, FCS, RCB X'00'.
fn null(bcb: u8) -> Vec<u8> {
    vec![DLE, STX, bcb, 0x8F, 0xCF, 0x00]
}

#[test]
fn null_blocks_do_not_cross_and_reset_the_next_count() {
    // RSCS's pattern: blocks D81, N82, D83, N84, N85, D86, D87, N88 reach
    // the partner as 81, A4, A7 and 87, each at once (D184 Q1). Hercules'
    // TCPNJE sends the same, but 81 at N82, A4 at N84, and A7 87 at N88
    // ([REC] 2; H165).
    let mut s = signed_on();
    let d = |bcb: u8| nje(bcb, 0x9A, 0x80, &[0xC4, bcb]);
    let mut with = |rec: Vec<u8>| s.turn(Turn::Block(rec), 5_000);
    // After the idle turn the first block's answer waits (D184 Q2); the
    // null block after it is the guest's next turn.
    assert_eq!(with(d(0x81)), [Action::Send(vec![d(0x81)])]);
    assert_eq!(with(null(0x82)), [line(&EMPTY)]);
    let mut a4 = d(0x83);
    a4[2] = 0xA4;
    assert_eq!(with(d(0x83)), [Action::Send(vec![a4])]);
    assert_eq!(with(null(0x84)), [line(&EMPTY)]);
    assert_eq!(with(null(0x85)), [line(&EMPTY)]);
    let mut a7 = d(0x86);
    a7[2] = 0xA7;
    assert_eq!(with(d(0x86)), [Action::Send(vec![a7])]);
    assert_eq!(with(d(0x87)), [Action::Send(vec![d(0x87)]), line(&EMPTY)]);
    assert_eq!(with(null(0x88)), [line(&EMPTY)]);
    // A record of the partner answers a null block, as any block.
    let r = nje(0x81, 0x9A, 0x80, b"IN");
    assert_eq!(s.record(r.clone()), []);
    assert_eq!(s.turn(Turn::Block(null(0x89)), 5_001), [line(&r)]);
}

#[test]
fn an_idle_link_of_null_blocks_sends_nothing() {
    // A minute of RSCS's idle answers, 24 a second: nothing crosses, and
    // nothing is kept for later (a TTB of 32,774 bytes with about 1,585
    // of them, a minute late).
    let mut s = signed_on();
    for k in 0..1_440u64 {
        assert_eq!(
            s.turn(Turn::Block(null(0x80 | (k as u8 & 0x0F))), 5_000 + k * 42),
            [line(&EMPTY)]
        );
    }
    // The signoff after them crosses at once, its count reset.
    let off = nje(0x81, 0xF0, 0xC2, &[0]);
    let mut reset = off.clone();
    reset[2] = 0xA2;
    assert_eq!(
        s.turn(Turn::Block(off), 70_000),
        [Action::Send(vec![reset]), line(&EMPTY)]
    );
}

#[test]
fn resync_takes_only_counted_blocks() {
    let mut b = nje(0x8F, 0x9A, 0x80, &[]);
    resync(&mut b);
    assert_eq!(b[2], 0xA0);
    for bcb in [0x90, 0xA3] {
        let mut b = nje(bcb, 0x9A, 0x80, &[]);
        resync(&mut b);
        assert_eq!(b[2], bcb);
    }
    assert!(is_null(&null(0x81)));
    assert!(!is_null(&nje(0x81, 0x9A, 0x80, &[])));
    assert!(!is_null(&EMPTY[..5]));
}

#[test]
fn after_a_loss_the_side_listens_until_the_program_signs_off_or_begins_again() {
    // The program reads the NAK and the signoff, then waits with a Read
    // alone (no turn): the side still listens, and the partner's new
    // connection is taken (D181; Hercules takes it too).
    let mut s = signed_on();
    s.turn(Turn::Ack0, 5_000);
    s.lost();
    s.turn(Turn::Ack0, 5_001);
    assert!(s.driven(5_001 + 60 * DRIVEN));
    assert_eq!(s.opened(false, 70_000), []);
    // A new connection: the usual rule again.
    assert!(!s.driven(70_000 + DRIVEN));
    // The program's own signoff ends the listening after a loss.
    let mut t = signed_on();
    t.lost();
    assert!(t.driven(1_000_000));
    let off = nje(0x81, 0xF0, 0xC2, &[0]);
    t.turn(Turn::Block(off), 1_000_001);
    assert!(!t.driven(1_000_002));
    // So does a reset of the line.
    let mut u = signed_on();
    u.lost();
    u.reset();
    assert!(!u.driven(1_000_000));
}

/// A line given up as no program drove it is not listened on, unlike
/// after a loss; a program that comes back finds a loss, and its first
/// turn has the side listen again.
#[test]
fn a_line_given_up_is_not_listened_on() {
    let mut s = signed_on();
    s.turn(Turn::Ack0, 5_000);
    s.record(EMPTY.to_vec());
    assert_eq!(s.abandoned(), []);
    assert!(!s.connected());
    assert!(!s.driven(5_001));
    // The program comes back in the middle of its session.
    assert_eq!(s.turn(Turn::Ack0, 90_000), [Action::Line(NO.to_vec())]);
    assert!(s.driven(90_001));
    assert_eq!(s.turn(Turn::Ack0, 90_002), [line(&SIGNOFF)]);
    assert!(!s.driven(90_002 + DRIVEN));
    // Or another one begins.
    let mut t = signed_on();
    t.abandoned();
    assert_eq!(t.turn(Turn::SohEnq, 90_000), [Action::Connect]);
    assert_eq!(
        t.opened(true, 90_010),
        [Action::Send(vec![SOH_ENQ.to_vec()])]
    );
}

#[test]
fn null_blocks_do_not_cross_before_the_signon_either() {
    // A link this side opened, before I: the null block does not cross,
    // its turn gets NAK after the wait, and I crosses with its count
    // reset, X'A1' (Hercules: [REC] 2).
    let mut s = Station::new();
    s.turn(Turn::SohEnq, 0);
    s.opened(true, 10);
    assert_eq!(s.record(DLE_ACK0.to_vec()), [line(&DLE_ACK0)]);
    assert_eq!(s.turn(Turn::Block(null(0x80)), 20), []);
    assert_eq!(s.due(20 + IDLE), [Action::Line(NO.to_vec())]);
    let mut a1 = i_record();
    a1[2] = 0xA1;
    assert_eq!(
        s.turn(Turn::Block(i_record()), 5_000),
        [Action::Send(vec![a1])]
    );
    // The partner opened the link anew after a loss and sent SYN NAK
    // (njord): RSCS's null block of the old session does not cross; it
    // reads the made-up signoff the loss owes (D182), its SOH ENQ reads
    // the SYN NAK, as DLE NAK, and its next SOH ENQ crosses.
    let mut t = signed_on();
    t.turn(Turn::Ack0, 5_000);
    assert_eq!(t.lost(), [Action::Line(NO.to_vec())]);
    assert_eq!(t.opened(false, 5_100), []);
    assert_eq!(t.record(SYN_NAK.to_vec()), []);
    assert_eq!(t.turn(Turn::Block(null(0x8F)), 6_900), [line(&SIGNOFF)]);
    assert_eq!(t.turn(Turn::SohEnq, 6_950), [line(&NO)]);
    assert_eq!(
        t.turn(Turn::SohEnq, 6_960),
        [Action::Send(vec![SOH_ENQ.to_vec()])]
    );
    // Its data blocks and DLE ACK 0 would cross, as on Hercules.
    let mut u = Station::new();
    u.opened(false, 0);
    let d = nje(0x83, 0x9A, 0x80, b"D");
    assert_eq!(u.turn(Turn::Block(d.clone()), 1), [Action::Send(vec![d])]);
    assert_eq!(
        u.turn(Turn::Ack0, 2),
        [Action::Send(vec![DLE_ACK0.to_vec()])]
    );
}

/// A system reset, as an IPL gives, ends the link: its program is gone.
/// The partner's connection is closed, nothing listens until a program
/// begins again, and that one's SOH ENQ opens the link anew.
#[test]
fn a_reset_of_the_line_closes_the_connection() {
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let (l, mut d, lport, notes) = far_station(other.local_addr().unwrap());
    let next = || notes.recv_timeout(Duration::from_secs(5)).unwrap();
    until(|| l.connected());
    // A reset without a connection, as the power-on's: nothing to tell.
    d.reset();
    let lost = Note::Lost("the line was reset".to_string());
    for again in [false, true] {
        assert_eq!(command(&mut d, 0x27, &[], 1).0, END);
        // The SOH ENQ right after the reset is the new program's.
        assert_eq!(write(&mut d, &[SOH, ENQ]), END);
        assert_eq!(next(), Note::Listening, "{again}");
        let (s, _) = other.accept().unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut p = Partner { s };
        let open = p.control();
        assert_eq!(open.kind, Kind::Open);
        p.send(&open.answer(Kind::Ack, 0).encode());
        assert_eq!(p.records(), [SOH_ENQ.to_vec()]);
        p.send(&block(&[DLE_ACK0.to_vec()]));
        assert_eq!(read(&mut d), (END, vec![DLE, ACK0]));
        assert_eq!(next(), Note::Connected);
        // The program reads, and the operator loads.
        d.reset();
        assert_eq!(next(), lost);
        let mut b = [0u8; 1];
        assert_eq!(p.s.read(&mut b).unwrap(), 0, "the partner sees it");
        until(|| TcpStream::connect(("127.0.0.1", lport)).is_err());
    }
    // A connect under way at the reset is given up: its ACK opens
    // nothing.
    assert_eq!(command(&mut d, 0x27, &[], 1).0, END);
    assert_eq!(write(&mut d, &[SOH, ENQ]), END);
    assert_eq!(next(), Note::Listening);
    let (s, _) = other.accept().unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut p = Partner { s };
    let open = p.control();
    d.reset();
    thread::sleep(Duration::from_millis(200));
    p.send(&open.answer(Kind::Ack, 0).encode());
    let mut b = [0u8; 1];
    assert_eq!(p.s.read(&mut b).unwrap(), 0);
    assert!(notes.try_recv().is_err());
}

/// A line without any command for a while has no program, as in a system
/// in a disabled wait: the partner's connection is closed,
/// and nothing listens until a program drives the line. A Read that
/// waits is a program, and so is a system whose CPUs are all stopped.
#[test]
fn a_line_no_program_drives_gives_its_connection_up() {
    use std::sync::atomic::{AtomicBool, Ordering};
    const LIMIT: Duration = Duration::from_millis(1500);
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let stopped = Arc::new(AtomicBool::new(false));
    let all = Arc::clone(&stopped);
    let times = Times {
        unused: LIMIT,
        ..Times::default()
    };
    let (l, mut d, lport, notes) =
        far_station_with(other.local_addr().unwrap(), times, move || {
            all.load(Ordering::Acquire)
        });
    let next = || notes.recv_timeout(Duration::from_secs(5)).unwrap();
    until(|| l.connected());
    assert_eq!(command(&mut d, 0x27, &[], 1).0, END);
    assert_eq!(write(&mut d, &[SOH, ENQ]), END);
    assert_eq!(next(), Note::Listening);
    let (s, _) = other.accept().unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut p = Partner { s };
    let open = p.control();
    p.send(&open.answer(Kind::Ack, 0).encode());
    assert_eq!(p.records(), [SOH_ENQ.to_vec()]);
    p.send(&block(&[DLE_ACK0.to_vec()]));
    assert_eq!(read(&mut d), (END, vec![DLE, ACK0]));
    assert_eq!(next(), Note::Connected);
    let stays = |why: &str| {
        thread::sleep(2 * LIMIT);
        assert_eq!(notes.try_recv(), Err(mpsc::TryRecvError::Empty), "{why}");
    };
    // A Read that waits, with nothing to end it, and then Halt I/O.
    let mut data = Data {
        out: Vec::new(),
        stored: Vec::new(),
        count: 1012,
    };
    assert_eq!(d.execute(0x02, &mut data), 0);
    stays("a Read waits");
    stopped.store(true, Ordering::Release);
    d.halt();
    stays("the CPUs are stopped");
    // The time runs anew from the start, and the program is gone.
    stopped.store(false, Ordering::Release);
    let start = Instant::now();
    assert_eq!(next(), Note::Lost("no program drives the line".to_string()));
    assert!(start.elapsed() >= LIMIT - LIMIT / 5);
    let mut b = [0u8; 1];
    assert_eq!(p.s.read(&mut b).unwrap(), 0, "the partner sees it");
    until(|| TcpStream::connect(("127.0.0.1", lport)).is_err());
    thread::sleep(Duration::from_millis(200));
    assert!(TcpStream::connect(("127.0.0.1", lport)).is_err());
    // The next program's SOH ENQ opens the link anew.
    assert_eq!(write(&mut d, &[SOH, ENQ]), END);
    let (s, _) = other.accept().unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    assert_eq!(Partner { s }.control().kind, Kind::Open);
}

/// After a session the partner ended, the guest begins again, and its
/// partner refuses some connects before it takes one: each way there, the
/// connect answered before or after the station's own NAK, or while the
/// wait for the next connect runs. Each turn of the guest gets one answer,
/// none is there that it did not ask for, and what answers the SOH ENQ
/// that crosses is the partner's DLE ACK 0, not a NAK or a signoff left
/// from the loss; then the signon crosses at once.
#[test]
fn nothing_is_left_of_a_loss_or_a_refusal_on_the_next_connection() {
    let answers = |a: &[Action]| {
        a.iter()
            .filter_map(|a| match a {
                Action::Line(c) => Some(c.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let i = i_record();
    // How far the guest read after the loss, and the fates of six
    // connects: refused or taken, before the station's NAK or after it.
    for (read, fates) in (0..4).flat_map(|r| (0..4096u32).map(move |f| (r, f))) {
        let mut s = signed_on();
        let mut now = 1_000_000;
        // The partner signs off and closes; the guest reads so many
        // answers of it.
        s.record(SIGNOFF.to_vec());
        s.lost();
        for _ in 0..read {
            assert_eq!(answers(&s.turn(Turn::Ack0, now)).len(), 1);
        }
        let mut fates = (0..6).map(|n| fates >> (2 * n) & 3);
        let taken = loop {
            let out = s.turn(Turn::SohEnq, now);
            assert_eq!(answers(&out), Vec::<Vec<u8>>::new());
            if out.is_empty() {
                // The next connect waits.
                now += IDLE;
                assert_eq!(s.due(now), [Action::Line(NO.to_vec())]);
                continue;
            }
            assert_eq!(out, [Action::Connect]);
            let Some(fate) = fates.next() else {
                break false;
            };
            let (take, late) = (fate & 1 == 1, fate & 2 == 2);
            if late {
                now += IDLE;
                assert_eq!(s.due(now), [Action::Line(NO.to_vec())]);
            }
            now += 1;
            if !take {
                let want: &[Action] = if late {
                    &[]
                } else {
                    &[Action::Line(NO.to_vec())]
                };
                assert_eq!(s.refused(now), want);
                continue;
            }
            let crossed = [Action::Send(vec![SOH_ENQ.to_vec()])];
            if late {
                assert_eq!(s.opened(true, now), []);
                assert_eq!(s.turn(Turn::SohEnq, now), crossed);
            } else {
                assert_eq!(s.opened(true, now), crossed);
            }
            break true;
        };
        if !taken {
            continue;
        }
        assert_eq!(
            s.record(DLE_ACK0.to_vec()),
            [Action::Line(DLE_ACK0.to_vec())]
        );
        assert_eq!((s.deadline(), s.due(now + 60_000)), (None, vec![]));
        assert_eq!(
            s.turn(Turn::Block(i.clone()), now + 3),
            [Action::Send(vec![i.clone()])]
        );
        let j = j_record();
        assert_eq!(s.record(j.clone()), [Action::Line(on_the_line(&j))]);
    }
}

/// A partner whose socket keeps little, so that what it does not read soon
/// holds this side's writes, and what this side does not read its own. Not
/// less than two packets of the loopback interface (64 KiB each): with 16
/// KiB some kernels give a record only at a timer of TCP, 0.2 s and more.
fn narrow(p: &Partner) {
    let s = socket2::SockRef::from(&p.s);
    s.set_recv_buffer_size(1 << 17).unwrap();
    s.set_send_buffer_size(1 << 17).unwrap();
}

/// `count` records, short and long ones in turn.
fn mixed(count: usize, first: usize) -> Vec<Vec<u8>> {
    let length = |k: usize| if (k + first) % 2 == 0 { 100 } else { 60_000 };
    let bcb = |k: usize| 0x80 | (k % 16) as u8;
    (0..count)
        .map(|k| nje(bcb(k), 0x9A, 0x80, &vec![0xC0 | (k % 64) as u8; length(k)]))
        .collect()
}

/// The guest sends a record, transparent text: its ending has a Write of its
/// own.
fn transmit(d: &mut Ibm2703, record: &[u8]) {
    assert_eq!(write(d, record), END);
    assert_eq!(write(d, &[DLE, ETB]), END);
}

/// The guest reads the partner's records with one turn for each.
fn read_records(d: &mut Ibm2703, count: usize) -> Vec<Vec<u8>> {
    let empty = [&EMPTY[..], &[ETB]].concat();
    let mut got = Vec::new();
    // Until none comes for long, not all in some time.
    let mut last = Instant::now();
    while got.len() < count {
        let quiet = last.elapsed();
        assert!(quiet < Duration::from_secs(60), "{} of {count}", got.len());
        assert_eq!(write(d, &DLE_ACK0), END);
        let (status, mut record) = command(d, 0x02, &[], usize::from(u16::MAX));
        assert_eq!(status, END);
        if record != empty {
            assert_eq!(record.pop(), Some(ETB));
            got.push(record);
            last = Instant::now();
        }
    }
    got
}

/// A partner that sends faster than the guest reads is held back, and the
/// guest gets every record, in order.
#[test]
fn a_partner_that_sends_faster_is_held_back() {
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let (l, mut d, _, notes) = far_station(other.local_addr().unwrap());
    let mut p = partner_signed_on(&other, &l, &mut d, &notes);
    narrow(&p);
    let sent = mixed(400, 0);
    let records = sent.clone();
    let (done, all) = mpsc::channel();
    thread::spawn(move || {
        for r in records {
            p.send(&block(&[r]));
        }
        done.send(p).unwrap();
    });
    assert!(all.recv_timeout(Duration::from_millis(500)).is_err());
    assert_eq!(read_records(&mut d, sent.len()), sent);
    let _p = all.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(notes.try_recv().ok(), None);
}

/// The partner goes while its records wait: the guest reads them, each once
/// and in their order, and then the loss, whether its turns send a block
/// (which goes nowhere) or not. The side listens all the time. What the
/// guest has not read is gone with the partner's new connection, with its
/// own SOH ENQ and with a reset.
#[test]
fn records_that_wait_come_before_the_loss() {
    let record = |k: u8| nje(0x80 | k, 0x9A, 0x80, &[k]);
    let gone = || {
        let mut s = signed_on();
        for k in 1..4 {
            assert_eq!(s.record(record(k)), []);
        }
        assert_eq!(s.left(), []);
        assert!(s.driven(1_000_000));
        s
    };
    let signoff = line(&SIGNOFF);
    for sends in [false, true] {
        let mut s = gone();
        for k in 1..4 {
            let now = 1_000_000 + u64::from(k);
            let (turn, mut want) = if sends {
                let b = i_record();
                (Turn::Block(b.clone()), vec![Action::Send(vec![b])])
            } else {
                (Turn::Ack0, vec![])
            };
            want.push(line(&record(k)));
            assert_eq!(s.turn(turn, now), want);
            s.placed(u64::from(k) * 100..u64::from(k) * 100 + 50);
        }
        // The guest wrote before it read the third: it comes again.
        s.became(std::slice::from_ref(&(300..350)), read_to(200));
        assert_eq!(s.turn(Turn::Ack0, 1_000_010), [line(&record(3))]);
        s.placed(400..450);
        s.became(&[], read_to(450));
        // A NAK to the last one is told all the same.
        assert_eq!(
            s.turn(Turn::Nak, 1_000_020),
            [Action::Refused(record(3).len()), Action::Line(NO.to_vec())]
        );
        assert_eq!(
            s.turn(Turn::Ack0, 1_000_030),
            std::slice::from_ref(&signoff)
        );
        assert_eq!(
            s.turn(Turn::Ack0, 1_000_040),
            std::slice::from_ref(&signoff)
        );
        assert!(s.driven(2_000_000));
    }
    // A turn waits: the loss is its answer.
    let mut s = signed_on();
    assert_eq!(s.turn(Turn::Ack0, 1_000), []);
    assert_eq!(s.left(), [Action::Line(NO.to_vec())]);
    // The partner is back.
    let mut s = gone();
    assert_eq!(s.turn(Turn::Ack0, 1_000_000), [line(&record(1))]);
    assert_eq!(s.opened(false, 1_000_001), []);
    assert_eq!(s.record(SYN_NAK.to_vec()), []);
    assert_eq!(
        s.turn(Turn::Block(null(0x81)), 1_000_002),
        [Action::Line(NO.to_vec())]
    );
    assert_eq!(s.turn(Turn::Block(null(0x82)), 1_000_003), [signoff]);
    assert_eq!(s.turn(Turn::SohEnq, 1_000_004), [line(&NO)]);
    // The guest begins again.
    let mut s = gone();
    assert_eq!(
        s.turn(Turn::SohEnq, 1_000_000),
        [Action::Close, Action::Connect]
    );
    assert_eq!(s.opened(true, 1_000_001).len(), 1);
    assert_eq!(s.deadline(), Some(1_000_001 + IDLE));
    let mut s = gone();
    assert_eq!(s.reset(), [Action::Close]);
    assert!(!s.driven(1_000_000));
}

/// The same over the connection, closed in order or reset. Of no more than
/// [`WAITING`] records the operator is told at once; with more, once the
/// guest has read on, as no more is read from the connection before.
#[test]
fn a_partner_that_goes_leaves_its_records() {
    let more = u8::try_from(WAITING).unwrap() + 4;
    // Windows drops what it has of a connection that the partner resets, and
    // all came there only when the reader was quicker (both seen in CI).
    let broken = if cfg!(target_os = "linux") { more } else { 3 };
    let ways = [
        (3, false, false),
        (3, true, false),
        (more, false, false),
        (broken, false, true),
    ];
    for (count, reset, sends) in ways {
        let other = TcpListener::bind("127.0.0.1:0").unwrap();
        let (l, mut d, _, notes) = far_station(other.local_addr().unwrap());
        let mut p = partner_signed_on(&other, &l, &mut d, &notes);
        let sent: Vec<_> = (0..count)
            .map(|k| nje(0x80 | (k % 16), 0x9A, 0x80, &[k]))
            .collect();
        for r in &sent {
            p.send(&block(std::slice::from_ref(r)));
        }
        thread::sleep(Duration::from_millis(300));
        if reset {
            let s = socket2::SockRef::from(&p.s);
            s.set_linger(Some(Duration::ZERO)).unwrap();
        }
        drop(p);
        let lost = |wait| match notes.recv_timeout(wait) {
            Ok(Note::Lost(_)) => true,
            Ok(n) => panic!("{n:?}"),
            Err(_) => false,
        };
        let way = format!("{count} {reset} {sends}");
        let now = lost(Duration::from_millis(300));
        assert_eq!(now, usize::from(count) <= WAITING, "{way}");
        for r in &sent {
            if sends {
                transmit(&mut d, &i_record());
            } else {
                assert_eq!(write(&mut d, &DLE_ACK0), END);
            }
            let (status, mut got) = command(&mut d, 0x02, &[], 1012);
            assert_eq!((status, got.pop()), (END, Some(ETB)), "{way}");
            assert_eq!(got, *r, "{way}");
        }
        assert!(now || lost(Duration::from_secs(5)), "{way}");
        assert_eq!(write(&mut d, &DLE_ACK0), END);
        assert_eq!(read(&mut d), (END, NO.to_vec()), "{way}");
        assert_eq!(write(&mut d, &DLE_ACK0), END);
        let signoff = vec![DLE, STX, 0x90, 0x8F, 0xCF, 0xF0, 0xC2, 0, ETB];
        assert_eq!(read(&mut d), (END, signoff), "{way}");
        assert!(notes.try_recv().is_err(), "{way}: told once");
    }
}

/// The partner goes, this side's write breaks, and the guest signs off with
/// records unread: as after any signoff nothing is listened on.
#[test]
fn a_signoff_after_a_write_that_broke_ends_the_listening() {
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let (l, mut d, lport, notes) = far_station(other.local_addr().unwrap());
    let mut p = partner_signed_on(&other, &l, &mut d, &notes);
    for k in 0..2 * WAITING {
        p.send(&block(&[nje(0x80 | (k % 16) as u8, 0x9A, 0x80, &[1])]));
    }
    thread::sleep(Duration::from_millis(300));
    drop(p);
    let listens = || TcpStream::connect(("127.0.0.1", lport)).is_ok();
    // The write after the partner's reset breaks.
    until(|| {
        transmit(&mut d, &i_record());
        thread::sleep(Duration::from_millis(50));
        matches!(notes.try_recv(), Ok(Note::Lost(_)))
    });
    assert!(listens());
    transmit(&mut d, &SIGNOFF);
    until(|| !listens());
}

/// Both sides write before they read, short and long records in turn: none
/// waits for the other for good.
#[test]
fn two_sides_that_write_at_once_both_go_on() {
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let (l, mut d, _, notes) = far_station(other.local_addr().unwrap());
    let mut p = partner_signed_on(&other, &l, &mut d, &notes);
    narrow(&p);
    let (theirs, ours) = (mixed(400, 0), mixed(400, 1));
    let records = theirs.clone();
    let (done, all) = mpsc::channel();
    thread::spawn(move || {
        for r in records {
            p.send(&block(&[r]));
        }
        let mut got = Vec::new();
        while got.len() < 400 {
            got.extend(p.records());
        }
        done.send((got, p)).unwrap();
    });
    for r in &ours {
        transmit(&mut d, r);
    }
    assert_eq!(read_records(&mut d, theirs.len()), theirs);
    let (got, _p) = all.recv_timeout(Duration::from_secs(60)).unwrap();
    assert_eq!(got, ours);
    assert_eq!(notes.try_recv().ok(), None);
}

/// A partner that reads and sends keeps its link, also when more of its
/// records wait than may, while the guest writes and does not read.
#[test]
fn a_busy_partner_that_reads_keeps_the_link() {
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let (l, mut d, _, notes) = far_station(other.local_addr().unwrap());
    let mut p = partner_signed_on(&other, &l, &mut d, &notes);
    let (theirs, ours) = (mixed(1400, 0), mixed(1400, 1));
    assert!(theirs.iter().map(Vec::len).sum::<usize>() > MOST);
    let mut reads = Partner {
        s: p.s.try_clone().unwrap(),
    };
    let reader = thread::spawn(move || {
        let mut got = Vec::new();
        while got.len() < 1400 {
            got.extend(reads.records());
        }
        got
    });
    let records = theirs.clone();
    let sender = thread::spawn(move || {
        records.into_iter().for_each(|r| p.send(&block(&[r])));
        p
    });
    for r in &ours {
        transmit(&mut d, r);
    }
    assert!(read_records(&mut d, theirs.len()) == theirs);
    assert!(reader.join().unwrap() == ours);
    let _p = sender.join().unwrap();
    assert_eq!(notes.try_recv().ok(), None);
}

/// The guest writes to a partner that does not read, until the station
/// stands in its write.
fn write_until_stuck(l: &Line, d: &mut Ibm2703) {
    let record = nje(0x90, 0x9A, 0x80, &vec![0xC1; 60_000]);
    let mut stuck = false;
    for _ in 0..1000 {
        transmit(d, &record);
        stuck = l.unacted(Instant::now() + Duration::from_millis(300)) > 0;
        if stuck {
            break;
        }
    }
    assert!(stuck, "the partner's socket takes all");
}

/// A reset of the line closes the connection also while the station stands
/// in a write to a partner that does not read.
#[test]
fn a_reset_ends_a_write_to_a_partner_that_does_not_read() {
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let (l, mut d, _, notes) = far_station(other.local_addr().unwrap());
    let p = partner_signed_on(&other, &l, &mut d, &notes);
    narrow(&p);
    write_until_stuck(&l, &mut d);
    assert_eq!(notes.try_recv().ok(), None);
    d.reset();
    let lost = notes.recv_timeout(RESETTING + Duration::from_secs(5));
    assert_eq!(lost, Ok(Note::Lost("the line was reset".into())));
    assert_eq!(l.unacted(Instant::now() + Duration::from_secs(5)), 0);
    // Told once.
    let more = notes.recv_timeout(Duration::from_millis(300));
    assert!(more.is_err(), "{more:?}");
}

/// So does the program that drives the line no more, but not while every
/// CPU is stopped.
#[test]
fn a_dead_program_ends_a_write_to_a_partner_that_does_not_read() {
    use std::sync::atomic::{AtomicBool, Ordering};
    const LIMIT: Duration = Duration::from_millis(1500);
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let stopped = Arc::new(AtomicBool::new(true));
    let all = Arc::clone(&stopped);
    let times = Times {
        unused: LIMIT,
        ..Times::default()
    };
    let (l, mut d, lport, notes) =
        far_station_with(other.local_addr().unwrap(), times, move || {
            all.load(Ordering::Acquire)
        });
    let p = partner_signed_on(&other, &l, &mut d, &notes);
    narrow(&p);
    write_until_stuck(&l, &mut d);
    thread::sleep(2 * LIMIT);
    assert_eq!(notes.try_recv().ok(), None);
    stopped.store(false, Ordering::Release);
    let lost = notes.recv_timeout(LIMIT + Duration::from_secs(5));
    assert_eq!(lost, Ok(Note::Lost("no program drives the line".into())));
    // Nobody listens for a program that is gone, once its last turn is old.
    let end = Instant::now() + Duration::from_secs(15);
    while TcpStream::connect(("127.0.0.1", lport)).is_ok() {
        assert!(Instant::now() < end, "the station listens");
        thread::sleep(Duration::from_millis(100));
    }
}

/// A write that stands while a program drives the line is given up, also if
/// the partner sends nothing; the time does not run while every CPU is
/// stopped.
#[test]
fn a_write_that_stands_is_given_up() {
    use std::sync::atomic::{AtomicBool, Ordering};
    const LIMIT: Duration = Duration::from_secs(2);
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let stopped = Arc::new(AtomicBool::new(true));
    let all = Arc::clone(&stopped);
    let times = Times {
        standing: LIMIT,
        ..Times::default()
    };
    let (l, mut d, _, notes) = far_station_with(other.local_addr().unwrap(), times, move || {
        all.load(Ordering::Acquire)
    });
    let p = partner_signed_on(&other, &l, &mut d, &notes);
    narrow(&p);
    write_until_stuck(&l, &mut d);
    // The guest writes on: a host may take the rest of a write late, and then
    // the next one stands.
    let record = nje(0x90, 0x9A, 0x80, &vec![0xC1; 60_000]);
    let mut noted = |time| {
        let end = Instant::now() + time;
        loop {
            transmit(&mut d, &record);
            match notes.recv_timeout(Duration::from_millis(100)) {
                Ok(note) => return Some(note),
                Err(_) if Instant::now() >= end => return None,
                Err(_) => {}
            }
        }
    };
    assert_eq!(noted(2 * LIMIT), None);
    stopped.store(false, Ordering::Release);
    let why = "the partner has not read for 2 s";
    assert_eq!(
        noted(LIMIT + Duration::from_secs(20)),
        Some(Note::Lost(why.into()))
    );
}

/// A partner that reads slowly but on keeps the link, however long this side
/// has more to write.
#[test]
fn a_partner_that_reads_slowly_keeps_the_link() {
    const LIMIT: Duration = Duration::from_secs(2);
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    // From the start: one made small later takes nothing more, which a slow
    // reader is long about, until it has read what the large one holds.
    let buffer = socket2::SockRef::from(&other);
    buffer.set_recv_buffer_size(1 << 17).unwrap();
    let times = Times {
        standing: LIMIT,
        ..Times::default()
    };
    let (l, mut d, _, notes) = far_station_with(other.local_addr().unwrap(), times, move || false);
    let mut p = partner_signed_on(&other, &l, &mut d, &notes);
    write_until_stuck(&l, &mut d);
    let end = Instant::now() + 3 * LIMIT;
    let reads = thread::spawn(move || {
        p.s.set_read_timeout(Some(LIMIT)).unwrap();
        let mut buf = vec![0; 1 << 15];
        while Instant::now() < end {
            p.s.read_exact(&mut buf).unwrap();
            thread::sleep(Duration::from_millis(100));
        }
        p
    });
    let record = nje(0x90, 0x9A, 0x80, &vec![0xC1; 60_000]);
    while Instant::now() < end {
        transmit(&mut d, &record);
        let _ = l.unacted(Instant::now() + Duration::from_millis(50));
    }
    let _p = reads.join().unwrap();
    assert_eq!(notes.try_recv().ok(), None);
}

/// Connections that send no OPEN are closed for the ones that come, and the
/// partner that sends one has the link.
#[test]
fn silent_connections_do_not_keep_the_partner_out() {
    let nobody = "127.0.0.1:1".parse().unwrap();
    let (l, mut d, lport, notes) = far_station(nobody);
    until(|| l.connected());
    assert_eq!(command(&mut d, 0x27, &[], 1).0, END);
    assert_eq!(write(&mut d, &[SOH, ENQ]), END);
    let next = || notes.recv_timeout(Duration::from_secs(5)).unwrap();
    // Not while this side still calls: then an OPEN gets NAK.
    let (mut listening, mut called) = (false, false);
    while !listening || !called {
        match next() {
            Note::Listening => listening = true,
            Note::Unreachable(_) => called = true,
            _ => {}
        }
    }
    let silent: Vec<TcpStream> = (0..=OPENINGS)
        .map(|_| TcpStream::connect(("127.0.0.1", lport)).unwrap())
        .collect();
    let first = silent[0].local_addr().unwrap();
    loop {
        if let Note::Silent(from, _) = next() {
            assert_eq!(from, first);
            break;
        }
    }
    let wait = Some(Duration::from_secs(5));
    silent[0].set_read_timeout(wait).unwrap();
    assert_eq!((&silent[0]).read(&mut [0]).unwrap(), 0);
    let mut partner = TcpStream::connect(("127.0.0.1", lport)).unwrap();
    let open = Control {
        kind: Kind::Open,
        rhost: n("THERE"),
        rip: [127, 0, 0, 1],
        ohost: n("HERE"),
        oip: [127, 0, 0, 1],
        reason: 0,
    };
    partner.write_all(&open.encode()).unwrap();
    partner.set_read_timeout(wait).unwrap();
    let mut answer = [0; CONTROL];
    partner.read_exact(&mut answer).unwrap();
    assert_eq!(Control::decode(&answer).unwrap().kind, Kind::Ack);
}

/// A connection that this side takes for lost is closed: its partner is not
/// left on a link that nobody reads.
#[test]
fn a_lost_connection_is_closed() {
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let (l, mut d, _, notes) = far_station(other.local_addr().unwrap());
    let mut p = partner_signed_on(&other, &l, &mut d, &notes);
    p.send(&[0; HEADER]);
    let lost = notes.recv_timeout(Duration::from_secs(5));
    assert_eq!(lost, Ok(Note::Lost("a block of length 0".into())));
    let wait = Some(Duration::from_secs(5));
    p.s.set_read_timeout(wait).unwrap();
    assert_eq!(p.s.read(&mut [0]).unwrap(), 0);
}

/// The records refused one after the other: the first is told by itself, the
/// others by their count at the latest when the connection is lost.
#[test]
fn many_refused_records_are_told_together() {
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let (l, mut d, _, notes) = far_station(other.local_addr().unwrap());
    let mut p = partner_signed_on(&other, &l, &mut d, &notes);
    let sent = mixed(6, 0);
    let short = |k: usize| &sent[2 * k];
    assert_eq!(write(&mut d, &DLE_ACK0), END);
    for k in 0..3 {
        p.send(&block(&[short(k).clone()]));
        assert_eq!(read(&mut d), (END, [&short(k)[..], &[ETB]].concat()));
        assert_eq!(write(&mut d, &[NAK]), END);
    }
    assert_eq!(l.unacted(Instant::now() + Duration::from_secs(5)), 0);
    drop(p);
    let next = || notes.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(next(), Note::RecordRefused(short(0).len()));
    assert_eq!(next(), Note::MoreRefused(2));
    assert!(matches!(next(), Note::Lost(_)));
}

/// What the operator has not been told of when the run ends is told once.
#[test]
fn the_end_of_the_run_tells_of_the_refused_records() {
    let refused = Arc::new(Mutex::new(Seldom::new(REFUSED_EVERY)));
    let untold = Untold {
        endpoint: Endpoint {
            bind: "127.0.0.1".parse().unwrap(),
            lport: 1175,
            partner: "127.0.0.1:2175".parse().unwrap(),
            lnode: n("HERE"),
            rnode: n("THERE"),
        },
        refused: Arc::clone(&refused),
    };
    let now = Instant::now();
    assert!(refused.lock().unwrap().tells(now));
    assert_eq!(untold.text(), None);
    assert!(!refused.lock().unwrap().tells(now));
    let text = untold.text().unwrap();
    assert!(text.contains("refused 1 more record from"), "{text}");
    assert_eq!(untold.text(), None);
}
