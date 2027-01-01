//! The `rate` events (openapi.yaml, `/events`): once a second while a
//! stream subscribes to them, the CPUs' instructions a second, from the
//! counts the CPC serves; none for a stream of other topics. With the
//! CPC's counters of D249 Q2 the CPUs' utilization and the image's I/O
//! rate too, which the image shows as well. The host's processors in use
//! (`getHost`'s `cpu_busy`, D249 Q5) from the same sampler.

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use common::*;
use ferrite_se_api::{CpuAddress, EventType, Host, ServerFrame};
use serde_json::json;

const CPC: &str = "/api/v1/cpcs/TEST";
const IMAGE: &str = "/api/v1/cpcs/TEST/images/TEST";

#[test]
fn the_rate_of_the_cpus_once_a_second() {
    let (fake, _events) = Fake::new();
    let se = se_with("rate", &[], Some(Arc::clone(&fake)));
    let mut s = se.stream();
    s.send(&json!({"type": "subscribe", "topics": ["rate"]}));
    let ServerFrame::Subscribed(_) = s.frame() else {
        panic!()
    };
    // The fake's CPU stands still at 1234 instructions.
    let began = Instant::now();
    let first = s.event();
    assert_eq!(
        (first.kind.clone(), first.cpc.as_str()),
        (EventType::Rate, "TEST")
    );
    let rates = first.rates.unwrap();
    assert_eq!(rates.len(), 1);
    assert_eq!(
        (rates[0].cpu, rates[0].mips),
        (Some(CpuAddress(0)), Some(0.0))
    );
    // A CPC without the counters of D249 Q2: no utilization, no I/O rate.
    assert_eq!((rates[0].utilization, first.io_rate), (None, None));
    // Two reads a second apart: the first only begins the count.
    assert!(
        began.elapsed() >= Duration::from_millis(900),
        "{:?}",
        began.elapsed()
    );
    // It counts on: a rate above nought follows.
    fake.cpu.lock().unwrap().instructions = Some(1234 + 50_000_000);
    let mips = until(&mut s, |e| {
        let mips = e.rates.as_ref()?.first()?.mips?;
        (mips > 0.0).then_some(mips)
    });
    assert!(mips > 1.0, "{mips}");
}

#[test]
fn no_rate_for_a_stream_of_other_topics() {
    let (fake, _events) = Fake::new();
    let se = se_with("rate-not", &[], Some(Arc::clone(&fake)));
    let mut s = se.stream();
    s.send(&json!({"type": "subscribe", "topics": ["status", "rate"]}));
    let ServerFrame::Subscribed(_) = s.frame() else {
        panic!()
    };
    until(&mut s, |e| e.rates.clone());
    // Subscribed again without `rate`: the next event is the status of
    // a CPU that starts, not a rate. A rate sent before the SE took the
    // `subscribe` may come before its `subscribed`.
    s.send(&json!({"type": "subscribe", "topics": ["status"]}));
    while !matches!(s.frame(), ServerFrame::Subscribed(_)) {}
    std::thread::sleep(Duration::from_millis(2500));
    fake.run();
    let next = s.event();
    assert_eq!(next.kind, EventType::Status, "{next:?}");
}

