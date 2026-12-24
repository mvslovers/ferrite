//! How `ferritectl` finds the SE a command goes to, and the token it
//! presents there (D251 Q1): the SE that `--se` or `FERRITE_SE` names;
//! else the CPC's, by its entry in `cpcs.toml` ([`ferrite_hmc::inventory`]),
//! then by the record of an SE of this user that runs on this host
//! ([`ferrite_se_api::record`]).
//!
//! Each token goes only to the SE it is of: `FERRITE_SE_TOKEN` to an
//! address of `--se` or `FERRITE_SE`, an entry's `token_file` to the
//! entry's SE, and the token in a CPC directory to the SE that runs for
//! that directory, at the address it says (D251 Q4).

use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ferrite_hmc::inventory::{self, Entry, Inventory, same};
use ferrite_se_api::record::{self, Record};
use ferrite_se_api::token as api_token;
use ferrite_se_client::{ApiToken, Client, Options, Tcp};

use crate::args::{Args, Command};
use crate::outcome::{End, Fail, NOT_SENT, Outcome};

/// Where the SE's address came from, which an SE not reached names
/// (D246).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SeFrom {
    /// `--se`.
    Option,
    /// `FERRITE_SE`.
    Environment,
    /// An entry in `cpcs.toml` (D246 Q3).
    Entry {
        /// The CPC's name in it.
        cpc: String,
        /// The file.
        file: PathBuf,
    },
    /// The record of an SE that runs on this host (D251 M2).
    Record {
        /// The CPC's name in it.
        cpc: String,
        /// The CPC directory.
        directory: PathBuf,
    },
}

impl std::fmt::Display for SeFrom {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Option => write!(f, "--se"),
            Self::Environment => write!(f, "FERRITE_SE"),
            Self::Entry { cpc, file } => write!(f, "{cpc}'s entry in {}", file.display()),
            Self::Record { cpc, directory } => {
                write!(f, "the record of {cpc}'s SE of {}", directory.display())
            }
        }
    }
}

/// The SE a command goes to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reached {
    /// Its host and port.
    pub address: String,
    /// Where they came from.
    pub from: SeFrom,
    /// Its record, where it is an SE of this user that runs on this host.
    recorded: Option<Record>,
    /// The token the requests present.
    pub token: Option<ApiToken>,
    /// The entry of `login`'s that the token is from.
    login: Option<Entry>,
    /// The CPC that was taken without being named, the only one known.
    pub only: Option<String>,
    /// The CPC the command goes to, by the SE's name for it (an entry's
    /// `cpc_name`); none for the SE's own command that names none, and
    /// where only the SE is named.
    pub cpc: Option<String>,
    /// The name of its entry, where that is another than the CPC's own.
    pub alias: Option<String>,
}

impl Reached {
    /// The connection to it: to a recorded SE only while that SE runs at
    /// the address.
    pub fn tcp(&self) -> Tcp {
        match &self.recorded {
            Some(r) => Tcp::recorded(r),
            None => Tcp::new(self.address.clone()),
        }
    }

    /// The end `end` of a command at this SE, told by what is known of it:
    /// one not reached with where its address came from (D246); one that
    /// refuses the token `login` kept with the command that keeps the new
    /// one.
    pub fn told(&self, end: &mut End) {
        let Some(message) = &mut end.message else {
            return;
        };
        if end.outcome == Outcome::NotSent {
            message.push_str(&format!("; the SE {} is from {}", self.address, self.from));
        }
        if let Some(entry) = &self.login
            && end.details.get("status").is_some_and(|s| *s == 401)
        {
            *message = format!(
                "refused: 401 unauthenticated: {}'s token is no longer valid; `ferritectl login \
                 {}` takes the new one",
                entry.name, entry.se
            );
        }
    }
}

/// Where `ferritectl` looks.
#[derive(Clone, Copy, Debug)]
pub struct Places<'a> {
    /// Its configuration directory, that of `cpcs.toml`.
    pub config: Option<&'a Path>,
    /// The directory of the records of the SEs that run.
    pub run: Option<&'a Path>,
    /// `$FERRITE_HOME`, with the user's CPC directories in `cpcs/`.
    pub home: Option<&'a Path>,
    /// `FERRITE_SE_TOKEN`.
    pub token: Option<&'a str>,
}

