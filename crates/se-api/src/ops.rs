//! The operations of openapi.yaml: the table that the server routes by
//! and that a client builds its requests from.

use crate::check::FieldError;
use crate::model::{DumpPart, ProfileKind, RegisterSetName, Role};
use crate::query::QueryValue;
use crate::wire::{CpuAddress, DeviceNumber};

/// An operation's HTTP method.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Method {
    /// GET.
    Get,
    /// PUT.
    Put,
    /// POST.
    Post,
    /// PATCH.
    Patch,
    /// DELETE.
    Delete,
}

impl Method {
    /// The methods, as openapi.yaml orders a path's.
    pub const ALL: [Method; 5] = [Self::Get, Self::Put, Self::Post, Self::Patch, Self::Delete];

    /// The method as a request line writes it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Put => "PUT",
            Self::Post => "POST",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
        }
    }

    /// The method of a request line; `None` for one no operation has.
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.as_str() == text)
    }
}

/// `x-ferrite-disruptive` (D240 Q1): whether an operation is a
/// disruptive task, which a console refuses its own user while
/// `lockout_disruptive_tasks` is on (Q2) and the SE refuses with
/// `object-busy` while a disruptive job runs on its object (Q3). Read it
/// with [`Operation::disruptive`], which every console uses, so that none
/// derives `without-cpu` itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Disruptive {
    /// `false`, and every GET, which carries none.
    No,
    /// `true`.
    Yes,
    /// `without-cpu`: disruptive when the request names no CPU (start
    /// all, stop all), not for one CPU (start, stop).
    WithoutCpu,
}

impl Disruptive {
    /// Every value, in the order of [`Disruptive::name`]'s.
    pub const ALL: [Disruptive; 3] = [Self::No, Self::Yes, Self::WithoutCpu];

    /// The extension's value as openapi.yaml writes it.
    pub fn name(self) -> &'static str {
        match self {
            Self::No => "false",
            Self::Yes => "true",
            Self::WithoutCpu => "without-cpu",
        }
    }

    /// The value of the extension's text; `None` for another text.
    pub fn from_name(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|d| d.name() == text)
    }
}

/// An operation of openapi.yaml.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Operation {
    /// Its `operationId`.
    pub id: &'static str,
    /// Its method.
    pub method: Method,
    /// The root its path is under: [`API`](crate::API) for
    /// `/api/version`, else [`V1`](crate::V1).
    pub base: &'static str,
    /// Its path as openapi.yaml writes it, below `base`: `/cpcs/{cpc}`.
    pub path: &'static str,
    /// `x-ferrite-role`, the least role it needs (D220 Q7); `None` for
    /// one without security (`getVersion`).
    pub role: Option<Role>,
    /// `x-ferrite-command`, the `ferrite run` command it mirrors.
    pub command: Option<&'static str>,
    /// `x-ferrite-disruptive` (D240); [`Disruptive::No`] for a GET, which
    /// carries none. Read it with [`Operation::disruptive`].
    pub disruptive: Disruptive,
    /// Its query parameters.
    pub query: &'static [&'static str],
    /// `x-ferrite-availability: later`: Ferrite cannot do it yet.
    pub later: bool,
    /// It upgrades to a WebSocket (101).
    pub upgrade: bool,
}

impl Operation {
    /// Whether a request of this operation is a disruptive task (D240 Q1),
    /// `cpu_named` telling whether it names a CPU: [`Disruptive::Yes`]
    /// always, [`Disruptive::WithoutCpu`] when it names none, and
    /// [`Disruptive::No`] never. The SE, the HMC and `ferritectl` all
    /// decide by it.
    pub fn disruptive(&self, cpu_named: bool) -> bool {
        match self.disruptive {
            Disruptive::No => false,
            Disruptive::Yes => true,
            Disruptive::WithoutCpu => !cpu_named,
        }
    }

