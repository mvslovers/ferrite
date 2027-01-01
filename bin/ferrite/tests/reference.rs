//! The reference in `docs/reference/` (D65) is complete: every key of the
//! configuration files, every device type the attach code knows, every
//! option and subcommand of the command line, every operator command and
//! every message number is in it. The names are read from the source, so
//! a new one without its documentation fails here.

use std::path::Path;

/// A file of the workspace, by its path from the workspace root.
fn read(path: &str) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    std::fs::read_to_string(root.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// A document of the reference, with the table escapes `\|` undone, so
/// that `a|b` is found as written in the code.
fn reference(name: &str) -> String {
    read(&format!("docs/reference/{name}")).replace("\\|", "|")
}

/// The names not in `doc` as `` `name` ``, or as the start of a code span
/// (`` `name ``) where `prefix` allows it.
fn missing<'a>(names: &'a [String], doc: &str, prefix: bool) -> Vec<&'a String> {
    names
        .iter()
        .filter(|n| {
            let whole = doc.contains(&format!("`{n}`"));
            let start = prefix && doc.contains(&format!("`{n} "));
            // A table of TOML: `[name]` or `[name."key"]`.
            let table = doc.contains(&format!("[{n}]")) || doc.contains(&format!("[{n}."));
            !whole && !start && !table
        })
        .collect()
}

/// The string literals of `text`, in order.
fn literals(text: &str) -> Vec<String> {
    text.split('"')
        .skip(1)
        .step_by(2)
        .map(str::to_string)
        .collect()
}

/// `CamelCase` as `kebab-case`.
fn kebab(name: &str) -> String {
    let mut s = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if i > 0 {
                s.push('-');
            }
            s.push(c.to_ascii_lowercase());
        } else {
            s.push(c);
        }
    }
    s
}

/// The keys and values a deserialized type of `source` takes: the field
/// names of its structs (or their `rename`), and of an enum with
/// `rename_all = "kebab-case"` its variants as kebab case and the fields
/// of its struct variants. Untagged enums give nothing of their own.
/// Each with whether it is a key (a field) or a value (a variant).
fn serde_names(source: &str) -> Vec<(String, bool)> {
    let mut names = Vec::new();
    let mut deserialized = false;
    let mut kebab_case = false;
    let mut untagged = false;
    let mut rename: Option<String> = None;
    // The item's kind and the brace depth inside it.
    let mut item: Option<(bool, usize)> = None;
    for line in source.lines() {
        let t = line.trim();
        if t.starts_with("//") {
            continue;
        }
        if let Some((is_enum, depth)) = item.as_mut() {
            let field = t
                .trim_start_matches("pub ")
                .split_once(':')
                .map(|(n, _)| n)
                .filter(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_lowercase() || c == '_'));
            if t.starts_with("#[serde(") {
                rename = t
                    .split("rename = \"")
                    .nth(1)
                    .and_then(|r| r.split('"').next())
                    .map(str::to_string);
            } else if *is_enum && *depth == 1 && t.starts_with(|c: char| c.is_ascii_uppercase()) {
                let variant: String = t.chars().take_while(char::is_ascii_alphanumeric).collect();
                let name = rename
                    .take()
                    .unwrap_or_else(|| if kebab_case { kebab(&variant) } else { variant });
                if !untagged {
                    names.push((name, false));
                }
            } else if let Some(f) = field
                && ((!*is_enum && *depth == 1) || (*is_enum && *depth == 2))
            {
                names.push((rename.take().unwrap_or_else(|| f.to_string()), true));
            }
            *depth += t.matches('{').count();
            *depth -= t.matches('}').count();
            if *depth == 0 {
                item = None;
                deserialized = false;
            }
            continue;
        }
        if t.starts_with("#[derive(") {
            deserialized = t.contains("Deserialize");
            kebab_case = false;
            untagged = false;
        } else if t.starts_with("#[serde(") {
            kebab_case |= t.contains("rename_all = \"kebab-case\"");
            untagged |= t.contains("untagged");
        } else if deserialized && (t.starts_with("pub struct ") || t.starts_with("pub enum ")) {
            item = Some((t.starts_with("pub enum "), t.matches('{').count()));
            rename = None;
        }
    }
    names
}

#[test]
fn configuration_keys() {
    let names = serde_names(&read("crates/se/src/config.rs"));
    // The parser must see the keys at all: a few of each kind.
    for k in [
        "storage",
        "control-unit",
        "dump_on_disabled_wait",
        "socket-reader",
        "chunksize",
        "binary",
    ] {
        assert!(
            names.iter().any(|(n, _)| n == k),
            "{k} not found in config.rs: {names:?}"
        );
    }
    let doc = reference("configuration.md");
    // A key has a row of its own in a table of keys (or is a TOML table,
    // `[name]`); a value is named.
    let (keys, values): (Vec<_>, Vec<_>) = names.into_iter().partition(|(_, key)| *key);
    let undescribed: Vec<_> = keys
        .iter()
        .map(|(k, _)| k)
        .filter(|k| {
            !doc.contains(&format!("| `{k}` |"))
                && !doc.contains(&format!("[{k}]"))
                && !doc.contains(&format!("[{k}."))
        })
        .collect();
    assert!(
        undescribed.is_empty(),
        "keys without their row in docs/reference/configuration.md: {undescribed:?}"
    );
    let values: Vec<String> = values.into_iter().map(|(v, _)| v).collect();
    let absent = missing(&values, &doc, false);
    assert!(
        absent.is_empty(),
        "values not in docs/reference/configuration.md: {absent:?}"
    );
}

