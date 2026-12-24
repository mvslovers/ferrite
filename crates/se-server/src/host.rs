//! The host the SE runs on (`getHost`, D249 Q5): what sysinfo tells of
//! its system, never a process list, a path, a user or the environment,
//! and the space of the CPC directory's file system.
//!
//! One [`System`] in the sampler ([`crate::events::sample`]) reads the
//! host's processors and memory at the SE's start and refreshes them each
//! sample second, so that both are there from the start and the
//! processors' use, which needs two refreshes an interval apart, from the
//! first sample second on. The file system of the CPC directory is read
//! at a request ([`ferrite_system::space`]). A directory on a network file
//! system whose server is gone holds the request up, as it holds up every
//! read of the CPC's files; the sampler's lock is not held through it
//! ([`Sampler::sampled`]).

use std::path::{Path, PathBuf};

use ferrite_se_api as api;
use ferrite_system::space;
use sysinfo::{CpuRefreshKind, MemoryRefreshKind, RefreshKind, System};

/// The host's processors and memory as the sampler refreshes them.
pub(crate) struct Sampler {
    system: System,
    /// The refreshes so far, up to two: the processors' use needs two.
    refreshed: u8,
}

impl Sampler {
    /// A sampler that has read the processors and the memory once, at the
    /// SE's start: their use comes with the first [`Sampler::tick`].
    pub(crate) fn new() -> Self {
        Self {
            system: System::new_with_specifics(refresh()),
            refreshed: 1,
        }
    }

    /// Refreshes the processors' use and the memory (a sample second).
    pub(crate) fn tick(&mut self) {
        self.system.refresh_specifics(refresh());
        self.refreshed = self.refreshed.saturating_add(1).min(2);
    }

    /// What the sampler holds of the host: its processors, its memory and
    /// the use of its processors over the last sample second. Taken under
    /// the sampler's lock, which [`host`] does not need, so that a slow
    /// file system holds up no sample.
    pub(crate) fn sampled(&self) -> Sampled {
        let logical = self.system.cpus().len() as u64;
        let processors = (logical > 0).then(|| api::HostProcessors {
            logical,
            physical: System::physical_core_count().map(|n| n as u64),
        });
        let total = self.system.total_memory();
        let memory = (total > 0).then(|| api::HostMemory {
            total,
            available: self.system.available_memory().min(total),
        });
        let busy =
            (self.refreshed >= 2 && logical > 0).then(|| percent(self.system.global_cpu_usage()));
        (processors, memory, busy)
    }
}

/// What a refresh of the sampler reads: the processors and their use, and
/// the memory; never a process.
fn refresh() -> RefreshKind {
    RefreshKind::nothing()
        .with_cpu(CpuRefreshKind::nothing().with_cpu_usage())
        .with_memory(MemoryRefreshKind::nothing().with_ram())
}

/// What the sampler holds of the host ([`Sampler::sampled`]).
pub(crate) type Sampled = (
    Option<api::HostProcessors>,
    Option<api::HostMemory>,
    Option<f64>,
);

/// `getHost`'s answer: what the sampler held (`sampled`) and what the
/// host tells now, with the file system of the CPC directory `dir`.
pub(crate) fn host(sampled: Sampled, dir: &Path) -> api::Host {
    let (processors, memory, cpu_busy) = sampled;
    let os = api::HostOs {
        name: given(System::name()),
        version: given(System::os_version()),
        kernel: given(System::kernel_version()),
    };
    api::Host {
        name: given(System::host_name()),
        os: (os != api::HostOs::default()).then_some(os),
        arch: given(Some(System::cpu_arch())).map(|a| arch(&a)),
        processors,
        memory,
        load: load(),
        cpu_busy,
        uptime_s: Some(System::uptime()).filter(|&s| s > 0),
        file_systems: file_system("cpc", dir).map(|f| vec![f]),
    }
}

/// A text the host gives, where it is not empty.
fn given(text: Option<String>) -> Option<String> {
    text.map(|t| t.trim().to_owned()).filter(|t| !t.is_empty())
}

/// An architecture by the name Rust gives it: `x86_64` for the `amd64`
/// that some hosts say, `aarch64` for `arm64`.
fn arch(said: &str) -> String {
    match said.to_ascii_lowercase().as_str() {
        "amd64" | "x86_64" | "x64" => "x86_64".into(),
        "arm64" | "aarch64" => "aarch64".into(),
        other => other.into(),
    }
}

