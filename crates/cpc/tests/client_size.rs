//! A TN3270 client's size (D167): the display takes it, and the service
//! element hears of a client smaller than the IOCP's model and of a
//! dynamic client whose size the display cannot take; any other client
//! connects silently.

use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::channel;
use std::time::Duration;

use ferrite_arch_s370::ChannelType;
use ferrite_cpc::{Input, Machine, Request, client_size, host_tod};
use ferrite_devices::display::ControlUnit;
use ferrite_devices::ds3270::{Model, reply_attributes};
use ferrite_host::outbox;
use ferrite_host::server::{Client, Event, Reply, Unattributed, Why};
use ferrite_mem::MainStorage;

/// What `next` gives after `client` connects to a display 010 of the
/// IOCP's `display`, and an operator's line after it.
fn connect(client: Client, display: Model) -> Option<Request> {
    let (events, inputs) = channel();
    let mut m = Machine::new(
        1,
        0,
        ferrite_arch_s370::S370_STANDARD_FACILITIES,
        host_tod(),
        MainStorage::new(64 * 1024),
        events.clone(),
    );
    m.attach_display(
        0x010,
        ChannelType::BlockMultiplexer,
        ControlUnit::B,
        display,
    );
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (outbox, _unread) = outbox::outbox();
    events
        .send(Input::Session(Event::Connected {
            device: 0x010,
            name: "010".into(),
            group: None,
            client,
            attributes: None,
            outbound: outbox::Client::new(outbox, stream),
        }))
        .unwrap();
    events.send(Input::Operator("status".into())).unwrap();
    m.next(&inputs, &[false])
}

/// A client without extended attributes is a request for the operator, as
/// the server tells it (D256).
#[test]
fn a_client_without_attributes_is_reported() {
    let (events, inputs) = channel();
    let mut m = Machine::new(
        1,
        0,
        ferrite_arch_s370::S370_STANDARD_FACILITIES,
        host_tod(),
        MainStorage::new(64 * 1024),
        events.clone(),
    );
    let client = Unattributed {
        terminal_type: "IBM-3277-2".into(),
        extended: false,
        why: Why::NotAsked,
    };
    events
        .send(Input::Session(Event::Unattributed {
            device: Some(0x010),
            client: client.clone(),
        }))
        .unwrap();
    assert_eq!(
        m.next(&inputs, &[false]),
        Some(Request::Unattributed {
            device: Some(0x010),
            client
        })
    );
}

/// A late reply that names extended attributes gives them to the display,
/// but not on a B unit, where nothing is told of it either (D280). The size
/// of the same client is told once a minute.
#[test]
fn a_late_reply_is_for_a_d_unit() {
    let reply = [0x88, 0, 7, 0x81, 0x87, 1, 0xF1, 0xF1];
    let attributes = reply_attributes(&reply).unwrap();
    for unit in [ControlUnit::B, ControlUnit::D] {
        let (events, _inputs) = channel();
        let mut m = Machine::new(
            1,
            0,
            ferrite_arch_s370::S370_STANDARD_FACILITIES,
            host_tod(),
            MainStorage::new(64 * 1024),
            events,
        );
        m.attach_display(0x010, ChannelType::BlockMultiplexer, unit, Model::M4);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        for first in [true, false] {
            let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let (outbox, _unread) = outbox::outbox();
            let told = m.handle(Event::Connected {
                device: 0x010,
                name: "010".into(),
                group: None,
                client: Client::Model(2),
                attributes: None,
                outbound: outbox::Client::new(outbox, stream),
            });
            assert_eq!(told.is_some(), first);
        }
        let told = m.handle(Event::Attributes {
            device: 0x010,
            attributes: attributes.clone(),
        });
        assert_eq!(told, None);
        assert_eq!(m.connected(0x010), Some(true));
        let late = |named| Event::Unattributed {
            device: Some(0x010),
            client: Unattributed {
                terminal_type: "IBM-3279-2".into(),
                extended: false,
                why: Why::Late {
                    after: Duration::from_secs(3),
                    named,
                    reply: Reply {
                        codes: vec![0x87],
                        rest: 0,
                        length: reply.len(),
                    },
                },
            },
        };
        assert_eq!(m.handle(late(true)).is_some(), unit == ControlUnit::D);
        assert!(m.handle(late(false)).is_some());
    }
}

#[test]
fn a_smaller_or_unusable_client_is_reported() {
    let told = |client, display| {
        Some(Request::ClientSize {
            device: 0x010,
            client,
            display,
        })
    };
    let silent = Some(Request::Command("status".into()));
    // Smaller than the IOCP's model: in rows (2 on 4), in columns (4 on
    // 5), in both (5 on a dynamic size).
    for (client, display) in [
        (Client::Model(2), Model::M4),
        (Client::Model(4), Model::M5),
        (Client::Model(5), Model::M4),
        (Client::Dynamic(Some((40, 100))), Model::M4),
    ] {
        assert_eq!(
            connect(client, display),
            told(client, display),
            "{client:?}"
        );
    }
    // A dynamic client without a usable size.
    for client in [
        Client::Dynamic(None),
        Client::Dynamic(Some((128, 129))),
        Client::Dynamic(Some((23, 80))),
    ] {
        assert_eq!(connect(client, Model::M2), told(client, Model::M2));
    }
    // The same size or a larger one: no report, the operator's line
    // comes next.
    for (client, display) in [
        (Client::Model(4), Model::M4),
        (Client::Model(4), Model::M2),
        (Client::Model(5), Model::M2),
        (Client::Dynamic(Some((62, 160))), Model::M4),
    ] {
        assert_eq!(connect(client, display), silent, "{client:?}");
    }
}

#[test]
fn the_size_a_display_takes() {
    assert_eq!(client_size(Client::Model(3), Model::M2), ((32, 80), false));
    assert_eq!(client_size(Client::Model(2), Model::M4), ((24, 80), true));
    assert_eq!(client_size(Client::Model(7), Model::M2), ((24, 80), false));
    assert_eq!(
        client_size(Client::Dynamic(Some((62, 160))), Model::M2),
        ((62, 160), false)
    );
    assert_eq!(
        client_size(Client::Dynamic(None), Model::M4),
        ((43, 80), true)
    );
    assert_eq!(
        client_size(Client::Dynamic(Some((200, 100))), Model::M5),
        ((27, 132), true)
    );
}
