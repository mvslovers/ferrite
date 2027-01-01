//! The crate against docs/se-api/openapi.yaml, read as text (D128 step
//! 1, D220 Q15): the operation table is the document's operations, each
//! schema's sample goes through serde and back unchanged, as TOML and as
//! JSON text, its required members are required, the requests' samples
//! pass the strict check, and the enumerations list the document's
//! values.

mod yaml;

use ferrite_se_api as api;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use yaml::Node;

const DOCUMENT: &str = include_str!("../../../../docs/se-api/openapi.yaml");

fn document() -> Node {
    yaml::parse(DOCUMENT)
}

fn text<'a>(node: &'a Node, path: &[&str]) -> &'a str {
    node.at(path)
        .and_then(Node::text)
        .unwrap_or_else(|| panic!("no text at {path:?}"))
}

/// The node a `$ref` names, within the document.
fn resolve<'a>(doc: &'a Node, reference: &str) -> &'a Node {
    let path: Vec<&str> = reference
        .strip_prefix("#/")
        .unwrap_or_else(|| panic!("not local: {reference}"))
        .split('/')
        .collect();
    doc.at(&path).unwrap_or_else(|| panic!("no {reference}"))
}

fn deref<'a>(doc: &'a Node, node: &'a Node) -> &'a Node {
    match node.get("$ref").and_then(Node::text) {
        Some(r) => deref(doc, resolve(doc, r)),
        None => node,
    }
}

#[test]
fn the_document_is_the_version_this_crate_implements() {
    assert_eq!(
        text(&document(), &["info", "version"]),
        api::DOCUMENT_VERSION
    );
}

/// An operation as the document has it.
#[derive(Debug, PartialEq)]
struct DocOperation {
    id: String,
    method: api::Method,
    base: String,
    path: String,
    role: Option<api::Role>,
    command: Option<String>,
    /// `x-ferrite-disruptive` (D240); `None` where it has none.
    disruptive: Option<api::Disruptive>,
    query: Vec<String>,
    later: bool,
    upgrade: bool,
}

fn server_base(servers: &Node) -> String {
    let url = text(&servers.items()[0], &["url"]);
    url.strip_prefix("http://127.0.0.1:{port}")
        .expect("a URL on the loopback with the variable port")
        .into()
}

/// A list of parameters' (name, in).
fn parameters(doc: &Node, list: Option<&Node>) -> Vec<(String, String)> {
    let Some(list) = list else { return Vec::new() };
    list.items()
        .iter()
        .map(|p| {
            let p = deref(doc, p);
            (text(p, &["name"]).into(), text(p, &["in"]).into())
        })
        .collect()
}

fn method_of(key: &str) -> Option<api::Method> {
    api::Method::ALL
        .into_iter()
        .find(|m| m.as_str().eq_ignore_ascii_case(key))
}

fn document_operations(doc: &Node) -> Vec<DocOperation> {
    let default_base = server_base(doc.get("servers").unwrap());
    let mut ops = Vec::new();
    for (path, item) in doc.get("paths").unwrap().entries() {
        let base = item
            .get("servers")
            .map(server_base)
            .unwrap_or(default_base.clone());
        let shared = parameters(doc, item.get("parameters"));
        for (key, op) in item.entries() {
            let Some(method) = method_of(key) else {
                assert!(
                    ["parameters", "servers"].contains(&key.as_str()),
                    "{path}: {key}"
                );
                continue;
            };
            let mut params = shared.clone();
            params.extend(parameters(doc, op.get("parameters")));
            let in_path: Vec<_> = params
                .iter()
                .filter(|(_, at)| at == "path")
                .map(|(n, _)| n.as_str())
                .collect();
            let braces: Vec<_> = path
                .split('/')
                .filter_map(|s| s.strip_prefix('{').and_then(|s| s.strip_suffix('}')))
                .collect();
            assert_eq!(in_path, braces, "{path}: path parameters");
            let role = op
                .get("x-ferrite-role")
                .and_then(Node::text)
                .map(api::Role::from_name);
            if let Some(role) = &role {
                assert!(role.is_known(), "{path}: role {role}");
            }
            // Every operation that is not a GET says whether it is
            // disruptive, and no GET does (D240 Q1).
            let disruptive = op.get("x-ferrite-disruptive").map(|d| {
                let text = d.text().expect("a scalar");
                api::Disruptive::from_name(text)
                    .unwrap_or_else(|| panic!("{path} {key}: x-ferrite-disruptive {text}"))
            });
            assert_eq!(
                disruptive.is_some(),
                method != api::Method::Get,
                "{path} {key}: x-ferrite-disruptive"
            );
            ops.push(DocOperation {
                id: text(op, &["operationId"]).into(),
                method,
                base: base.clone(),
                path: path.clone(),
                role,
                command: op
                    .get("x-ferrite-command")
                    .and_then(Node::text)
                    .map(Into::into),
                disruptive,
                query: params
                    .iter()
                    .filter(|(_, at)| at == "query")
                    .map(|(n, _)| n.clone())
                    .collect(),
                later: op.get("x-ferrite-availability").and_then(Node::text) == Some("later"),
                upgrade: op.at(&["responses", "101"]).is_some(),
            });
        }
    }
    ops
}

