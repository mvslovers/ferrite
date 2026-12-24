//! A CPC's IOCDS slots as the fake SE keeps them (D246 step 3): the
//! slots listed and read with their ETags, a slot's write protection
//! changed ([`World::write_protected`]), its IOCDS erased, a build as a
//! job, the report of its last build and its IOCDS as stored, each
//! answered and refused as the real SE does where a client's test needs
//! it. A slot's files are [`World::files`] `{cpc}/iocds/{slot}/source`,
//! `.../iocds` and `.../report`; a build writes the last two from the
//! first.

use ferrite_http::head::RequestHead;
use ferrite_se_api::{
    BuildIocdsRequest, ChangeIocdsSlotRequest, FieldError, IocdsSlot, Operation, PathParams,
    Problem, ProblemType, TEXT, TOML,
};

use crate::{
    Effect, Reply, TIME, World, body, etag, job, json, no_content, not_found, param, precondition,
    problem, refuse, required,
};

/// The slots every CPC has, as the real SE's.
const ALWAYS: [&str; 4] = ["A0", "A1", "A2", "A3"];

/// The operations of this module, answered; `None` for another.
pub(crate) fn handle(
    world: &mut World,
    op: &Operation,
    params: &PathParams,
    head: &RequestHead,
    raw: &[u8],
    fails: Option<Problem>,
) -> Option<Reply> {
    if !matches!(
        op.id,
        "listIocds"
            | "getIocdsSlot"
            | "changeIocdsSlot"
            | "eraseIocds"
            | "buildIocds"
            | "getIocpReport"
            | "getIocds"
    ) {
        return None;
    }
    let cpc = param(params, "cpc").to_owned();
    if world.cpc(&cpc).is_none() {
        return Some(not_found(format!("no CPC {cpc}")));
    }
    if op.id == "listIocds" {
        let slots: Vec<IocdsSlot> = names(world, &cpc)
            .iter()
            .map(|s| view(world, &cpc, s))
            .collect();
        return Some(json(200, &slots));
    }
    // The body first, then the slot's name, as the real SE reads them
    // (D246 step 3).
    let request = match op.id {
        "changeIocdsSlot" => match required::<ChangeIocdsSlotRequest>(raw) {
            Ok(r) => Body::Change(r),
            Err(reply) => return Some(reply),
        },
        "buildIocds" => match body::<BuildIocdsRequest>(raw) {
            Ok(r) => Body::Build(r),
            Err(reply) => return Some(reply),
        },
        _ => Body::None,
    };
    let slot = match parameter(world, &cpc, param(params, "slot")) {
        Ok(s) => s,
        Err(reply) => return Some(reply),
    };
    let reply = match (op.id, request) {
        ("getIocdsSlot", _) => {
            existing(world, &cpc, &slot).map_or_else(|r| r, |(v, tag)| tagged(&v, tag))
        }
        ("changeIocdsSlot", Body::Change(r)) => change(world, &cpc, &slot, head, &r),
        ("eraseIocds", _) => erase(world, &cpc, &slot, head),
        ("buildIocds", Body::Build(r)) => build(world, op, &cpc, &slot, head, &r, fails),
        ("getIocpReport", _) => text(world, &cpc, &slot, "report", TEXT),
        _ => text(world, &cpc, &slot, "iocds", TOML),
    };
    Some(reply)
}

/// The body of a request on a slot, read before the slot's name.
enum Body {
    /// `changeIocdsSlot`'s.
    Change(ChangeIocdsSlotRequest),
    /// `buildIocds`'s.
    Build(BuildIocdsRequest),
    /// None.
    None,
}

