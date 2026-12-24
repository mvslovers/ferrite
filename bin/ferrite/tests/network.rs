//! The settings of a network of `emio.toml` and the warnings of CTCI
//! devices (D73).

use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::mpsc::channel;
use std::time::Duration;

use ferrite::{NOTICE_EVERY, nat_config, notice};
use ferrite_cpc::Input;
use ferrite_host::nat::{Forward, Protocol};
use ferrite_se::config::Network;

fn network(guest: &str, host: &str) -> Network {
    Network {
        guest: guest.into(),
        host: host.into(),
        ..Network::default()
    }
}

#[test]
fn the_settings_of_a_network() {
    let mut n = network("192.168.200.1", "192.168.200.2");
    n.forward = vec!["tcp:2121:21".into(), "udp:0.0.0.0:7777:7".into()];
    n.dns = Some("10.0.0.53".into());
    n.mtu = Some(9000);
    let c = nat_config(&n).unwrap();
    assert_eq!(c.guest, Ipv4Addr::new(192, 168, 200, 1));
    assert_eq!(c.host, Ipv4Addr::new(192, 168, 200, 2));
    assert_eq!(
        c.forwards,
        [
            Forward {
                protocol: Protocol::Tcp,
                bind: Ipv4Addr::LOCALHOST,
                port: 2121,
                guest_port: 21
            },
            Forward {
                protocol: Protocol::Udp,
                bind: Ipv4Addr::UNSPECIFIED,
                port: 7777,
                guest_port: 7
            }
        ]
    );
    assert_eq!(
        c.dns,
        Some(SocketAddrV4::new(Ipv4Addr::new(10, 0, 0, 53), 53))
    );
    assert_eq!(c.mtu, 9000);
    n.dns = Some("10.0.0.53:5353".into());
    assert_eq!(
        nat_config(&n).unwrap().dns,
        Some("10.0.0.53:5353".parse().unwrap())
    );
    // The defaults.
    let c = nat_config(&network("10.1.1.1", "10.1.1.2")).unwrap();
    assert_eq!((c.mtu, c.forwards.len()), (1500, 0));
    assert_eq!(c.dns, ferrite_host::nat::host_name_server());
}

#[test]
fn settings_that_are_not_valid() {
    let bad = |n: Network, why: &str| {
        let e = nat_config(&n).unwrap_err();
        assert!(e.contains(why), "{e}");
    };
    bad(
        network("192.168.200.1", "192.168.200.1"),
        "the same address",
    );
    bad(
        network("host", "192.168.200.1"),
        "guest \"host\" is not an IPv4",
    );
    bad(
        network("192.168.200.1", "::1"),
        "host \"::1\" is not an IPv4",
    );
    let mut n = network("192.168.200.1", "192.168.200.2");
    n.forward = vec!["tcp:21".into()];
    bad(n, "forward \"tcp:21\"");
    let mut n = network("192.168.200.1", "192.168.200.2");
    n.dns = Some("name.server".into());
    bad(n, "dns \"name.server\"");
    for mtu in [67, 20471] {
        let mut n = network("192.168.200.1", "192.168.200.2");
        n.mtu = Some(mtu);
        bad(n, "is not 68 to 20470");
    }
    for mtu in [68, 20470] {
        let mut n = network("192.168.200.1", "192.168.200.2");
        n.mtu = Some(mtu);
        assert_eq!(nat_config(&n).unwrap().mtu, usize::from(mtu));
    }
}

#[test]
fn a_devices_warnings_come_once_in_a_while() {
    assert_eq!(NOTICE_EVERY, Duration::from_secs(10));
    let every = Duration::from_millis(300);
    let (tx, rx) = channel();
    let report = notice(tx, every);
    let texts = |rx: &std::sync::mpsc::Receiver<Input>| -> Vec<(u16, String)> {
        rx.try_iter()
            .map(|i| match i {
                Input::Notice { device, text } => (device, text),
                other => panic!("{other:?}"),
            })
            .collect()
    };
    report(0x501, "first".into());
    report(0x501, "second".into());
    report(0x501, "third".into());
    report(0x500, "other device".into());
    assert_eq!(
        texts(&rx),
        [(0x501, "first".into()), (0x500, "other device".into())]
    );
    std::thread::sleep(every + Duration::from_millis(50));
    report(0x501, "later".into());
    report(0x500, "again".into());
    assert_eq!(
        texts(&rx),
        [
            (0x501, "later (2 more not shown)".into()),
            (0x500, "again".into())
        ]
    );
}