#[test]
fn the_operation_table_is_the_documents() {
    let doc = document();
    let ops = document_operations(&doc);
    assert_eq!(ops.len(), api::OPERATIONS.len());
    for (mine, theirs) in api::OPERATIONS.iter().zip(&ops) {
        let mine = DocOperation {
            id: mine.id.into(),
            method: mine.method,
            base: mine.base.into(),
            path: mine.path.into(),
            role: mine.role.clone(),
            command: mine.command.map(Into::into),
            disruptive: (mine.method != api::Method::Get).then_some(mine.disruptive),
            query: mine.query.iter().map(|q| (*q).into()).collect(),
            later: mine.later,
            upgrade: mine.upgrade,
        };
        assert_eq!(&mine, theirs);
    }
    // The comparison above leaves a GET's value out, as the document has
    // none for it: no GET is disruptive in the table either.
    assert!(
        api::OPERATIONS
            .iter()
            .filter(|o| o.method == api::Method::Get)
            .all(|o| o.disruptive == api::Disruptive::No)
    );
}

/// What a generator of clients needs: the refusals that follow from an
/// operation's form are declared at it. (What the SE really answers is
/// checked against the document in se-server's tests.)
#[test]
fn every_operation_has_a_summary_and_declares_its_refusals() {
    let doc = document();
    for (path, item) in doc.get("paths").unwrap().entries() {
        for (key, op) in item
            .entries()
            .iter()
            .filter(|(k, _)| method_of(k).is_some())
        {
            let mut given = parameters(&doc, item.get("parameters"));
            given.extend(parameters(&doc, op.get("parameters")));
            let declares = |status: &str| op.at(&["responses", status]).is_some();
            let open = op.get("security").is_some_and(|s| s.items().is_empty());
            assert_eq!(declares("401"), !open, "{key} {path}: 401");
            // An unknown query parameter is one (D220 Q13).
            assert!(declares("422"), "{key} {path}: 422");
            assert!(op.get("summary").is_some(), "{key} {path}: summary");
            let named = given.iter().any(|(_, at)| at == "path");
            assert!(declares("404") || !named, "{key} {path}: 404");
            let versioned = given.iter().any(|(name, _)| name == "If-Match");
            for status in ["412", "428"] {
                assert_eq!(declares(status), versioned, "{key} {path}: {status}");
            }
        }
    }
}

#[test]
fn every_path_routes_to_its_operation() {
    for op in api::OPERATIONS {
        let values: Vec<String> = op
            .path_parameters()
            .map(|p| match p {
                "address" => "1".into(),
                "device" => "0150".into(),
                "number" => "8".into(),
                "kind" => "load".into(),
                "part" => "trace".into(),
                "set" => "gpr".into(),
                "system" => "mvs38j".into(),
                other => format!("{other} 1/x"),
            })
            .collect();
        let values: Vec<&str> = values.iter().map(String::as_str).collect();
        let target = op.target(&values);
        let api::Route::Found(found, params) = api::route(op.method.as_str(), &target) else {
            panic!("{target}: not found");
        };
        assert_eq!(found.id, op.id, "{target}");
        let got: Vec<&str> = params.0.iter().map(|(_, v)| v.as_str()).collect();
        assert_eq!(got, values, "{target}");
        assert!(params.check(op).is_ok(), "{target}");
    }
}