pub fn usage(message: String) -> Fail {
    Box::new(End::fail(Outcome::Usage, message))
}

pub fn not_sent(message: String) -> Fail {
    Box::new(End::fail(Outcome::NotSent, format!("{NOT_SENT}{message}")))
}

/// The token of the file that `--token-file` names.
pub fn named_token(args: &Args) -> Result<Option<ApiToken>, Fail> {
    let Some(file) = &args.token_file else {
        return Ok(None);
    };
    api_token::read(file)
        .map(Some)
        .map_err(|e| usage(format!("--token-file {}: {e}", file.display())))
}

/// The SE of the command, and its token.
pub fn find(args: &Args, places: Places<'_>) -> Result<Reached, Fail> {
    // --token-file names the token of whichever SE it is.
    let named = named_token(args)?;
    let running = Running::load(places.run);
    if let Some((address, from)) = &args.se {
        let recorded = running.at(address);
        let (token, login) = match named {
            Some(token) => (Some(token), None),
            None => typed_token(address, args.cpc.as_deref(), recorded, places)?,
        };
        return Ok(Reached {
            address: recorded.map_or(address, |r| &r.address).clone(),
            from: from.clone(),
            recorded: recorded.cloned(),
            token,
            login,
            only: None,
            cpc: args.cpc.clone(),
            alias: None,
        });
    }
    let known = Known::load(places, running, named)?;
    match &args.cpc {
        Some(cpc) => known.reach(cpc),
        None => {
            let only = known.only(&args.command)?;
            let mut se = known.reach(&only)?;
            se.only = Some(only);
            if args.command.of_the_se() {
                se.cpc = None;
            }
            Ok(se)
        }
    }
}

/// A token, and the entry of `login`'s that it is from.
type Token = (Option<ApiToken>, Option<Entry>);

/// The token for an address of `--se` or `FERRITE_SE`: `FERRITE_SE_TOKEN`,
/// else that of the entry of the same address (D251 M5), else, for an SE
/// of this user that runs here, `recorded`, the one in its CPC directory;
/// else none, and the SE answers 401.
fn typed_token(
    address: &str,
    cpc: Option<&str>,
    recorded: Option<&Record>,
    places: Places<'_>,
) -> Result<Token, Fail> {
    if let Some(text) = places.token.filter(|t| !t.is_empty()) {
        let token = ApiToken::parse(text.trim_end()).ok_or_else(|| {
            usage(format!(
                "{}: not a token ({} lowercase hexadecimal digits)",
                api_token::ENV,
                api_token::DIGITS
            ))
        })?;
        return Ok((Some(token), None));
    }
    if let Some(config) = places.config {
        let inventory = Inventory::load(config)
            .map_err(|e| usage(format!("{e}; --token-file names a token without it")))?;
        if let Some(entry) = inventory.at(address, cpc)
            && entry.token_file.is_some()
        {
            return entry_token(places.config, entry);
        }
    }
    Ok((recorded.map_or(Ok(None), own_token)?, None))
}

/// The token of the file that `entry` names, if it names one.
fn entry_token(config: Option<&Path>, entry: &Entry) -> Result<Token, Fail> {
    let token = match config {
        Some(config) => inventory::token(config, entry).map_err(not_sent)?,
        None => None,
    };
    let login = (token.is_some() && entry.login).then(|| entry.clone());
    Ok((token, login))
}

/// The token in the CPC directory of the SE of the record `r`.
fn own_token(r: &Record) -> Result<Option<ApiToken>, Fail> {
    let file = api_token::file(&r.directory).map_err(|e| not_sent(e.to_string()))?;
    api_token::read(&file)
        .map(Some)
        .map_err(|e| not_sent(format!("the SE's token: {}: {e}", file.display())))
}