/// The `UNIT` names of the attach code's device match in `lib.rs`.
fn unit_names() -> Vec<String> {
    let lib = read("bin/ferrite/src/lib.rs");
    let start = lib
        .find("let device: Option<Box<dyn Device>> = match d.unit.as_str() {")
        .expect("the device match of the attach code");
    let mut names = Vec::new();
    for line in lib[start..].lines().skip(1) {
        if line.starts_with("            unit => {") {
            break;
        }
        // An arm of the match: its patterns before the guard or the arrow.
        if let Some(arm) = line.strip_prefix("            \"") {
            let patterns = arm
                .split(" if ")
                .next()
                .unwrap()
                .split("=>")
                .next()
                .unwrap();
            names.extend(literals(&format!("\"{patterns}")));
        }
    }
    names
}

#[test]
fn device_types() {
    let units = unit_names();
    for u in ["2314", "3390", "3215", "1403", "2540P"] {
        assert!(units.iter().any(|n| n == u), "{u} not found: {units:?}");
    }
    let doc = reference("devices.md");
    let absent = missing(&units, &doc, false);
    assert!(
        absent.is_empty(),
        "not in docs/reference/devices.md: {absent:?}"
    );
    // The volume types of `ferrite dasd init`.
    let dasd = read("crates/dasd/src/lib.rs");
    let usage = dasd
        .lines()
        .find(|l| l.starts_with("types: "))
        .expect("dasd USAGE types");
    let types: Vec<String> = usage["types: ".len()..]
        .trim_end_matches("\";")
        .split(", ")
        .map(str::to_string)
        .collect();
    let commands = reference("commands.md");
    let absent = missing(&types, &commands, false);
    assert!(
        absent.is_empty(),
        "dasd types not in docs/reference/commands.md: {absent:?}"
    );
}

#[test]
fn command_line() {
    let main = read("bin/ferrite/src/main.rs");
    let dasd = read("crates/dasd/src/lib.rs");
    let import = read("bin/ferrite/src/import.rs");
    let systems = read("bin/ferrite/src/systems.rs");
    let images = read("bin/ferrite/src/images.rs");
    let hardware = read("bin/ferrite/src/hardware.rs");
    let doc = reference("commands.md");
    // Subcommands: `Some("run") =>` in main, in `dasd::command`, in
    // `systems::command` (`ferrite cpc new`, `ferrite cpc recipes`) and in
    // `images::command` (`ferrite image new`).
    let sub = |text: &str, prefix: &str| -> Vec<String> {
        text.lines()
            .filter_map(|l| l.trim().strip_prefix("Some(\""))
            .filter_map(|l| l.split_once("\") =>").map(|(s, _)| format!("{prefix}{s}")))
            .collect()
    };
    let mut commands = sub(&main, "ferrite ");
    commands.extend(sub(&dasd, "ferrite dasd "));
    commands.extend(sub(&import, "ferrite import "));
    commands.extend(sub(&systems, "ferrite cpc "));
    commands.extend(sub(&images, "ferrite image "));
    assert!(commands.len() >= 10, "{commands:?}");
    let absent = missing(&commands, &doc, true);
    assert!(
        absent.is_empty(),
        "not in docs/reference/commands.md: {absent:?}"
    );
    // Options: every "--name" of the command line.
    let mut options: Vec<String> = [&main, &dasd, &import, &systems, &images, &hardware]
        .iter()
        .flat_map(|t| literals(t))
        .filter(|l| l.starts_with("--") && l.len() > 2 && !l.contains(' '))
        .collect();
    // The options of `dasd init` and `copy`, by name.
    for line in dasd.lines().filter(|l| l.contains("].contains(n)")) {
        options.extend(literals(line).into_iter().map(|n| format!("--{n}")));
    }
    options.sort();
    options.dedup();
    for o in [
        "--reset",
        "--no-load",
        "--repair",
        "--volser",
        "--compress",
        "--base",
        "--printer",
        "--load-at-power-on",
        "--from",
        "--template",
        "--image",
        "--cpc",
        "--yes",
    ] {
        assert!(options.iter().any(|n| n == o), "{o} not found: {options:?}");
    }
    let absent = missing(&options, &doc, true);
    assert!(
        absent.is_empty(),
        "options not in docs/reference/commands.md: {absent:?}"
    );
}