/// A value of a schema: each property present (in a request's, those
/// not read-only), the first value of an enumeration or alternative,
/// the example or a value of the pattern.
fn sample(doc: &Node, schema: &Node, request: bool, depth: usize) -> toml::Value {
    assert!(depth < 16, "too deep");
    let schema = deref(doc, schema);
    if let Some(parts) = schema.get("allOf") {
        let mut merged: Option<toml::Value> = None;
        for part in parts.items() {
            let value = sample(doc, part, request, depth + 1);
            merged = Some(match (merged, value) {
                (Some(toml::Value::Table(mut a)), toml::Value::Table(b)) => {
                    a.extend(b);
                    toml::Value::Table(a)
                }
                (None, value) => value,
                (Some(_), _) => panic!("allOf of scalars"),
            });
        }
        return merged.expect("an empty allOf");
    }
    // Alternatives that only say which of its members it has (a fault's
    // track or block) leave the schema as it is: the sample has them all.
    let alternatives = schema
        .get("oneOf")
        .filter(|of| of.items()[0].get("required").is_none());
    if let Some(alternatives) = alternatives {
        return sample(doc, &alternatives.items()[0], request, depth + 1);
    }
    if let Some(value) = schema.get("const").and_then(Node::text) {
        return toml::Value::String(value.into());
    }
    let kind = schema.get("type").and_then(Node::text);
    if let Some(values) = schema.get("enum") {
        let first = values.items()[0].text().unwrap();
        return match kind {
            Some("integer") => toml::Value::Integer(first.parse().unwrap()),
            _ => toml::Value::String(first.into()),
        };
    }
    match kind {
        Some("array") => toml::Value::Array(vec![sample(
            doc,
            schema.get("items").unwrap(),
            request,
            depth + 1,
        )]),
        Some("string") => {
            let value = if let Some(example) = schema.get("example").and_then(Node::text) {
                example
            } else if schema.get("format").and_then(Node::text) == Some("date-time") {
                "2026-12-11T00:00:00Z"
            } else if schema.get("pattern").is_some() {
                "0A"
            } else {
                "x"
            };
            toml::Value::String(value.into())
        }
        Some("integer") => {
            let at_least = schema.get("minimum").and_then(Node::text).unwrap_or("1");
            toml::Value::Integer(at_least.parse().unwrap())
        }
        Some("number") => toml::Value::Float(1.5),
        Some("boolean") => toml::Value::Boolean(true),
        Some("object") | None => {
            let mut table = toml::Table::new();
            for (name, property) in schema.get("properties").map(Node::entries).unwrap_or(&[]) {
                let read_only = deref(doc, property).get("readOnly").and_then(Node::text);
                if request && read_only == Some("true") {
                    continue;
                }
                table.insert(name.clone(), sample(doc, property, request, depth + 1));
            }
            if table.is_empty() {
                assert!(
                    schema.get("additionalProperties").is_some(),
                    "an empty object"
                );
                table.insert("key".into(), toml::Value::String("value".into()));
            }
            toml::Value::Table(table)
        }
        Some(other) => panic!("type {other}"),
    }
}

/// A schema's required members (with allOf's).
fn required(doc: &Node, schema: &Node) -> Vec<String> {
    let schema = deref(doc, schema);
    let mut names: Vec<String> = schema
        .get("required")
        .map(|r| r.items().iter().map(|n| n.text().unwrap().into()).collect())
        .unwrap_or_default();
    for part in schema.get("allOf").map(Node::items).unwrap_or(&[]) {
        names.extend(required(doc, part));
    }
    names
}

#[derive(Serialize, Deserialize)]
struct Wrapped<T> {
    v: T,
}

/// The sample through `T` as JSON text, the SE's wire form (D227 (2)),
/// and back unchanged; without each member in turn, read if and only if
/// the member is not required.
fn json_round_trip<T: Serialize + DeserializeOwned>(
    value: &toml::Value,
    required: &[String],
    what: &str,
) {
    let json = serde_json::to_value(value).unwrap_or_else(|e| panic!("{what}: {e}"));
    let text = json.to_string();
    let read: T =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{what}: JSON: {e}\n{text}"));
    let written = serde_json::to_string(&read).unwrap_or_else(|e| panic!("{what}: JSON: {e}"));
    let back: serde_json::Value = serde_json::from_str(&written).unwrap();
    assert_eq!(back, json, "{what}: not as read from JSON");
    if let serde_json::Value::Object(object) = &json {
        for name in object.keys() {
            let mut fewer = object.clone();
            fewer.remove(name);
            let read = serde_json::from_str::<T>(&serde_json::Value::Object(fewer).to_string());
            assert_eq!(
                read.is_err(),
                required.contains(name),
                "{what}: JSON without {name}: {:?}",
                read.err()
            );
        }
    }
}

