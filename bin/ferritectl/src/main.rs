//! `ferritectl`: the SE API's command-line client (D128 step 3; section
//! 17: the API first, a CLI second, the GUI third). It reads and changes
//! one SE through `se-client`: the CPCs and their state, activate, load,
//! power-on, a power-on reset and deactivate as jobs, a command of
//! `ferrite run` as its operation (`do`, D246), the lockout, the CPC's
//! devices, consoles, CPUs, images, hardware messages and log, a
//! console's last lines and then its new ones, the SE's events as they
//! come, the jobs and their cancel, the CPC's configuration (`cpc.toml`,
//! its profiles, its IOCDS slots and its device map), the files of the
//! media libraries, the DASD jobs and the dumps the SE keeps, a file
//! streamed both ways. Its SE is the one of `--se` or `FERRITE_SE`, else
//! the CPC's: by its entry in `cpcs.toml` of ferritectl's configuration
//! directory, or that of this user that runs on this host (`reach.rs`, D251
//! Q1).
//!
//! Its output is for a person (a table), for a script (`--plain`, tab
//! separated) or JSON (`--json`), and its exit code says what became of
//! the request: done, refused or failed, a usage error, not sent, an
//! outcome unknown, or an answer not of the API (docs/reference/commands.md).

use std::io::Write;
use std::process::ExitCode;

mod args;
mod commands;
mod config;
mod faults;
mod images;
mod interrupt;
mod lists;
mod login;
mod machine;
mod media;
mod orders;
mod outcome;
mod reach;
mod stream;
mod tasks;
mod version;

use args::{Args, Command, Format};
use ferrite_se_api::places;
use outcome::{End, Fail, Outcome};

const USAGE: &str = "\
Usage: ferritectl [options] <command> [arguments]

