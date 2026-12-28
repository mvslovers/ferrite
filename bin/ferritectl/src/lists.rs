//! What the SE shows of a CPC without a command of `ferrite run` (D246
//! step 2): its devices or one of them, its consoles, the CPUs of an
//! image, its images, its hardware messages (and one deleted), its log,
//! the systems an image is put on with and the check of one (D247 step
//! 5b), and the SE's own version. Each is one read, rendered for a person
//! and for a script as `status` is.

use ferrite_se_api::{
    CheckSystemRequest, Console, CpuState, Device, Extra, HardwareMessage, Host, Image, LogQuery,
    Message, System, SystemCheck, Version,
};
use ferrite_se_client::{Client, Request};
use serde_json::Value;

use crate::commands::{
    answer, columns, cpu_head, cpu_rendered, get, image_rendered, op, or_dash, record,
    step_rendered, tenths, yes_no,
};
use crate::orders::image_of;
use crate::outcome::{End, Fail, Outcome};

/// A device's medium: its file.
fn medium(d: &Device) -> Option<String> {
    d.medium.as_ref().map(|m| m.file.path.clone())
}

/// A device as a record of `--plain`.
fn device_record(d: &Device) -> String {
    record(&[
        d.number.0.clone(),
        d.kind.clone(),
        or_dash(d.model.as_ref()),
        yes_no(d.attached),
        yes_no(d.ready),
        or_dash(medium(d)),
    ])
}

/// `devices <cpc> [<device>]`: the devices of the IOCDS in use, or all
/// that the SE shows of one.
pub fn devices(c: &Client, cpc: &str, device: Option<&str>) -> Result<End, Fail> {
    if let Some(number) = device {
        let (d, value): (Device, _) = get(c, "getDevice", &[cpc, number], None)?;
        let mut facts = vec![
            vec!["device".to_owned(), d.number.0.clone()],
            vec!["type".into(), d.kind.clone()],
        ];
        let optional = [
            ("model", d.model.clone()),
            (
                "control units",
                d.control_units.as_ref().map(|u| u.join(", ")),
            ),
            ("paths", d.paths.as_ref().map(|p| p.join(", "))),
            ("attached", d.attached.map(|a| yes_no(Some(a)))),
            ("not attached", d.not_attached.clone()),
            ("backend", d.backend.clone()),
            ("ready", d.ready.map(|r| yes_no(Some(r)))),
            ("LU", d.lu.clone()),
            ("session", d.session.clone()),
            ("medium", medium(&d)),
        ];
        for (k, v) in optional {
            if let Some(v) = v {
                facts.push(vec![k.into(), v]);
            }
        }
        return Ok(End::ok(value, columns(&facts), device_record(&d)));
    }
    let (all, value): (Vec<Device>, _) = get(c, "listDevices", &[cpc], None)?;
    let mut rows = vec![vec![
        "DEVICE".into(),
        "TYPE".into(),
        "MODEL".into(),
        "ATTACHED".into(),
        "READY".into(),
        "MEDIUM".into(),
    ]];
    let mut plain = String::new();
    for d in &all {
        plain.push_str(&device_record(d));
        rows.push(vec![
            d.number.0.clone(),
            d.kind.clone(),
            or_dash(d.model.as_ref()),
            yes_no(d.attached),
            yes_no(d.ready),
            or_dash(medium(d)),
        ]);
    }
    Ok(End::ok(value, columns(&rows), plain))
}

/// `consoles <cpc>`: the consoles, their PROCEED light and what is typed
/// ahead.
pub fn consoles(c: &Client, cpc: &str) -> Result<End, Fail> {
    let (all, value): (Vec<Console>, _) = get(c, "listConsoles", &[cpc], None)?;
    let mut rows = vec![vec![
        "DEVICE".into(),
        "TYPE".into(),
        "BACKEND".into(),
        "PROCEED".into(),
        "TYPED AHEAD".into(),
        "CONNECTED".into(),
    ]];
    let mut plain = String::new();
    for k in &all {
        let row = vec![
            k.device.0.clone(),
            or_dash(k.kind.as_ref()),
            k.backend.to_string(),
            yes_no(Some(k.read_waiting)),
            or_dash(k.typed_ahead),
            yes_no(k.connected),
        ];
        plain.push_str(&record(&row));
        rows.push(row);
    }
    Ok(End::ok(value, columns(&rows), plain))
}