/// A schema's sample through `T` and back, unchanged; without each
/// member in turn, read if and only if the member is not required. The
/// same as JSON text.
fn round_trip<T: Serialize + DeserializeOwned>(doc: &Node, schema: &Node, what: &str) -> T {
    let value = sample(doc, schema, false, 0);
    let wrapped = toml::Value::Table(toml::Table::from_iter([("v".to_owned(), value.clone())]));
    let read: Wrapped<T> = wrapped
        .clone()
        .try_into()
        .unwrap_or_else(|e| panic!("{what}: {e}\n{value}"));
    let back = toml::Value::try_from(&read).unwrap_or_else(|e| panic!("{what}: {e}"));
    assert_eq!(back, wrapped, "{what}: not as read");
    let required = required(doc, schema);
    json_round_trip::<T>(&value, &required, what);
    if let toml::Value::Table(table) = &value {
        for name in table.keys() {
            let mut fewer = table.clone();
            fewer.remove(name);
            let wrapped = toml::Table::from_iter([("v".to_owned(), toml::Value::Table(fewer))]);
            let read = toml::Value::Table(wrapped).try_into::<Wrapped<T>>();
            assert_eq!(
                read.is_err(),
                required.contains(name),
                "{what}: without {name}: {:?}",
                read.err()
            );
        }
    }
    read.v
}

/// As [`round_trip`], and the request's sample (without read-only
/// members) passes the strict check; with an unknown member in any of
/// its objects, or a wrong scalar anywhere, the check names that place
/// and no other.
fn request<T: Serialize + DeserializeOwned + api::Check>(doc: &Node, schema: &Node, what: &str) {
    round_trip::<T>(doc, schema, what);
    let value = sample(doc, schema, true, 0);
    let read: T = value
        .clone()
        .try_into()
        .unwrap_or_else(|e| panic!("{what}: {e}"));
    assert_eq!(read.check(), Ok(()), "{what}: {value}");
    let mut probes = Vec::new();
    probe(&value, &value, &[], &mut probes);
    for (changed, at, unknown_member) in probes {
        let pointer: String = at.iter().map(|s| format!("/{s}")).collect();
        let Ok(read) = changed.clone().try_into::<T>() else {
            assert!(!unknown_member, "{what}: {pointer}: not read");
            continue;
        };
        let errors: Vec<_> = match read.check() {
            Ok(()) => Vec::new(),
            Err(errors) => errors.into_iter().map(|e| e.pointer.unwrap()).collect(),
        };
        if unknown_member {
            assert_eq!(errors, [format!("{pointer}/zz")], "{what}: {changed}");
        } else {
            assert!(
                errors.is_empty() || errors == [pointer.clone()],
                "{what}: {errors:?} {changed}"
            );
        }
    }
}

/// Each change of a sample: an unknown member `zz` in an object, or a
/// scalar replaced by one no pattern takes; with where it is.
fn probe(
    root: &toml::Value,
    node: &toml::Value,
    at: &[String],
    out: &mut Vec<(toml::Value, Vec<String>, bool)>,
) {
    let replaced = |at: &[String], with: toml::Value| {
        let mut changed = root.clone();
        let mut place = &mut changed;
        for step in at {
            place = match place {
                toml::Value::Table(t) => t.get_mut(step).unwrap(),
                toml::Value::Array(a) => &mut a[step.parse::<usize>().unwrap()],
                _ => unreachable!(),
            };
        }
        match with {
            toml::Value::Table(member) => place.as_table_mut().unwrap().extend(member),
            scalar => *place = scalar,
        }
        changed
    };
    match node {
        toml::Value::Table(table) => {
            let zz = toml::Table::from_iter([("zz".to_owned(), toml::Value::Integer(1))]);
            out.push((replaced(at, toml::Value::Table(zz)), at.to_vec(), true));
            for (name, value) in table {
                let mut deeper = at.to_vec();
                deeper.push(name.clone());
                probe(root, value, &deeper, out);
            }
        }
        toml::Value::Array(items) => {
            for (i, value) in items.iter().enumerate() {
                let mut deeper = at.to_vec();
                deeper.push(i.to_string());
                probe(root, value, &deeper, out);
            }
        }
        toml::Value::String(_) => {
            out.push((
                replaced(at, toml::Value::String("zz?".into())),
                at.to_vec(),
                false,
            ));
        }
        toml::Value::Integer(_) => {
            out.push((replaced(at, toml::Value::Integer(99)), at.to_vec(), false));
        }
        _ => {}
    }
}

