//! Every IOCP source of the repository, compiled, written as a slot's
//! IOCDS and read back, gives the IOCDS compiled (D223):
//! no field is lost to a default or a skipped key. With `FERRITE_MEDIA`
//! naming a media directory, its beds' sources too.

use std::path::{Path, PathBuf};

use ferrite_se::{iocds, iocp};

/// The `.iocp` files below `dir`, but in `target` and hidden directories.
fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name == "target" {
            continue;
        }
        if p.is_dir() {
            sources(&p, out);
        } else if p.extension().is_some_and(|x| x == "iocp") {
            out.push(p);
        }
    }
}

#[test]
fn every_source_reads_back() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut found = Vec::new();
    sources(&root, &mut found);
    assert!(found.len() >= 2, "{found:?}");
    if let Some(media) = std::env::var_os("FERRITE_MEDIA") {
        let before = found.len();
        sources(Path::new(&media), &mut found);
        assert!(found.len() > before, "no IOCP source in {media:?}");
    }
    for path in found {
        let source = std::fs::read_to_string(&path).unwrap();
        let (built, messages) = iocp::compile(&source);
        let Some(built) = built else {
            panic!("{}: {messages:?}", path.display());
        };
        let text = iocds::text(
            "A0",
            &built,
            source.as_bytes(),
            "ferrite 0.0.0",
            iocds::utc(0),
        )
        .unwrap();
        let stored = iocds::read(&text).unwrap();
        assert_eq!(stored.iocds, built, "{}", path.display());
        assert_eq!(stored.generated.source, iocds::checksum(source.as_bytes()));
    }
}
