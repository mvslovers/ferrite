//! The devices of the IOCDS in use through the SE (D242 Q5 to Q7, step
//! 3-1): listed with their backends, states and media by the CPC
//! process's `Devices` (the control protocol's version 3), or, of a CPC
//! process of version 2, from the last power-on reset's IOCDS slot and
//! `emio.toml`; a deck into a reader's hopper, a tape onto a drive and
//! off it (`Deck`, `Mount`, `Unmount`); a disk's usage counts owed an
//! offload (`Offload`); a disk's faults, listed by `Faults` and set and
//! cleared by `Fault` with the command's words, so that the CPC parses
//! one grammar.
//!
//! The SE publishes a `device` event after its own mount and unmount,
//! with the device as `Devices` then says it. A change the CPC process
//! makes on its own (a program unloads a tape, a client connects) has no
//! event yet: a client reads the list again (D242 Q5).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ferrite_command::message::number as said;
use ferrite_control::{
    self as control, DeviceState, FaultArea, FaultKind, FaultPlace, FaultRecord, FaultState,
    MediumState, OrderKind, Refused, ReplyKind,
};
use ferrite_media::name::{self, Host, Library};
use ferrite_se::config::{Backend, CpcDirectory, Emio};
use ferrite_se::iocp::{self, Takes};
use ferrite_se_api::{
    self as api, DeviceFile, DeviceNumber, EventType, FieldError, Hex, Pointer, Problem,
    ProblemType,
};

use super::image::refusal;
use super::{Link, message};
use crate::library::{self, resolve};
use crate::{Se, problem};

/// Where the SE reads the devices from: the CPC process that serves
/// (every version the SE speaks has `Devices` and `Faults`, D242 Q5,
/// Q7); the IOCDS slot of the last power-on reset.
struct Source {
    cpc: Option<Arc<dyn Link>>,
    slot: Option<String>,
}

/// The device number a request names: the device numbers of the IOCDS
/// are channel set 0's, so another set names none (404).
fn number_of(device: &DeviceNumber) -> Result<u16, Problem> {
    match device.parse() {
        Some((None | Some(0), n)) => Ok(n),
        _ => Err(no_device(device)),
    }
}

/// 404 for a device not in the list.
fn no_device(device: &DeviceNumber) -> Problem {
    problem(
        ProblemType::NotFound,
        404,
        format!("device {} is not in the IOCDS in use", device.0),
    )
}

/// The CPC's refusal of an order for one device: 502 `outcome-unknown`
/// for FE0711E, else 404 with its words (no such device, or one that
/// keeps no faults).
fn refused_device(r: &Refused) -> Problem {
    let p = refusal(r);
    if p.status == Some(502) {
        p
    } else {
        problem(ProblemType::NotFound, 404, r.text.clone())
    }
}

/// The CPC's refusal of a mount: 502 `outcome-unknown` for FE0711E; 409
/// `in-use` for a file another holds locked, a lock of `ferrite_media`
/// or Windows' sharing violation; else 409 `wrong-state` with its words.
fn refused_mount(r: &Refused) -> Problem {
    let p = refusal(r);
    let locked = r.text.contains("in use by another process")
        || cfg!(windows) && r.text.contains("(os error 32)");
    if p.status == Some(502) || !locked {
        p
    } else {
        problem(ProblemType::InUse, 409, r.text.clone())
    }
}

/// 422 for the member `at` of the body.
fn invalid_at(at: &Pointer, detail: impl Into<String>) -> Problem {
    Problem::invalid(vec![FieldError::member(at, detail)])
}

/// A file the CPC process opened, as the SE shows it: a file of one of the
/// libraries `roots` ([`Se::library_roots`]) by its path there, any other
/// as the host's (D242 Q5), so also one that its library does not serve: by
/// its path from the CPC directory on where it is in it, else by its
/// absolute one.
fn device_file(roots: &[(Library, PathBuf)], file: &str) -> DeviceFile {
    let mut host = file.to_owned();
    for (name, root) in roots {
        let Some(path) = library::within(root, Path::new(file)) else {
            continue;
        };
        if name::check(&path, *name, Host::THIS).is_ok() {
            let library = match name {
                Library::Cpc => api::Library::Cpc,
                Library::Shared => api::Library::Shared,
                Library::Image => api::Library::Image,
            };
            return DeviceFile { library, path };
        }
        if *name == Library::Cpc && !path.is_empty() {
            host = path;
        }
    }
    DeviceFile {
        library: api::Library::Host,
        path: host,
    }
}