#[test]
fn every_schema_goes_through_serde_and_back() {
    let doc = document();
    let schemas = doc.at(&["components", "schemas"]).unwrap();
    let mut tested = Vec::new();
    let mut schema = |name: &'static str| {
        tested.push(name);
        schemas
            .get(name)
            .unwrap_or_else(|| panic!("no schema {name}"))
    };
    round_trip::<api::Hex>(&doc, schema("Hex"), "Hex");
    round_trip::<String>(&doc, schema("RequestId"), "RequestId");
    round_trip::<String>(&doc, schema("Instance"), "Instance");
    round_trip::<api::CpuAddress>(&doc, schema("CpuAddress"), "CpuAddress");
    round_trip::<api::DeviceNumber>(&doc, schema("DeviceNumber"), "DeviceNumber");
    round_trip::<api::Severity>(&doc, schema("Severity"), "Severity");
    round_trip::<api::Version>(&doc, schema("Version"), "Version");
    round_trip::<api::Host>(&doc, schema("Host"), "Host");
    round_trip::<api::HostOs>(&doc, schema("HostOs"), "HostOs");
    round_trip::<api::HostProcessors>(&doc, schema("HostProcessors"), "HostProcessors");
    round_trip::<api::HostMemory>(&doc, schema("HostMemory"), "HostMemory");
    round_trip::<api::HostLoad>(&doc, schema("HostLoad"), "HostLoad");
    round_trip::<api::HighestRates>(&doc, schema("HighestRates"), "HighestRates");
    round_trip::<api::HostFileSystem>(&doc, schema("HostFileSystem"), "HostFileSystem");
    round_trip::<api::CpcSummary>(&doc, schema("CpcSummary"), "CpcSummary");
    round_trip::<api::CpcStateName>(&doc, schema("CpcStateName"), "CpcStateName");
    round_trip::<api::Cpc>(&doc, schema("Cpc"), "Cpc");
    request::<api::CpcSettings>(&doc, schema("CpcSettings"), "CpcSettings");
    round_trip::<api::System>(&doc, schema("System"), "System");
    round_trip::<api::SystemCheck>(&doc, schema("SystemCheck"), "SystemCheck");
    round_trip::<api::CheckLine>(&doc, schema("CheckLine"), "CheckLine");
    request::<api::AddImage>(&doc, schema("AddImage"), "AddImage");
    round_trip::<api::Image>(&doc, schema("Image"), "Image");
    round_trip::<api::CpuState>(&doc, schema("CpuState"), "CpuState");
    round_trip::<api::CpuDisplay>(&doc, schema("CpuDisplay"), "CpuDisplay");
    request::<api::RegisterSet>(&doc, schema("RegisterSet"), "RegisterSet");
    request::<api::StorageBlock>(&doc, schema("StorageBlock"), "StorageBlock");
    request::<api::StorageKeys>(&doc, schema("StorageKeys"), "StorageKeys");
    round_trip::<api::Dump>(&doc, schema("Dump"), "Dump");
    request::<api::Compare>(&doc, schema("Compare"), "Compare");
    round_trip::<api::ReferenceKind>(&doc, schema("ReferenceKind"), "ReferenceKind");
    round_trip::<api::TraceEntry>(&doc, schema("TraceEntry"), "TraceEntry");
    request::<api::LoadRequest>(&doc, schema("LoadRequest"), "LoadRequest");
    round_trip::<api::Console>(&doc, schema("Console"), "Console");
    round_trip::<api::ConsoleLine>(&doc, schema("ConsoleLine"), "ConsoleLine");
    round_trip::<api::Device>(&doc, schema("Device"), "Device");
    round_trip::<api::DeviceMedium>(&doc, schema("DeviceMedium"), "DeviceMedium");
    round_trip::<api::DeviceFile>(&doc, schema("DeviceFile"), "DeviceFile");
    request::<api::Medium>(&doc, schema("Medium"), "Medium");
    request::<api::Fault>(&doc, schema("Fault"), "Fault");
    request::<api::FaultPlace>(&doc, schema("FaultPlace"), "FaultPlace");
    request::<api::FaultTrack>(&doc, schema("FaultTrack"), "FaultTrack");
    request::<api::FaultRecord>(&doc, schema("FaultRecord"), "FaultRecord");
    request::<api::MediaRef>(&doc, schema("MediaRef"), "MediaRef");
    round_trip::<api::MediaFile>(&doc, schema("MediaFile"), "MediaFile");
    round_trip::<api::InUse>(&doc, schema("InUse"), "InUse");
    round_trip::<api::DasdType>(&doc, schema("DasdType"), "DasdType");
    request::<api::DasdInit>(&doc, schema("DasdInit"), "DasdInit");
    request::<api::DasdCheck>(&doc, schema("DasdCheck"), "DasdCheck");
    round_trip::<api::DasdCheckResult>(&doc, schema("DasdCheckResult"), "DasdCheckResult");
    request::<api::DasdCopy>(&doc, schema("DasdCopy"), "DasdCopy");
    round_trip::<api::StoreResult>(&doc, schema("StoreResult"), "StoreResult");
    round_trip::<api::TomlDocument>(&doc, schema("TomlDocument"), "TomlDocument");
    round_trip::<api::ProfileSummary>(&doc, schema("ProfileSummary"), "ProfileSummary");
    round_trip::<api::IocdsSlot>(&doc, schema("IocdsSlot"), "IocdsSlot");
    round_trip::<api::Job>(&doc, schema("Job"), "Job");
    round_trip::<api::Message>(&doc, schema("Message"), "Message");
    round_trip::<api::HardwareMessage>(&doc, schema("HardwareMessage"), "HardwareMessage");
    request::<api::PowerOffRequest>(&doc, schema("PowerOffRequest"), "PowerOffRequest");
    request::<api::PowerOnResetRequest>(&doc, schema("PowerOnResetRequest"), "PowerOnResetRequest");
    request::<api::ActivateRequest>(&doc, schema("ActivateRequest"), "ActivateRequest");
    request::<api::DeactivateRequest>(&doc, schema("DeactivateRequest"), "DeactivateRequest");
    request::<api::CheckSystemRequest>(&doc, schema("CheckSystemRequest"), "CheckSystemRequest");
    request::<api::ResetRequest>(&doc, schema("ResetRequest"), "ResetRequest");
    request::<api::SetRateRequest>(&doc, schema("SetRateRequest"), "SetRateRequest");
    request::<api::RunScriptRequest>(&doc, schema("RunScriptRequest"), "RunScriptRequest");
    request::<api::ConsoleInputRequest>(&doc, schema("ConsoleInputRequest"), "ConsoleInputRequest");
    request::<api::ChangeIocdsSlotRequest>(
        &doc,
        schema("ChangeIocdsSlotRequest"),
        "ChangeIocdsSlotRequest",
    );
    request::<api::BuildIocdsRequest>(&doc, schema("BuildIocdsRequest"), "BuildIocdsRequest");
    request::<api::OptionalCpu>(&doc, schema("OptionalCpu"), "OptionalCpu");
    round_trip::<api::Problem>(&doc, schema("Problem"), "Problem");
    round_trip::<api::FieldError>(&doc, schema("FieldError"), "FieldError");
    request::<api::ClientFrame>(&doc, schema("EventSubscribe"), "EventSubscribe");
    request::<api::ClientFrame>(&doc, schema("ConsoleInputFrame"), "ConsoleInputFrame");
    round_trip::<api::Topic>(&doc, schema("Topic"), "Topic");
    round_trip::<api::Subscribed>(&doc, schema("Subscribed"), "Subscribed");
    round_trip::<api::ErrorFrame>(&doc, schema("ErrorFrame"), "ErrorFrame");
    round_trip::<api::Event>(&doc, schema("Event"), "Event");
    let mut all: Vec<&str> = schemas.entries().iter().map(|(n, _)| n.as_str()).collect();
    all.sort();
    tested.sort();
    assert_eq!(tested, all, "a schema without its type");
}