/// sysinfo's percent, to one decimal, from 0 to 100.
fn percent(use_: f32) -> f64 {
    let p = f64::from(use_);
    if p.is_finite() {
        ((p * 10.0).round() / 10.0).clamp(0.0, 100.0)
    } else {
        0.0
    }
}

/// The host's load averages; none on Windows, which keeps none.
#[cfg(not(windows))]
fn load() -> Option<api::HostLoad> {
    let l = System::load_average();
    [l.one, l.five, l.fifteen]
        .iter()
        .all(|v| v.is_finite() && *v >= 0.0)
        .then(|| api::HostLoad {
            one: hundredths(l.one),
            five: hundredths(l.five),
            fifteen: hundredths(l.fifteen),
        })
}

#[cfg(windows)]
fn load() -> Option<api::HostLoad> {
    None
}

/// `v` to two decimals.
#[cfg(not(windows))]
fn hundredths(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// The file system that holds `dir`, as `holds`.
fn file_system(holds: &str, dir: &Path) -> Option<api::HostFileSystem> {
    let (total, available) = space::of(dir)?;
    (total > 0).then(|| api::HostFileSystem {
        holds: holds.to_owned(),
        total,
        available: available.min(total),
    })
}

/// `dir`'s full path, links resolved, as the SE's record names it (D251
/// M2).
pub(crate) fn full(dir: &Path) -> std::io::Result<PathBuf> {
    #[cfg(windows)]
    return space::plain(dir)
        .ok_or_else(|| std::io::Error::other(format!("{}: it has no full path", dir.display())));
    #[cfg(not(windows))]
    dir.canonicalize()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_architecture_has_rust_s_name() {
        assert_eq!(arch("AMD64"), "x86_64");
        assert_eq!(arch("x86_64"), "x86_64");
        assert_eq!(arch("arm64"), "aarch64");
        assert_eq!(arch("s390x"), "s390x");
    }

    #[test]
    fn a_percent_has_one_decimal_from_0_to_100() {
        assert_eq!(percent(12.345), 12.3);
        assert_eq!(percent(100.04), 100.0);
        assert_eq!(percent(-0.2), 0.0);
        assert_eq!(percent(f32::NAN), 0.0);
    }

    /// The host's own values are the host's; only their kinds and ranges
    /// are held, and the CPC directory's file system where it is local.
    #[test]
    fn the_host_tells_what_it_can() {
        let mut sampler = Sampler::new();
        let dir = std::env::temp_dir();
        let before = host(sampler.sampled(), &dir);
        assert_eq!(before.cpu_busy, None, "one refresh is no interval");
        if sysinfo::IS_SUPPORTED_SYSTEM {
            assert!(before.processors.is_some(), "from the start");
            assert!(before.memory.is_some(), "from the start");
        }
        std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
        sampler.tick();
        let h = host(sampler.sampled(), &dir);
        if sysinfo::IS_SUPPORTED_SYSTEM {
            assert!(h.cpu_busy.is_some(), "from the first tick");
        }
        if let Some(p) = &h.processors {
            assert!(p.logical >= 1);
            assert!(p.physical.is_none_or(|n| (1..=p.logical).contains(&n)));
        }
        if let Some(m) = &h.memory {
            assert!(m.available <= m.total);
        }
        if let Some(busy) = h.cpu_busy {
            assert!((0.0..=100.0).contains(&busy));
            assert_eq!(busy, (busy * 10.0).round() / 10.0);
        }
        for f in h.file_systems.iter().flatten() {
            assert_eq!(f.holds, "cpc");
            assert!(f.available <= f.total);
        }
        if cfg!(windows) {
            assert_eq!(h.load, None);
        }
        let json = serde_json::to_value(&h).unwrap();
        for key in json.as_object().unwrap().keys() {
            assert!(
                [
                    "name",
                    "os",
                    "arch",
                    "processors",
                    "memory",
                    "load",
                    "cpu_busy",
                    "uptime_s",
                    "file_systems"
                ]
                .contains(&key.as_str()),
                "{key}"
            );
        }
    }
}
