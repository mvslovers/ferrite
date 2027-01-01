//! The ports a CPC listens on (D247 N2), each with the key of its file
//! that names it: as `ferrite cpc new` and `ferrite import hercules`
//! (D251 Q8) move them by an offset, find an
//! offset at which they are free, and names their holders among the CPCs
//! under `$FERRITE_HOME/cpcs/`.
//!
//! A CPC listens on `cpc.toml`'s `[tn3270] port` (3270 where it is not
//! set), the port of `[se] listen` (`127.0.0.1:9950`) and `[device-server]
//! port`, and on `emio.toml`'s `port` of a device (socket-reader,
//! socket-punch, telnet-line, bsc-line), `listen` (ctca), `lport` (ctct, ctce, tcpnje)
//! and the host's port of each `forward` of a `[network.<name>]`, TCP or
//! UDP. A partner's `rport`, `connect` or `server` is the partner's port:
//! it moves with an offset only where the partner is this CPC itself, a
//! loopback host and one of the CPC's own ports, as two devices of one
//! template paired with each other. Port 0, a free one the system picks
//! at each start, never moves. The ports a guest binds itself through
//! X'75' (the facility `tcpip`) are the guest's, named by neither file.
//!
//! The holders are found among the CPC directories under
//! `$FERRITE_HOME/cpcs/` by their files, and on this host by a bind tried
//! now ([`refused`]): a CPC elsewhere is seen only while it runs.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Error, ErrorKind};
use std::net::{IpAddr, ToSocketAddrs};
use std::path::{Path, PathBuf};

use ferrite_command::message::{Message, number};
use ferrite_se::config::Cpc;
use socket2::{Domain, Socket, Type};

use crate::compose::toml_inside;

/// The address a listener of `emio.toml` binds where its entry names
/// none, but for the `port` of a socket-reader, socket-punch,
/// telnet-line or bsc-line.
const LOOPBACK: &str = "127.0.0.1";

/// What those bind then, and the TN3270 server: 127.0.0.1 and ::1 (D257).
const LOCALHOST: &str = "localhost";

/// The keys of an entry of `emio.toml` that name a port it listens on.
const LISTENING: [&str; 3] = ["port", "lport", "listen"];

/// How `ferrite cpc new` takes the template's ports (D247 N2).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Choice {
    /// As the template has them; each that another CPC under
    /// `$FERRITE_HOME/cpcs/` names, or that is in use now, is named
    /// (FE0838W).
    #[default]
    Template,
    /// Each moved by the offset (`--port-offset <n>`).
    Offset(u16),
    /// Each moved by the smallest offset at which none is another CPC's
    /// under `$FERRITE_HOME/cpcs/` or in use now (`--free-ports`).
    Free,
}

/// A port a CPC listens on, as its files name it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Port {
    /// The port.
    pub port: u16,
    /// The address it is bound on, as the file names it; an IPv6
    /// address without its brackets.
    pub bind: String,
    /// UDP (a `forward` of `udp:`); TCP otherwise.
    pub udp: bool,
    /// The file that names it: `cpc.toml` or `emio.toml`.
    pub file: &'static str,
    /// Its key in the file: `[tn3270] port`, `[se] listen`,
    /// `[device."602"] lport`, `[network."lan"] forward "tcp:3000:80"`.
    pub key: String,
    /// For the `lport` of a ctct, ctce or tcpnje: its partner,
    /// `rhost:rport`, whose own `rport` names this port.
    pub partner: Option<String>,
}

impl Port {
    /// Where it is named: the file and the key.
    pub fn place(&self) -> String {
        format!("{} {}", self.file, self.key)
    }

    /// TCP or UDP.
    pub fn protocol(&self) -> &'static str {
        if self.udp { "UDP" } else { "TCP" }
    }
}

/// The ports of a CPC whose `cpc.toml` is `cpc` and `emio.toml` `emio`.
pub fn of_texts(cpc: &str, emio: Option<&str>) -> Result<Vec<Port>, String> {
    let c: Cpc = ferrite_se::config::from_toml(cpc).map_err(|e| format!("cpc.toml: {e}"))?;
    let mut ports = Vec::new();
    let mut push = |port: u16, bind: &str, udp: bool, file, key: String, partner| {
        if port != 0 {
            ports.push(Port {
                port,
                bind: bind.to_string(),
                udp,
                file,
                key,
                partner,
            });
        }
    };
    push(
        c.tn3270.port,
        &c.tn3270.bind,
        false,
        "cpc.toml",
        "[tn3270] port".into(),
        None,
    );
    if let Some((host, port)) = listen_parts(&c.se.listen) {
        push(
            port,
            unbracketed(host),
            false,
            "cpc.toml",
            "[se] listen".into(),
            None,
        );
    }
    if let Some(d) = &c.device_server {
        push(
            d.port,
            &d.bind,
            false,
            "cpc.toml",
            "[device-server] port".into(),
            None,
        );
    }
    if let Some(emio) = emio {
        let t: toml::Table = emio.parse().map_err(|e| format!("emio.toml: {e}"))?;
        for (number, entry) in tables(&t, "device") {
            for key in LISTENING {
                let default = if key == "port" { LOCALHOST } else { LOOPBACK };
                let bind = entry
                    .get("bind")
                    .and_then(|v| v.as_str())
                    .unwrap_or(default);
                let Some(port) = int(entry, key) else {
                    continue;
                };
                let partner = (key == "lport").then(|| partner_of(entry)).flatten();
                push(
                    port,
                    bind,
                    false,
                    "emio.toml",
                    format!("[device.\"{number}\"] {key}"),
                    partner,
                );
            }
        }
        for (name, network) in tables(&t, "network") {
            for f in forwards(network) {
                if let Some(fw) = Forward::parse(f) {
                    push(
                        fw.port,
                        fw.bind.unwrap_or(LOOPBACK),
                        fw.udp,
                        "emio.toml",
                        format!("[network.\"{name}\"] forward \"{f}\""),
                        None,
                    );
                }
            }
        }
    }
    Ok(ports)
}