/// Every reference of a node and below it.
fn references<'a>(node: &'a Node, out: &mut Vec<&'a str>) {
    if let Some(r) = node.get("$ref").and_then(Node::text) {
        out.push(r);
    }
    for (_, below) in node.entries() {
        references(below, out);
    }
    for below in node.items() {
        references(below, out);
    }
}

/// A component that nothing refers to is one a reader, or a generator of
/// clients, does not find: a WebSocket's frames, a job's result and the
/// headers of every operation are named by their extensions.
#[test]
fn every_component_is_referred_to() {
    let doc = document();
    let mut used = Vec::new();
    references(&doc, &mut used);
    for (kind, components) in doc.get("components").unwrap().entries() {
        if kind == "securitySchemes" {
            continue;
        }
        for (name, _) in components.entries() {
            let path = format!("#/components/{kind}/{name}");
            assert!(used.contains(&path.as_str()), "{path}");
        }
    }
}

/// An operation's JSON request body's schema.
fn body<'a>(doc: &'a Node, id: &str) -> &'a Node {
    let op = doc
        .get("paths")
        .unwrap()
        .entries()
        .iter()
        .flat_map(|(_, item)| item.entries().iter().map(|(_, op)| op))
        .find(|op| op.get("operationId").and_then(Node::text) == Some(id))
        .unwrap_or_else(|| panic!("no {id}"));
    let body = deref(
        doc,
        op.get("requestBody")
            .unwrap_or_else(|| panic!("{id}: no body")),
    );
    body.at(&["content", "application/json", "schema"]).unwrap()
}

