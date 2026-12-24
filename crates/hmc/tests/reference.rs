//! The reference (D65) is complete for `ferritectl`'s `cpcs.toml`: each key
//! has its row in its section of `docs/reference/configuration.md`.

use std::path::Path;

use ferrite_hmc::inventory;

/// The section of the reference, up to the next of its level.
fn section() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/reference/configuration.md");
    let doc = std::fs::read_to_string(path).expect("the reference");
    let start = doc
        .find("\n## `ferritectl`'s `cpcs.toml`\n")
        .expect("the section of cpcs.toml");
    let rest = &doc[start + 1..];
    let end = rest[3..].find("\n## ").map_or(rest.len(), |e| e + 3);
    rest[..end].to_owned()
}

#[test]
fn every_key_has_its_row() {
    let doc = section();
    for k in inventory::KEYS {
        assert!(doc.contains(&format!("| `{k}` |")), "cpcs.toml: {k}");
    }
}

#[test]
fn the_example_parses() {
    let doc = section();
    let examples: Vec<&str> = doc
        .split("```toml\n")
        .skip(1)
        .filter_map(|b| b.split_once("```").map(|(t, _)| t))
        .collect();
    assert_eq!(examples.len(), 1);
    let inv = inventory::Inventory::parse(examples[0]).unwrap();
    assert_eq!(inv.cpcs.len(), 2);
}
