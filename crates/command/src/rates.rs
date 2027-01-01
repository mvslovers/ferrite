//! `maxrates` (D277): the highest rates since the power-on reset, which the
//! CPC keeps and its status gives.

use ferrite_control::{OrderKind, Peak, ReplyKind};
use jiff::{Timestamp, tz::TimeZone};

use crate::console::Orders;

/// A highest rate as the command shows it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reached {
    /// Millions of instructions, or starts of devices, a second.
    pub rate: f64,
    /// The end of its second, in seconds since 1970.
    pub at: u64,
}

/// `maxrates`, by the CPC's status.
pub fn max_rates(cpc: &mut dyn Orders) -> Result<String, String> {
    let highest = match cpc.order(OrderKind::Status)? {
        ReplyKind::Status { highest, .. } => highest,
        other => return Err(format!("maxrates: the CPC replied {other:?}")),
    };
    let highest = highest.ok_or(NOT_KEPT)?;
    let reached = |p: Option<Peak>, unit: f64| {
        p.map(|p| Reached {
            rate: p.per_second() / unit,
            at: p.at,
        })
    };
    Ok(text(
        reached(highest.instructions, 1e6),
        reached(highest.io_starts, 1.0),
        &TimeZone::system(),
    ))
}

/// Why there are none. No promise for the next power-on reset: the host may
/// have no thread then either.
pub const NOT_KEPT: &str = "maxrates: this CPC keeps no highest rates: its process is of a version before 1.3.0, or the host gave it no thread to measure them";

/// FE0324I's text, the times in the host's time zone.
pub fn local_text(mips: Option<Reached>, io: Option<Reached>) -> String {
    text(mips, io, &TimeZone::system())
}

fn text(mips: Option<Reached>, io: Option<Reached>, zone: &TimeZone) -> String {
    let line = |r: Option<Reached>, what: String, none: &str| match r {
        Some(r) => format!("{what:<32}{}", stamp(r.at, zone)),
        None => none.to_owned(),
    };
    let rate = |r: Option<Reached>| r.map_or(0.0, |r| r.rate);
    format!(
        "highest rates since the power-on reset, each over one second:\n{}\n{}",
        line(
            mips,
            format!("{:.3} million/s", rate(mips)),
            "no instructions yet"
        ),
        line(io, format!("{:.1} io/s", rate(io)), "no I/O yet"),
    )
}

/// A time with its zone's offset, as a person reads it.
fn stamp(at: u64, zone: &TimeZone) -> String {
    i64::try_from(at)
        .ok()
        .and_then(|s| Timestamp::from_second(s).ok())
        .unwrap_or_default()
        .to_zoned(zone.clone())
        .strftime("%Y-%m-%d %H:%M:%S %:z")
        .to_string()
}

/// A time of the SE API (RFC 3339) in seconds since 1970.
pub fn seconds(time: &str) -> Option<u64> {
    let t: Timestamp = time.parse().ok()?;
    u64::try_from(t.as_second()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrite_control::Highest;

    struct Kept(Option<Highest>);

    impl Orders for Kept {
        fn cpus(&self) -> u16 {
            1
        }

        fn order(&mut self, kind: OrderKind) -> Result<ReplyKind, String> {
            assert_eq!(kind, OrderKind::Status);
            Ok(ReplyKind::Status {
                cpus: Vec::new(),
                steps: 0,
                host_ns: None,
                io_starts: None,
                highest: self.0,
            })
        }
    }

    #[test]
    fn the_rates_with_their_times() {
        let zone = TimeZone::fixed(jiff::tz::offset(1));
        let at = seconds("2027-01-01T14:02:11Z").unwrap();
        let of = |rate, at| Some(Reached { rate, at });
        assert_eq!(
            text(of(45.3124, at), of(812.44, at + 89), &zone),
            "highest rates since the power-on reset, each over one second:\n\
             45.312 million/s                2027-01-01 15:02:11 +01:00\n\
             812.4 io/s                      2027-01-01 15:03:40 +01:00"
        );
        assert_eq!(
            text(of(0.0006, at), None, &zone).lines().last(),
            Some("no I/O yet")
        );
    }

    /// Over the interval as it was; and a CPC that keeps none says so.
    #[test]
    fn from_the_status() {
        let peak = |count, interval_ns| {
            Some(Peak {
                count,
                interval_ns,
                at: 0,
            })
        };
        let highest = Highest {
            instructions: peak(3_000_000, 2_000_000_000),
            io_starts: peak(25, 2_000_000_000),
        };
        let shown = max_rates(&mut Kept(Some(highest))).unwrap();
        assert!(shown.contains("\n1.500 million/s "), "{shown}");
        assert!(shown.contains("\n12.5 io/s "), "{shown}");
        let none = max_rates(&mut Kept(Some(Highest::default()))).unwrap();
        assert!(
            none.ends_with("\nno instructions yet\nno I/O yet"),
            "{none}"
        );
        assert_eq!(max_rates(&mut Kept(None)), Err(NOT_KEPT.into()));
    }
}
