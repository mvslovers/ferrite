//! The reference (D65) is complete for `ferritectl`: every command, every
//! option and every outcome is in its section of
//! `docs/reference/commands.md`, and every option in `--help`; the names
//! are read from the source, so a new one without its documentation
//! fails here.

use std::path::Path;

/// A file of the workspace, by its path from the workspace root.
fn read(path: &str) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    std::fs::read_to_string(root.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// `ferritectl`'s section of the reference, up to the next section.
fn section() -> String {
    let doc = read("docs/reference/commands.md").replace("\\|", "|");
    let start = doc
        .find("\n## `ferritectl`\n")
        .expect("a section for ferritectl");
    let rest = &doc[start + 1..];
    let end = rest[3..].find("\n## ").map_or(rest.len(), |e| e + 3);
    rest[..end].to_owned()
}

/// The string literals of `text`, in order.
fn literals(text: &str) -> Vec<String> {
    text.split('"')
        .skip(1)
        .step_by(2)
        .map(str::to_string)
        .collect()
}

#[test]
fn commands_options_and_outcomes() {
    let args = read("bin/ferritectl/src/args.rs");
    let main = read("bin/ferritectl/src/main.rs");
    let outcome = read("bin/ferritectl/src/outcome.rs");
    let doc = section();
    let mut commands: Vec<String> = args
        .lines()
        .filter_map(|l| l.trim().strip_prefix("Some(\""))
        .filter_map(|l| l.split_once("\") =>").map(|(c, _)| c.to_owned()))
        .collect();
    // The configuration's nouns share one arm (D246 step 3).
    let nouns = args
        .lines()
        .find(|l| l.contains("Some(noun @ ("))
        .expect("the configuration's nouns");
    commands.extend(literals(nouns));
    assert_eq!(commands.len(), 32, "{commands:?}");
    for c in &commands {
        assert!(
            doc.contains(&format!("### `ferritectl {c}")),
            "ferritectl {c} not in docs/reference/commands.md"
        );
        assert!(main.contains(&format!("\n  {c}")), "{c} not in --help");
    }
    let mut options: Vec<String> = literals(&args)
        .into_iter()
        .filter(|l| l.starts_with("--") && l.len() > 2 && !l.contains(' '))
        .collect();
    options.sort();
    options.dedup();
    assert!(options.len() >= 20, "{options:?}");
    for o in &options {
        let documented = doc.contains(&format!("`{o}`")) || doc.contains(&format!("`{o} "));
        assert!(documented, "{o} not in docs/reference/commands.md");
        assert!(main.contains(o.as_str()), "{o} not in --help");
    }
    let names: Vec<String> = outcome
        .lines()
        .filter(|l| l.trim().starts_with("Self::") && l.contains("=> \""))
        .flat_map(literals)
        .collect();
    assert_eq!(names.len(), 7, "{names:?}");
    for n in &names {
        assert!(
            doc.contains(&format!("| `{n}` |")),
            "outcome {n} not in the table"
        );
    }
    let doc = read("docs/reference/commands.md");
    assert!(
        doc.contains("| `FERRITE_SE` |"),
        "FERRITE_SE not in the variables"
    );
}