    /// The path's parameters, in their order.
    pub fn path_parameters(&self) -> impl Iterator<Item = &'static str> {
        self.path
            .split('/')
            .filter_map(|s| s.strip_prefix('{').and_then(|s| s.strip_suffix('}')))
    }

    /// The path of a request: the parameters' values in their order,
    /// percent-encoded as a segment needs.
    pub fn target(&self, values: &[&str]) -> String {
        let mut out = String::from(self.base);
        let mut values = values.iter();
        for segment in self.path.split('/').skip(1) {
            out.push('/');
            if segment.starts_with('{') {
                for b in values.next().copied().unwrap_or_default().bytes() {
                    if b.is_ascii_alphanumeric() || b"-._~:@!$&'()*+,;=".contains(&b) {
                        out.push(b as char);
                    } else {
                        out.push_str(&format!("%{b:02X}"));
                    }
                }
            } else {
                out.push_str(segment);
            }
        }
        out
    }
}

#[allow(clippy::too_many_arguments)]
const fn op(
    id: &'static str,
    method: Method,
    base: &'static str,
    path: &'static str,
    role: Option<Role>,
    command: Option<&'static str>,
    disruptive: Disruptive,
    query: &'static [&'static str],
    later: bool,
    upgrade: bool,
) -> Operation {
    Operation {
        id,
        method,
        base,
        path,
        role,
        command,
        disruptive,
        query,
        later,
        upgrade,
    }
}

const API: &str = crate::API;
const V1: &str = crate::V1;