/// The ports of the CPC directory `dir`, by its `cpc.toml` and its
/// `emio.toml` (none without one).
pub fn of_dir(dir: &Path) -> Result<Vec<Port>, String> {
    let read = |name: &str| {
        let p = dir.join(name);
        match std::fs::read_to_string(&p) {
            Ok(t) => Ok(Some(t)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", p.display())),
        }
    };
    let cpc = read("cpc.toml")?.ok_or_else(|| format!("{}: no cpc.toml", dir.display()))?;
    of_texts(&cpc, read("emio.toml")?.as_deref())
}

/// A CPC under `$FERRITE_HOME/cpcs/` and the ports it listens on.
#[derive(Clone, Debug)]
pub struct Holder {
    /// Its name, the name of its directory.
    pub cpc: String,
    /// Its directory.
    pub dir: PathBuf,
    /// Its ports.
    pub ports: Vec<Port>,
}

/// The CPCs under `home/cpcs/` and their ports, by name: each directory
/// whose `cpc.toml` reads, but `except` and those whose names begin with
/// a dot (as a CPC directory being written, `.ferrite-new-...`).
pub fn holders(home: &Path, except: &Path) -> Vec<Holder> {
    let Ok(entries) = std::fs::read_dir(home.join("cpcs")) else {
        return Vec::new();
    };
    let mut all: Vec<Holder> = entries
        .flatten()
        .filter_map(|e| {
            let cpc = e.file_name().to_string_lossy().into_owned();
            let dir = e.path();
            if cpc.starts_with('.') || dir == except || !dir.is_dir() {
                return None;
            }
            let ports = of_dir(&dir).ok()?;
            Some(Holder { cpc, dir, ports })
        })
        .collect();
    all.sort_by(|a, b| a.cpc.cmp(&b.cpc));
    all
}

/// The ports of `holders` that are `port`, TCP or UDP as `udp`: each with
/// its CPC.
pub fn held(holders: &[Holder], port: u16, udp: bool) -> Vec<(&Holder, &Port)> {
    holders
        .iter()
        .flat_map(|h| h.ports.iter().map(move |p| (h, p)))
        .filter(|(_, p)| p.port == port && p.udp == udp)
        .collect()
}

/// Whether the port `port` is in use on this host now: a listener of its
/// own on `bind` would share it or be refused ([`refused`]), TCP or UDP
/// as `udp`. An address this host does not have, or a port the user may
/// not bind, does not count.
pub fn in_use(bind: &str, port: u16, udp: bool) -> bool {
    refused(bind, port, udp).is_some_and(|e| means_in_use(&e))
}

/// Why this host would not give the port `port` on `bind`, TCP or UDP as
/// `udp`, to a listener of its own, by a bind tried now: `None` where it
/// is free. For `localhost` both its addresses are tried, but a host
/// without ::1 is not in the way. A port held on ::1 alone is not free,
/// though a CPC would run on 127.0.0.1: a client of `localhost` could
/// reach the program that holds it. Not on Linux another address is tried too
/// (`beside`).
pub fn refused(bind: &str, port: u16, udp: bool) -> Option<Error> {
    let host = if bind.is_empty() { LOOPBACK } else { bind };
    let bound = |host: &str| bind_alone(host, port, udp);
    let (host, six): (_, &[&str]) = if host.eq_ignore_ascii_case(LOCALHOST) {
        (LOOPBACK, &["::1"])
    } else {
        (host, &[])
    };
    if let Err(e) = bound(host) {
        return Some(e);
    }
    // A host without IPv6 refuses its addresses for another reason.
    six.iter()
        .chain(beside(host, cfg!(target_os = "linux")))
        .filter_map(|other| bound(other).err())
        .find(means_in_use)
}

/// A bind of `port` on `host`, given back at once, as std's listeners bind
/// it, but without a listener: one on every address, for a moment only,
/// makes the firewall of Windows and of macOS ask the user about Ferrite.
fn bind_alone(host: &str, port: u16, udp: bool) -> std::io::Result<()> {
    let mut last = Error::from(ErrorKind::AddrNotAvailable);
    for at in (host, port).to_socket_addrs()? {
        let kind = if udp { Type::DGRAM } else { Type::STREAM };
        let bound = Socket::new(Domain::for_address(at), kind, None).and_then(|s| {
            #[cfg(unix)]
            if !udp {
                s.set_reuse_address(true)?;
            }
            s.bind(&at.into())
        });
        match bound {
            Ok(()) => return Ok(()),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// The addresses that a port wanted on `host` must be free on as well.
/// macOS and Windows give a port on one address to a second program
/// while another listens on every address, and the other way round; what
/// connects then reaches one of the two. So there the addresses for
/// every address are tried, of both families as a listener on `::` may
/// take IPv4 as well, and for one of these the loopback addresses.
/// `linux` refuses the bind of `host` itself then, and there the others
/// would only find listeners that are not in the way.
fn beside(host: &str, linux: bool) -> &'static [&'static str] {
    let every = host.parse::<IpAddr>().is_ok_and(|a| a.is_unspecified());
    match (linux, every) {
        (true, _) => &[],
        (false, false) => &["0.0.0.0", "::"],
        (false, true) => &["0.0.0.0", "::", LOOPBACK, "::1"],
    }
}

/// Whether a bind was refused as another program has the port: Windows
/// says so of one held for itself alone by a missing permission.
fn means_in_use(e: &Error) -> bool {
    e.kind() == ErrorKind::AddrInUse || (cfg!(windows) && e.kind() == ErrorKind::PermissionDenied)
}

/// The smallest offset at which none of `ports`, each moved by it, is a
/// port of `holders` or `busy` (a port in use now, [`in_use`]).
pub fn free_offset(
    ports: &[Port],
    holders: &[Holder],
    busy: &dyn Fn(&Port, u16) -> bool,
) -> Result<u16, String> {
    let taken: BTreeSet<(bool, u16)> = holders
        .iter()
        .flat_map(|h| h.ports.iter().map(|p| (p.udp, p.port)))
        .collect();
    let top = ports.iter().map(|p| p.port).max().unwrap_or(0);
    (0..=u16::MAX - top)
        .find(|n| {
            ports.iter().all(|p| {
                let q = p.port + n;
                !taken.contains(&(p.udp, q)) && !busy(p, q)
            })
        })
        .ok_or_else(|| {
            "no offset leaves all of its ports free: they are taken up to 65535".to_string()
        })
}

/// A port, or a partner's port, moved by [`shift`]: where it is named,
/// and its value before and after.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Moved {
    /// The file and the key, as [`Port::place`] gives them.
    pub place: String,
    /// The value as the template has it: a port, `host:port` for `[se]
    /// listen` and a `connect`, the whole `forward`.
    pub from: String,
    /// The value written.
    pub to: String,
}

/// Moves each port that `cpc.toml` and `emio.toml` among `files` name by
/// `n` (D247 N2), the rest of their texts kept and each result checked by
/// reading it: `[se] listen` keeps its host; a port the template leaves
/// to its default is written, under its table, which is added where the
/// template has none; a partner's `rport` or `connect` moves only where
/// it is this CPC's own port on a loopback host. Refused, nothing
/// changed, where a port would pass 65535 or a file does not name its
/// ports as `key = value` lines of their tables. Returns what moved.
pub fn shift(files: &mut [(String, String)], n: u16) -> Result<Vec<Moved>, String> {
    if n == 0 {
        return Ok(Vec::new());
    }
    let text = |name: &str| {
        files
            .iter()
            .find(|(p, _)| p == name)
            .map(|(_, t)| t.clone())
    };
    let cpc = text("cpc.toml").ok_or("the template has no cpc.toml")?;
    let emio = text("emio.toml");
    let own: BTreeSet<u16> = of_texts(&cpc, emio.as_deref())?
        .iter()
        .filter(|p| !p.udp)
        .map(|p| p.port)
        .collect();
    let mut moved = Vec::new();
    let new_cpc = shift_cpc(&cpc, n, &mut moved)?;
    let new_emio = emio
        .as_deref()
        .map(|e| shift_emio(e, n, &own, &mut moved))
        .transpose()?;
    for (p, t) in files.iter_mut() {
        match p.as_str() {
            "cpc.toml" => *t = new_cpc.clone(),
            "emio.toml" => *t = new_emio.clone().unwrap_or_default(),
            _ => {}
        }
    }
    Ok(moved)
}

/// What `ferrite cpc new`, or an import, does with the ports in `files`, the
/// files of the new CPC `cpc` in `dir` under `$FERRITE_HOME` `home`
/// (D247 N2): moves them as `choice` says ([`shift`]) and returns what it
/// says of them. FE0839I gives the ports moved. FE0838W names each port
/// that a CPC under `home/cpcs/` names as well, with that CPC, or that is
/// in use on this host now, and each moved `lport` whose partner is not
/// this CPC, for the partner's `rport` to follow.
pub fn apply(
    files: &mut [(String, String)],
    choice: Choice,
    cpc: &str,
    home: &Path,
    dir: &Path,
) -> Result<Vec<Message>, String> {
    let texts = |files: &[(String, String)]| {
        let text = |name: &str| {
            files
                .iter()
                .find(|(p, _)| p == name)
                .map(|(_, t)| t.clone())
        };
        (text("cpc.toml"), text("emio.toml"))
    };
    let (Some(c), e) = texts(files) else {
        return Ok(Vec::new());
    };
    let holders = holders(home, dir);
    let n = match choice {
        Choice::Template => 0,
        Choice::Offset(n) => n,
        Choice::Free => free_offset(&of_texts(&c, e.as_deref())?, &holders, &|p, q| {
            in_use(&p.bind, q, p.udp)
        })
        .map_err(|e| format!("CPC {cpc}: {e}"))?,
    };
    let moved = shift(files, n)?;
    let mut said = Vec::new();
    if choice == Choice::Free || n > 0 {
        let how = if choice == Choice::Free {
            " (the smallest offset at which none is a port of a CPC under $FERRITE_HOME/cpcs/ or \
             in use on this host now)"
        } else {
            ""
        };
        let list = if moved.is_empty() {
            "none".to_string()
        } else {
            moved
                .iter()
                .map(|m| format!("{} {} to {}", m.place, m.from, m.to))
                .collect::<Vec<_>>()
                .join("; ")
        };
        said.push(Message::info(
            number::PORTS_MOVED,
            format!("the ports of {cpc} moved by {n}{how}: {list}"),
        ));
    }
    let (Some(c), e) = texts(files) else {
        return Ok(said);
    };
    let hint = "`--port-offset <n>` or `--free-ports` gives a new CPC other ports";
    // Per holder, and then in use now: each port with its place, and the
    // holder's place where it is another.
    let mut by_holder: BTreeMap<&str, (&Holder, Vec<String>)> = BTreeMap::new();
    let mut busy = Vec::new();
    let mut partners = Vec::new();
    for p in of_texts(&c, e.as_deref())? {
        let named = |q: Option<&Port>| {
            let udp = if p.udp { " UDP" } else { "" };
            match q {
                Some(q) if q.place() != p.place() => {
                    format!("{}{udp} {} (its {})", p.place(), p.port, q.place())
                }
                _ => format!("{}{udp} {}", p.place(), p.port),
            }
        };
        let by = held(&holders, p.port, p.udp);
        for (h, q) in &by {
            by_holder
                .entry(h.cpc.as_str())
                .or_insert((h, Vec::new()))
                .1
                .push(named(Some(q)));
        }
        if by.is_empty() && in_use(&p.bind, p.port, p.udp) {
            busy.push(named(None));
        }
        // A moved lport whose partner is not this CPC: the partner's own
        // rport names the port as it was.
        if n > 0
            && let Some(partner) = &p.partner
            && let Some(rport) = p
                .key
                .strip_suffix(" lport")
                .map(|d| format!("{} {d} rport", p.file))
            && !moved.iter().any(|m| m.place == rport)
        {
            let from = p.port - n;
            partners.push(Message::warning(
                number::PORT_HELD,
                format!(
                    "{}: port {from} is {} now; its partner at {partner} reaches it as its \
                     `rport`: set that to {}",
                    p.place(),
                    p.port,
                    p.port
                ),
            ));
        }
    }
    let count = |v: &[String]| {
        if v.len() == 1 {
            format!("a port of {cpc} is")
        } else {
            format!("{} ports of {cpc} are", v.len())
        }
    };
    for (h, ports) in by_holder.values() {
        said.push(Message::warning(
            number::PORT_HELD,
            format!(
                "{} the CPC {}'s as well ({}): {}; the two cannot run at the same time; \
                 {hint}",
                count(ports),
                h.cpc,
                h.dir.display(),
                ports.join("; ")
            ),
        ));
    }
    if !busy.is_empty() {
        said.push(Message::warning(
            number::PORT_HELD,
            format!(
                "{} in use on this host now (by a CPC elsewhere or another program): {}; \
                 {hint}",
                count(&busy),
                busy.join("; ")
            ),
        ));
    }
    said.extend(partners);
    Ok(said)
}

/// `port` moved by `n`, refused past 65535.
fn plus(port: u16, n: u16, place: &str) -> Result<u16, String> {
    port.checked_add(n).ok_or_else(|| {
        format!("{place}: port {port} moved by {n} is past 65535; nothing is written")
    })
}

/// `cpc.toml`'s ports moved by `n` ([`shift`]).
fn shift_cpc(text: &str, n: u16, moved: &mut Vec<Moved>) -> Result<String, String> {
    let mut want: Cpc = toml::from_str(text).map_err(|e| format!("cpc.toml: {e}"))?;
    let mut new = text.to_string();
    if want.tn3270.port != 0 {
        let from = want.tn3270.port;
        let to = plus(from, n, "cpc.toml [tn3270] port")?;
        new = set(&new, "tn3270", "port", &to.to_string());
        want.tn3270.port = to;
        moved.push(Moved {
            place: "cpc.toml [tn3270] port".into(),
            from: from.to_string(),
            to: to.to_string(),
        });
    }
    if let Some((host, from)) = listen_parts(&want.se.listen) {
        let to = plus(from, n, "cpc.toml [se] listen")?;
        let value = format!("{host}:{to}");
        new = set(
            &new,
            "se",
            "listen",
            &format!("\"{}\"", toml_inside(&value)),
        );
        moved.push(Moved {
            place: "cpc.toml [se] listen".into(),
            from: want.se.listen.clone(),
            to: value.clone(),
        });
        want.se.listen = value;
    }
    if let Some(d) = want.device_server.as_mut()
        && d.port != 0
    {
        let from = d.port;
        let to = plus(from, n, "cpc.toml [device-server] port")?;
        new = set(&new, "device-server", "port", &to.to_string());
        d.port = to;
        moved.push(Moved {
            place: "cpc.toml [device-server] port".into(),
            from: from.to_string(),
            to: to.to_string(),
        });
    }
    if toml::from_str::<Cpc>(&new).ok().as_ref() != Some(&want) {
        return Err(format!(
            "cpc.toml: its ports cannot be moved by {n}: one is not named as a `key = value` line \
             of its table; nothing is written"
        ));
    }
    Ok(new)
}

/// One change of a line of `emio.toml` ([`shift_emio`]).
#[derive(Clone, Debug)]
enum Edit {
    /// The integer `key` from one port to another.
    Int(String, u16, u16),
    /// `connect` from one `host:port` to another.
    Connect(String, String),
    /// A `forward` from one text to another.
    Forward(String, String),
}

/// `emio.toml`'s ports moved by `n` ([`shift`]); `own` the CPC's own TCP
/// ports before, for the partners that are the CPC itself.
fn shift_emio(
    text: &str,
    n: u16,
    own: &BTreeSet<u16>,
    moved: &mut Vec<Moved>,
) -> Result<String, String> {
    let mut want: toml::Table = text.parse().map_err(|e| format!("emio.toml: {e}"))?;
    let mut plan: BTreeMap<(String, String), Vec<Edit>> = BTreeMap::new();
    for (number, entry) in tables(&want, "device") {
        let place = |key: &str| format!("emio.toml [device.\"{number}\"] {key}");
        let mut edits = Vec::new();
        for key in LISTENING {
            if let Some(from) = int(entry, key) {
                edits.push(Edit::Int(key.into(), from, plus(from, n, &place(key))?));
            }
        }
        let rhost = entry.get("rhost").and_then(|v| v.as_str());
        if let (Some(host), Some(from)) = (rhost, int(entry, "rport"))
            && loopback(host)
            && own.contains(&from)
        {
            edits.push(Edit::Int(
                "rport".into(),
                from,
                plus(from, n, &place("rport"))?,
            ));
        }
        if let Some(c) = entry.get("connect").and_then(|v| v.as_str())
            && let Some((host, from)) = listen_parts(c)
            && loopback(unbracketed(host))
            && own.contains(&from)
        {
            let to = plus(from, n, &place("connect"))?;
            edits.push(Edit::Connect(c.to_string(), format!("{host}:{to}")));
        }
        if !edits.is_empty() {
            plan.insert(("device".into(), number.to_string()), edits);
        }
    }
    for (name, network) in tables(&want, "network") {
        let mut edits = Vec::new();
        for f in forwards(network) {
            if let Some(fw) = Forward::parse(f) {
                let place = format!("emio.toml [network.\"{name}\"] forward \"{f}\"");
                edits.push(Edit::Forward(
                    f.to_string(),
                    fw.moved(plus(fw.port, n, &place)?),
                ));
            }
        }
        if !edits.is_empty() {
            plan.insert(("network".into(), name.to_string()), edits);
        }
    }

    // The table as it is to read, and what moved.
    for ((kind, name), edits) in &plan {
        let Some(entry) = want
            .get_mut(kind.as_str())
            .and_then(|v| v.as_table_mut())
            .and_then(|t| t.get_mut(name.as_str()))
            .and_then(|v| v.as_table_mut())
        else {
            continue;
        };
        for e in edits {
            match e {
                Edit::Int(key, from, to) => {
                    entry.insert(key.clone(), toml::Value::Integer(i64::from(*to)));
                    moved.push(Moved {
                        place: format!("emio.toml [{kind}.\"{name}\"] {key}"),
                        from: from.to_string(),
                        to: to.to_string(),
                    });
                }
                Edit::Connect(from, to) => {
                    entry.insert("connect".into(), toml::Value::String(to.clone()));
                    moved.push(Moved {
                        place: format!("emio.toml [{kind}.\"{name}\"] connect"),
                        from: from.clone(),
                        to: to.clone(),
                    });
                }
                Edit::Forward(from, to) => {
                    if let Some(list) = entry.get_mut("forward").and_then(|v| v.as_array_mut()) {
                        for v in list.iter_mut() {
                            if v.as_str() == Some(from.as_str()) {
                                *v = toml::Value::String(to.clone());
                            }
                        }
                    }
                    moved.push(Moved {
                        place: format!("emio.toml [{kind}.\"{name}\"] forward"),
                        from: from.clone(),
                        to: to.clone(),
                    });
                }
            }
        }
    }

    // The text, line by line within each table.
    let mut new = String::with_capacity(text.len() + 16);
    let mut current: Option<&Vec<Edit>> = None;
    for line in text.split_inclusive('\n') {
        if let Some(h) = header(line) {
            current = plan.get(&h);
            new.push_str(line);
            continue;
        }
        let Some(edits) = current else {
            new.push_str(line);
            continue;
        };
        let mut l = line.to_string();
        for e in edits {
            match e {
                Edit::Int(key, from, to) => {
                    if let Some((k, at)) = assignment(&l)
                        && k == key
                        && l[at.clone()].parse::<u16>().ok() == Some(*from)
                    {
                        l.replace_range(at, &to.to_string());
                    }
                }
                Edit::Connect(from, to) => {
                    if let Some((k, at)) = assignment(&l)
                        && k == "connect"
                        && l[at.clone()] == format!("\"{from}\"")
                    {
                        l.replace_range(at, &format!("\"{to}\""));
                    }
                }
                Edit::Forward(from, to) => {
                    l = l.replace(&format!("\"{from}\""), &format!("\"{to}\""));
                }
            }
        }
        new.push_str(&l);
    }
    if new.parse::<toml::Table>().ok().as_ref() != Some(&want) {
        return Err(format!(
            "emio.toml: its ports cannot be moved by {n}: one is not named as a `key = value` line \
             of its table; nothing is written"
        ));
    }
    Ok(new)
}

/// `text` with `key = value` in its table `[table]`: the key's line
/// changed, or added after the table's header, or the table added at the
/// end. The value is written as given.
fn set(text: &str, table: &str, key: &str, value: &str) -> String {
    let mut new = String::with_capacity(text.len() + key.len() + value.len() + 16);
    let mut inside = false;
    let mut done = false;
    let mut header_at = None;
    for line in text.split_inclusive('\n') {
        if let Some((t, name)) = header(line) {
            inside = name.is_empty() && t == table;
            if inside && !done && header_at.is_none() {
                new.push_str(line);
                if !line.ends_with('\n') {
                    new.push('\n');
                }
                header_at = Some(new.len());
                continue;
            }
        } else if inside
            && !done
            && let Some((k, at)) = assignment(line)
            && k == key
        {
            let mut l = line.to_string();
            l.replace_range(at, value);
            new.push_str(&l);
            done = true;
            continue;
        }
        new.push_str(line);
    }
    if done {
        return new;
    }
    let line = format!("{key} = {value}\n");
    match header_at {
        Some(at) => new.insert_str(at, &line),
        None => {
            if !new.is_empty() && !new.ends_with('\n') {
                new.push('\n');
            }
            new.push_str(&format!("\n[{table}]\n{line}"));
        }
    }
    new
}

/// The table a header line opens, `[kind]` or `[kind."name"]`: the kind
/// and the name, empty for none; none for another line, or an array of
/// tables.
fn header(line: &str) -> Option<(String, String)> {
    let l = line.trim();
    let inner = l.strip_prefix('[')?;
    if inner.starts_with('[') {
        return None;
    }
    let inner = inner[..inner.find(']')?].trim();
    let (kind, name) = match inner.split_once('.') {
        Some((k, n)) => (k.trim(), n.trim()),
        None => (inner, ""),
    };
    let unquoted = |s: &str| s.trim_matches(|c| c == '"' || c == '\'').to_string();
    Some((unquoted(kind), unquoted(name)))
}

/// A line `key = value` with a value of one word (a number) or a basic
/// string: its key, and where the value lies in the line.
fn assignment(line: &str) -> Option<(&str, std::ops::Range<usize>)> {
    let body = line.trim_start();
    let indent = line.len() - body.len();
    let eq = body.find('=')?;
    let key = body[..eq].trim();
    if key.is_empty()
        || !key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return None;
    }
    let after = &body[eq + 1..];
    let start = indent + eq + 1 + (after.len() - after.trim_start().len());
    let v = &line[start..];
    let len = if let Some(rest) = v.strip_prefix('"') {
        rest.find('"')? + 2
    } else {
        v.find(|c: char| !c.is_ascii_digit()).unwrap_or(v.len())
    };
    (len > 0).then_some((key, start..start + len))
}

/// `host:port` split at its last colon: the host as written (an IPv6
/// address in its brackets) and the port; none for port 0 or another
/// text.
fn listen_parts(s: &str) -> Option<(&str, u16)> {
    let (host, port) = s.rsplit_once(':')?;
    let port: u16 = port.parse().ok()?;
    (port != 0 && !host.is_empty()).then_some((host, port))
}

/// An IPv6 address without its brackets; another host as it is.
fn unbracketed(host: &str) -> &str {
    host.strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host)
}