/// `cpus <cpc> [<image>]`: the CPUs of the image, by default the CPC's
/// one image (D247 C1), as `status` shows them.
pub fn cpus(c: &Client, cpc: &str, image: Option<&str>) -> Result<End, Fail> {
    let image = match image {
        Some(i) => i.to_owned(),
        None => image_of(c, cpc)?,
    };
    let (all, value): (Vec<CpuState>, _) = get(c, "listCpus", &[cpc, &image], None)?;
    let mut rows = vec![cpu_head()];
    let mut plain = String::new();
    let mut steps = String::new();
    for cpu in &all {
        steps.push_str(&step_rendered(cpu));
        let (r, row) = cpu_rendered(cpc, &image, cpu);
        plain.push_str(&r);
        rows.push(row);
    }
    Ok(End::ok(value, columns(&rows) + &steps, plain))
}

/// `images <cpc>`: each image and its CPUs, as `status` shows them.
pub fn images(c: &Client, cpc: &str) -> Result<End, Fail> {
    let (all, value): (Vec<Image>, _) = get(c, "listImages", &[cpc], None)?;
    let mut table = String::new();
    let mut plain = String::new();
    for (n, image) in all.iter().enumerate() {
        if n > 0 {
            table.push('\n');
        }
        image_rendered(cpc, image, None, &mut table, &mut plain);
    }
    Ok(End::ok(value, table, plain))
}

/// `systems`: the systems an image is put on with, by name (D247 Q7).
pub fn systems(c: &Client) -> Result<End, Fail> {
    let (all, value): (Vec<System>, _) = get(c, "listSystems", &[], None)?;
    let mut rows = vec![vec![
        "SYSTEM".into(),
        "VERSION".into(),
        "TITLE".into(),
        "TEMPLATE".into(),
        "IMAGE".into(),
        "SOURCE".into(),
        "PLACED".into(),
        "FETCH".into(),
    ]];
    let mut plain = String::new();
    let mut unusable = String::new();
    for s in &all {
        let mut row = vec![
            s.name.clone(),
            or_dash(s.version.as_ref()),
            or_dash(s.title.as_ref()),
            or_dash(s.template.as_ref()),
            or_dash(s.image.as_ref()),
            s.source.name().to_owned(),
        ];
        match &s.unusable {
            // Absent: false.
            None => {
                row.push(yes_no(Some(s.placed == Some(true))));
                row.push(yes_no(Some(s.fetchable == Some(true))));
            }
            Some(why) => {
                row.extend(["-".into(), "-".into()]);
                unusable.push_str(&format!("{} cannot be used: {why}\n", s.name));
            }
        }
        rows.push(row.clone());
        // The reason stays the eighth field, the column after it.
        row.insert(7, or_dash(s.unusable.as_ref()));
        plain.push_str(&record(&row));
    }
    Ok(End::ok(value, columns(&rows) + &unusable, plain))
}

/// `images <cpc> check <system>`: the system against the CPC's hardware,
/// as `ferrite image check` does it on the SE's host. One that does not
/// fit ends with exit code 1, as that command.
pub fn check_system(c: &Client, cpc: &str, system: &str) -> Result<End, Fail> {
    let request = Request::operation(op("checkSystem"), &[cpc]).json(&CheckSystemRequest {
        system: system.to_owned(),
        extra: Extra::default(),
    });
    let (check, value): (SystemCheck, _) = answer(c, request, "checkSystem")?;
    let (table, plain) = check_rendered(cpc, &check);
    let mut end = End::ok(value, table, plain);
    if check.errors > 0 {
        end.outcome = Outcome::Failed;
        end.message = Some(format!(
            "{} does not fit {cpc}: {}",
            check.system,
            count(check.errors, "error")
        ));
    }
    Ok(end)
}