/// A medium as the API shows it.
fn medium(roots: &[(Library, PathBuf)], m: MediumState) -> api::DeviceMedium {
    api::DeviceMedium {
        file: device_file(roots, &m.file),
        binary: m.binary,
        eof: m.eof,
        read_only: m.read_only,
    }
}

/// The image of each device whose entry of `emio.toml` names one, the file
/// as it is now, by the device's number (D247 step 5a).
fn image_numbers(emio: &Emio) -> BTreeMap<u16, String> {
    emio.image
        .iter()
        .filter_map(|(n, image)| Some((u16::from_str_radix(n, 16).ok()?, image.clone())))
        .collect()
}

/// A device as the CPC process said it, with its image of `images`.
fn shown(
    roots: &[(Library, PathBuf)],
    d: DeviceState,
    images: &BTreeMap<u16, String>,
) -> api::Device {
    api::Device {
        image: images.get(&d.number).cloned(),
        number: DeviceNumber::new(None, d.number),
        kind: d.device_type,
        model: d.model,
        control_units: Some(d.control_units.iter().map(|n| format!("{n:03X}")).collect()),
        paths: Some(d.paths.iter().map(|p| format!("{p:02X}")).collect()),
        attached: Some(d.attached),
        not_attached: d.not_attached,
        backend: d.backend,
        ready: d.ready,
        lu: d.lu,
        session: d.session,
        medium: d.medium.map(|m| medium(roots, m)),
        starts: d.starts,
    }
}

/// The devices of the IOCDS slot `slot` as it is now, with their backends
/// of `emio.toml`: what the SE knows after a power-on reset while no CPC
/// process serves, or one does not answer. Whether each is attached, ready,
/// its LU, session and medium it cannot know, and leaves out (D242).
fn listed(dir: &CpcDirectory, slot: &str) -> Vec<api::Device> {
    let Ok(Some(text)) = dir.read_slot_file(slot, "iocds") else {
        return Vec::new();
    };
    let Ok(stored) = ferrite_se::iocds::read(&text) else {
        return Vec::new();
    };
    // Not `devices()`, which refuses a file changed since the power-on reset
    // to two entries for one device: the others are listed all the same.
    let backends: BTreeMap<u16, &Backend> = dir.emio.entries().collect();
    let images = image_numbers(&dir.emio);
    let iocds = &stored.iocds;
    let mut all: Vec<api::Device> = iocds
        .devices
        .iter()
        .map(|d| api::Device {
            number: DeviceNumber::new(None, d.number),
            kind: d.unit.clone(),
            model: d.model.clone(),
            control_units: Some(d.control_units.iter().map(|n| format!("{n:03X}")).collect()),
            paths: Some(
                iocds
                    .chpids_of(d)
                    .iter()
                    .map(|p| format!("{p:02X}"))
                    .collect(),
            ),
            attached: None,
            not_attached: None,
            backend: backends.get(&d.number).map(|b| b.name()),
            ready: None,
            lu: None,
            session: None,
            medium: None,
            starts: None,
            image: images.get(&d.number).cloned(),
        })
        .collect();
    all.sort_by(|a, b| a.number.cmp(&b.number));
    all
}