/// The SEs of this user that run on this host.
#[derive(Default)]
pub struct Running {
    /// Those that run.
    ses: Vec<Record>,
    /// Why an SE that has a record is not among them, with its CPC's
    /// name: not for one that has ended.
    not_taken: Vec<(String, String)>,
    /// The records of those that have ended.
    ended: Vec<Record>,
    /// Why the records cannot be read.
    unread: Option<String>,
}

impl Running {
    /// Those whose records are in `records`.
    pub fn load(records: Option<&Path>) -> Self {
        let Some(dir) = records else {
            return Self::default();
        };
        let mut running = Self::default();
        let all = record::all(dir).unwrap_or_else(|e| {
            running.unread = Some(e.to_string());
            Vec::new()
        });
        for mut r in all {
            if let Err(why) = r.here() {
                running.not_taken.push((r.name, why));
                continue;
            }
            match record::running(&r.directory) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotConnected => {
                    running.ended.push(r);
                    continue;
                }
                Err(e) => {
                    running.not_taken.push((r.name, e.to_string()));
                    continue;
                }
            }
            // Where it listens the SE says itself: the record may be an
            // earlier one's, of another port.
            match record::address(&r.directory) {
                Ok(address) => {
                    r.address = address.to_string();
                    running.ses.push(r);
                }
                Err(e) => running.not_taken.push((r.name, e.to_string())),
            }
        }
        running
    }

    /// The SE at `address` as typed: at that of its record, or, for one
    /// that is reached on a loopback address, at its port of `localhost`,
    /// which may lead to the address of the other family, where another
    /// program can have the port. Beside an SE on another of the host's
    /// addresses `localhost` is free for one more, the end of an `ssh -L`,
    /// say.
    pub fn at(&self, address: &str) -> Option<&Record> {
        let localhost = address
            .rsplit_once(':')
            .filter(|(host, _)| host.eq_ignore_ascii_case("localhost"))
            .and_then(|(_, port)| port.parse::<u16>().ok());
        self.ses.iter().find(|r| {
            let at = r.address.parse::<SocketAddr>();
            r.address == address
                || at.is_ok_and(|a| a.ip().is_loopback() && Some(a.port()) == localhost)
        })
    }
}

/// The CPCs `ferritectl` knows.
pub struct Known<'a> {
    config: Option<&'a Path>,
    home: Option<&'a Path>,
    inventory: Inventory,
    running: Running,
    /// The token of `--token-file`, for whichever SE it is.
    token: Option<ApiToken>,
}

/// Where the address of an SE came from, its entry and its record: one of
/// the two at least.
type Found<'k> = (SeFrom, Option<&'k Entry>, Option<&'k Record>);

impl<'a> Known<'a> {
    fn load(places: Places<'a>, running: Running, token: Option<ApiToken>) -> Result<Self, Fail> {
        let inventory = match places.config {
            Some(config) => Inventory::load(config)
                .map_err(|e| usage(format!("{e}; --se or FERRITE_SE names an SE without it")))?,
            None => Inventory::default(),
        };
        Ok(Self {
            config: places.config,
            home: places.home,
            inventory,
            running,
            token,
        })
    }

    /// All of them, for `list`: one at least. A token of `--token-file` is
    /// one SE's, and goes to no other.
    pub fn all(args: &Args, places: Places<'a>) -> Result<Self, Fail> {
        let token = named_token(args)?;
        let known = Self::load(places, Running::load(places.run), token)?;
        match known.listed()[..] {
            [] => Err(known.none()),
            [_] => Ok(known),
            _ if known.token.is_none() => Ok(known),
            ref more => Err(usage(format!(
                "--token-file is the token of one SE, and several CPCs are known: {}; --se names \
                 the SE",
                more.join(", ")
            ))),
        }
    }

    /// The names `list` shows: those of the CPCs known, and of the SEs that
    /// run here and cannot be taken.
    pub fn listed(&self) -> Vec<String> {
        let not_taken = self.running.not_taken.iter().map(|(name, _)| name.as_str());
        let names = each_once(self.names().into_iter().chain(not_taken).collect());
        names.into_iter().map(str::to_owned).collect()
    }

    /// That no CPC is known.
    fn none(&self) -> Fail {
        not_sent(format!("no CPC is known: {}", self.unknown(None)))
    }

