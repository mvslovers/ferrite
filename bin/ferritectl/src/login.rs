//! `login` and `logout` (D251 M1): a CPC whose SE runs elsewhere, known
//! by its name. `login` asks for the SE's token, sees that the SE takes it,
//! and keeps it in a file of its own, `<name>.token` beside `cpcs.toml`,
//! that the entry it adds there names. `logout` removes both. A token is
//! only ever kept for the address it was asked for.
//!
//! Only what `login` made is changed: an entry with `login = true`, and
//! the file that it names. The user's own are theirs to change.

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::terminal;
use ferrite_hmc::inventory::{self, Change, Entry, Inventory, same};
use ferrite_se_api::{CpcSummary, token as api_token};
use ferrite_se_client::{ApiToken, Client, Options, Tcp};
use serde_json::json;

use crate::args::Args;
use crate::commands::get;
use crate::outcome::{End, Fail, Outcome};
use crate::reach::{Places, Running, named_token, not_sent, usage};

/// The file of the token `login` keeps for the entry `name`, as its
/// `token_file` has it.
fn token_file(name: &str) -> PathBuf {
    format!("{name}.token").into()
}

/// Whether `login` made the entry, and its token's file is still that of
/// its name.
fn made(entry: &Entry) -> bool {
    entry.login && entry.token_file.as_deref() == Some(&token_file(&entry.name))
}

/// `ferritectl`'s configuration directory.
fn config(places: Places<'_>) -> Result<&Path, Fail> {
    places
        .config
        .ok_or_else(|| usage("the user has no configuration directory: HOME is not set".into()))
}

fn client(address: &str, token: Option<ApiToken>, args: &Args) -> Client {
    Client::new(
        Arc::new(Tcp::new(address.to_owned())),
        Options {
            acting_user: args.user.clone(),
            token,
            ..Options::default()
        },
    )
}

/// `login <address> [<cpc>] [--as <alias>]`.
pub fn login(
    args: &Args,
    address: &str,
    cpc: Option<&str>,
    alias: Option<&str>,
    places: Places<'_>,
) -> Result<End, Fail> {
    let config = config(places)?;
    let file = config.join(inventory::FILE);
    let inventory = Inventory::load(config).map_err(usage)?;
    if let Some(r) = Running::load(places.run).at(address) {
        return Err(usage(format!(
            "the SE at {address} is your own and runs on this host, of {}: {} is known by its \
             name without a login",
            r.directory.display(),
            r.name
        )));
    }
    let named = named_token(args)?;
    // That it answers, before its token is asked for.
    client(address, None, args).version()?;
    let token = match named {
        Some(token) => token,
        None => ask(address)?,
    };
    let cpc = cpc_of(address, cpc, &token, args)?;
    let name = alias.unwrap_or(&cpc);
    let same_se = |e: &&Entry| e.se.eq_ignore_ascii_case(address) && same(e.cpc(), &cpc);
    let known = inventory
        .cpcs
        .iter()
        .find(same_se)
        .or_else(|| inventory.get(name));
    if let Some(e) = known {
        if alias.is_some_and(|a| !same(a, &e.name)) && same_se(&e) {
            return Err(usage(format!(
                "{cpc} at {address} is known as {} already: ferritectl logout {} removes that name",
                e.name, e.name
            )));
        }
        // Not even where both addresses lead to the same SE, which nothing
        // proves: the token of the one would go to the other.
        if !same_se(&e) {
            return Err(usage(format!(
                "{n} is known at {se} by {}: `ferritectl login {se}` renews its token there; \
                 `ferritectl logout {n}`, then `ferritectl login {address}`, where its SE is at \
                 {address} now; `ferritectl login {address} --as <alias>` knows this one by \
                 another name",
                file.display(),
                n = e.name,
                se = e.se,
            )));
        }
        if !made(e) {
            return Err(usage(format!(
                "{}'s entry in {} is your own, which login does not change: its token_file names \
                 the SE's token",
                e.name,
                file.display()
            )));
        }
        let kept = config.join(token_file(&e.name));
        keep(&kept, &token)?;
        return Ok(done(e, &kept, "a new token"));
    }
    ferrite_media::name::cpc(name).map_err(|e| {
        usage(format!(
            "{e}; ferritectl login {address} --as <alias> gives it another"
        ))
    })?;
    let entry = Entry {
        name: name.to_owned(),
        cpc_name: (name != cpc).then(|| cpc.clone()),
        se: address.to_owned(),
        token_file: Some(token_file(name)),
        login: true,
    };
    let kept = config.join(token_file(name));
    if std::fs::symlink_metadata(&kept).is_ok() {
        return Err(usage(format!(
            "{} is there and not of a login, which does not write over it: --as <alias> keeps \
             the token in a file of another name",
            kept.display()
        )));
    }
    // Refused before anything is written; the token first, so that an
    // entry never names a file that is not there.
    let edit = inventory::edit(config, &Change::Add(entry.clone())).map_err(usage)?;
    ignore(config).map_err(not_sent)?;
    keep(&kept, &token)?;
    if let Err(e) = edit.write() {
        let _ = std::fs::remove_file(&kept);
        return Err(not_sent(e));
    }
    Ok(done(&entry, &kept, "logged in"))
}