/// The fault a request names, checked before the CPC sees it: 422 naming
/// each member that names no one fault.
/// What the drive refuses, a place beyond it, is the CPC's to say.
pub(crate) fn fault_state(f: &api::Fault) -> Result<FaultState, Problem> {
    let mut errors = Vec::new();
    let root = Pointer::root();
    let place_at = root.child("place");
    let mut wrong = |at: &Pointer, detail: &str| errors.push(FieldError::member(at, detail));
    let area = match f.area {
        api::FaultArea::HomeAddress => FaultArea::HomeAddress,
        api::FaultArea::Count => FaultArea::Count,
        api::FaultArea::Key => FaultArea::Key,
        api::FaultArea::Data => FaultArea::Data,
        api::FaultArea::Id => FaultArea::Id,
        api::FaultArea::Unknown(_) => unreachable!("checked as the request"),
    };
    let kind = match f.kind {
        api::FaultKind::Correctable => FaultKind::Correctable,
        api::FaultKind::Temporary => FaultKind::Temporary,
        api::FaultKind::Permanent => FaultKind::Permanent,
        api::FaultKind::Unknown(_) => unreachable!("checked as the request"),
    };
    let place = match (&f.place.track, f.place.block) {
        (Some(t), None) => {
            let track_at = place_at.child("track");
            let cylinder = u16::try_from(t.cylinder).unwrap_or_else(|_| {
                wrong(&track_at.child("cylinder"), "above 65535");
                0
            });
            let head = u16::try_from(t.head).unwrap_or_else(|_| {
                wrong(&track_at.child("head"), "above 65535");
                0
            });
            let record_at = track_at.child("record");
            let record = t.record.as_ref().and_then(|r| match (r.place, r.id) {
                (Some(p), None) => match u16::try_from(p) {
                    Ok(p) => Some(FaultRecord::Place(p)),
                    Err(_) => {
                        wrong(&record_at.child("place"), "above 65535");
                        None
                    }
                },
                (None, Some(id)) => match u8::try_from(id) {
                    Ok(id) => Some(FaultRecord::Id(id)),
                    Err(_) => {
                        wrong(&record_at.child("id"), "above 255");
                        None
                    }
                },
                _ => {
                    wrong(&record_at, "names a record by one of place and id");
                    None
                }
            });
            match (area, &t.record) {
                (FaultArea::HomeAddress, Some(_)) => {
                    wrong(&record_at, "the home address is a track's, of no record");
                }
                (FaultArea::Count | FaultArea::Key | FaultArea::Data, None) => {
                    wrong(
                        &track_at,
                        "count, key and data are a record's: name the record",
                    );
                }
                (FaultArea::Id, _) => {
                    wrong(
                        &root.child("area"),
                        "id is a block's ID field: a track's areas are ha, count, key and data",
                    );
                }
                _ => {}
            }
            FaultPlace::Track {
                cylinder,
                head,
                record,
            }
        }
        (None, Some(block)) => {
            if !matches!(area, FaultArea::Id | FaultArea::Data) {
                wrong(&root.child("area"), "a block's areas are id and data");
            }
            FaultPlace::Block(block)
        }
        _ => {
            wrong(&place_at, "names one of track and block");
            FaultPlace::Block(0)
        }
    };
    if f.times == Some(0) {
        wrong(
            &root.child("times"),
            "not 0: a fault acts once at least; absent, until it is cleared",
        );
    }
    let correctable = kind == FaultKind::Correctable;
    let mut pattern = vec![0x80];
    if let Some(hex) = &f.pattern {
        if !correctable {
            wrong(&root.child("pattern"), "for a correctable fault only");
        } else if let Some(bytes) = hex.to_bytes() {
            pattern = bytes;
        } else {
            wrong(
                &root.child("pattern"),
                "whole bytes: an even number of hexadecimal digits",
            );
        }
    }
    if f.at.is_some() && !correctable {
        wrong(&root.child("at"), "for a correctable fault only");
    }
    if !errors.is_empty() {
        return Err(Problem::invalid(errors));
    }
    Ok(FaultState {
        place,
        area,
        kind,
        times: f.times,
        at: f.at.unwrap_or(0),
        pattern,
    })
}