/// `1 error`, `2 errors`.
fn count(n: u32, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// A check for a person and for a script: a line a finding, then the
/// system and the counts.
pub(crate) fn check_rendered(cpc: &str, check: &SystemCheck) -> (String, String) {
    let mut table = String::new();
    let mut plain = String::new();
    for l in &check.lines {
        let severity = l.severity.name().to_owned();
        table.push_str(&format!("{severity} {}: {}", l.subject, l.text));
        if let Some(hint) = &l.hint {
            table.push_str(&format!("; {hint}"));
        }
        table.push('\n');
        plain.push_str(&record(&[
            severity,
            l.code.clone(),
            l.subject.clone(),
            l.text.clone(),
            or_dash(l.hint.as_ref()),
        ]));
    }
    table.push_str(&format!(
        "{} {} on {cpc} (IOCDS {}): {}, {}\n",
        check.system,
        or_dash(check.version.as_ref()),
        or_dash(check.slot.as_ref()),
        count(check.errors, "error"),
        count(check.warnings, "warning"),
    ));
    plain.push_str(&record(&[
        "check".into(),
        check.system.clone(),
        or_dash(check.version.as_ref()),
        or_dash(check.slot.as_ref()),
        check.errors.to_string(),
        check.warnings.to_string(),
    ]));
    (table, plain)
}

/// `messages <cpc> [delete <number>]`: the hardware messages, kept until
/// deleted (D220 Q14, D244 Q2), or one deleted.
pub fn messages(c: &Client, cpc: &str, delete: Option<u64>) -> Result<End, Fail> {
    if let Some(n) = delete {
        let number = n.to_string();
        let r = Request::operation(op("deleteHardwareMessage"), &[cpc, &number]);
        let response = c.send(r)?;
        return Ok(End::ok(
            Value::Null,
            format!("message {n} deleted\n"),
            record(&["deleted".into()]),
        )
        .with("status", response.status));
    }
    let (all, value): (Vec<HardwareMessage>, _) = get(c, "listHardwareMessages", &[cpc], None)?;
    let mut rows = vec![vec![
        "NUMBER".into(),
        "TIME".into(),
        "MESSAGE".into(),
        "TEXT".into(),
    ]];
    let mut plain = String::new();
    for h in &all {
        let m = &h.message;
        let row = vec![
            h.number.to_string(),
            or_dash(m.time.as_ref()),
            m.id.clone(),
            m.text.clone(),
        ];
        plain.push_str(&record(&row));
        rows.push(row);
    }
    Ok(End::ok(value, columns(&rows), plain))
}

/// `log <cpc>`: the CPC's log, the entries the query asks for (D244 Q1).
pub fn log(c: &Client, cpc: &str, query: &LogQuery) -> Result<End, Fail> {
    let with = |r: Request| r.query(query);
    let (all, value): (Vec<Message>, _) = get(c, "getLog", &[cpc], Some(&with))?;
    let mut table = String::new();
    let mut plain = String::new();
    for m in &all {
        let time = or_dash(m.time.as_ref());
        table.push_str(&format!("{time}  {} {}\n", m.id, m.text));
        plain.push_str(&record(&[
            time,
            m.id.clone(),
            or_dash(m.cpu),
            or_dash(m.device.as_ref().map(|d| d.0.clone())),
            or_dash(m.acting_user.as_ref()),
            m.text.clone(),
        ]));
    }
    Ok(End::ok(value, table, plain))
}

/// `version`: the SE's API versions, its build and its instance.
pub fn version(c: &Client) -> Result<End, Fail> {
    let (v, value): (Version, _) = get(c, "getVersion", &[], None)?;
    let mut facts = vec![
        vec!["ferrite".to_owned(), v.ferrite.clone()],
        vec!["API versions".into(), v.versions.join(", ")],
    ];
    if let Some(commit) = &v.commit {
        facts.push(vec!["commit".into(), commit.clone()]);
    }
    if let Some(p) = &v.cpc_protocols {
        let p: Vec<String> = p.iter().map(u32::to_string).collect();
        facts.push(vec!["CPC protocols".into(), p.join(", ")]);
    }
    facts.push(vec!["instance".into(), v.instance.clone()]);
    let plain = record(&[
        v.ferrite.clone(),
        or_dash(v.commit.as_ref()),
        v.versions.join(","),
        v.instance.clone(),
    ]);
    Ok(End::ok(value, columns(&facts), plain))
}

/// `host`: the host the SE runs on (D249 Q5), as the host tells it.
pub fn host(c: &Client) -> Result<End, Fail> {
    let (h, value): (Host, _) = get(c, "getHost", &[], None)?;
    let os = h.os.clone().unwrap_or_default();
    let processors = h.processors.as_ref();
    let memory = h.memory.as_ref();
    let load = h.load.as_ref();
    let mut plain = record(&[
        "host".into(),
        or_dash(h.name.as_ref()),
        or_dash(os.name.as_ref()),
        or_dash(os.version.as_ref()),
        or_dash(os.kernel.as_ref()),
        or_dash(h.arch.as_ref()),
        or_dash(processors.map(|p| p.logical)),
        or_dash(processors.and_then(|p| p.physical)),
        or_dash(memory.map(|m| m.total)),
        or_dash(memory.map(|m| m.available)),
        or_dash(load.map(|l| format!("{:.2}", l.one))),
        or_dash(load.map(|l| format!("{:.2}", l.five))),
        or_dash(load.map(|l| format!("{:.2}", l.fifteen))),
        tenths(h.cpu_busy),
        or_dash(h.uptime_s),
    ]);
    let mut facts = Vec::new();
    if let Some(n) = &h.name {
        facts.push(vec!["host".to_owned(), n.clone()]);
    }
    let mut os_text = [os.name.clone(), os.version.clone()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ");
    if let Some(k) = &os.kernel {
        if !os_text.is_empty() {
            os_text.push_str(", ");
        }
        os_text.push_str(&format!("kernel {k}"));
    }
    if !os_text.is_empty() {
        facts.push(vec!["os".into(), os_text]);
    }
    if let Some(a) = &h.arch {
        facts.push(vec!["arch".into(), a.clone()]);
    }
    if let Some(p) = processors {
        let mut text = format!("{} logical", p.logical);
        if let Some(n) = p.physical {
            text.push_str(&format!(", {n} physical"));
        }
        facts.push(vec!["processors".into(), text]);
    }
    if let Some(m) = memory {
        facts.push(vec!["memory".into(), of_free(m.total, m.available)]);
    }
    if let Some(l) = load {
        facts.push(vec![
            "load".into(),
            format!("{:.2} {:.2} {:.2}", l.one, l.five, l.fifteen),
        ]);
    }
    if let Some(b) = h.cpu_busy {
        facts.push(vec!["cpu busy".into(), format!("{b:.1} %")]);
    }
    if let Some(s) = h.uptime_s {
        facts.push(vec!["up".into(), duration(s)]);
    }
    for f in h.file_systems.iter().flatten() {
        plain.push_str(&record(&[
            "fs".into(),
            f.holds.clone(),
            f.total.to_string(),
            f.available.to_string(),
        ]));
        facts.push(vec![
            format!("{} files", f.holds),
            of_free(f.total, f.available),
        ]);
    }
    Ok(End::ok(value, columns(&facts), plain))
}

/// A size and what of it is free, for a person: `31.2 GiB, 12.3 GiB
/// free`.
fn of_free(total: u64, free: u64) -> String {
    format!("{}, {} free", bytes(total), bytes(free))
}

/// Bytes for a person, to one decimal in the largest binary unit with a
/// whole number: as shown, so that 1023.95 KiB is 1.0 MiB, not 1024.0 KiB.
fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["KiB", "MiB", "GiB", "TiB", "PiB"];
    if n < 1024 {
        return format!("{n} B");
    }
    let mut v = n as f64 / 1024.0;
    let mut unit = 0;
    while (v * 10.0).round() >= 10240.0 && unit + 1 < UNITS.len() {
        v /= 1024.0;
        unit += 1;
    }
    format!("{v:.1} {}", UNITS[unit])
}

/// Seconds for a person: `3 d 04:05:06`, `04:05:06`.
fn duration(s: u64) -> String {
    let (d, h, m, s) = (s / 86_400, s / 3600 % 24, s / 60 % 60, s % 60);
    if d > 0 {
        format!("{d} d {h:02}:{m:02}:{s:02}")
    } else {
        format!("{h:02}:{m:02}:{s:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_change_their_unit_as_shown() {
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(1023), "1023 B");
        assert_eq!(bytes(1024), "1.0 KiB");
        assert_eq!(bytes(1024 * 1024 - 52), "1023.9 KiB");
        // 1023.95 KiB rounds to 1024.0, which is 1.0 MiB.
        assert_eq!(bytes(1024 * 1024 - 51), "1.0 MiB");
        assert_eq!(bytes(1024 * 1024 - 1), "1.0 MiB");
        assert_eq!(bytes(460 * (1 << 30) + (1 << 29)), "460.5 GiB");
        assert_eq!(bytes(u64::MAX), "16384.0 PiB");
    }

    #[test]
    fn a_duration_has_days_and_a_clock() {
        assert_eq!(duration(0), "00:00:00");
        assert_eq!(duration(3 * 3600 + 4 * 60 + 5), "03:04:05");
        assert_eq!(duration(86_399), "23:59:59");
        assert_eq!(duration(3 * 86_400 + 4 * 3600 + 5 * 60 + 6), "3 d 04:05:06");
    }
}