Commands:
  login <host[:port]> [<cpc>]
                             know the CPC of the SE there by its name: ask for
                               the SE's token, and keep it with an entry in
                               cpcs.toml; again: a new token (--token-file)
    --as <alias>               by another name than its own
  logout <cpc>               remove that entry and that token
  list                       the CPCs and their states: all that are known, or
                               those of the SE that --se or FERRITE_SE names
  status [<cpc>]             a CPC, its images and their CPUs
  activate [<cpc>]           power on, reset and load as the profiles say
    --reset <profile>          the reset profile
    --load <profile>           the load profile
    --no-load                  no load
  load [<cpc> [<image>]]     load an image (default: the CPC's own)
    --profile <profile>        the load profile
    --clear, --normal          the load's reset
    --stop                     load and stop
    --no-script                without the profile's script
    --store-status             store status before a normal load
    --address <device>         load from this device instead of the profile's
  do [<cpc>] <command>...    a command of ferrite run's console, as its
                               operation: stop, /D A,L, mount 00C a.jcl, ...;
                               do help lists them, do help mount shows one
    --show[=<seconds>]         /text: the lines the console writes after it,
                               until none came for a second (default: 10 s at
                               most)
  power-on [<cpc>]           power on, without a power-on reset
  por [<cpc>]                a power-on reset
    --reset <profile>          the reset profile (default: the CPC's)
    --iocds <slot>             the IOCDS slot in place of the profile's
    --force                    even while a system is up
  deactivate [<cpc>]         end the images and power off
    --force                    even while a system is up
  lockout <cpc> on|off       lock the CPC's disruptive tasks out, or not
  console [<cpc> [<device>]] a console's last lines (default: the only one)
    --lines <n>                how many (default 20; 0: all the SE has)
    --since <n>                only those after event <n>
    --follow                   then each new line, until interrupted
    --instance <id>            with --follow: the SE instance of --since
  consoles [<cpc>]           the CPC's consoles
  devices [<cpc> [<device>]] the devices of the IOCDS in use, or one
  cpus [<cpc> [<image>]]     an image's CPUs (default: the CPC's one image)
  images [<cpc>]             the images and their CPUs
    check <system>             check a system against the CPC's hardware
    new <system>               put a system on the CPC, powered off, as its image
      --image <IMAGE>            the image's name (default: the system's)
      --fetch                    fetch its release first where the SE needs it
      --standalone               keep its bases in the CPC directory
    remove <IMAGE>             take it off again
      --discard-changes          with the changes made to its volumes
                                 and the other files in its directory
  messages [<cpc>]           the hardware messages
    delete <number>            delete one
  log [<cpc>]                the CPC's log
    --since <time>             the entries at or after the time (RFC 3339)
    --severity <s>             of this severity or worse: I, W, E, F
    --last <n>                 the last n (1 to 100000)
  events [<cpc>]             the SE's events as they come, until interrupted
    --topic <a,b,...>          the topics (default: all but rate)
    --since <n>                from after event <n> of the SE's instance
    --instance <id>            the SE instance of --since (default: now)
  config [<cpc> [get]]       the CPC's cpc.toml, its ETag on standard error
    put <file>                 replace it (-: standard input)
  profile [<cpc> [list [reset|load]]]
                             the reset and load profiles
    get reset|load <name>      one, its ETag on standard error
    put reset|load <name> <file>  store one
    delete reset|load <name>   delete one
  iocds [<cpc> [list]]       the IOCDS slots
    get <slot>                 one, its ETag on standard error
    protect <slot> on|off      write-protect it, or not
    erase <slot>               erase its IOCDS and report, not its source
    build <slot>               build its IOCDS from its source
    report <slot>              the last build's report
    data <slot>                the IOCDS as stored
    source get <slot>          its IOCP source, its ETag on standard error
    source put <slot> <file>   store its IOCP source
  devmap [<cpc> [get]]       the CPC's emio.toml, its ETag on standard error
    put <file>                 replace it
    entry get <device>         a device's entry, the map's ETag on standard error
    entry put <device> <file>  store a device's entry
    entry delete <device>      delete it
    --if-match <etag>          a write: the ETag a read wrote (a write needs it)
    --create                   a write that creates: only where none is there
    --check                    build: only check the source, and the report
  media [<cpc> [list [cpc|shared|image]]]
                             the files of the media libraries (LIB) cpc, shared
                             and image, the CPC's image's
    get LIB/PATH               a file, its ETag on standard error
      --out <file>               the new file it is written to
    put LIB/PATH <file>        store a file (--if-match or --create)
    delete LIB/PATH            delete one (--if-match)
  dasd <cpc> init LIB/PATH <type> [<cylinders>|<blocks>]
                             a new volume, as ferrite dasd init makes one
    --volser <volser>          the volume serial (default FERRIT)
    --vtoc <tracks>            the VTOC's tracks, CKD only (default 1)
    --raw                      no label and no VTOC
    --format <format>          ckd, cckd, cckd64, fba or cfba
    --compress <compression>   zlib, bzip2 or none
    check LIB/PATH             check a volume: exit code 0, 4, 8 or 12
      --shadow LIB/TEMPLATE      with its shadow files
      --repair                   repair an image that was not closed
    copy LIB/FROM LIB/TO       copy a volume (--format, --compress, --shadow)
  dumps [<cpc> [list]]       the dumps the SE keeps of the CPC's image
    get <dump> --out <file>    its parts: <file>, <file>.keys, .txt, .trace
      --part <part>              only storage, keys, cpus or trace, into <file>
  job [<cpc>] <id>           a job
  jobs [<cpc>]               the jobs
    --request-id <id>          the job of a request
  cancel [<cpc>] <job>       cancel a job
  version [<cpc>]            the SE's API versions, build and instance
  host [<cpc>]               the host the SE runs on: processors, memory, disk
  systems [<cpc>]            the systems an image is put on with
    fetch <system>             have the SE fetch a system's release

<cpc> may be left out where no other word follows it: with --se or FERRITE_SE
it is that SE's only CPC, else the only one known, for a command that changes
nothing. A verb (get, put, ...) needs it. do's first word is a CPC where the
rest is a command by itself.