/// A fault as the API shows it: `at` and `pattern` of a correctable one.
pub(crate) fn fault(s: &FaultState) -> api::Fault {
    let extra = api::Extra::default;
    let place = match s.place {
        FaultPlace::Track {
            cylinder,
            head,
            record,
        } => api::FaultPlace {
            track: Some(api::FaultTrack {
                cylinder: cylinder.into(),
                head: head.into(),
                record: record.map(|r| match r {
                    FaultRecord::Place(p) => api::FaultRecord {
                        place: Some(p.into()),
                        id: None,
                        extra: extra(),
                    },
                    FaultRecord::Id(id) => api::FaultRecord {
                        place: None,
                        id: Some(id.into()),
                        extra: extra(),
                    },
                }),
                extra: extra(),
            }),
            block: None,
            extra: extra(),
        },
        FaultPlace::Block(n) => api::FaultPlace {
            track: None,
            block: Some(n),
            extra: extra(),
        },
    };
    let correctable = s.kind == FaultKind::Correctable;
    api::Fault {
        place,
        area: match s.area {
            FaultArea::HomeAddress => api::FaultArea::HomeAddress,
            FaultArea::Count => api::FaultArea::Count,
            FaultArea::Key => api::FaultArea::Key,
            FaultArea::Data => api::FaultArea::Data,
            FaultArea::Id => api::FaultArea::Id,
        },
        kind: match s.kind {
            FaultKind::Correctable => api::FaultKind::Correctable,
            FaultKind::Temporary => api::FaultKind::Temporary,
            FaultKind::Permanent => api::FaultKind::Permanent,
        },
        times: s.times,
        at: correctable.then_some(s.at),
        pattern: correctable.then(|| Hex::from_bytes(&s.pattern)),
        extra: extra(),
    }
}

impl Se {
    /// Where the devices are read from; none before a power-on reset and
    /// after a power off.
    fn source(&self) -> Option<Source> {
        let s = self.state();
        s.held.as_ref()?;
        Some(Source {
            cpc: self.serving(&s).ok(),
            slot: s.last_reset.as_ref().and_then(|r| r.iocds.clone()),
        })
    }

    /// The devices of the last power-on reset's IOCDS slot, while no CPC
    /// process serves.
    fn listed(&self, slot: Option<&str>) -> Vec<api::Device> {
        match (self.directory(), slot) {
            (Ok(dir), Some(slot)) => listed(&dir, slot),
            _ => Vec::new(),
        }
    }

    /// The devices as the CPC process says them, for the files they hold
    /// (D242); none before a power-on reset, while no
    /// CPC process serves, or from one that does not answer.
    pub(crate) fn device_states(&self) -> Option<Vec<DeviceState>> {
        let cpc = self.source()?.cpc?;
        match self.order(&*cpc, OrderKind::Devices { device: None }) {
            Ok(ReplyKind::Devices(all)) => Some(all),
            _ => None,
        }
    }

    /// `listDevices` (D242 Q5): the devices of the IOCDS in use, by
    /// device number; none before the power-on reset.
    pub fn list_devices(&self) -> Vec<api::Device> {
        let Some(source) = self.source() else {
            return Vec::new();
        };
        if let Some(cpc) = &source.cpc
            && let Ok(ReplyKind::Devices(all)) =
                self.order(&**cpc, OrderKind::Devices { device: None })
        {
            let (roots, images) = (self.library_roots(), self.device_images());
            return all.into_iter().map(|d| shown(&roots, d, &images)).collect();
        }
        self.listed(source.slot.as_deref())
    }

    /// The images of the devices as `emio.toml` names them; none where the
    /// CPC directory does not read.
    fn device_images(&self) -> BTreeMap<u16, String> {
        self.directory()
            .map(|dir| image_numbers(&dir.emio))
            .unwrap_or_default()
    }

    /// `getDevice`: one device of the list; 404 for one not in it, and
    /// 409 `wrong-state` before a power-on reset, when there is no list.
    pub fn get_device(&self, device: &DeviceNumber) -> Result<api::Device, Problem> {
        let n = number_of(device)?;
        let Some(source) = self.source() else {
            self.serving(&self.state())?;
            return Err(no_device(device));
        };
        self.device_of(&source, device, n)
    }

    /// The device `n` as the CPC process says it, or as the SE knows it
    /// from the slot; 404 for one not in the list.
    fn device_of(
        &self,
        source: &Source,
        device: &DeviceNumber,
        n: u16,
    ) -> Result<api::Device, Problem> {
        if let Some(cpc) = &source.cpc {
            match self.order(&**cpc, OrderKind::Devices { device: Some(n) }) {
                Ok(ReplyKind::Devices(mut one)) if one.len() == 1 => {
                    return Ok(shown(
                        &self.library_roots(),
                        one.remove(0),
                        &self.device_images(),
                    ));
                }
                Err(r) if !cpc.lost() => return Err(refused_device(&r)),
                _ => {}
            }
        }
        let number = DeviceNumber::new(None, n);
        self.listed(source.slot.as_deref())
            .into_iter()
            .find(|d| d.number == number)
            .ok_or_else(|| no_device(device))
    }