#[test]
fn every_request_body_is_a_schema() {
    let doc = document();
    let d = &doc;
    for (id, ty) in [
        ("changeCpcSettings", "CpcSettings"),
        ("powerOff", "PowerOffRequest"),
        ("powerOnReset", "PowerOnResetRequest"),
        ("activate", "ActivateRequest"),
        ("deactivate", "DeactivateRequest"),
        ("checkSystem", "CheckSystemRequest"),
        ("reset", "ResetRequest"),
        ("setRate", "SetRateRequest"),
        ("runScript", "RunScriptRequest"),
        ("consoleInput", "ConsoleInputRequest"),
        ("changeIocdsSlot", "ChangeIocdsSlotRequest"),
        ("buildIocds", "BuildIocdsRequest"),
        ("start", "OptionalCpu"),
        ("stop", "OptionalCpu"),
        ("restart", "OptionalCpu"),
        ("interrupt", "OptionalCpu"),
        ("storeStatus", "OptionalCpu"),
        ("checkstop", "OptionalCpu"),
        ("addImage", "AddImage"),
        ("load", "LoadRequest"),
        ("alterRegisters", "RegisterSet"),
        ("alterStorage", "StorageBlock"),
        ("alterKeys", "StorageKeys"),
        ("setCompare", "Compare"),
        ("mount", "Medium"),
        ("setFault", "Fault"),
        ("newDasd", "DasdInit"),
        ("checkDasd", "DasdCheck"),
        ("copyDasd", "DasdCopy"),
    ] {
        let reference = text(body(d, id), &["$ref"]);
        assert_eq!(reference, format!("#/components/schemas/{ty}"), "{id}");
    }
}

/// An enumeration's values in the document.
fn values(doc: &Node, at: &[&str]) -> Vec<String> {
    let node = deref(
        doc,
        doc.at(at).unwrap_or_else(|| panic!("nothing at {at:?}")),
    );
    let node = node.get("items").map(|i| deref(doc, i)).unwrap_or(node);
    node.get("enum")
        .unwrap_or_else(|| panic!("no enum at {at:?}"))
        .items()
        .iter()
        .map(|v| v.text().unwrap().into())
        .collect()
}

#[test]
fn the_enumerations_are_the_documents() {
    let doc = document();
    let s = |schema: &'static str, property: &'static str| {
        let mut at = vec!["components", "schemas", schema];
        if !property.is_empty() {
            at.extend(["properties", property]);
        }
        at
    };
    let cases: Vec<(Vec<&str>, &[&str])> = vec![
        (s("Severity", ""), api::Severity::NAMES),
        (s("CpcStateName", ""), api::CpcStateName::NAMES),
        (s("ReferenceKind", ""), api::ReferenceKind::NAMES),
        (s("DasdType", ""), api::DasdType::KNOWN),
        (s("System", "source"), api::SystemSource::NAMES),
        (s("Image", "mode"), api::ImageMode::NAMES),
        (s("Image", "state"), api::ImageStateName::NAMES),
        (s("CpuState", "state"), api::CpuStateName::NAMES),
        (s("CpuState", "stopped_by"), api::StoppedBy::NAMES),
        (s("CpuState", "rate"), api::Rate::NAMES),
        (s("RegisterSet", "set"), api::RegisterSetName::NAMES),
        (s("StorageBlock", "space"), api::Space::NAMES),
        (s("Dump", "reason"), api::DumpReason::NAMES),
        (s("Compare", "kind"), api::CompareKind::NAMES),
        (s("Compare", "space"), api::CompareSpace::NAMES),
        (s("Compare", "action"), api::CompareAction::NAMES),
        (s("TraceEntry", "space"), api::CompareSpace::NAMES),
        (s("LoadRequest", "type"), api::LoadType::NAMES),
        (s("ResetRequest", "type"), api::ResetType::NAMES),
        (s("SetRateRequest", "rate"), api::Rate::NAMES),
        (s("Console", "backend"), api::ConsoleBackend::NAMES),
        (s("ConsoleLine", "source"), api::LineSource::NAMES),
        (s("Fault", "area"), api::FaultArea::NAMES),
        (s("Fault", "kind"), api::FaultKind::NAMES),
        (s("MediaRef", "library"), api::MediaLibrary::NAMES),
        (s("DeviceFile", "library"), api::Library::NAMES),
        (s("MediaFile", "library"), api::MediaLibrary::NAMES),
        (s("MediaFile", "kind"), api::MediaKind::NAMES),
        (s("DasdInit", "format"), api::DasdFormat::NAMES),
        (s("DasdInit", "compress"), api::Compression::NAMES),
        (s("DasdCopy", "format"), api::DasdFormat::NAMES),
        (s("DasdCopy", "compress"), api::Compression::NAMES),
        (s("DasdCheckResult", "meaning"), api::CheckMeaning::NAMES),
        (s("ProfileSummary", "kind"), api::ProfileKind::NAMES),
        (s("Job", "state"), api::JobState::NAMES),
        (s("Topic", ""), api::Topic::NAMES),
        (s("EventSubscribe", "topics"), api::Topic::NAMES),
        (s("Subscribed", "topics"), api::Topic::NAMES),
        (s("Event", "type"), api::EventType::NAMES),
        (
            vec![
                "components",
                "schemas",
                "Event",
                "properties",
                "gap",
                "properties",
                "reason",
            ],
            api::GapReason::NAMES,
        ),
        (
            vec!["components", "parameters", "profileKind", "schema"],
            api::ProfileKind::NAMES,
        ),
        (
            vec!["components", "parameters", "space", "schema"],
            api::Space::NAMES,
        ),
        (
            vec!["components", "parameters", "library", "schema"],
            api::MediaLibrary::NAMES,
        ),
    ];
    for (at, names) in cases {
        assert_eq!(values(&doc, &at), names, "{at:?}");
    }
    let path_enum = |path: &str, name: &str| -> Vec<String> {
        let list = doc.at(&["paths", path, "parameters"]).unwrap();
        let p = list
            .items()
            .iter()
            .find(|p| p.get("name").and_then(Node::text) == Some(name));
        let schema = p.and_then(|p| p.get("schema")).unwrap();
        schema
            .get("enum")
            .unwrap()
            .items()
            .iter()
            .map(|v| v.text().unwrap().into())
            .collect()
    };
    let dump = "/cpcs/{cpc}/images/{image}/dumps/{dump}/{part}";
    assert_eq!(path_enum(dump, "part"), api::DumpPart::NAMES);
    let registers = "/cpcs/{cpc}/images/{image}/cpus/{address}/registers/{set}";
    assert_eq!(path_enum(registers, "set"), api::RegisterSetName::NAMES);
    let list_media = doc
        .at(&["paths", "/cpcs/{cpc}/media", "get", "parameters"])
        .unwrap();
    let library = list_media.items()[0].at(&["schema", "enum"]).unwrap();
    let library: Vec<_> = library.items().iter().map(|v| v.text().unwrap()).collect();
    assert_eq!(library, api::MediaLibrary::NAMES);

    let check = values(&doc, &s("DasdCheckResult", "exit_code"));
    assert_eq!(check, ["0", "4", "8", "12"]);

    let problem = text(
        &doc,
        &[
            "components",
            "schemas",
            "Problem",
            "properties",
            "type",
            "description",
        ],
    );
    let list = problem
        .split("followed by")
        .nth(1)
        .unwrap()
        .split(".\n")
        .next()
        .unwrap();
    let types: Vec<String> = list
        .split(',')
        .map(|t| t.split('(').next().unwrap().trim().to_owned())
        .collect();
    assert_eq!(types, api::ProblemType::NAMES);
}