/// Whether `host` is this host by its loopback: `localhost`, or an
/// address of 127.0.0.0/8 or `::1`.
fn loopback(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || unbracketed(host)
            .parse::<IpAddr>()
            .is_ok_and(|a| a.is_loopback())
}

/// The partner of an entry with `rhost` and `rport`: `rhost:rport`, an
/// IPv6 address in brackets.
fn partner_of(entry: &toml::Table) -> Option<String> {
    let host = entry.get("rhost")?.as_str()?;
    let port = int(entry, "rport")?;
    Some(if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    })
}

/// The tables of `t`'s table `kind` (`device`, `network`), by name.
fn tables<'a>(t: &'a toml::Table, kind: &str) -> Vec<(&'a str, &'a toml::Table)> {
    t.get(kind)
        .and_then(|v| v.as_table())
        .map(|all| {
            all.iter()
                .filter_map(|(k, v)| Some((k.as_str(), v.as_table()?)))
                .collect()
        })
        .unwrap_or_default()
}

/// The `forward` texts of a network's table.
fn forwards(network: &toml::Table) -> Vec<&str> {
    network
        .get("forward")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_default()
}

/// The integer `key` of `entry` as a port other than 0.
fn int(entry: &toml::Table, key: &str) -> Option<u16> {
    let v = entry.get(key)?.as_integer()?;
    u16::try_from(v).ok().filter(|p| *p != 0)
}