    /// The CPC process that serves, for an order to a device, and the
    /// device: 409 `wrong-state` where none serves, 404 for a device not
    /// in the list.
    fn for_device(
        &self,
        device: &DeviceNumber,
    ) -> Result<(Arc<dyn Link>, Source, u16, api::Device), Problem> {
        let n = number_of(device)?;
        let (cpc, source) = {
            let s = self.state();
            let cpc = self.serving(&s)?;
            let source = Source {
                cpc: Some(Arc::clone(&cpc)),
                slot: s.last_reset.as_ref().and_then(|r| r.iocds.clone()),
            };
            (cpc, source)
        };
        let shown = self.device_of(&source, device, n)?;
        Ok((cpc, source, n, shown))
    }

    /// The device after an order of the SE's that changed it, published
    /// as a `device` event (D242 Q5).
    fn changed(
        &self,
        source: &Source,
        device: &DeviceNumber,
        n: u16,
    ) -> Result<api::Device, Problem> {
        let now = self.device_of(source, device, n)?;
        let published = now.clone();
        self.events
            .publish(EventType::Device, |e| e.device = Some(published));
        Ok(now)
    }

    /// Says the messages of the CPC's reply; the warnings of number
    /// `refused` (FE0230W, FE0235W) are its refusals, given back instead.
    fn done(&self, reply: ReplyKind, refused: Option<u16>) -> Result<(), String> {
        let ReplyKind::Done { messages, .. } = reply else {
            return Err(format!("the CPC replied with {reply:?}"));
        };
        let mut refusal = None;
        for m in &messages {
            if Some(m.number) == refused && m.severity == control::Severity::Warning {
                refusal = Some(m.text.clone());
            } else {
                self.say(message(m));
            }
        }
        refusal.map_or(Ok(()), Err)
    }

    /// `mount` (D242 Q6): a deck into a reader's hopper, a tape onto a
    /// drive. The file is checked by MediaRef's rules (403, 422) and must
    /// be there (404); then the device (404), and that the medium fits it
    /// (422). The device afterwards, as a `device` event too.
    pub fn mount(&self, device: &DeviceNumber, m: &api::Medium) -> Result<api::Device, Problem> {
        let file_at = Pointer::root().child("file");
        let name = library::dasd::library(&m.file, "file")?;
        let root = self.library_root(name)?;
        let resolved = resolve::resolve(&root, name, &m.file.path, false)?;
        match &resolved.metadata {
            None => {
                return Err(problem(
                    ProblemType::NotFound,
                    404,
                    format!("{}: no such file in the library", m.file.path),
                ));
            }
            Some(md) if !md.is_file() => {
                return Err(invalid_at(&file_at.child("path"), "not a file"));
            }
            Some(_) => {}
        }
        // The file as the CPC opens it, against its directory.
        let file = match name {
            Library::Cpc => resolved.components.join("/"),
            _ => std::path::absolute(&resolved.path)
                .unwrap_or(resolved.path)
                .display()
                .to_string(),
        };
        let (cpc, source, n, shown) = self.for_device(device)?;
        let takes = iocp::takes(&shown.kind);
        let misfit =
            |member: &str, detail: String| invalid_at(&Pointer::root().child(member), detail);
        let order = match takes {
            None => {
                return Err(misfit(
                    "file",
                    format!(
                        "device {} is a {}, which takes no medium",
                        shown.number.0, shown.kind
                    ),
                ));
            }
            Some(Takes::Deck) => {
                if m.read_only.is_some() {
                    return Err(misfit("read_only", "for a tape only".into()));
                }
                OrderKind::Deck {
                    device: n,
                    file,
                    binary: m.binary.unwrap_or(false),
                    eof: m.eof.unwrap_or(true),
                }
            }
            Some(Takes::Tape) => {
                for (member, given) in [("binary", m.binary), ("eof", m.eof)] {
                    if given.is_some() {
                        return Err(misfit(member, "for a reader only".into()));
                    }
                }
                OrderKind::Mount {
                    device: n,
                    file,
                    options: if m.read_only == Some(true) {
                        vec!["ro".into()]
                    } else {
                        Vec::new()
                    },
                }
            }
        };
        let reply = self.order(&*cpc, order).map_err(|r| refused_mount(&r))?;
        self.done(reply, None).map_err(crate::failed)?;
        self.changed(&source, device, n)
    }

