//! A file that a CPC writes, given to `check` and `copy` as the SE and
//! `ferrite dasd` may give it: here a print file, which has no lock on
//! Windows (D228 Q6 (iv)). It is in use, and none of the tools takes a
//! lock on it, which would fail the CPC's writes there.

use std::io::Write;
use std::path::PathBuf;

use ferrite_dasd::{CheckRequest, CopyRequest, check, copy};

#[test]
fn a_print_file_that_is_written_is_in_use() {
    let dir = std::env::temp_dir().join(format!("ferrite-dasd-in-use-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let print = dir.join("prt.txt");
    let mut printer = ferrite_media::lock::append(&print).unwrap();
    printer
        .write_all(b"line 1, longer than an eye-catcher\n")
        .unwrap();
    let request = |shadow: Option<PathBuf>, repair| CheckRequest {
        path: print.clone(),
        shadow,
        repair,
    };
    for repair in [false, true] {
        let mut said = Vec::new();
        let checked = check(&request(None, repair), &mut |l| said.push(l)).unwrap();
        assert_eq!((checked.code, checked.repaired), (12, false), "{said:?}");
        assert!(said[0].contains("not checked: in use by another process"));
    }
    // With a template of shadow files, and as the source of a copy.
    let e = check(&request(Some(dir.join("prt_*.txt")), false), &mut |_| ()).unwrap_err();
    assert!(e.contains("in use by another process"), "{e}");
    let from = CopyRequest {
        from: print.clone(),
        to: dir.join("new.cckd"),
        shadow: None,
        format: None,
        compress: None,
    };
    let e = copy(&from, &mut |_| ()).unwrap_err();
    assert!(e.contains("in use by another process"), "{e}");
    assert!(!from.to.exists());
    // The printer goes on, and once it is closed the file is looked at:
    // it is no image.
    printer.write_all(b"line 2\n").unwrap();
    drop(printer);
    let e = check(&request(None, false), &mut |_| ()).map(|c| c.code);
    assert_ne!(e, Ok(12));
    let _ = std::fs::remove_dir_all(&dir);
}