#[test]
fn every_query_is_its_operations() {
    let queries: &[(&str, &[&str])] = &[
        ("displayStorage", <api::StorageQuery as api::Query>::NAMES),
        ("displayKeys", <api::KeysQuery as api::Query>::NAMES),
        ("displayTrace", <api::TraceQuery as api::Query>::NAMES),
        ("clearFaults", <api::ClearFaultsQuery as api::Query>::NAMES),
        ("listMedia", <api::ListMediaQuery as api::Query>::NAMES),
        ("downloadMedium", <api::MediaFileQuery as api::Query>::NAMES),
        ("uploadMedium", <api::MediaFileQuery as api::Query>::NAMES),
        ("deleteMedium", <api::MediaFileQuery as api::Query>::NAMES),
        ("getLog", <api::LogQuery as api::Query>::NAMES),
        ("consoleOutput", <api::SinceQuery as api::Query>::NAMES),
        ("listJobs", <api::ListJobsQuery as api::Query>::NAMES),
        ("removeImage", <api::RemoveImageQuery as api::Query>::NAMES),
    ];
    for op in api::OPERATIONS {
        let names = queries
            .iter()
            .find(|(id, _)| *id == op.id)
            .map(|(_, n)| *n)
            .unwrap_or(&[]);
        assert_eq!(op.query, names, "{}", op.id);
    }
}

#[test]
fn a_client_reads_what_a_newer_se_sends() {
    let cpc: api::Cpc = toml::from_str(
        "name = \"C\"\nstate = \"hibernating\"\nweather = \"fine\"\n\
         [[images]]\nname = \"C\"\nstate = \"dreaming\"\nmode = \"z\"\ncpus = []\n",
    )
    .unwrap();
    assert_eq!(cpc.state, api::CpcStateName::Unknown("hibernating".into()));
    let image = &cpc.images.as_ref().unwrap()[0];
    assert_eq!(image.mode, Some(api::ImageMode::Unknown("z".into())));
}