    /// The SE of the CPC `cpc`, and its token.
    pub fn reach(&self, cpc: &str) -> Result<Reached, Fail> {
        let (from, entry, recorded) = self.se(cpc)?;
        let (token, login) = match (&self.token, entry, recorded) {
            (Some(token), _, _) => (Some(token.clone()), None),
            // An entry that names no file is one of the user's own SE too.
            (None, Some(e), Some(r)) if e.token_file.is_none() => (own_token(r)?, None),
            (None, Some(e), _) => entry_token(self.config, e)?,
            (None, None, Some(r)) => (own_token(r)?, None),
            (None, None, None) => (None, None),
        };
        let address = match (recorded, entry) {
            (Some(r), _) => r.address.clone(),
            (None, Some(e)) => e.se.clone(),
            (None, None) => unreachable!("an SE is found by its entry or its record"),
        };
        Ok(Reached {
            address,
            from,
            recorded: recorded.cloned(),
            token,
            login,
            only: None,
            cpc: Some(
                match (entry, recorded) {
                    // Its own SE's record has the name as the SE has it.
                    (Some(e), Some(r)) if same(e.cpc(), &r.name) => &r.name,
                    (Some(e), _) => e.cpc(),
                    (None, Some(r)) => &r.name,
                    (None, None) => cpc,
                }
                .to_owned(),
            ),
            alias: entry
                .filter(|e| !same(e.cpc(), &e.name))
                .map(|e| e.name.clone()),
        })
    }

    /// The names of the CPCs known, each once.
    fn names(&self) -> Vec<&str> {
        let entries = self.inventory.cpcs.iter().map(|c| c.name.as_str());
        each_once(
            entries
                .chain(self.running.ses.iter().map(|r| r.name.as_str()))
                .collect(),
        )
    }

    /// The directory of the CPC `cpc` of this user, whose SE does not run:
    /// of an SE's record that is left, or in `$FERRITE_HOME/cpcs/`.
    fn stopped(&self, cpc: &str) -> Option<(String, PathBuf)> {
        let there = |dir: &Path| dir.join("cpc.toml").is_file();
        let ended = self.running.ended.iter();
        let of_record = ended
            .filter(|r| same(&r.name, cpc) && there(&r.directory))
            .map(|r| (r.name.clone(), r.directory.clone()));
        let home = self.home.map(|home| home.join("cpcs"));
        let in_home = home
            .and_then(|dir| std::fs::read_dir(dir).ok())
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| Some((e.file_name().to_str()?.to_owned(), e.path())))
            .filter(|(name, dir)| same(name, cpc) && there(dir));
        of_record.chain(in_home).next()
    }

    /// The only CPC known, for `command`, which names none: taken for a
    /// command that only reads (D251 Q2).
    fn only(&self, command: &Command) -> Result<String, Fail> {
        match self.names()[..] {
            [] => Err(self.none()),
            [one] if !command.changes() => Ok(one.to_owned()),
            [one] => Err(usage(format!(
                "no CPC is named, and a command that changes something does not take the only one \
                 known, {one}: name it, or its SE with --se or FERRITE_SE"
            ))),
            ref more => Err(usage(format!(
                "no CPC is named, and several are known: {}",
                more.join(", ")
            ))),
        }
    }

    /// Whether an SE of the CPC `cpc` is here that cannot be taken, or may
    /// be.
    fn not_taken(&self, cpc: &str) -> bool {
        self.running.unread.is_some() || self.running.not_taken.iter().any(|(n, _)| same(n, cpc))
    }

    /// Why the CPC `cpc`, or any, is not known, and what makes it so.
    fn unknown(&self, cpc: Option<&str>) -> String {
        let of = cpc.map_or(String::new(), |c| format!(" of {c}"));
        // Not the path of a file that the user never made.
        let file = self.config.map(|c| c.join(inventory::FILE));
        let mut text = match file.filter(|f| f.exists()) {
            Some(f) => format!("no entry{of} in {}, and ", f.display()),
            None => String::new(),
        };
        text.push_str(&format!("no SE{of} runs on this host"));
        for (name, why) in &self.running.not_taken {
            if cpc.is_none_or(|c| same(c, name)) {
                text.push_str(&format!(" ({why})"));
            }
        }
        if let Some(why) = &self.running.unread {
            text.push_str(&format!(" (its records cannot be read: {why})"));
        }
        text.push_str(
            "; ferrite se <directory> starts a CPC's SE here, and ferritectl login <host> or --se \
             names one that runs elsewhere",
        );
        let names = self.names();
        if !names.is_empty() {
            text.push_str(&format!("; known: {}", names.join(", ")));
        }
        text
    }

    /// The SE of the CPC `cpc`: by its entry, else by its record. The same
    /// name at two SEs is refused, naming both.
    fn se(&self, cpc: &str) -> Result<Found<'_>, Fail> {
        let mut here = self.running.ses.iter().filter(|r| same(&r.name, cpc));
        let local = here.next();
        if let (Some(a), Some(b)) = (local, here.next()) {
            return Err(usage(format!(
                "two SEs of a CPC {cpc} run on this host: at {}, of {}, and at {}, of {}; --se \
                 names the one that is meant",
                a.address,
                a.directory.display(),
                b.address,
                b.directory.display()
            )));
        }
        let entry = self
            .config
            .and_then(|config| Some((config, self.inventory.get(cpc)?)));
        match (entry, local) {
            (Some((config, entry)), local) => {
                let from = SeFrom::Entry {
                    cpc: entry.name.clone(),
                    file: config.join(inventory::FILE),
                };
                if let Some(r) = local {
                    one_se(entry, &from, r)?;
                }
                Ok((from, Some(entry), local))
            }
            (None, Some(r)) => {
                let from = SeFrom::Record {
                    cpc: r.name.clone(),
                    directory: r.directory.clone(),
                };
                Ok((from, None, Some(r)))
            }
            (None, None) => Err(not_sent(match self.stopped(cpc) {
                Some((name, dir)) if !self.not_taken(cpc) => {
                    format!(
                        "{name}'s SE does not run; start it with `ferrite se {}`",
                        word(&dir)
                    )
                }
                _ => self.unknown(Some(cpc)),
            })),
        }
    }
}