/// A host's port forwarded to a guest's, `PROTOCOL:[ADDRESS:]PORT:GUEST`
/// (the NAT of a CTCI network, `ferrite_host::nat::Forward`).
struct Forward<'a> {
    udp: bool,
    protocol: &'a str,
    bind: Option<&'a str>,
    port: u16,
    guest: &'a str,
}

impl<'a> Forward<'a> {
    fn parse(s: &'a str) -> Option<Self> {
        let parts: Vec<&str> = s.split(':').collect();
        let (protocol, bind, port, guest) = match parts[..] {
            [p, port, guest] => (p, None, port, guest),
            [p, bind, port, guest] => (p, Some(bind), port, guest),
            _ => return None,
        };
        let udp = match protocol {
            "tcp" => false,
            "udp" => true,
            _ => return None,
        };
        let port: u16 = port.parse().ok().filter(|p| *p != 0)?;
        Some(Self {
            udp,
            protocol,
            bind,
            port,
            guest,
        })
    }

    /// The text with the host's port `port`.
    fn moved(&self, port: u16) -> String {
        match self.bind {
            Some(b) => format!("{}:{b}:{port}:{}", self.protocol, self.guest),
            None => format!("{}:{port}:{}", self.protocol, self.guest),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, UdpSocket};

    const CPC: &str = "name = \"ONE\"\nmodel = \"3033\"\nstorage = 16\n\n[tn3270]\nport = 3270 # the \
                       consoles\nbind = \"127.0.0.1\"\n";

    const EMIO: &str = "\
[device.\"00C\"]
backend = \"socket-reader\"
port = 3505
[device.\"010\"]
backend = \"tn3270\"
# MVSDDT's pair: the partner is a program of its own.
[device.\"610\"]
backend = \"ctct\"
lport = 17610
rhost = \"127.0.0.1\"
rport = 18610
# A loopback pair within the CPC.
[device.\"620\"]
backend = \"ctce\"
lport = 4620
rhost = \"127.0.0.1\"
rport = 4621
[device.\"621\"]
backend = \"ctce\"
rport = 4620
rhost = \"localhost\"
lport = 4621
# NJE to another host, its rport the same number as the lport.
[device.\"602\"]
backend = \"tcpnje\"
lnode = \"SYSA\"
rnode = \"SYSB\"
lport = 1175
rhost = \"10.10.10.10\"
rport = 1175
[device.\"630\"]
backend = \"ctca\"
listen = 4630
[device.\"631\"]
backend = \"ctca\"
connect = \"127.0.0.1:4630\"
[device.\"632\"]
backend = \"ctca\"
connect = \"192.0.2.1:4630\"
[device.\"670\"]
backend = \"bsc-line\"
port = 0

[network.\"lan\"]
guest = \"10.0.0.2\"
host = \"10.0.0.1\"
forward = [
    \"tcp:3000:80\",
    \"udp:0.0.0.0:7777:7\",
]
";

    fn places(ports: &[Port]) -> Vec<(String, u16, bool)> {
        ports.iter().map(|p| (p.place(), p.port, p.udp)).collect()
    }

    /// P1: the ports a CPC listens on, with the defaults of `cpc.toml`;
    /// a partner's port is not one, nor port 0.
    #[test]
    fn the_ports_of_a_cpc() {
        let ports = of_texts(CPC, Some(EMIO)).unwrap();
        let want: Vec<(String, u16, bool)> = [
            ("cpc.toml [tn3270] port", 3270, false),
            ("cpc.toml [se] listen", 9950, false),
            ("emio.toml [device.\"00C\"] port", 3505, false),
            ("emio.toml [device.\"602\"] lport", 1175, false),
            ("emio.toml [device.\"610\"] lport", 17610, false),
            ("emio.toml [device.\"620\"] lport", 4620, false),
            ("emio.toml [device.\"621\"] lport", 4621, false),
            ("emio.toml [device.\"630\"] listen", 4630, false),
            (
                "emio.toml [network.\"lan\"] forward \"tcp:3000:80\"",
                3000,
                false,
            ),
            (
                "emio.toml [network.\"lan\"] forward \"udp:0.0.0.0:7777:7\"",
                7777,
                true,
            ),
        ]
        .iter()
        .map(|(p, n, u)| ((*p).to_string(), *n, *u))
        .collect();
        let mut got = places(&ports);
        got.sort();
        let mut want = want;
        want.sort();
        assert_eq!(got, want);
        let nje = ports.iter().find(|p| p.port == 1175).unwrap();
        assert_eq!(nje.partner.as_deref(), Some("10.10.10.10:1175"));
        let udp = ports.iter().find(|p| p.udp).unwrap();
        assert_eq!(udp.bind, "0.0.0.0");
        let server = format!("{CPC}\n[device-server]\nport = 3990\n");
        let ports = of_texts(&server, None).unwrap();
        assert!(
            ports
                .iter()
                .any(|p| p.place() == "cpc.toml [device-server] port")
        );
    }

    /// P2: each port moved by the offset, the host of `[se] listen` kept,
    /// a default written out, the loopback pairs within the CPC moved
    /// together, a partner elsewhere and port 0 left.
    #[test]
    fn the_ports_moved_by_an_offset() {
        let mut files = vec![
            ("cpc.toml".to_string(), CPC.to_string()),
            ("emio.toml".to_string(), EMIO.to_string()),
        ];
        let moved = shift(&mut files, 2).unwrap();
        let cpc = &files[0].1;
        let emio = &files[1].1;
        assert!(cpc.contains("port = 3272 # the consoles\n"), "{cpc}");
        assert!(
            cpc.ends_with("\n[se]\nlisten = \"127.0.0.1:9952\"\n"),
            "{cpc}"
        );
        for (line, there) in [
            ("port = 3507\n", true),
            ("lport = 17612\n", true),
            ("rport = 18610\n", true),
            ("lport = 4622\nrhost = \"127.0.0.1\"\nrport = 4623\n", true),
            ("rport = 4622\nrhost = \"localhost\"\nlport = 4623\n", true),
            (
                "lport = 1177\nrhost = \"10.10.10.10\"\nrport = 1175\n",
                true,
            ),
            ("listen = 4632\n", true),
            ("connect = \"127.0.0.1:4632\"\n", true),
            ("connect = \"192.0.2.1:4630\"\n", true),
            ("port = 0\n", true),
            ("\"tcp:3002:80\",\n", true),
            ("\"udp:0.0.0.0:7779:7\",\n", true),
        ] {
            assert_eq!(emio.contains(line), there, "{line}: {emio}");
        }
        assert!(emio.contains("# MVSDDT's pair"));
        let set = |v: &[Port]| v.iter().map(|p| (p.udp, p.port)).collect::<BTreeSet<_>>();
        let after = set(&of_texts(cpc, Some(emio)).unwrap());
        let before = set(&of_texts(CPC, Some(EMIO)).unwrap());
        assert_eq!(after, before.iter().map(|(u, p)| (*u, p + 2)).collect());
        assert!(moved.contains(&Moved {
            place: "cpc.toml [se] listen".into(),
            from: "127.0.0.1:9950".into(),
            to: "127.0.0.1:9952".into(),
        }));
        assert!(moved.contains(&Moved {
            place: "emio.toml [device.\"631\"] connect".into(),
            from: "127.0.0.1:4630".into(),
            to: "127.0.0.1:4632".into(),
        }));
        assert!(!moved.iter().any(|m| m.place.contains("\"602\"] rport")));

        // The host of [se] listen, IPv6 in brackets or a wildcard, kept;
        // a [tn3270] without its port gets one.
        for (listen, want) in [
            ("[::1]:9950", "[::1]:9951"),
            ("0.0.0.0:9950", "0.0.0.0:9951"),
            ("127.0.0.1:0", "127.0.0.1:0"),
        ] {
            let text = format!(
                "name = \"ONE\"\nmodel = \"3033\"\nstorage = 16\n[tn3270]\nbind = \"0.0.0.0\"\n\
                 [se]\nlisten = \"{listen}\"\n"
            );
            let mut files = vec![("cpc.toml".to_string(), text)];
            shift(&mut files, 1).unwrap();
            let c: Cpc = toml::from_str(&files[0].1).unwrap();
            assert_eq!(c.se.listen, want);
            assert_eq!((c.tn3270.port, c.tn3270.bind.as_str()), (3271, "0.0.0.0"));
        }

        // Past 65535: refused, nothing changed.
        let mut files = vec![("cpc.toml".to_string(), CPC.to_string())];
        let e = shift(&mut files, 63000).unwrap_err();
        assert!(
            e.contains("[tn3270] port: port 3270 moved by 63000 is past 65535"),
            "{e}"
        );
        assert_eq!(files[0].1, CPC);
        assert_eq!(shift(&mut files, 0).unwrap(), Vec::new());
        assert_eq!(files[0].1, CPC);

        // A port not on a line of its own: refused.
        let inline = "[device.\"00C\"]\nbackend = \"socket-reader\"\nport = 3505\n\
                      [device.\"00D\"]\nbackend = \"socket-reader\"\nport = 3506\n";
        let odd = inline.replace("port = 3506\n", "port = 0x0DB2\n");
        let mut files = vec![
            ("cpc.toml".to_string(), CPC.to_string()),
            ("emio.toml".to_string(), odd.clone()),
        ];
        let e = shift(&mut files, 1).unwrap_err();
        assert!(
            e.starts_with("emio.toml: its ports cannot be moved by 1"),
            "{e}"
        );
        assert_eq!(files[1].1, odd);
    }

    /// P3: the smallest offset at which none of the ports is another
    /// CPC's or in use, UDP and TCP apart.
    #[test]
    fn the_smallest_free_offset() {
        let ours = of_texts(CPC, Some(EMIO)).unwrap();
        let other = |ports: &[(u16, bool)]| Holder {
            cpc: "OTHER".into(),
            dir: PathBuf::from("/x"),
            ports: ports
                .iter()
                .map(|(p, u)| Port {
                    port: *p,
                    bind: LOOPBACK.into(),
                    udp: *u,
                    file: "cpc.toml",
                    key: "[tn3270] port".into(),
                    partner: None,
                })
                .collect(),
        };
        let none = |_: &Port, _: u16| false;
        assert_eq!(free_offset(&ours, &[], &none), Ok(0));
        // 3270 another CPC's: 1; 3271 too: 2; 7779 in use as UDP: 3;
        // 7780 another CPC's as TCP only.
        let holders = [other(&[(3270, false), (3271, false), (7780, false)])];
        assert_eq!(free_offset(&ours, &holders, &none), Ok(2));
        let busy = |p: &Port, q: u16| p.udp && q == 7779;
        assert_eq!(free_offset(&ours, &holders, &busy), Ok(3));
        let all = |_: &Port, _: u16| true;
        assert!(free_offset(&ours, &holders, &all).is_err());
        assert_eq!(held(&holders, 3271, false).len(), 1);
        assert!(held(&holders, 3271, true).is_empty());
    }

    /// A port bound now is in use; the same port as the other protocol
    /// is not.
    #[test]
    fn a_port_in_use_now() {
        let l = TcpListener::bind((LOOPBACK, 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        assert!(in_use(LOOPBACK, port, false));
        drop(l);
        let u = UdpSocket::bind((LOOPBACK, 0)).unwrap();
        let port = u.local_addr().unwrap().port();
        assert!(in_use(LOOPBACK, port, true));
    }

    /// On every host: a port is in use on one address while another
    /// program listens on every address, and on every address while it
    /// listens on one.
    #[test]
    fn a_port_in_use_on_another_address() {
        for (listening, wanted) in [
            ("0.0.0.0", LOOPBACK),
            ("0.0.0.0", ""),
            (LOOPBACK, "0.0.0.0"),
            (LOOPBACK, LOOPBACK),
        ] {
            let l = TcpListener::bind((listening, 0)).unwrap();
            let port = l.local_addr().unwrap().port();
            assert!(in_use(wanted, port, false), "{listening}, {wanted:?}");
            let ours = Port {
                port,
                bind: wanted.into(),
                udp: false,
                file: "cpc.toml",
                key: "port".into(),
                partner: None,
            };
            let busy = |p: &Port, q: u16| in_use(&p.bind, q, p.udp);
            assert_ne!(free_offset(&[ours], &[], &busy), Ok(0));
        }
    }

    /// `localhost` is in use if one of its two addresses is.
    #[test]
    fn a_port_in_use_on_localhost() {
        let port = crate::free_port::free_port();
        let l = TcpListener::bind((LOOPBACK, port)).unwrap();
        assert!(in_use("LocalHost", port, false));
        drop(l);
        assert!(!in_use(LOCALHOST, port, false));
        let Ok(l) = TcpListener::bind(("::1", 0)) else {
            assert!(
                std::env::var_os("FERRITE_TEST_IPV6").is_none(),
                "FERRITE_TEST_IPV6 is set, and this host does not have ::1"
            );
            let _ = std::io::Write::write_all(
                &mut std::io::stderr(),
                b"SKIPPED in a_port_in_use_on_localhost: this host does not have ::1\n",
            );
            return;
        };
        let port = l.local_addr().unwrap().port();
        assert!(in_use(LOCALHOST, port, false));
    }

    /// The addresses tried beside the listener's own.
    #[test]
    fn the_addresses_beside() {
        for host in [LOOPBACK, "0.0.0.0", "::", "192.0.2.1", "localhost"] {
            assert!(beside(host, true).is_empty(), "{host}");
        }
        for host in [LOOPBACK, "192.0.2.1", "::1", "localhost"] {
            assert_eq!(beside(host, false), ["0.0.0.0", "::"], "{host}");
        }
        for host in ["0.0.0.0", "::"] {
            let tried = beside(host, false);
            assert_eq!(tried, ["0.0.0.0", "::", "127.0.0.1", "::1"], "{host}");
        }
    }

    /// What `cpc new` says: a holder named with its place and directory;
    /// a moved `lport` whose partner is not the CPC itself named with the
    /// partner; the ports moved.
    #[test]
    fn what_cpc_new_says_of_the_ports() {
        let home = std::env::temp_dir().join(format!("ferrite-ports-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let other = home.join("cpcs").join("OTHER");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("cpc.toml"), CPC).unwrap();
        std::fs::write(
            other.join("emio.toml"),
            "[device.\"01A\"]\nbackend = \"socket-reader\"\nport = 3505\n\
             [network.\"wan\"]\nforward = [\"udp:7777:9\", \"tcp:7777:9\"]\n",
        )
        .unwrap();
        std::fs::create_dir_all(home.join("cpcs/.ferrite-new-x")).unwrap();
        std::fs::write(home.join("cpcs/.ferrite-new-x/cpc.toml"), CPC).unwrap();
        let files = || {
            vec![
                ("cpc.toml".to_string(), CPC.to_string()),
                ("emio.toml".to_string(), EMIO.to_string()),
            ]
        };
        let new = home.join("cpcs/NEW");
        let texts = |said: &[Message]| said.iter().map(|m| m.to_string()).collect::<Vec<_>>();

        let mut f = files();
        let said = texts(&apply(&mut f, Choice::Template, "NEW", &home, &new).unwrap());
        assert_eq!(f, files());
        let held: Vec<_> = said.iter().filter(|m| m.contains("the CPC ")).collect();
        assert_eq!(
            held,
            [&format!(
                "FE0838W 4 ports of NEW are the CPC OTHER's as well ({}): cpc.toml [tn3270] port \
                 3270; cpc.toml [se] listen 9950; emio.toml [device.\"00C\"] port 3505 (its \
                 emio.toml [device.\"01A\"] port); emio.toml [network.\"lan\"] forward \
                 \"udp:0.0.0.0:7777:7\" UDP 7777 (its emio.toml [network.\"wan\"] forward \
                 \"udp:7777:9\"); the two cannot run at the same time; \
                 `--port-offset <n>` or `--free-ports` gives a new CPC other ports",
                other.display()
            )],
            "{said:#?}"
        );
        assert!(!said.iter().any(|m| m.starts_with("FE0839I")));

        let mut f = files();
        let said = texts(&apply(&mut f, Choice::Offset(2), "NEW", &home, &new).unwrap());
        assert!(
            said[0].starts_with(
                "FE0839I the ports of NEW moved by 2: cpc.toml [tn3270] port 3270 to 3272; "
            ),
            "{}",
            said[0]
        );
        let partners: Vec<_> = said.iter().filter(|m| m.contains("its partner")).collect();
        assert_eq!(
            partners,
            [
                "FE0838W emio.toml [device.\"602\"] lport: port 1175 is 1177 now; its partner at \
                 10.10.10.10:1175 reaches it as its `rport`: set that to 1177",
                "FE0838W emio.toml [device.\"610\"] lport: port 17610 is 17612 now; its partner \
                 at 127.0.0.1:18610 reaches it as its `rport`: set that to 17612",
            ],
            "{said:#?}"
        );

        let mut f = files();
        let said = texts(&apply(&mut f, Choice::Free, "NEW", &home, &new).unwrap());
        assert!(
            said[0].contains("(the smallest offset at which none is a port of a CPC"),
            "{}",
            said[0]
        );
        assert!(!said.iter().any(|m| m.contains("the CPC ")), "{said:#?}");
        assert_ne!(f, files());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_lines_as_written() {
        assert_eq!(
            header("[device.\"00C\"]  # x\n"),
            Some(("device".into(), "00C".into()))
        );
        assert_eq!(header("[ se ]\n"), Some(("se".into(), String::new())));
        assert_eq!(header("[[x]]\n"), None);
        assert_eq!(header("port = 1\n"), None);
        let l = "  lport = 17610   # the server's\n";
        let (k, at) = assignment(l).unwrap();
        assert_eq!((k, &l[at]), ("lport", "17610"));
        let l = "listen = \"[::1]:9950\"\n";
        let (k, at) = assignment(l).unwrap();
        assert_eq!((k, &l[at]), ("listen", "\"[::1]:9950\""));
        assert!(assignment("# port = 1\n").is_none());
        assert!(loopback("127.0.0.2") && loopback("[::1]") && loopback("LOCALHOST"));
        assert!(!loopback("10.10.10.10"));
        assert_eq!(listen_parts("[::1]:9950"), Some(("[::1]", 9950)));
        assert_eq!(listen_parts("127.0.0.1:0"), None);
    }
}