    /// `unmount`: the tape off a drive; done as well when none is on it
    /// (D242 Q6). 422 for a device that is not a tape drive.
    pub fn unmount(&self, device: &DeviceNumber) -> Result<(), Problem> {
        let (cpc, source, n, shown) = self.for_device(device)?;
        if iocp::takes(&shown.kind) != Some(Takes::Tape) {
            return Err(problem(
                ProblemType::Invalid,
                422,
                format!(
                    "device {} is a {}: only a tape is unmounted",
                    shown.number.0, shown.kind
                ),
            ));
        }
        if shown.ready == Some(false) {
            return Ok(());
        }
        match self.order(&*cpc, OrderKind::Unmount { device: n }) {
            Ok(reply) => self.done(reply, None).map_err(crate::failed)?,
            // The CPC's words for a drive without a tape (`unmount`).
            Err(r) if r.text.starts_with("no tape on") => return Ok(()),
            Err(r) => return Err(refusal(&r)),
        }
        self.changed(&source, device, n).map(drop)
    }

    /// `offload` (D197): the disk's usage counts owe an offload on its
    /// path; 409 with the CPC's words (FE0230W) for a device without
    /// usage counts.
    pub fn offload(&self, device: &DeviceNumber) -> Result<(), Problem> {
        let (cpc, _, n, _) = self.for_device(device)?;
        let reply = self
            .order(
                &*cpc,
                OrderKind::Offload {
                    device: n,
                    by_number: true,
                },
            )
            .map_err(|r| refusal(&r))?;
        self.done(reply, Some(said::OFFLOAD_REFUSED))
            .map_err(|why| problem(ProblemType::WrongState, 409, why))
    }

    /// The CPC process that serves for a disk's faults, and the device:
    /// 409 `wrong-state` where none serves.
    fn faulted(&self, device: &DeviceNumber) -> Result<(Arc<dyn Link>, u16), Problem> {
        let n = number_of(device)?;
        let s = self.state();
        let cpc = self.serving(&s)?;
        Ok((cpc, n))
    }

    /// The faults of the disk `n` as its drive keeps them: 404 with the
    /// CPC's words for a device that keeps none (not a disk, a model or
    /// backend without faults, D199).
    fn faults_of(&self, cpc: &dyn Link, n: u16) -> Result<Vec<FaultState>, Problem> {
        match self.order(cpc, OrderKind::Faults { device: n }) {
            Ok(ReplyKind::Faults(all)) => Ok(all),
            Ok(other) => Err(crate::failed(format!(
                "the CPC replied to Faults with {other:?}"
            ))),
            Err(r) => Err(refused_device(&r)),
        }
    }

    /// `listFaults` (D242 Q7).
    pub fn list_faults(&self, device: &DeviceNumber) -> Result<Vec<api::Fault>, Problem> {
        let (cpc, n) = self.faulted(device)?;
        Ok(self.faults_of(&*cpc, n)?.iter().map(fault).collect())
    }

    /// `setFault` (D242 Q7): the fault, as its drive then keeps it, new
    /// or in place of one at its place and area (FE0232I says which).
    /// What the drive refuses (FE0235W) is 422 with
    /// its words.
    pub fn set_fault(&self, device: &DeviceNumber, f: &api::Fault) -> Result<api::Fault, Problem> {
        let state = fault_state(f)?;
        let (cpc, n) = self.faulted(device)?;
        // A device that keeps no faults is 404, before the order.
        self.faults_of(&*cpc, n)?;
        let same = |s: &FaultState| s.place == state.place && s.area == state.area;
        let operands = state.words();
        let reply = self
            .order(
                &*cpc,
                OrderKind::Fault {
                    device: n,
                    operands,
                    by_number: true,
                },
            )
            .map_err(|r| refusal(&r))?;
        self.done(reply, Some(said::FAULT_REFUSED))
            .map_err(|why| invalid_at(&Pointer::root(), why))?;
        // A fault the drive no longer lists (one of `times 1` that has
        // acted between the order and this read) is answered as sent.
        let set = self
            .faults_of(&*cpc, n)?
            .into_iter()
            .find(same)
            .unwrap_or(state);
        Ok(fault(&set))
    }