#[test]
fn operator_commands() {
    let console = read("crates/command/src/console.rs");
    let doc = reference("commands.md");
    // The commands of the dispatch: `("name", ...) =>`.
    let mut names: Vec<String> = console
        .lines()
        .filter_map(|l| l.strip_prefix("        (\""))
        .filter_map(|l| l.split_once('"').map(|(n, _)| n.to_string()))
        .collect();
    // The syntax that `help` shows: each command's leading words.
    let forms = ferrite_command::help::TOPICS.iter().flat_map(|t| t.forms);
    for (syntax, _) in forms {
        let mut words = syntax.split_whitespace();
        let mut command = words.next().unwrap().to_string();
        for w in words {
            if !w.chars().all(|c| c.is_ascii_lowercase() || c == '|') {
                break;
            }
            command = format!("{command} {w}");
        }
        names.push(command);
    }
    names.sort();
    names.dedup();
    for c in [
        "start",
        "display storage absolute|real|virtual",
        "store status",
        "reset normal|clear",
        "/<text>",
    ] {
        assert!(names.iter().any(|n| n == c), "{c} not found: {names:?}");
    }
    let absent = missing(&names, &doc, true);
    assert!(
        absent.is_empty(),
        "operator commands not in docs/reference/commands.md: {absent:?}"
    );
}

#[test]
fn messages() {
    // The control connection's numbers are its crate's, the Support
    // Element's its own (D229).
    let source = read("crates/command/src/message.rs")
        + &read("crates/control/src/number.rs")
        + &read("crates/se-server/src/number.rs");
    let numbers: Vec<String> = source
        .lines()
        .filter_map(|l| l.trim().strip_prefix("pub const "))
        .filter_map(|l| l.split_once(": u16 = "))
        .filter_map(|(_, n)| n.trim_end_matches(';').parse::<u16>().ok())
        .map(|n| format!("FE{n:04}"))
        .collect();
    assert!(numbers.len() >= 30, "{numbers:?}");
    let doc = read("docs/messages.md");
    let absent: Vec<_> = numbers
        .iter()
        .filter(|n| !doc.contains(n.as_str()))
        .collect();
    assert!(absent.is_empty(), "not in docs/messages.md: {absent:?}");
}

/// The page of the facilities has a section for each of the catalogue and
/// for no other, with its name and its state, and names there what it
/// requires, includes and cannot be installed with.
#[test]
fn every_facility_is_on_its_page() {
    use ferrite_arch_s370::FacilityState;
    let page = reference("facilities.md");
    let sections: Vec<(&str, String)> = page
        .split("\n### `")
        .skip(1)
        .map(|s| {
            let (id, text) = s.split_once('`').unwrap();
            // To the next part of the page.
            let text = text.split("\n## ").next().unwrap();
            (id, text.split_whitespace().collect::<Vec<_>>().join(" "))
        })
        .collect();
    let catalogue = ferrite_arch_s370::S370_FACILITIES;
    let mut wrong: Vec<String> = sections
        .iter()
        .filter(|(id, _)| !catalogue.iter().any(|f| f.id == *id))
        .map(|(id, _)| format!("{id}: not in the catalogue"))
        .collect();
    for f in catalogue {
        let own: Vec<_> = sections.iter().filter(|(id, _)| *id == f.id).collect();
        let [(_, text)] = own[..] else {
            wrong.push(format!("{}: {} sections", f.id, own.len()));
            continue;
        };
        let state = match f.state {
            FacilityState::Standard => "standard",
            FacilityState::Optional => "optional",
            FacilityState::Absent => "absent",
        };
        let head = format!("**{}**, {state}", f.name);
        if !text.trim_start().starts_with(&head) {
            wrong.push(format!("{}: does not begin with {head:?}", f.id));
        }
        for (label, ids) in [
            ("Requires:", f.requires),
            ("Includes:", f.members),
            ("Not together with:", f.excludes),
        ] {
            // The point of the list that begins with the label.
            let point = text.split(" - ").find_map(|p| p.strip_prefix(label));
            let named: Vec<&str> = point
                .map(|p| p.split('`').skip(1).step_by(2).collect())
                .unwrap_or_default();
            if named != ids {
                wrong.push(format!("{}: {label} {named:?}, not {ids:?}", f.id));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "docs/reference/facilities.md and crates/isa/catalog/s370-facilities.toml: {wrong:#?}"
    );
}

/// The chapter of the facilities in the User's Guide names each one of the
/// catalogue, so that one added there is not forgotten in the book.
#[test]
fn every_facility_is_in_the_guide() {
    let chapter = read("docs/books/guide/ug-facilities.typ");
    let absent: Vec<_> = ferrite_arch_s370::S370_FACILITIES
        .iter()
        .map(|f| f.id)
        .filter(|id| !chapter.contains(&format!("#cmd(\"{id}\")")))
        .collect();
    assert!(
        absent.is_empty(),
        "not in docs/books/guide/ug-facilities.typ: {absent:?}"
    );
}