/// The CPC of the SE at `address`, which takes the token: the one the user
/// named, or the only one.
fn cpc_of(
    address: &str,
    named: Option<&str>,
    token: &ApiToken,
    args: &Args,
) -> Result<String, Fail> {
    let refused = |why: String| Box::new(End::fail(Outcome::Refused, why));
    let client = client(address, Some(token.clone()), args);
    let (cpcs, _): (Vec<CpcSummary>, _) =
        get(&client, "listCpcs", &[], None).map_err(|end| match end.details.get("status") {
            Some(status) if *status == 401 => {
                let why = format!("refused: the SE at {address} does not take this token");
                Box::new(End::fail(Outcome::Refused, why).with("status", 401))
            }
            _ => end,
        })?;
    let names: Vec<String> = cpcs.into_iter().map(|c| c.name).collect();
    let shown = || format!("{names:?}");
    // In any case; as written, where the SE has two of the name.
    let its = |n: &str| {
        let exact = names.iter().find(|c| *c == n);
        exact.or_else(|| names.iter().find(|c| same(c, n)))
    };
    if let Some(cpc) = named.and_then(its) {
        return Ok(cpc.clone());
    }
    match (named, &names[..]) {
        (None, [one]) => Ok(one.clone()),
        (_, []) => Err(refused(format!("the SE at {address} has no CPC"))),
        (Some(n), _) => Err(refused(format!(
            "the SE at {address} has no CPC {n}, but {}",
            shown()
        ))),
        (None, _) => Err(usage(format!(
            "the SE at {address} has several CPCs, {}: ferritectl login {address} <cpc> names one",
            shown()
        ))),
    }
}

/// Sees that a repository made of the configuration directory leaves the
/// tokens out: a `.gitignore` there, unless the user has one.
fn ignore(config: &Path) -> Result<(), String> {
    let file = config.join(".gitignore");
    directory(config)
        .and_then(|()| std::fs::File::create_new(&file))
        .and_then(|mut f| f.write_all(b"*.token\n"))
        .or_else(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => Ok(()),
            _ => Err(format!("{}: {e}", file.display())),
        })
}

/// Makes the directory `config`, the user's alone; one that is there stays
/// as it is.
fn directory(config: &Path) -> std::io::Result<()> {
    let mut made = std::fs::DirBuilder::new();
    made.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut made, 0o700);
    made.create(config)
}

/// Keeps `token` in `file`, the user's alone.
fn keep(file: &Path, token: &ApiToken) -> Result<(), Fail> {
    api_token::write(file, token).map_err(|e| not_sent(format!("{}: {e}", file.display())))
}

fn done(e: &Entry, token: &Path, what: &str) -> End {
    let token = token.display().to_string();
    End::ok(
        json!({"name": e.name, "cpc": e.cpc(), "se": e.se, "token_file": token}),
        format!("{} at {}: {what}, kept in {token}\n", e.name, e.se),
        format!("{}\t{}\t{}\t{token}\n", e.name, e.cpc(), e.se),
    )
}