/// Whether `name` can name a slot: 1 to 8 letters and digits, as A0.
pub(crate) fn slot_name(name: &str) -> bool {
    (1..=8).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// The key of a slot's file of `kind` (`source`, `iocds`, `report`).
fn key(cpc: &str, slot: &str, kind: &str) -> String {
    format!("{cpc}/iocds/{slot}/{kind}")
}

/// The slots that have a file, in the files' spellings.
fn with_files(world: &World, cpc: &str) -> Vec<String> {
    let prefix = format!("{cpc}/iocds/");
    let mut slots: Vec<String> = world
        .files
        .keys()
        .filter_map(|k| {
            k.strip_prefix(&prefix)?
                .split_once('/')
                .map(|(s, _)| s.to_owned())
        })
        .collect();
    slots.dedup();
    slots
}

/// The slot a path names: 422 for no slot's name, and for one that
/// differs from a slot's file only in case.
fn parameter(world: &World, cpc: &str, slot: &str) -> Result<String, Reply> {
    if !slot_name(slot) {
        return Err(problem(Problem::invalid(vec![FieldError::parameter(
            "slot",
            "an IOCDS slot's name is 1 to 8 letters and digits",
        )])));
    }
    if let Some(twin) = with_files(world, cpc)
        .into_iter()
        .find(|s| s != slot && s.eq_ignore_ascii_case(slot))
    {
        return Err(problem(Problem::invalid(vec![FieldError::parameter(
            "slot",
            format!(
                "{twin} is there, a slot's name that differs only in case, which Windows and \
                 macOS take for the same"
            ),
        )])));
    }
    Ok(slot.to_owned())
}

/// The reset profiles' slots: each profile's `iocds`, A0 without one.
fn profiles_slots(world: &World, cpc: &str) -> Vec<String> {
    let prefix = format!("{cpc}/profiles/reset/");
    let mut slots = vec!["A0".to_owned()];
    for (_, text) in world.files.iter().filter(|(k, _)| k.starts_with(&prefix)) {
        let slot = text
            .parse::<toml::Table>()
            .ok()
            .and_then(|t| t.get("iocds")?.as_str().map(str::to_owned));
        slots.push(slot.unwrap_or_else(|| "A0".into()));
    }
    slots
}

/// The IOCDS slot of the reset profile `name`: its `iocds`, A0 without
/// one or without its file (`default`).
pub(crate) fn profile_slot(world: &World, cpc: &str, name: &str) -> String {
    world
        .files
        .get(&format!("{cpc}/profiles/reset/{name}"))
        .and_then(|text| text.parse::<toml::Table>().ok())
        .and_then(|t| t.get("iocds")?.as_str().map(str::to_owned))
        .unwrap_or_else(|| "A0".into())
}

/// Whether the slot `slot` holds an IOCDS or its source, as a power-on
/// reset that names it needs.
pub(crate) fn held(world: &World, cpc: &str, slot: &str) -> bool {
    ["iocds", "source"]
        .iter()
        .any(|kind| world.files.contains_key(&key(cpc, slot, kind)))
}

/// The slots' names: those with files, A0 to A3, the reset profiles'
/// and those write-protected, each once in whatever case it comes first;
/// in order.
fn names(world: &World, cpc: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let mut add = |name: &str| {
        if slot_name(name) && !names.iter().any(|n| n.eq_ignore_ascii_case(name)) {
            names.push(name.to_owned());
        }
    };
    for s in with_files(world, cpc) {
        add(&s);
    }
    for s in ALWAYS {
        add(s);
    }
    for s in profiles_slots(world, cpc) {
        add(&s);
    }
    for (_, s) in world.write_protected.iter().filter(|(c, _)| c == cpc) {
        add(s);
    }
    names.sort();
    names
}

/// Whether the slot `slot` of `cpc` is write-protected.
fn protected(world: &World, cpc: &str, slot: &str) -> bool {
    world
        .write_protected
        .iter()
        .any(|(c, s)| c == cpc && s == slot)
}

/// A text's checksum as the fake SE writes it in an IOCDS's header.
fn checksum(text: &str) -> String {
    etag(text).trim_matches('"').to_owned()
}

/// The slot `slot` as the API shows it: its IOCDS's header read, the
/// slot unusable where its IOCDS is no IOCDS of the fake's form.
fn view(world: &mut World, cpc: &str, slot: &str) -> IocdsSlot {
    let active = world
        .cpc(cpc)
        .and_then(|c| c.last_reset.as_ref()?.iocds.clone())
        .is_some_and(|a| a == slot);
    let mut v = IocdsSlot {
        slot: slot.to_owned(),
        active,
        write_protected: protected(world, cpc, slot),
        ..IocdsSlot::default()
    };
    let Some(text) = world.files.get(&key(cpc, slot, "iocds")) else {
        return v;
    };
    let header = text.parse::<toml::Table>().ok().and_then(|t| {
        let generated = t.get("generated")?.as_table()?;
        let at = generated.get("at")?.to_string();
        let source = generated.get("source")?.as_str()?.to_owned();
        let name = t
            .get("iocds")
            .and_then(|i| i.get("name")?.as_str().map(str::to_owned));
        Some((at.trim_matches('"').to_owned(), source, name))
    });
    match header {
        Some((at, source, name)) => {
            v.name = name.filter(|n| !n.trim().is_empty());
            v.built = Some(at);
            v.current = world
                .files
                .get(&key(cpc, slot, "source"))
                .map(|s| checksum(s) == source);
            v.source_checksum = Some(source);
        }
        None => {
            v.unusable = Some(format!(
                "FE0119E IOCDS {slot} not used: it has no header of an IOCDS"
            ));
        }
    }
    v
}

/// The slot `slot`, which must be one of the CPC's (404), and its ETag.
fn existing(world: &mut World, cpc: &str, slot: &str) -> Result<(IocdsSlot, String), Reply> {
    if !names(world, cpc).iter().any(|n| n == slot) {
        return Err(not_found(format!(
            "no IOCDS slot {slot}: the slots are A0 to A3 and those the CPC directory names"
        )));
    }
    let v = view(world, cpc, slot);
    let tag = etag(&serde_json::to_string(&v).expect("a slot is JSON"));
    Ok((v, tag))
}

/// A slot answered with its ETag.
fn tagged(v: &IocdsSlot, tag: String) -> Reply {
    let mut reply = json(200, v);
    reply.fields.push(("ETag", tag));
    reply
}

/// `If-Match` alone, for a change of a slot: 428 without it, 412 for
/// another ETag.
fn if_match(head: &RequestHead, what: &str, tag: &str) -> Result<(), Reply> {
    if head.headers.get("if-match").is_none() {
        return Err(refuse(
            ProblemType::PreconditionRequired,
            428,
            format!("{what} without If-Match"),
        ));
    }
    precondition(head, Some(tag), true, false)
}

/// `changeIocdsSlot`: the slot's write protection, with `If-Match`;
/// answered with the slot and its new ETag.
fn change(
    world: &mut World,
    cpc: &str,
    slot: &str,
    head: &RequestHead,
    request: &ChangeIocdsSlotRequest,
) -> Reply {
    if head.headers.get("if-match").is_none() {
        return refuse(
            ProblemType::PreconditionRequired,
            428,
            "a change of a slot without If-Match".into(),
        );
    }
    let tag = match existing(world, cpc, slot) {
        Ok((_, tag)) => tag,
        Err(reply) => return reply,
    };
    if let Err(reply) = if_match(head, "a change of a slot", &tag) {
        return reply;
    }
    if let Some(on) = request.write_protected {
        world
            .write_protected
            .retain(|(c, s)| !(c == cpc && s == slot));
        if on {
            world
                .write_protected
                .push((cpc.to_owned(), slot.to_owned()));
            world.write_protected.sort();
        }
    }
    match existing(world, cpc, slot) {
        Ok((v, tag)) => tagged(&v, tag),
        Err(reply) => reply,
    }
}

/// `eraseIocds`: the slot's IOCDS and report removed, its source kept,
/// with `If-Match`: 409 `wrong-state` for the active slot,
/// `write-protected` for a protected one, 404 where it has neither.
fn erase(world: &mut World, cpc: &str, slot: &str, head: &RequestHead) -> Reply {
    if head.headers.get("if-match").is_none() {
        return refuse(
            ProblemType::PreconditionRequired,
            428,
            "an erase without If-Match".into(),
        );
    }
    let (v, tag) = match existing(world, cpc, slot) {
        Ok(found) => found,
        Err(reply) => return reply,
    };
    if let Err(reply) = if_match(head, "an erase", &tag) {
        return reply;
    }
    if v.active {
        return refuse(
            ProblemType::WrongState,
            409,
            format!(
                "IOCDS {slot} is active: the last power-on reset used it; it can be erased \
                 after a power off, or a power-on reset with another slot"
            ),
        );
    }
    if v.write_protected {
        return refuse(
            ProblemType::WriteProtected,
            409,
            format!(
                "IOCDS slot {slot} is write-protected: remove its protection first \
                 (changeIocdsSlot)"
            ),
        );
    }
    let removed: Vec<_> = ["iocds", "report"]
        .iter()
        .filter_map(|kind| world.files.remove(&key(cpc, slot, kind)))
        .collect();
    if removed.is_empty() {
        return not_found(format!("IOCDS slot {slot} has no IOCDS and no report"));
    }
    no_content()
}

/// `buildIocds`: a job, which does not make the CPC busy and cannot be
/// cancelled. 404 without the slot's source; 409 `write-protected` for a
/// protected slot, not with `check`; 409 `object-busy` while a build of
/// the slot runs. A build of a source with errors fails, as the real
/// SE's (FE0815E), the slot as it was; a check of one succeeds, IOCP's
/// return code 8 in its result.
fn build(
    world: &mut World,
    op: &Operation,
    cpc: &str,
    slot: &str,
    head: &RequestHead,
    request: &BuildIocdsRequest,
    fails: Option<Problem>,
) -> Reply {
    let check = request.check == Some(true);
    if !world.files.contains_key(&key(cpc, slot, "source")) {
        return not_found(format!(
            "IOCDS slot {slot} has no source iocds/{slot}.iocp: store it first (putIocpSource)"
        ));
    }
    if !check && protected(world, cpc, slot) {
        return refuse(
            ProblemType::WriteProtected,
            409,
            format!(
                "IOCDS slot {slot} is write-protected: remove its protection (changeIocdsSlot) \
                 to build it; a build with `check` writes nothing"
            ),
        );
    }
    if let Some(id) = world.building(cpc, slot) {
        return problem(Problem {
            detail: Some(format!(
                "the build {id} of IOCDS slot {slot} runs: wait for its end"
            )),
            job: Some(id),
            ..Problem::new(ProblemType::ObjectBusy, 409)
        });
    }
    let errors = built(world, cpc, slot).is_some_and(|b| b.iocds.is_none());
    let fails = fails.or_else(|| {
        (errors && !check).then(|| Problem {
            title: Some(format!("The build of IOCDS {slot} failed")),
            detail: Some(format!(
                "IOCDS {slot} has errors: it was not built, and the slot is as it was"
            )),
            message_id: Some("FE0815E".into()),
            ..Problem::default()
        })
    });
    let effect = Effect::Build {
        cpc: cpc.to_owned(),
        slot: slot.to_owned(),
        check,
    };
    job(world, op, cpc, head, effect, fails)
}

/// A slot's report or IOCDS as stored: 404 where there is none.
fn text(world: &World, cpc: &str, slot: &str, kind: &str, content_type: &'static str) -> Reply {
    match world.files.get(&key(cpc, slot, kind)) {
        Some(text) => Reply {
            status: 200,
            content_type,
            body: text.as_bytes().to_vec(),
            fields: Vec::new(),
        },
        None => {
            let what = if kind == "iocds" {
                "IOCDS"
            } else {
                "report: none was built"
            };
            not_found(format!(
                "IOCDS slot {slot} has no {what} (iocds/{slot}.{kind})"
            ))
        }
    }
}

/// The name in an IOCP source's `MSG1='...'`, if it has one.
fn msg1(source: &str) -> Option<String> {
    let at = source.find("MSG1='")? + "MSG1='".len();
    let rest = &source[at..];
    let end = rest.find('\'')?;
    Some(rest[..end].trim().to_owned()).filter(|n| !n.is_empty())
}

/// What a build of a slot gives.
pub(crate) struct Built {
    /// The IOCDS as the fake SE writes it; none for a source with errors.
    pub(crate) iocds: Option<String>,
    /// The report.
    pub(crate) report: String,
    /// IOCP's return code: 0, or 8 for a source with errors.
    pub(crate) return_code: i64,
}

/// Whether the fake IOCP refuses a card: one that starts with `ERROR`,
/// the fake's stand-in for a statement IOCP finds wrong.
fn wrong(card: &str) -> bool {
    card.starts_with("ERROR")
}

/// What a build of the slot `slot` gives, where it has a source.
pub(crate) fn built(world: &World, cpc: &str, slot: &str) -> Option<Built> {
    let source = world.files.get(&key(cpc, slot, "source"))?;
    let wrong: Vec<_> = source
        .lines()
        .enumerate()
        .filter(|(_, card)| wrong(card))
        .map(|(n, card)| format!("card {}: {card}: an error\n", n + 1))
        .collect();
    let return_code = if wrong.is_empty() { 0 } else { 8 };
    let name = msg1(source);
    let mut iocds = format!(
        "[generated]\nformat = 1\nby = \"ferrite {}\"\nfrom = \"{slot}.iocp\"\nat = {TIME}\n\
         source = \"{}\"\n",
        env!("CARGO_PKG_VERSION"),
        checksum(source)
    );
    if let Some(name) = &name {
        iocds.push_str(&format!("\n[iocds]\nname = \"{name}\"\n"));
    }
    let report = format!(
        "IOCP report of IOCDS slot {slot}{}\n{}{} cards read, return code {return_code}\n",
        name.map(|n| format!(" ({n})")).unwrap_or_default(),
        wrong.concat(),
        source.lines().count()
    );
    Some(Built {
        iocds: wrong.is_empty().then_some(iocds),
        report,
        return_code,
    })
}

/// Writes a build's IOCDS and report of the slot `slot`; nothing where
/// its source has errors.
pub(crate) fn write(world: &mut World, cpc: &str, slot: &str) {
    if let Some(Built {
        iocds: Some(iocds),
        report,
        ..
    }) = built(world, cpc, slot)
    {
        world.files.insert(key(cpc, slot, "iocds"), iocds);
        world.files.insert(key(cpc, slot, "report"), report);
    }
}