/// Every operation of openapi.yaml, in its order.
pub static OPERATIONS: &[Operation] = &[
    op(
        "getVersion",
        Method::Get,
        API,
        "/version",
        None,
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "getHost",
        Method::Get,
        V1,
        "/host",
        Some(Role::Operator),
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "listSystems",
        Method::Get,
        V1,
        "/systems",
        Some(Role::Operator),
        Some("ferrite systems"),
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "fetchRelease",
        Method::Post,
        V1,
        "/systems/{system}/fetch",
        Some(Role::SystemProgrammer),
        Some("ferrite systems fetch <system>"),
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "listCpcs",
        Method::Get,
        V1,
        "/cpcs",
        Some(Role::Operator),
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "getCpc",
        Method::Get,
        V1,
        "/cpcs/{cpc}",
        Some(Role::Operator),
        Some("status"),
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "changeCpcSettings",
        Method::Patch,
        V1,
        "/cpcs/{cpc}",
        Some(Role::AdvancedOperator),
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "powerOn",
        Method::Post,
        V1,
        "/cpcs/{cpc}/power-on",
        Some(Role::Operator),
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "powerOff",
        Method::Post,
        V1,
        "/cpcs/{cpc}/power-off",
        Some(Role::Operator),
        Some("quit [force]"),
        Disruptive::Yes,
        &[],
        false,
        false,
    ),
    op(
        "powerOnReset",
        Method::Post,
        V1,
        "/cpcs/{cpc}/power-on-reset",
        Some(Role::SystemProgrammer),
        None,
        Disruptive::Yes,
        &[],
        false,
        false,
    ),
    op(
        "activate",
        Method::Post,
        V1,
        "/cpcs/{cpc}/activate",
        Some(Role::Operator),
        Some("ferrite run [--reset P] [--load P | --no-load]"),
        Disruptive::Yes,
        &[],
        false,
        false,
    ),
    op(
        "deactivate",
        Method::Post,
        V1,
        "/cpcs/{cpc}/deactivate",
        Some(Role::Operator),
        None,
        Disruptive::Yes,
        &[],
        false,
        false,
    ),
    op(
        "checkSystem",
        Method::Post,
        V1,
        "/cpcs/{cpc}/system-check",
        Some(Role::Operator),
        Some("ferrite image check <system> --cpc <name|cpc-directory>"),
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "listImages",
        Method::Get,
        V1,
        "/cpcs/{cpc}/images",
        Some(Role::Operator),
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "addImage",
        Method::Post,
        V1,
        "/cpcs/{cpc}/images",
        Some(Role::SystemProgrammer),
        Some(
            "ferrite image new [<IMAGE>] --cpc <name|cpc-directory> --system <system> [<release-directory>]",
        ),
        Disruptive::Yes,
        &[],
        false,
        false,
    ),
    op(
        "getImage",
        Method::Get,
        V1,
        "/cpcs/{cpc}/images/{image}",
        Some(Role::Operator),
        Some("status"),
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "removeImage",
        Method::Delete,
        V1,
        "/cpcs/{cpc}/images/{image}",
        Some(Role::SystemProgrammer),
        Some("ferrite image remove <IMAGE> --cpc <name|cpc-directory> [--yes]"),
        Disruptive::Yes,
        &["discard_changes"],
        false,
        false,
    ),
    op(
        "load",
        Method::Post,
        V1,
        "/cpcs/{cpc}/images/{image}/load",
        Some(Role::Operator),
        Some("load [profile] [clear|normal] [stop] [noscript]"),
        Disruptive::Yes,
        &[],
        false,
        false,
    ),
    op(
        "start",
        Method::Post,
        V1,
        "/cpcs/{cpc}/images/{image}/start",
        Some(Role::AdvancedOperator),
        Some("start [cpu]"),
        Disruptive::WithoutCpu,
        &[],
        false,
        false,
    ),
    op(
        "stop",
        Method::Post,
        V1,
        "/cpcs/{cpc}/images/{image}/stop",
        Some(Role::AdvancedOperator),
        Some("stop [cpu]"),
        Disruptive::WithoutCpu,
        &[],
        false,
        false,
    ),
    op(
        "restart",
        Method::Post,
        V1,
        "/cpcs/{cpc}/images/{image}/restart",
        Some(Role::AdvancedOperator),
        Some("restart [cpu]"),
        Disruptive::Yes,
        &[],
        false,
        false,
    ),
    op(
        "interrupt",
        Method::Post,
        V1,
        "/cpcs/{cpc}/images/{image}/interrupt",
        Some(Role::AdvancedOperator),
        Some("interrupt [cpu]"),
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "reset",
        Method::Post,
        V1,
        "/cpcs/{cpc}/images/{image}/reset",
        Some(Role::Operator),
        Some("reset normal|clear"),
        Disruptive::Yes,
        &[],
        false,
        false,
    ),
    op(
        "storeStatus",
        Method::Post,
        V1,
        "/cpcs/{cpc}/images/{image}/store-status",
        Some(Role::SystemProgrammer),
        Some("store status [cpu N]"),
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "checkstop",
        Method::Post,
        V1,
        "/cpcs/{cpc}/images/{image}/checkstop",
        Some(Role::ServiceRepresentative),
        Some("checkstop [cpu]"),
        Disruptive::Yes,
        &[],
        false,
        false,
    ),
    op(
        "listCpus",
        Method::Get,
        V1,
        "/cpcs/{cpc}/images/{image}/cpus",
        Some(Role::Operator),
        Some("status"),
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "getCpu",
        Method::Get,
        V1,
        "/cpcs/{cpc}/images/{image}/cpus/{address}",
        Some(Role::SystemProgrammer),
        Some("display cpu [N]"),
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "displayRegisters",
        Method::Get,
        V1,
        "/cpcs/{cpc}/images/{image}/cpus/{address}/registers/{set}",
        Some(Role::SystemProgrammer),
        Some("display psw|gpr|cr|fpr|prefix|timer|ckc [cpu N]"),
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "alterRegisters",
        Method::Put,
        V1,
        "/cpcs/{cpc}/images/{image}/cpus/{address}/registers/{set}",
        Some(Role::SystemProgrammer),
        Some("alter psw|gpr|cr|fpr|prefix|timer|ckc [R] HEX ... [cpu N]"),
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "displayStorage",
        Method::Get,
        V1,
        "/cpcs/{cpc}/images/{image}/storage",
        Some(Role::SystemProgrammer),
        Some("display storage absolute|real|virtual ADDR[.LEN] [cpu N]"),
        Disruptive::No,
        &["space", "address", "length", "cpu"],
        false,
        false,
    ),
    op(
        "alterStorage",
        Method::Put,
        V1,
        "/cpcs/{cpc}/images/{image}/storage",
        Some(Role::SystemProgrammer),
        Some("alter storage absolute|real|virtual ADDR HEX [cpu N]"),
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "displayKeys",
        Method::Get,
        V1,
        "/cpcs/{cpc}/images/{image}/keys",
        Some(Role::SystemProgrammer),
        Some("display key ADDR[.LEN]"),
        Disruptive::No,
        &["address", "length"],
        false,
        false,
    ),
    op(
        "alterKeys",
        Method::Put,
        V1,
        "/cpcs/{cpc}/images/{image}/keys",
        Some(Role::SystemProgrammer),
        Some("alter key ADDR KEY ..."),
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "listDumps",
        Method::Get,
        V1,
        "/cpcs/{cpc}/images/{image}/dumps",
        Some(Role::SystemProgrammer),
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "dump",
        Method::Post,
        V1,
        "/cpcs/{cpc}/images/{image}/dumps",
        Some(Role::SystemProgrammer),
        Some("dump FILE"),
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "getDumpPart",
        Method::Get,
        V1,
        "/cpcs/{cpc}/images/{image}/dumps/{dump}/{part}",
        Some(Role::SystemProgrammer),
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "listCompares",
        Method::Get,
        V1,
        "/cpcs/{cpc}/images/{image}/compares",
        Some(Role::SystemProgrammer),
        Some("compare"),
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "setCompare",
        Method::Post,
        V1,
        "/cpcs/{cpc}/images/{image}/compares",
        Some(Role::SystemProgrammer),
        Some(
            "compare instruction|store|fetch|any|io ADDR [logical|real|absolute] [stop [all]|trace] [cpu N]",
        ),
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "clearCompares",
        Method::Delete,
        V1,
        "/cpcs/{cpc}/images/{image}/compares",
        Some(Role::SystemProgrammer),
        Some("compare off all"),
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "clearCompare",
        Method::Delete,
        V1,
        "/cpcs/{cpc}/images/{image}/compares/{number}",
        Some(Role::SystemProgrammer),
        Some("compare off N"),
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "setRate",
        Method::Put,
        V1,
        "/cpcs/{cpc}/images/{image}/rate",
        Some(Role::SystemProgrammer),
        Some("rate step|process [cpu N]"),
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "displayTrace",
        Method::Get,
        V1,
        "/cpcs/{cpc}/images/{image}/trace",
        Some(Role::SystemProgrammer),
        Some("display trace [N]"),
        Disruptive::No,
        &["last"],
        false,
        false,
    ),
    op(
        "runScript",
        Method::Post,
        V1,
        "/cpcs/{cpc}/images/{image}/scripts",
        Some(Role::SystemProgrammer),
        Some("script FILE"),
        Disruptive::Yes,
        &[],
        false,
        false,
    ),
    op(
        "listConsoles",
        Method::Get,
        V1,
        "/cpcs/{cpc}/consoles",
        Some(Role::Operator),
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "consoleInput",
        Method::Post,
        V1,
        "/cpcs/{cpc}/consoles/{device}/input",
        Some(Role::Operator),
        Some("/text"),
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "consoleCancel",
        Method::Post,
        V1,
        "/cpcs/{cpc}/consoles/{device}/cancel",
        Some(Role::Operator),
        Some("cancel"),
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "consoleOutput",
        Method::Get,
        V1,
        "/cpcs/{cpc}/consoles/{device}/output",
        Some(Role::Operator),
        None,
        Disruptive::No,
        &["since", "instance"],
        false,
        false,
    ),
    op(
        "tn3270Tunnel",
        Method::Get,
        V1,
        "/cpcs/{cpc}/tn3270",
        Some(Role::Operator),
        None,
        Disruptive::No,
        &[],
        false,
        true,
    ),
    op(
        "listDevices",
        Method::Get,
        V1,
        "/cpcs/{cpc}/devices",
        Some(Role::Operator),
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "getDevice",
        Method::Get,
        V1,
        "/cpcs/{cpc}/devices/{device}",
        Some(Role::Operator),
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "mount",
        Method::Put,
        V1,
        "/cpcs/{cpc}/devices/{device}/medium",
        Some(Role::Operator),
        Some("mount <device> <file> [binary] [noeof] | [ro]"),
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "unmount",
        Method::Delete,
        V1,
        "/cpcs/{cpc}/devices/{device}/medium",
        Some(Role::Operator),
        Some("unmount <device>"),
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "offload",
        Method::Post,
        V1,
        "/cpcs/{cpc}/devices/{device}/offload",
        Some(Role::ServiceRepresentative),
        Some("offload <device>"),
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "listFaults",
        Method::Get,
        V1,
        "/cpcs/{cpc}/devices/{device}/faults",
        Some(Role::ServiceRepresentative),
        Some("fault <device>"),
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "setFault",
        Method::Post,
        V1,
        "/cpcs/{cpc}/devices/{device}/faults",
        Some(Role::ServiceRepresentative),
        Some(
            "fault <device> <cyl> <head> ha|<record> count|key|data KIND [times N] [at D] [pattern HEX]",
        ),
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "clearFaults",
        Method::Delete,
        V1,
        "/cpcs/{cpc}/devices/{device}/faults",
        Some(Role::ServiceRepresentative),
        Some("fault <device> clear [PLACE]"),
        Disruptive::No,
        &["place"],
        false,
        false,
    ),
    op(
        "listMedia",
        Method::Get,
        V1,
        "/cpcs/{cpc}/media",
        Some(Role::Operator),
        None,
        Disruptive::No,
        &["library"],
        false,
        false,
    ),
    op(
        "downloadMedium",
        Method::Get,
        V1,
        "/cpcs/{cpc}/media/files",
        Some(Role::SystemProgrammer),
        None,
        Disruptive::No,
        &["library", "path"],
        false,
        false,
    ),
    op(
        "uploadMedium",
        Method::Put,
        V1,
        "/cpcs/{cpc}/media/files",
        Some(Role::SystemProgrammer),
        None,
        Disruptive::No,
        &["library", "path"],
        false,
        false,
    ),
    op(
        "deleteMedium",
        Method::Delete,
        V1,
        "/cpcs/{cpc}/media/files",
        Some(Role::SystemProgrammer),
        None,
        Disruptive::No,
        &["library", "path"],
        false,
        false,
    ),
    op(
        "newDasd",
        Method::Post,
        V1,
        "/cpcs/{cpc}/dasd/init",
        Some(Role::SystemProgrammer),
        Some("ferrite dasd init <file> <type> [<cylinders>|<blocks>]"),
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "checkDasd",
        Method::Post,
        V1,
        "/cpcs/{cpc}/dasd/check",
        Some(Role::SystemProgrammer),
        Some("ferrite dasd check <file> [--shadow <template>] [--repair]"),
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "copyDasd",
        Method::Post,
        V1,
        "/cpcs/{cpc}/dasd/copy",
        Some(Role::SystemProgrammer),
        Some("ferrite dasd copy <from> <to>"),
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "getConfiguration",
        Method::Get,
        V1,
        "/cpcs/{cpc}/configuration",
        Some(Role::Operator),
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "putConfiguration",
        Method::Put,
        V1,
        "/cpcs/{cpc}/configuration",
        Some(Role::SystemProgrammer),
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "listProfiles",
        Method::Get,
        V1,
        "/cpcs/{cpc}/profiles/{kind}",
        Some(Role::Operator),
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "getProfile",
        Method::Get,
        V1,
        "/cpcs/{cpc}/profiles/{kind}/{name}",
        Some(Role::Operator),
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "putProfile",
        Method::Put,
        V1,
        "/cpcs/{cpc}/profiles/{kind}/{name}",
        Some(Role::SystemProgrammer),
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "deleteProfile",
        Method::Delete,
        V1,
        "/cpcs/{cpc}/profiles/{kind}/{name}",
        Some(Role::SystemProgrammer),
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "listIocds",
        Method::Get,
        V1,
        "/cpcs/{cpc}/iocds",
        Some(Role::Operator),
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "getIocdsSlot",
        Method::Get,
        V1,
        "/cpcs/{cpc}/iocds/{slot}",
        Some(Role::Operator),
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "changeIocdsSlot",
        Method::Patch,
        V1,
        "/cpcs/{cpc}/iocds/{slot}",
        Some(Role::SystemProgrammer),
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "eraseIocds",
        Method::Delete,
        V1,
        "/cpcs/{cpc}/iocds/{slot}",
        Some(Role::SystemProgrammer),
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "getIocpSource",
        Method::Get,
        V1,
        "/cpcs/{cpc}/iocds/{slot}/source",
        Some(Role::SystemProgrammer),
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "putIocpSource",
        Method::Put,
        V1,
        "/cpcs/{cpc}/iocds/{slot}/source",
        Some(Role::SystemProgrammer),
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "buildIocds",
        Method::Post,
        V1,
        "/cpcs/{cpc}/iocds/{slot}/build",
        Some(Role::SystemProgrammer),
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "getIocpReport",
        Method::Get,
        V1,
        "/cpcs/{cpc}/iocds/{slot}/report",
        Some(Role::SystemProgrammer),
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "getIocds",
        Method::Get,
        V1,
        "/cpcs/{cpc}/iocds/{slot}/data",
        Some(Role::SystemProgrammer),
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "getDeviceMap",
        Method::Get,
        V1,
        "/cpcs/{cpc}/device-map",
        Some(Role::Operator),
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "putDeviceMap",
        Method::Put,
        V1,
        "/cpcs/{cpc}/device-map",
        Some(Role::SystemProgrammer),
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "getDeviceMapEntry",
        Method::Get,
        V1,
        "/cpcs/{cpc}/device-map/{device}",
        Some(Role::Operator),
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "putDeviceMapEntry",
        Method::Put,
        V1,
        "/cpcs/{cpc}/device-map/{device}",
        Some(Role::SystemProgrammer),
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "deleteDeviceMapEntry",
        Method::Delete,
        V1,
        "/cpcs/{cpc}/device-map/{device}",
        Some(Role::SystemProgrammer),
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "listHardwareMessages",
        Method::Get,
        V1,
        "/cpcs/{cpc}/hardware-messages",
        Some(Role::Operator),
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "deleteHardwareMessage",
        Method::Delete,
        V1,
        "/cpcs/{cpc}/hardware-messages/{number}",
        Some(Role::Operator),
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "getLog",
        Method::Get,
        V1,
        "/cpcs/{cpc}/log",
        Some(Role::SystemProgrammer),
        None,
        Disruptive::No,
        &["since", "severity", "last"],
        false,
        false,
    ),
    op(
        "listJobs",
        Method::Get,
        V1,
        "/jobs",
        Some(Role::Operator),
        None,
        Disruptive::No,
        &["request_id"],
        false,
        false,
    ),
    op(
        "getJob",
        Method::Get,
        V1,
        "/jobs/{job}",
        Some(Role::Operator),
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "cancelJob",
        Method::Delete,
        V1,
        "/jobs/{job}",
        Some(Role::Operator),
        None,
        Disruptive::No,
        &[],
        false,
        false,
    ),
    op(
        "events",
        Method::Get,
        V1,
        "/events",
        Some(Role::Operator),
        None,
        Disruptive::No,
        &[],
        false,
        true,
    ),
];