Options:
  --se <host[:port]>         the SE (default: FERRITE_SE, else the CPC's: its
                               entry in ~/.config/ferritectl/cpcs.toml (on
                               Windows %APPDATA%\\ferritectl\\cpcs.toml), else
                               your SE of that name that runs on this host)
  --token-file <file>        the file of the SE's token (default: for --se or
                               FERRITE_SE FERRITE_SE_TOKEN; else the
                               token_file of the SE's entry in cpcs.toml; else
                               the token of your SE that runs on this host)
  --user <name>              the user to act for (default: the OS's)
  --plain                    fields separated by tabs, no header
  --json                     JSON: the outcome and the SE's answer
  --no-wait                  activate, load, power-on, por, deactivate, do,
                               iocds build, dasd: do not wait for the job's end
  --timeout <seconds>        the same: wait at most so long
  --version                  this program's version and build
  --help                     this text

Exit codes: 0 done (a stream: interrupted); 1 refused, or the job failed;
2 usage; 3 not sent, nothing done; 4 sent, outcome unknown (a stream:
lost); 5 an answer not of the API.
";

/// Writes `text` on standard output or error; a closed pipe is no panic.
fn write(mut to: impl Write, text: &str) {
    let _ = to.write_all(text.as_bytes());
    let _ = to.flush();
}

/// The user of the OS, whom the SE logs as the acting user (D128 Q7).
fn os_user() -> Option<String> {
    ["USER", "USERNAME", "LOGNAME"]
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|v| !v.is_empty()))
}

/// Looks up the command's SE and runs the command there.
fn at_se(mut args: Args, places: reach::Places<'_>) -> Result<End, Fail> {
    let se = reach::find(&args, places)?;
    // The CPC not named by the user is named to them.
    if let Some(cpc) = &se.only {
        let text = format!("ferritectl: at {cpc}'s SE, the only one known\n");
        write(std::io::stderr(), &text);
    }
    args.cpc.clone_from(&se.cpc);
    let mut end = commands::run(&args, &se);
    se.told(&mut end);
    Ok(end)
}

fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let json = args::wants_json(&words);
    let env_se = std::env::var("FERRITE_SE").ok();
    let (end, format) = match args::parse(&words, env_se.as_deref()) {
        Ok(a) if a.command == Command::Help => {
            write(std::io::stdout(), &format!("{}\n{USAGE}", version::line()));
            return ExitCode::SUCCESS;
        }
        Ok(a) if a.command == Command::Build => {
            write(std::io::stdout(), &format!("{}\n", version::line()));
            return ExitCode::SUCCESS;
        }
        Ok(mut a) => {
            // Every request names a user; without --user, the
            // OS's (D128 Q7).
            if a.user.is_none() {
                a.user = os_user();
            }
            let format = a.format;
            let config = places::config(places::env, places::FERRITECTL);
            let run = places::run(places::env);
            let home = places::home(places::env);
            let env_token = std::env::var(ferrite_se_api::token::ENV).ok();
            let places = reach::Places {
                config: config.as_deref(),
                run: run.as_deref(),
                home: home.as_deref(),
                token: env_token.as_deref(),
            };
            let end = match &a.command {
                Command::Login {
                    address,
                    cpc,
                    alias,
                } => login::login(&a, address, cpc.as_deref(), alias.as_deref(), places),
                Command::Logout { cpc } => login::logout(cpc, places),
                Command::DoHelp(text) => {
                    let lines = format!("{text}\n");
                    Ok(End::ok(text.as_str().into(), lines.clone(), lines))
                }
                Command::List if a.se.is_none() => commands::list_known(&a, places),
                _ => at_se(a, places),
            };
            (end.unwrap_or_else(|end| *end), format)
        }
        Err(e) => {
            // `ferritectl` alone says which version it is.
            if words.is_empty() {
                write(std::io::stderr(), &format!("{}\n", version::line()));
            }
            let format = if json { Format::Json } else { Format::Table };
            (
                End::fail(
                    Outcome::Usage,
                    format!("{e}; ferritectl --help lists the commands"),
                ),
                format,
            )
        }
    };
    match format {
        _ if end.streamed => {}
        Format::Json => {
            let text =
                serde_json::to_string_pretty(&end.json()).expect("a JSON value is written as JSON");
            write(std::io::stdout(), &format!("{text}\n"));
        }
        Format::Plain => write(std::io::stdout(), &end.plain),
        Format::Table => write(std::io::stdout(), &end.table),
    }
    // A configuration file's version, for the next write's --if-match
    // (D246 Q4); --json has it as `etag`.
    if let Some(tag) = &end.etag
        && format != Format::Json
    {
        write(std::io::stderr(), &format!("etag {tag}\n"));
    }
    if format != Format::Json {
        for note in &end.notes {
            write(std::io::stderr(), &format!("ferritectl: {note}\n"));
        }
    }
    if let Some(m) = &end.message {
        write(std::io::stderr(), &format!("ferritectl: {m}\n"));
    }
    ExitCode::from(end.outcome.code())
}