/// `logout <cpc>`.
pub fn logout(cpc: &str, places: Places<'_>) -> Result<End, Fail> {
    let config = config(places)?;
    let file = config.join(inventory::FILE);
    let inventory = Inventory::load(config).map_err(usage)?;
    let Some(e) = inventory.get(cpc) else {
        return Err(not_sent(format!(
            "{cpc} has no entry in {}",
            file.display()
        )));
    };
    if !made(e) {
        return Err(usage(format!(
            "{cpc}'s entry in {} is your own, not of ferritectl login: it is yours to remove",
            file.display()
        )));
    }
    let cpc = e.name.as_str();
    inventory::edit(config, &Change::Remove(e.name.clone()))
        .map_err(usage)?
        .write()
        .map_err(not_sent)?;
    let token = config.join(token_file(cpc));
    match std::fs::remove_file(&token) {
        Err(why) if why.kind() != std::io::ErrorKind::NotFound => {
            return Err(Box::new(End::fail(
                Outcome::Failed,
                format!(
                    "{cpc}'s entry is removed, but not its token: {}: {why}",
                    token.display()
                ),
            )));
        }
        _ => {}
    }
    Ok(End::ok(
        json!({"name": e.name, "cpc": e.cpc(), "se": e.se}),
        format!("{cpc}: its entry and its token are removed\n"),
        format!("{cpc}\t{}\t{}\n", e.cpc(), e.se),
    ))
}

/// Asks on the terminal for the token of the SE at `address`, without
/// showing it.
fn ask(address: &str) -> Result<ApiToken, Fail> {
    if !std::io::stdin().is_terminal() {
        return Err(usage(
            "login asks for the SE's token on a terminal; --token-file names a file that holds it"
                .into(),
        ));
    }
    eprint!("Token of the SE at {address}, the content of se.token in its CPC directory: ");
    let _ = std::io::stderr().flush();
    let typed = typed();
    eprintln!();
    let typed = typed
        .map_err(|e| usage(format!("the terminal: {e}; --token-file names a file")))?
        .ok_or_else(|| not_sent("interrupted".into()))?;
    ApiToken::parse(typed.trim()).ok_or_else(|| {
        usage(format!(
            "not a token ({} lowercase hexadecimal digits)",
            api_token::DIGITS
        ))
    })
}

/// The terminal's raw mode, in which it shows nothing typed, until it is
/// dropped.
struct Raw;

impl Drop for Raw {
    fn drop(&mut self) {
        let _ = terminal::disable_raw_mode();
    }
}

/// A line typed on the terminal, not shown; `None`: given up.
fn typed() -> std::io::Result<Option<String>> {
    terminal::enable_raw_mode()?;
    let _raw = Raw;
    let mut text = String::new();
    loop {
        match event::read()? {
            Event::Key(k) => match key(&mut text, k) {
                Key::More => {}
                Key::Done => return Ok(Some(text)),
                Key::GivenUp => return Ok(None),
            },
            Event::Paste(pasted) => text.push_str(&pasted),
            _ => {}
        }
    }
}

/// What a key makes of the line.
#[derive(Debug, PartialEq, Eq)]
enum Key {
    More,
    Done,
    GivenUp,
}

/// The key `k`, typed after `text`. Ctrl-J is Enter, as the line end of a
/// text pasted comes on Unix.
fn key(text: &mut String, k: KeyEvent) -> Key {
    if k.kind == KeyEventKind::Release {
        return Key::More;
    }
    let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
    match k.code {
        KeyCode::Enter => return Key::Done,
        KeyCode::Char('j') if ctrl => return Key::Done,
        KeyCode::Char('c' | 'd') if ctrl => return Key::GivenUp,
        KeyCode::Char('u') if ctrl => text.clear(),
        KeyCode::Backspace => {
            text.pop();
        }
        KeyCode::Char(c) if !ctrl => text.push(c),
        _ => {}
    }
    Key::More
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_typed() {
        let mut text = String::new();
        let mut press = |code, modifiers| key(&mut text, KeyEvent::new(code, modifiers));
        let none = KeyModifiers::NONE;
        let ctrl = KeyModifiers::CONTROL;
        for c in ['x', 'a', 'b'] {
            assert_eq!(press(KeyCode::Char(c), none), Key::More);
            if c == 'x' {
                press(KeyCode::Char('u'), ctrl);
            }
        }
        press(KeyCode::Backspace, none);
        press(KeyCode::Left, none);
        assert_eq!(press(KeyCode::Char('c'), ctrl), Key::GivenUp);
        assert_eq!(press(KeyCode::Char('j'), ctrl), Key::Done);
        assert_eq!(press(KeyCode::Enter, none), Key::Done);
        assert_eq!(text, "a");
    }
}