/// The names in order, each once, in any case.
fn each_once(mut names: Vec<&str>) -> Vec<&str> {
    // The first of equals stays: an entry's before a record's.
    names.sort_by_key(|name| name.to_ascii_lowercase());
    names.dedup_by(|b, a| same(a, b));
    names
}

/// The path `dir` as one word of a command line.
fn word(dir: &Path) -> String {
    let dir = dir.display().to_string();
    if dir.contains(char::is_whitespace) {
        format!("\"{dir}\"")
    } else {
        dir
    }
}

/// That the entry's SE is the one of the record `r`, which has
/// the same CPC's name: it has the same address, or both say without a
/// token that they are the same instance. Else refused, naming both; also
/// where the entry's does not answer, as it may be the one the user means.
fn one_se(entry: &Entry, from: &SeFrom, r: &Record) -> Result<(), Fail> {
    if entry.se.eq_ignore_ascii_case(&r.address) {
        return Ok(());
    }
    let instance = |tcp: Tcp| {
        Client::new(Arc::new(tcp), Options::default())
            .version()
            .map(|v| v.instance)
    };
    let here = format!(
        "an SE of a CPC {} runs on this host at {}, of {}",
        r.name,
        r.address,
        r.directory.display()
    );
    let theirs = instance(Tcp::new(entry.se.clone())).map_err(|e| {
        not_sent(format!(
            "the SE {} is from {from} and does not answer: {e}; {here}, and is taken without the \
             entry, or with --se",
            entry.se
        ))
    })?;
    let ours = instance(Tcp::recorded(r))
        .map_err(|e| not_sent(format!("{here}, and does not answer: {e}")))?;
    if theirs == ours {
        return Ok(());
    }
    Err(usage(format!(
        "two SEs of a CPC {}: the SE {} is from {from}, and {here}; --se names the one that is \
         meant",
        r.name, entry.se
    )))
}