/// The operation of an `operationId`.
pub fn operation(id: &str) -> Option<&'static Operation> {
    OPERATIONS.iter().find(|op| op.id == id)
}

/// A request's path parameters, decoded.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PathParams(pub Vec<(&'static str, String)>);

impl PathParams {
    /// A parameter's value.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.as_str())
    }

    /// Gives a parameter that is there the value `value`: a CPC's name as
    /// the SE has it for one written in another case.
    pub fn set(&mut self, name: &str, value: &str) {
        if let Some((_, v)) = self.0.iter_mut().find(|(n, _)| *n == name) {
            value.clone_into(v);
        }
    }

    /// The values outside their schema in `op`: a CPU address, a device
    /// number, a compare's number (1 to 8), a hardware message's number, a
    /// profile's kind, a dump's part, a register set or a system's name;
    /// each named.
    pub fn check(&self, op: &Operation) -> Result<(), Vec<FieldError>> {
        let mut errors = Vec::new();
        for (name, value) in &self.0 {
            let wrong = match *name {
                "address" => CpuAddress::from_query(value).err(),
                "device" => (!DeviceNumber(value.clone()).is_valid())
                    .then(|| format!("not a device number: `{value}`")),
                "number" if op.id == "deleteHardwareMessage" => u64::from_query(value).err(),
                "number" => match u8::from_query(value) {
                    Ok(1..=8) => None,
                    _ => Some(format!("not a compare's number (1 to 8): `{value}`")),
                },
                "kind" => ProfileKind::from_query(value).err(),
                "part" => DumpPart::from_query(value).err(),
                "set" => RegisterSetName::from_query(value).err(),
                "system" => (!crate::request::is_system_name(value))
                    .then(|| format!("not a system's name: `{value}`")),
                _ => None,
            };
            if let Some(detail) = wrong {
                errors.push(FieldError::parameter(name, detail));
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

/// Where a request goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    /// To an operation, with the path's parameters.
    Found(&'static Operation, PathParams),
    /// No operation has the path: 404.
    NotFound,
    /// Operations have the path, not with the method: 405, with the
    /// methods they have (for `Allow`).
    MethodNotAllowed(Vec<Method>),
}

/// The operation a request's method and path (without the query) go to.
/// Each segment of the path is percent-decoded; one that does not decode
/// to UTF-8 matches no parameter.
pub fn route(method: &str, path: &str) -> Route {
    let method = Method::parse(method);
    let mut allowed = Vec::new();
    for op in OPERATIONS {
        let Some(params) = matches(op, path) else {
            continue;
        };
        if Some(op.method) == method {
            return Route::Found(op, params);
        }
        allowed.push(op.method);
    }
    if allowed.is_empty() {
        Route::NotFound
    } else {
        Route::MethodNotAllowed(allowed)
    }
}

fn matches(op: &'static Operation, path: &str) -> Option<PathParams> {
    let rest = path.strip_prefix(op.base)?;
    let mut template = op.path.split('/');
    let mut given = rest.split('/');
    let mut params = Vec::new();
    loop {
        match (template.next(), given.next()) {
            (None, None) => return Some(PathParams(params)),
            (Some(t), Some(g)) => {
                if let Some(name) = t.strip_prefix('{').and_then(|t| t.strip_suffix('}')) {
                    if g.is_empty() {
                        return None;
                    }
                    params.push((name, decode_segment(g)?));
                } else if t != g {
                    return None;
                }
            }
            _ => return None,
        }
    }
}

fn decode_segment(segment: &str) -> Option<String> {
    let bytes = segment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = segment.get(i + 1..i + 3)?;
            if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_disruptive_task_by_the_cpu_named() {
        let op = |id| operation(id).unwrap();
        for cpu_named in [false, true] {
            assert!(op("load").disruptive(cpu_named));
            assert!(op("powerOff").disruptive(cpu_named));
            assert!(!op("interrupt").disruptive(cpu_named));
            assert!(!op("getCpc").disruptive(cpu_named));
        }
        assert!(op("start").disruptive(false));
        assert!(!op("start").disruptive(true));
        assert!(op("stop").disruptive(false));
        assert!(!op("stop").disruptive(true));
        for d in Disruptive::ALL {
            assert_eq!(Disruptive::from_name(d.name()), Some(d));
        }
        assert_eq!(Disruptive::from_name("yes"), None);
    }

    #[test]
    fn routes() {
        let Route::Found(op, params) = route("GET", "/api/v1/cpcs/MVS%20CE/images/MVSCE/cpus/1")
        else {
            panic!("not found");
        };
        assert_eq!(op.id, "getCpu");
        assert_eq!(params.get("cpc"), Some("MVS CE"));
        assert_eq!(params.get("address"), Some("1"));
        assert!(params.check(op).is_ok());

        let Route::Found(op, _) = route("GET", "/api/version") else {
            panic!()
        };
        assert_eq!(op.id, "getVersion");
        assert_eq!(route("GET", "/api/v1/version"), Route::NotFound);
        assert_eq!(route("GET", "/api/v1/cpcs/"), Route::NotFound);
        assert_eq!(route("GET", "/api/v1/cpcs//images"), Route::NotFound);
        assert_eq!(route("GET", "/api/v1/cpcs/A/images/"), Route::NotFound);
        assert_eq!(route("GET", "/api/v1/cpcs/%zz"), Route::NotFound);
        assert_eq!(
            route("POST", "/api/v1/cpcs/A/iocds/A0"),
            Route::MethodNotAllowed(vec![Method::Get, Method::Patch, Method::Delete])
        );
        assert_eq!(
            route("HEAD", "/api/v1/jobs"),
            Route::MethodNotAllowed(vec![Method::Get])
        );
    }

    #[test]
    fn path_parameters_are_checked() {
        let Route::Found(op, params) = route("DELETE", "/api/v1/cpcs/A/images/A/compares/9") else {
            panic!()
        };
        assert_eq!(
            params.check(op).unwrap_err()[0].parameter.as_deref(),
            Some("number")
        );
        // A hardware message's number has no such bound.
        let number =
            |n: &str| match route("DELETE", &format!("/api/v1/cpcs/A/hardware-messages/{n}")) {
                Route::Found(op, params) => params.check(op),
                other => panic!("{other:?}"),
            };
        assert!(number("4711").is_ok());
        assert_eq!(
            number("x").unwrap_err()[0].parameter.as_deref(),
            Some("number")
        );
        let Route::Found(op, params) =
            route("GET", "/api/v1/cpcs/A/images/A/cpus/16/registers/gprs")
        else {
            panic!()
        };
        let names: Vec<_> = params
            .check(op)
            .unwrap_err()
            .into_iter()
            .map(|e| e.parameter.unwrap())
            .collect();
        assert_eq!(names, ["address", "set"]);
        let Route::Found(op, params) = route("GET", "/api/v1/cpcs/A/devices/1:0E0") else {
            panic!()
        };
        assert!(params.check(op).is_ok());
    }

    #[test]
    fn targets() {
        let op = operation("getDumpPart").unwrap();
        assert_eq!(
            op.target(&["MVS CE", "MVSCE", "wait/001", "cpus"]),
            "/api/v1/cpcs/MVS%20CE/images/MVSCE/dumps/wait%2F001/cpus"
        );
        assert_eq!(operation("getVersion").unwrap().target(&[]), "/api/version");
        let params: Vec<_> = op.path_parameters().collect();
        assert_eq!(params, ["cpc", "image", "dump", "part"]);
    }

    #[test]
    fn no_two_templates_take_one_path() {
        for (i, a) in OPERATIONS.iter().enumerate() {
            for b in &OPERATIONS[i + 1..] {
                if a.base != b.base || a.path == b.path {
                    continue;
                }
                let (sa, sb): (Vec<_>, Vec<_>) =
                    (a.path.split('/').collect(), b.path.split('/').collect());
                let apart = sa.len() != sb.len()
                    || sa
                        .iter()
                        .zip(&sb)
                        .any(|(x, y)| !x.starts_with('{') && !y.starts_with('{') && x != y);
                assert!(apart, "{} and {} overlap", a.path, b.path);
            }
        }
    }
}