    /// `clearFaults`: all the disk's faults, or those at `place`, the
    /// command's PLACE words. What the drive refuses (FE0235W) is 422 at
    /// the parameter `place`.
    pub fn clear_faults(&self, device: &DeviceNumber, place: Option<&str>) -> Result<(), Problem> {
        let (cpc, n) = self.faulted(device)?;
        self.faults_of(&*cpc, n)?;
        let mut operands = vec!["clear".to_string()];
        operands.extend(
            place
                .unwrap_or_default()
                .split_whitespace()
                .map(str::to_owned),
        );
        let reply = self
            .order(
                &*cpc,
                OrderKind::Fault {
                    device: n,
                    operands,
                    by_number: true,
                },
            )
            .map_err(|r| refusal(&r))?;
        self.done(reply, Some(said::FAULT_REFUSED))
            .map_err(|why| Problem::invalid(vec![FieldError::parameter("place", why)]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_the_cpc_opened_as_a_client_names_it() {
        let roots = [
            (
                Library::Image,
                PathBuf::from("/home/f/cpcs/mvs/images/MVS1"),
            ),
            (Library::Cpc, PathBuf::from("/home/f/cpcs/mvs")),
            (Library::Shared, PathBuf::from("/home/f/media")),
        ];
        let r = |file: &str| {
            let m = device_file(&roots, file);
            (m.library.name().to_owned(), m.path)
        };
        assert_eq!(
            r("/home/f/cpcs/mvs/tapes/t1.aws"),
            ("cpc".into(), "tapes/t1.aws".into())
        );
        assert_eq!(
            r("/home/f/cpcs/mvs/../../media/a.het"),
            ("shared".into(), "a.het".into())
        );
        assert_eq!(
            r("/home/f/media/x/b.txt"),
            ("shared".into(), "x/b.txt".into())
        );
        assert_eq!(
            r("/home/f/cpcs/mvs/images/MVS1/tapes/s.aws"),
            ("image".into(), "tapes/s.aws".into())
        );
        // What its library does not serve, a client cannot name there; it
        // does not see where the CPC directory is.
        for file in ["images/MVS2/tapes/s.aws", "dumps/d.aws"] {
            let opened = format!("/home/f/cpcs/mvs/{file}");
            assert_eq!(r(&opened), ("host".into(), file.into()));
        }
        assert_eq!(r("/tmp/deck.txt"), ("host".into(), "/tmp/deck.txt".into()));
        assert_eq!(
            r("/home/f/cpcs/mvs"),
            ("host".into(), "/home/f/cpcs/mvs".into())
        );
    }

    /// Two entries for one device, which the power-on reset refuses, leave
    /// the other devices their backends.
    #[test]
    fn the_backends_are_listed_beside_two_entries_for_one_device() {
        let path = std::env::temp_dir().join(format!("ferrite-se-listed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(path.join("iocds")).unwrap();
        std::fs::write(path.join("cpc.toml"), "name = \"TEST\"\nstorage = 1\n").unwrap();
        let entry = |n: &str, backend: &str| {
            format!("[device.\"{n}\"]\nbackend = \"{backend}\"\npath = \"{n}.txt\"\n")
        };
        let emio = [
            entry("E", "print-file"),
            entry("00E", "print-file"),
            entry("00C", "card-reader"),
        ];
        std::fs::write(path.join("emio.toml"), emio.concat()).unwrap();
        let source = concat!(
            "         CHPID PATH=((00,0,0)),TYPE=BY\n",
            "         CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X\n",
            "               UNITADD=((00,64))\n",
            "         IODEVICE ADDRESS=00C,UNIT=3505,CUNUMBR=000\n",
            "         IODEVICE ADDRESS=00E,UNIT=1403,CUNUMBR=000\n",
        );
        std::fs::write(path.join("iocds/A0.iocp"), source).unwrap();
        let dir = CpcDirectory::open(&path).unwrap();
        let now = ferrite_se::iocds::now();
        ferrite_se::iocds::build(&dir, "A0", "test", now).unwrap();
        let all: Vec<_> = listed(&dir, "A0")
            .into_iter()
            .map(|d| (d.number.0, d.backend))
            .collect();
        assert_eq!(
            all,
            [
                ("00C".into(), Some("card-reader".into())),
                ("00E".into(), Some("print-file".into())),
            ]
        );
        std::fs::remove_dir_all(&path).unwrap();
    }

    fn checked(json: serde_json::Value) -> Result<FaultState, Vec<String>> {
        let f: api::Fault = serde_json::from_value(json).unwrap();
        fault_state(&f).map_err(|p| {
            p.errors
                .unwrap()
                .into_iter()
                .map(|e| e.pointer.unwrap())
                .collect()
        })
    }

    #[test]
    fn a_fault_names_one_place_and_area() {
        use serde_json::json;
        let ok = checked(json!({
            "place": {"track": {"cylinder": 5, "head": 1, "record": {"id": 3}}},
            "area": "data", "kind": "correctable", "times": 2, "pattern": "0180"
        }))
        .unwrap();
        assert_eq!(
            ok.words().join(" "),
            "5 1 id 03 data correctable times 2 at 0 pattern 0180"
        );
        assert_eq!(fault(&ok).at, Some(0));
        let ha = checked(json!({
            "place": {"track": {"cylinder": 0, "head": 0}}, "area": "ha", "kind": "permanent"
        }))
        .unwrap();
        assert_eq!(ha.words().join(" "), "0 0 ha permanent");
        assert_eq!(fault(&ha).pattern, None);
        let block = checked(json!({"place": {"block": 9}, "area": "id", "kind": "temporary"}));
        assert_eq!(block.unwrap().words().join(" "), "block 9 id temporary");
        for (json, at) in [
            (
                json!({"place": {}, "area": "ha", "kind": "permanent"}),
                "/place",
            ),
            (
                json!({"place": {"block": 1, "track": {"cylinder": 0, "head": 0}},
                       "area": "data", "kind": "permanent"}),
                "/place",
            ),
            (
                json!({"place": {"track": {"cylinder": 0, "head": 0, "record": {"place": 1}}},
                       "area": "ha", "kind": "permanent"}),
                "/place/track/record",
            ),
            (
                json!({"place": {"track": {"cylinder": 0, "head": 0}},
                       "area": "key", "kind": "permanent"}),
                "/place/track",
            ),
            (
                json!({"place": {"track": {"cylinder": 0, "head": 0, "record": {}}},
                       "area": "key", "kind": "permanent"}),
                "/place/track/record",
            ),
            (
                json!({"place": {"track": {"cylinder": 0, "head": 0,
                       "record": {"place": 1, "id": 1}}}, "area": "key", "kind": "permanent"}),
                "/place/track/record",
            ),
            (
                json!({"place": {"track": {"cylinder": 0, "head": 0, "record": {"id": 256}}},
                       "area": "key", "kind": "permanent"}),
                "/place/track/record/id",
            ),
            (
                json!({"place": {"track": {"cylinder": 65536, "head": 0}},
                       "area": "ha", "kind": "permanent"}),
                "/place/track/cylinder",
            ),
            (
                json!({"place": {"track": {"cylinder": 0, "head": 0}},
                       "area": "id", "kind": "permanent"}),
                "/area",
            ),
            (
                json!({"place": {"block": 1}, "area": "key", "kind": "permanent"}),
                "/area",
            ),
            (
                json!({"place": {"block": 1}, "area": "data", "kind": "permanent", "times": 0}),
                "/times",
            ),
            (
                json!({"place": {"block": 1}, "area": "data", "kind": "temporary", "at": 1}),
                "/at",
            ),
            (
                json!({"place": {"block": 1}, "area": "data", "kind": "permanent",
                       "pattern": "80"}),
                "/pattern",
            ),
            (
                json!({"place": {"block": 1}, "area": "data", "kind": "correctable",
                       "pattern": "801"}),
                "/pattern",
            ),
        ] {
            assert_eq!(checked(json.clone()), Err(vec![at.to_string()]), "{json}");
        }
    }
}