#[test]
fn the_utilization_and_the_io_rate_from_the_cpc_s_counters() {
    let (fake, _events) = Fake::new();
    fake.counting.store(true, Ordering::SeqCst);
    fake.devices.lock().unwrap()[1].starts = Some(7);
    let se = se_with("measures", &[], Some(Arc::clone(&fake)));
    let mut s = se.stream();
    s.send(&json!({"type": "subscribe", "topics": ["rate"]}));
    let ServerFrame::Subscribed(_) = s.frame() else {
        panic!()
    };
    // Each status a second on the fake's clock, its CPU busy half of it,
    // a thousand starts: 50 % and 1000 a second, between any two.
    let (utilization, io_rate) = until(&mut s, |e| {
        Some((e.rates.as_ref()?.first()?.utilization?, e.io_rate?))
    });
    assert_eq!((utilization, io_rate), (50.0, 1000.0));
    // The image shows them, with the counters of its last status, the
    // n-th (the sampler may ask for another before the test reads n).
    let image = se.get(IMAGE).body;
    assert_eq!(image["cpus"][0]["utilization"], 50.0);
    assert_eq!(image["io_rate"], 1000.0);
    let n = image["elapsed_ms"].as_u64().expect("elapsed_ms") / 1000;
    assert!(
        n >= 2 && n <= fake.statuses.load(Ordering::SeqCst),
        "{image}"
    );
    assert_eq!(image["elapsed_ms"], n * 1000, "{image}");
    assert_eq!(image["io_starts"], n * 1000);
    assert_eq!(image["cpus"][0]["busy_ms"], n * 500);
    // So do its CPU and the device that counts its starts.
    let cpu = se.get(&format!("{IMAGE}/cpus/0")).body;
    assert_eq!(cpu["utilization"], 50.0, "{cpu}");
    assert_eq!(se.get(&format!("{CPC}/devices/00C")).body["starts"], 7);
    assert!(
        se.get(&format!("{CPC}/devices/180"))
            .body
            .get("starts")
            .is_none()
    );
}

/// The highest rates as the CPC keeps them (D277), and none from one that
/// keeps none.
#[test]
fn the_highest_rates_of_the_cpc() {
    let (fake, _events) = Fake::new();
    let se = se_with("highest", &[], Some(Arc::clone(&fake)));
    assert!(se.get(IMAGE).body.get("highest_rates").is_none());
    let peak = |count, at| {
        Some(ferrite_control::Peak {
            count,
            interval_ns: 1_000_000_000,
            at,
        })
    };
    let keep = |instructions, io_starts| {
        *fake.highest.lock().unwrap() = Some(ferrite_control::Highest {
            instructions,
            io_starts,
        });
    };
    keep(None, None);
    assert_eq!(se.get(IMAGE).body["highest_rates"], json!({}));
    keep(peak(45_312_400, 1_798_812_131), peak(812, 1_798_812_220));
    assert_eq!(
        se.get(IMAGE).body["highest_rates"],
        json!({
            "mips": 45.312, "mips_at": "2027-01-01T14:02:11Z",
            "io_rate": 812.0, "io_rate_at": "2027-01-01T14:03:40Z",
        })
    );
}

/// `getHost`: what the host tells, of the schema's kinds and ranges; its
/// values are the host's own, so none is held. The processors and the
/// memory are there from the SE's start, `cpu_busy` from its first sample
/// second.
#[test]
fn the_host_and_its_processors_in_use() {
    let se = se_with("host", &[], None);
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut first = true;
    let host = loop {
        let r = se.get("/api/v1/host");
        assert_eq!(r.status(), 200);
        let host: Host = serde_json::from_value(r.body.clone()).unwrap();
        if std::mem::take(&mut first) && sysinfo::IS_SUPPORTED_SYSTEM {
            assert!(host.processors.is_some(), "from the start");
            assert!(host.memory.is_some(), "from the start");
        }
        // Nothing beyond the schema's members (no path, user or
        // environment).
        let keys = [
            "name",
            "os",
            "arch",
            "processors",
            "memory",
            "load",
            "cpu_busy",
            "uptime_s",
            "file_systems",
        ];
        for key in r.body.as_object().unwrap().keys() {
            assert!(keys.contains(&key.as_str()), "{key}");
        }
        if host.cpu_busy.is_some() || Instant::now() > deadline {
            break host;
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    let busy = host
        .cpu_busy
        .expect("the processors in use after the first sample second");
    assert!((0.0..=100.0).contains(&busy));
    if let Some(p) = &host.processors {
        assert!(p.logical >= 1);
    }
    if let Some(m) = &host.memory {
        assert!(m.available <= m.total);
    }
    for f in host.file_systems.iter().flatten() {
        assert_eq!(f.holds, "cpc");
        assert!(f.available <= f.total);
    }
}
