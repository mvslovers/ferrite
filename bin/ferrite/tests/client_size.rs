//! FE0504W, when a TN3270 client smaller than the IOCP's model of its
//! display connects, or a dynamic one whose size the display cannot take
//! (D167 Q5); FE0511I, when its display has no extended attributes (D256).

use std::time::Duration;

use ferrite::{client_size, unattributed};
use ferrite_devices::ds3270::Model;
use ferrite_host::server::{Client, Reply, Unattributed, Why};

#[test]
fn the_operator_is_told_of_a_smaller_or_unusable_client() {
    assert_eq!(
        client_size(0x010, Client::Model(2), Model::M4).to_string(),
        "FE0504W 010: the client is 24x80 (a 3278 model 2), the IOCP's model 4 43x80: the \
         display takes the client's size; a program that writes 43x80 screens gets operation \
         check"
    );
    assert_eq!(
        client_size(0x0C0, Client::Dynamic(Some((40, 100))), Model::M4).to_string(),
        "FE0504W 0C0: the client is 40x100 (IBM-DYNAMIC), the IOCP's model 4 43x80: the \
         display takes the client's size; a program that writes 43x80 screens gets operation \
         check"
    );
    assert_eq!(
        client_size(0x0C1, Client::Dynamic(None), Model::M2).to_string(),
        "FE0504W 0C1: the client IBM-DYNAMIC gave no size within 5 seconds: the display takes \
         the IOCP's model 2, 24x80"
    );
    assert_eq!(
        client_size(0x0C2, Client::Dynamic(Some((200, 100))), Model::M4).to_string(),
        "FE0504W 0C2: the client IBM-DYNAMIC is 200x100, more than 16384 positions: the \
         display takes the IOCP's model 4, 43x80"
    );
    assert!(
        client_size(0x0C3, Client::Dynamic(Some((20, 80))), Model::M2)
            .to_string()
            .contains("is 20x80, fewer than 24x80:")
    );
}

#[test]
fn the_operator_is_told_why_a_display_has_no_extended_attributes() {
    let line = |terminal_type: &str, extended, why| {
        let client = Unattributed {
            terminal_type: terminal_type.into(),
            extended,
            why,
        };
        unattributed(Some(0x0C0), &client).to_string()
    };
    let reply = |codes: &[u8], rest, length| Reply {
        codes: codes.to_vec(),
        rest,
        length,
    };
    let time = Duration::from_secs(2);
    let silent = |received, part| Why::Silent {
        time,
        received,
        part,
    };
    assert_eq!(
        line("IBM-3279-4-E", true, silent(vec![], 0)),
        "FE0511I 0C0: the display has no color or highlighting: the client IBM-3279-4-E (TN3270E) \
         did not answer the query within 2 seconds (received: nothing)"
    );
    assert_eq!(
        line("IBM-3278-2", false, silent(vec![vec![0x7D, 0x40, 0x40]], 9)),
        "FE0511I 0C0: the display has no color or highlighting: the client IBM-3278-2 (TN3270) \
         did not answer the query within 2 seconds (received: a record X'7D4040', 9 bytes of a \
         record without its end)"
    );
    // Summary and Usable Area, whole and with a rest.
    let two = [0x80, 0x81];
    assert_eq!(
        line("IBM-3278-2", false, Why::Unnamed(reply(&two, 0, 9))),
        "FE0511I 0C0: the display has no color or highlighting: the client IBM-3278-2 (TN3270) \
         names neither in its query reply (X'80' X'81')"
    );
    let after = Duration::from_millis(3420);
    let late = |named, rest| Why::Late {
        after,
        named,
        reply: reply(&two, rest, 14),
    };
    assert_eq!(
        line("IBM-3278-2", true, late(false, 5)),
        "FE0511I 0C0: the display still has no color or highlighting: neither is in the late \
         query reply of the client IBM-3278-2 (TN3270E), 3.4 seconds after the query (X'80' \
         X'81', then 5 bytes not understood)"
    );
    assert_eq!(
        line("IBM-3279-2", false, late(true, 0)),
        "FE0511I 0C0: the display has color and highlighting from now on: a late query reply of \
         the client IBM-3279-2 (TN3270), 3.4 seconds after the query (X'80' X'81')"
    );
    assert_eq!(
        line("IBM-DYNAMIC", false, late(true, 0)),
        "FE0511I 0C0: the display has color and highlighting from now on, and keeps its size: a \
         late query reply of the client IBM-DYNAMIC (TN3270), 3.4 seconds after the query \
         (X'80' X'81')"
    );
    assert!(
        line("IBM-3278-2", false, Why::Unnamed(reply(&[], 2, 3)))
            .ends_with("in its query reply (3 bytes, not understood)")
    );
    // Sixteen codes at most.
    let all: Vec<u8> = (0..=255).collect();
    let long = line("IBM-3278-2", false, Why::Unnamed(reply(&all, 0, 1025)));
    assert!(long.ends_with(" X'0E' X'0F' and 240 more)"), "{long}");
    assert!(long.len() < 300, "{long}");
    assert_eq!(
        line("IBM-3277-2", false, Why::NotAsked),
        "FE0511I 0C0: the display has no color or highlighting: the client IBM-3277-2 (TN3270) is \
         of a terminal type that is not asked what it can show"
    );
    assert_eq!(
        line("IBM-3279-4", false, Why::Closed),
        "FE0511I 0C0: the client IBM-3279-4 (TN3270) closed the connection after the server's \
         query"
    );
    assert_eq!(
        line("IBM-3279-4", false, Why::Ended("not a record".into())),
        "FE0511I 0C0: the connection of the client IBM-3279-4 (TN3270) ended after the server's \
         query: not a record"
    );
    let client = Unattributed {
        terminal_type: "IBM-3279-4".into(),
        extended: true,
        why: Why::Closed,
    };
    assert_eq!(
        unattributed(None, &client).to_string(),
        "FE0511I the client IBM-3279-4 (TN3270E) closed the connection after the server's query"
    );
}
