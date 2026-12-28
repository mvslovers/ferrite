//! The tests of templates and systems (D234 Q6, D247).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use ferrite_dasd::{ImageFormat, InitRequest};
use ferrite_media::sha256 as sha;
use ferrite_se::config::{Backend, CpcDirectory};

use crate::catalogue::{self, BUILT_IN_SYSTEMS, BUILT_IN_TEMPLATES, Source};
mod fetch;

use crate::check::{self, Hardware, Severity};
use crate::compose::{self, toml_inside};
use crate::files;
use crate::name;
use crate::place::{NewRequest, PLACED, Placed, new_cpc};
use crate::stamp;
use crate::system::{Form, System};
use crate::template::Template;

/// The version the IOCDS's header names in the tests.
const VERSION: &str = "0.0.0-test";

/// A scratch directory of its own for each test, empty.
fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ferrite-system-{}-{name}", std::process::id()));
    remove(&d);
    std::fs::create_dir_all(&d).unwrap();
    // Not what this host's disk has.
    crate::space::plenty();
    d
}

/// `text` with `/` for each separator of Windows' paths, also those of a
/// TOML string, which has two: a path joined there has the one it was
/// written with, `\` or `/`, in each of its parts. Elsewhere as it is.
fn slashes(text: &str) -> String {
    if cfg!(windows) {
        text.replace("\\\\", "/").replace('\\', "/")
    } else {
        text.to_owned()
    }
}

/// Removes `d`, whose bases are read-only.
fn remove(d: &Path) {
    fn writable(p: &Path) {
        if let Ok(rd) = std::fs::read_dir(p) {
            for e in rd.flatten() {
                writable(&e.path());
            }
        }
        if let Ok(m) = std::fs::symlink_metadata(p) {
            if m.file_type().is_symlink() {
                return;
            }
            let mut perm = m.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            perm.set_readonly(false);
            let _ = std::fs::set_permissions(p, perm);
        }
    }
    writable(d);
    let _ = std::fs::remove_dir_all(d);
}

/// The repository's directory `dir`: `cpc-templates/` or `cpc-systems/`.
fn repo(dir: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(dir)
}

/// The files of the directory `d`, by their paths in it with `/`.
fn files_of(d: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut todo = vec![d.to_path_buf()];
    while let Some(p) = todo.pop() {
        for e in std::fs::read_dir(&p).unwrap().flatten() {
            let path = e.path();
            if path.is_dir() {
                todo.push(path);
            } else {
                let rel = path.strip_prefix(d).unwrap();
                let parts: Vec<_> = rel
                    .iter()
                    .map(|c| c.to_string_lossy().into_owned())
                    .collect();
                out.insert(parts.join("/"));
            }
        }
    }
    out
}

/// The subdirectories of `d`, by name.
fn dirs_of(d: &Path) -> BTreeSet<String> {
    std::fs::read_dir(d)
        .unwrap()
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect()
}

#[test]
fn every_file_of_a_template_and_a_system_is_built_in() {
    // Each directory of cpc-templates/ and cpc-systems/ is built in, and
    // each of its files: a file added there and not here would not reach
    // the CPC.
    for (dir, built) in [
        ("cpc-templates", BUILT_IN_TEMPLATES),
        ("cpc-systems", BUILT_IN_SYSTEMS),
    ] {
        let names: BTreeSet<String> = built.iter().map(|(n, _)| (*n).to_string()).collect();
        assert_eq!(dirs_of(&repo(dir)), names, "{dir}");
        for (name, files) in built {
            let listed: BTreeSet<String> = files.iter().map(|(p, _)| (*p).to_string()).collect();
            assert_eq!(files_of(&repo(dir).join(name)), listed, "{dir}/{name}");
        }
    }
    let templates = catalogue::built_in_templates().unwrap();
    let systems = catalogue::built_in_systems().unwrap();
    assert_eq!(templates.len(), 4);
    assert_eq!(systems.len(), 4);
    // The built-in ones read from the repository's directories as from
    // outside, the same.
    for t in &templates {
        let dir = repo("cpc-templates").join(&t.manifest.name);
        let outside = catalogue::template_dir(&dir, Source::Path(dir.clone())).unwrap();
        assert_eq!(outside.files, t.files, "{}", t.manifest.name);
    }
    for s in &systems {
        let dir = repo("cpc-systems").join(&s.manifest.system);
        let outside = catalogue::system_dir(&dir, Source::Path(dir.clone())).unwrap();
        assert_eq!(outside.files, s.files, "{}", s.manifest.system);
    }
}

#[test]
fn every_template_makes_a_cpc_alone() {
    // A template's files make a CPC without a system: its IOCP builds
    // against its cpc.toml with no message, and no device has a medium.
    for t in catalogue::built_in_templates().unwrap() {
        let n = t.manifest.name.clone();
        let d = scratch(&format!("template-{n}"));
        let dir = d.join("cpc");
        let created = ferrite_se::create::create(
            &dir,
            &compose::cpc_files(&t, None, "TEST").unwrap(),
            &compose::directories(&t, None),
            ferrite_se::create::Warnings::Refuse,
            VERSION,
            ferrite_se::iocds::now(),
        )
        .unwrap_or_else(|e| panic!("{n}: {e}"));
        assert_eq!(created.built, [("A0".to_string(), Vec::new())], "{n}");
        let cpc = CpcDirectory::open(&dir).unwrap();
        assert_eq!(cpc.cpc.name, "TEST", "{n}");
        assert!(!cpc.cpc.diag8.shell, "{n}");
        for (k, b) in cpc.emio.devices().unwrap() {
            assert!(!crate::template::medium(&b), "{n}: {k:03X}");
        }
        for p in &t.manifest.directories {
            assert!(dir.join(p).is_dir(), "{n}: {p}");
        }
        assert!(!dir.join("dasd").exists(), "{n}");
        // No image yet: images/ is there, and empty.
        assert_eq!(
            cpc.images().unwrap(),
            ferrite_se::config::Images::Listed(Vec::new()),
            "{n}"
        );
        remove(&d);
    }
}

#[test]
fn every_template_has_its_ports_moved() {
    // `--port-offset` (D247 N2): each port of each template moves by the
    // offset, the files read as before but for the ports, and a CPC is
    // made of them.
    use crate::ports;
    for t in catalogue::built_in_templates().unwrap() {
        let n = t.manifest.name.clone();
        let mut files = compose::cpc_files(&t, None, "TEST").unwrap();
        let text = |files: &[(String, String)], name: &str| {
            files
                .iter()
                .find(|(p, _)| p == name)
                .map(|(_, t)| t.clone())
        };
        // The ports, TCP or UDP, sorted: a forward's place names its port.
        let of = |files: &[(String, String)]| {
            let mut v: Vec<(bool, u16)> = ports::of_texts(
                &text(files, "cpc.toml").unwrap(),
                text(files, "emio.toml").as_deref(),
            )
            .unwrap_or_else(|e| panic!("{n}: {e}"))
            .iter()
            .map(|p| (p.udp, p.port))
            .collect();
            v.sort();
            v
        };
        let before = of(&files);
        assert!(before.len() >= 2, "{n}: {before:?}");
        let moved = ports::shift(&mut files, 1000).unwrap_or_else(|e| panic!("{n}: {e}"));
        assert!(moved.len() >= before.len(), "{n}: {moved:?}");
        let after: Vec<_> = of(&files).iter().map(|(u, p)| (*u, p - 1000)).collect();
        assert_eq!(after, before, "{n}");
        let d = scratch(&format!("ports-{n}"));
        ferrite_se::create::create(
            &d.join("cpc"),
            &files,
            &compose::directories(&t, None),
            ferrite_se::create::Warnings::Refuse,
            VERSION,
            ferrite_se::iocds::now(),
        )
        .unwrap_or_else(|e| panic!("{n}: {e}"));
        remove(&d);
    }
}

#[test]
fn each_system_makes_a_cpc_on_its_template_whose_files_agree() {
    // The gate's check of each system (D234 Q6, D247): written on its
    // template as `ferrite cpc new --from` writes it, its files parse, the
    // IOCP builds against cpc.toml, emio.toml names only devices of the
    // IOCDS, and each release file is the base of exactly one drive,
    // read-only with shadow files of the image's own in
    // images/<IMAGE>/dasd/, the entry naming the image (Q4, Q6).
    let templates = catalogue::built_in_templates().unwrap();
    for s in catalogue::built_in_systems().unwrap() {
        let n = s.manifest.system.clone();
        let t = templates
            .iter()
            .find(|t| t.manifest.name == s.manifest.template)
            .unwrap_or_else(|| panic!("{n}: no template {}", s.manifest.template));
        let d = scratch(&format!("system-{n}"));
        let dir = d.join("cpc");
        let image = name::image(&s.manifest.image).unwrap();
        let files = compose::image_files(&s, &image, "/bases", None, VERSION);
        let created = ferrite_se::create::create(
            &dir,
            &compose::cpc_files(t, Some((&s, &files)), "TEST").unwrap(),
            &compose::directories(t, Some(&files)),
            ferrite_se::create::Warnings::Refuse,
            VERSION,
            ferrite_se::iocds::now(),
        )
        .unwrap_or_else(|e| panic!("{n}: {e}"));
        assert_eq!(created.built, [("A0".to_string(), Vec::new())], "{n}");
        let cpc = CpcDirectory::open(&dir).unwrap();
        let iocds = ferrite_se::iocds::build(&cpc, "A0", VERSION, ferrite_se::iocds::now())
            .unwrap()
            .iocds
            .unwrap();
        let in_iocds: BTreeSet<u16> = iocds.devices.iter().map(|d| d.number).collect();
        let mut bases = BTreeSet::new();
        let mut shadows = BTreeSet::new();
        for (k, b) in cpc.emio.devices().unwrap() {
            assert!(
                in_iocds.contains(&k),
                "{n}: device {k:03X} not in the IOCDS"
            );
            if let Backend::Ckd {
                path,
                shadow,
                readonly,
                ..
            }
            | Backend::Fba {
                path,
                shadow,
                readonly,
                ..
            } = b
            {
                let file = path
                    .strip_prefix("/bases/")
                    .unwrap_or_else(|| panic!("{n}: {k:03X}: {path} not a base"));
                assert!(readonly, "{n}: {k:03X}");
                let shadow = shadow.unwrap_or_else(|| panic!("{n}: {k:03X} has no shadow"));
                assert!(
                    shadow.starts_with(&format!("images/{image}/dasd/")),
                    "{n}: {shadow}"
                );
                assert_eq!(cpc.emio.image.get(&format!("{k:03X}")), Some(&image), "{n}");
                assert!(bases.insert(file.to_string()), "{n}: {file} twice");
                assert!(shadows.insert(shadow.clone()), "{n}: {shadow} twice");
            }
        }
        let files: BTreeSet<String> = s.manifest.files.iter().map(|f| f.path.clone()).collect();
        assert_eq!(bases, files, "{n}");
        // The entries that name the image are exactly the volumes'.
        assert_eq!(
            cpc.emio.devices_of(&image).len(),
            s.manifest.volumes.len(),
            "{n}"
        );
        let own = cpc.image_dir(&image);
        assert!(own.join("dasd").is_dir(), "{n}");
        assert!(!dir.join("dasd").exists(), "{n}");
        assert_eq!(
            cpc.images().unwrap(),
            ferrite_se::config::Images::Listed(vec![image.clone()]),
            "{n}"
        );
        // The READMEs: the template's of the CPC, the system's of the
        // image; the record of the image; the load profiles at the
        // CPC's level.
        assert_eq!(
            std::fs::read_to_string(dir.join("README.md")).unwrap(),
            t.file("README.md").unwrap(),
            "{n}"
        );
        assert_eq!(
            std::fs::read_to_string(own.join("README.md")).unwrap(),
            s.file("README.md").unwrap(),
            "{n}"
        );
        let record = crate::image::ImageManifest::read(&own).unwrap().unwrap();
        assert_eq!(record.system, n);
        assert_eq!(record.image, image);
        assert_eq!(record.ferrite, VERSION);
        let mut theirs: Vec<String> = s
            .files
            .iter()
            .map(|(p, _)| p.clone())
            .filter(|p| p != "README.md")
            .collect();
        theirs.sort();
        let mut listed = record.files.clone();
        listed.sort();
        assert_eq!(listed, theirs, "{n}");
        assert!(dir.join("profiles/load/default.toml").is_file(), "{n}");
        remove(&d);
    }
}

#[test]
fn each_system_passes_the_check_on_its_template() {
    // No error and no warning: every volume and device of the system's
    // generation is in its template, of its type, with its control
    // unit's model, the facilities it needs and wants installed.
    let templates = catalogue::built_in_templates().unwrap();
    for s in catalogue::built_in_systems().unwrap() {
        let t = templates
            .iter()
            .find(|t| t.manifest.name == s.manifest.template)
            .unwrap();
        let hw = Hardware::read(&t.files_for("TEST")).unwrap();
        let lines = check::check(&s.manifest, &hw, Some(&hw.model));
        assert_eq!(lines, [], "{}", s.manifest.system);
        // Every device of the template's IOCDS is the system's: a
        // volume's or one of its generation.
        let mut of_system: BTreeSet<u16> = s.manifest.volumes.iter().map(|v| v.device.0).collect();
        for d in &s.manifest.devices {
            of_system.extend(d.device.0..d.device.0 + d.count);
        }
        let in_iocds: BTreeSet<u16> = hw.devices.keys().copied().collect();
        assert_eq!(of_system, in_iocds, "{}", s.manifest.system);
    }
}

#[test]
fn no_one_template_carries_the_four_systems() {
    // D247 step 1's question, whether one "S/370 general" template can
    // carry all four systems: no, the systems put devices of other types
    // on the same numbers (00F a 3211 for MVS/CE, a 1403 for the others;
    // 610 a 3088 for TK4-, a CTCA for TK5), and they differ in their
    // CPUs and facilities as well.
    let systems = catalogue::built_in_systems().unwrap();
    let mut types: std::collections::BTreeMap<u16, BTreeSet<String>> = Default::default();
    for s in &systems {
        for v in &s.manifest.volumes {
            types.entry(v.device.0).or_default().insert(v.kind.clone());
        }
        for d in &s.manifest.devices {
            for n in d.device.0..d.device.0 + d.count {
                types.entry(n).or_default().insert(d.kind.clone());
            }
        }
    }
    let clashes: Vec<u16> = types
        .iter()
        .filter(|(_, t)| t.len() > 1)
        .map(|(n, _)| *n)
        .collect();
    assert!(clashes.contains(&0x00F), "{clashes:03X?}");
    assert!(clashes.contains(&0x610), "{clashes:03X?}");
}

#[test]
fn the_systems_name_their_releases() {
    // The releases D234 pins: the system, its version, the archive, the
    // template, the image's name, and how many volumes the CPC takes of
    // it, all of them CCKD as released.
    let want = [
        (
            "mvsce",
            "4.1.2",
            "MVSCE.release.v4.1.2.tar",
            "MVSCE",
            "3033-mvsce",
            "MVS1",
            16,
        ),
        (
            "tk4",
            "update-08",
            "tk4-_v1.00_current.zip",
            "tk4-",
            "3033-tk4",
            "TK4",
            28,
        ),
        (
            "tk5",
            "update-6",
            "mvs-tk5.zip",
            "mvs-tk5",
            "3033-tk5",
            "TK5",
            15,
        ),
        (
            "vm370ce",
            "V1R1.2",
            "VM370CE.V1.R1.2.zip",
            "VM370CE.V1.R1.2",
            "4381-vm370ce",
            "VM1",
            17,
        ),
    ];
    let all = catalogue::built_in_systems().unwrap();
    assert_eq!(all.len(), want.len());
    for (system, version, archive, unpacks_to, template, image, files) in want {
        let m = &all
            .iter()
            .find(|s| s.manifest.system == system)
            .unwrap_or_else(|| panic!("{system}"))
            .manifest;
        assert_eq!(m.version, version, "{system}");
        assert_eq!(m.archive, archive, "{system}");
        assert_eq!(m.unpacks_to, unpacks_to, "{system}");
        assert_eq!(m.template, template, "{system}");
        assert_eq!(m.image, image, "{system}");
        assert!(sha::parse_hex(&m.archive_sha256).is_some(), "{system}");
        assert_eq!(m.files.len(), files, "{system}");
        assert_eq!(m.volumes.len(), files, "{system}");
        assert!(m.files.iter().all(|f| f.form == Form::Cckd), "{system}");
    }
}

/// A test card deck of IOCP: a reader at 00C, a printer at 00E, a 3278
/// at 010 on a 3274, and two 3350s at 150 and 151.
fn test_iocp() -> String {
    let c = |a: &str, b: &str| format!("{a:<71}X\n               {b}\n");
    let mut s = String::from(
        "         ID    MSG1='TEST'\n         CHPID PATH=((00,0,0)),TYPE=BY\n         \
         CHPID PATH=((01,1,0)),TYPE=BL\n",
    );
    s += &c(
        "         CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=3505,",
        "UNITADD=((0C,1))",
    );
    s += &c(
        "         CNTLUNIT CUNUMBR=001,PATH=00,SHARED=N,UNIT=2821,",
        "UNITADD=((0E,1))",
    );
    s += &c(
        "         CNTLUNIT CUNUMBR=002,PATH=00,SHARED=N,UNIT=3274,",
        "UNITADD=((10,1))",
    );
    s += &c(
        "         CNTLUNIT CUNUMBR=011,PATH=01,SHARED=N,UNIT=3880,",
        "UNITADD=((50,2))",
    );
    s += "         IODEVICE ADDRESS=00C,UNIT=3505,CUNUMBR=000\n\
          \x20        IODEVICE ADDRESS=00E,UNIT=1403,CUNUMBR=001\n\
          \x20        IODEVICE ADDRESS=010,UNIT=3278,MODEL=2,CUNUMBR=002\n\
          \x20        IODEVICE ADDRESS=(150,2),UNIT=3350,CUNUMBR=011\n";
    s
}

/// The files of the test template `test`: 1 MiB, the IOCP of
/// [`test_iocp`], the printer 00E to `printers/`.
fn test_template_files() -> Vec<(String, String)> {
    [
        (
            "template.toml",
            "name = \"test\"\ntitle = \"Test\"\ndescription = \"A test\"\n\
             architecture = \"S/370\"\ndirectories = [\"printers\"]\n",
        ),
        ("README.md", "# The template test\n"),
        (
            "cpc.toml",
            "name = \"{name}\"\nmodel = \"3033\"\nstorage = 1\n",
        ),
        (
            "emio.toml",
            "[device.\"00E\"]\nbackend = \"print-file\"\npath = \"printers/prt00e.txt\"\n",
        ),
        ("iocds/A0.iocp", &test_iocp()),
    ]
    .iter()
    .map(|(p, t)| ((*p).to_string(), (*t).to_string()))
    .collect()
}

fn test_template() -> Template {
    Template::parse(test_template_files(), Source::BuiltIn).unwrap()
}

/// The manifest of the test system `test`, version 1, of the release in
/// `release/` of `d`: the files `DASD/a.3350` (CCKD) and `DASD/b.3350`
/// (plain CKD), new volumes of two cylinders, at 150 and 151; `extra`
/// goes before `[requires]`.
fn test_manifest(d: &Path, extra: &str, requires: &str) -> String {
    let release = d.join("release/DASD");
    std::fs::create_dir_all(&release).unwrap();
    let mut files = Vec::new();
    for (name, format) in [("a.3350", ImageFormat::Cckd), ("b.3350", ImageFormat::Ckd)] {
        let path = release.join(name);
        if !path.exists() {
            let req = InitRequest {
                path: path.clone(),
                device: "3350".into(),
                size: Some(2),
                volser: Some(name[..1].to_uppercase()),
                vtoc: None,
                raw: false,
                format: Some(format),
                compress: None,
            };
            ferrite_dasd::init(&req, &mut |_| {}).unwrap();
        }
        let (digest, size) = sha::file(&path, &mut |_| {}).unwrap();
        let form = if format == ImageFormat::Cckd {
            "cckd"
        } else {
            "ckd"
        };
        files.push(format!(
            "[[file]]\npath = \"DASD/{name}\"\nsize = {size}\nsha256 = \"{}\"\nform = \"{form}\"\n",
            sha::hex(&digest)
        ));
    }
    format!(
        "system = \"test\"\ntitle = \"Test\"\nversion = \"1\"\npublisher = \"P\"\n\
         page = \"https://example.invalid/\"\narchive = \"test.tar\"\n\
         archive_sha256 = \"{}\"\nunpacks_to = \"TEST\"\ntemplate = \"test\"\n\
         image = \"TEST1\"\n\
         volume = [\n  {{ device = \"150\", type = \"3350\", file = \"DASD/a.3350\" }},\n  \
         {{ device = \"151\", type = \"3350\", file = \"DASD/b.3350\" }},\n]\n\
         device = [\n  {{ device = \"00C\", type = \"3505\" }},\n  \
         {{ device = \"00E\", type = \"1403\" }},\n  {{ device = \"010\", type = \"3278-2\" }},\n]\n\
         {extra}\n[requires]\narchitecture = \"S/370\"\n{requires}\n{}",
        "0".repeat(64),
        files.join("\n")
    )
}

/// The test system's own files.
fn test_system_files() -> Vec<(String, String)> {
    vec![
        ("README.md".into(), "# The system test\n".into()),
        (
            "profiles/load/default.toml".into(),
            "address = \"150\"\n".into(),
        ),
    ]
}

/// The test system, with what it needs of a CPC of the test template.
fn test_system(d: &Path) -> System {
    System::parse(
        &test_manifest(d, "", "cpus = { min = 1, max = 1 }\nstorage = { min = 1 }"),
        test_system_files(),
        Source::BuiltIn,
    )
    .unwrap()
}

/// `ferrite cpc new` of `name` from the test template with `system` in
/// the home `d`, and the messages it gave.
fn new_in(
    system: Option<&System>,
    d: &Path,
    name: &str,
    release: bool,
    dir: Option<PathBuf>,
) -> (Result<PathBuf, String>, Vec<String>) {
    new_on(&test_template(), system, d, name, release, dir)
}

fn new_on(
    template: &Template,
    system: Option<&System>,
    d: &Path,
    name: &str,
    release: bool,
    dir: Option<PathBuf>,
) -> (Result<PathBuf, String>, Vec<String>) {
    let req = NewRequest {
        name: name.into(),
        release: release.then(|| d.join("release")),
        dir,
        home: d.join("home"),
        settings: Some(settings_of(d)),
        version: VERSION.into(),
        image: None,
        ports: Default::default(),
        standalone: false,
    };
    let mut said = Vec::new();
    let r = new_cpc(template, system, &req, &mut |_, _, _| Ok(None), &mut |m| {
        said.push(m.to_string())
    });
    (r, not_of_the_host(said))
}

/// The messages but those of a port in use on this host now, which the
/// host decides, not the test (D247 N2).
fn not_of_the_host(said: Vec<String>) -> Vec<String> {
    said.into_iter()
        .filter(|m| !(m.starts_with("FE0838W") && m.contains("in use on this host now")))
        .collect()
}

fn header(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap()[..8].to_vec()
}

fn ids(said: &[String]) -> Vec<&str> {
    said.iter().map(|m| &m[..7]).collect()
}

#[test]
fn a_cpc_from_a_release() {
    let d = scratch("new");
    let s = test_system(&d);
    let (got, said) = new_in(Some(&s), &d, "ONE", true, None);
    let dir = got.unwrap();
    assert_eq!(dir, d.join("home/cpcs/ONE"));
    // The bases: read-only, the CCKD file as released, the plain one
    // copied to a CCKD base, its form and both hashes recorded.
    let bases = d.join("home/media/test-1");
    let a = bases.join("DASD/a.3350");
    let b = bases.join("DASD/b.3350");
    assert_eq!(
        std::fs::read(&a).unwrap(),
        std::fs::read(d.join("release/DASD/a.3350")).unwrap()
    );
    assert_eq!(header(&b), b"CKD_C370");
    assert_eq!(header(&d.join("release/DASD/b.3350")), b"CKD_P370");
    for base in [&a, &b] {
        assert!(
            std::fs::metadata(base).unwrap().permissions().readonly(),
            "{}",
            base.display()
        );
    }
    let placed = Placed::read(&bases).unwrap();
    let pb = placed.get("DASD/b.3350").unwrap();
    let release_b = &s.manifest.files[1];
    assert_eq!(pb.form, Form::Ckd);
    assert_eq!(pb.release_sha256, release_b.sha256);
    assert_eq!(pb.sha256, sha::hex(&sha::file(&b, &mut |_| {}).unwrap().0));
    assert_ne!(pb.sha256, pb.release_sha256);
    assert_eq!(
        placed.get("DASD/a.3350").unwrap().sha256,
        s.manifest.files[0].sha256
    );
    // The CPC directory: its name, the bases by a path relative to it,
    // the shadow files' directory, the system's files, the IOCDS built.
    let cpc = std::fs::read_to_string(dir.join("cpc.toml")).unwrap();
    assert!(cpc.starts_with("name = \"ONE\"\n"), "{cpc}");
    let emio = std::fs::read_to_string(dir.join("emio.toml")).unwrap();
    assert!(
        emio.contains("path = \"../../media/test-1/DASD/a.3350\""),
        "{emio}"
    );
    assert!(
        emio.contains("image = \"TEST1\"\nbackend = \"ckd\""),
        "{emio}"
    );
    assert!(
        emio.contains("shadow = \"images/TEST1/dasd/b_*.3350\""),
        "{emio}"
    );
    assert!(dir.join("images/TEST1/dasd").is_dir() && dir.join("printers").is_dir());
    assert!(dir.join("iocds/A0.iocds").is_file());
    assert_eq!(
        std::fs::read_to_string(dir.join("README.md")).unwrap(),
        "# The template test\n"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("images/TEST1/README.md")).unwrap(),
        "# The system test\n"
    );
    assert!(dir.join("profiles/load/default.toml").is_file());
    // What it said: the check, each file checked and placed, then the
    // CPC.
    assert_eq!(
        ids(&said),
        [
            "FE0833I", "FE0826I", "FE0826I", "FE0827I", "FE0827I", "FE0829I"
        ],
        "{said:#?}"
    );
    assert!(said[0].contains("no error, no warning"), "{}", said[0]);
    assert!(said[4].contains("from the plain image"), "{}", said[4]);
    assert!(said[5].contains("2 bases"), "{}", said[5]);
    // A second CPC of the release shares the bases, which it checks; the
    // release is not needed any more. Its ports are ONE's (N2).
    let (got, said) = new_in(Some(&s), &d, "TWO", false, None);
    got.unwrap();
    assert_eq!(
        ids(&said),
        ["FE0833I", "FE0826I", "FE0826I", "FE0838W", "FE0829I"],
        "{said:#?}"
    );
    let last = said.last().unwrap();
    assert!(last.contains("0 placed now and 2 there already"), "{last}");
    remove(&d);
}

#[test]
fn a_cpc_from_a_template_alone() {
    let d = scratch("alone");
    let (got, said) = new_in(None, &d, "BARE", false, None);
    let dir = got.unwrap();
    assert_eq!(ids(&said), ["FE0829I"], "{said:#?}");
    assert!(
        said[0].contains("from the template test (Test), without a system"),
        "{}",
        said[0]
    );
    let cpc = CpcDirectory::open(&dir).unwrap();
    assert_eq!(cpc.cpc.name, "BARE");
    // No volume, no shadow directory, no media library.
    assert_eq!(cpc.emio.devices().unwrap().len(), 1);
    assert!(!dir.join("dasd").exists());
    assert!(!d.join("home/media").exists());
    assert_eq!(
        cpc.images().unwrap(),
        ferrite_se::config::Images::Listed(Vec::new())
    );
    assert!(dir.join("iocds/A0.iocds").is_file());
    remove(&d);
}

#[test]
fn a_cpc_elsewhere_names_the_bases_by_their_absolute_path() {
    let d = scratch("elsewhere");
    let s = test_system(&d);
    let (got, _) = new_in(Some(&s), &d, "ONE", true, Some(d.join("mine/one")));
    let dir = got.unwrap();
    let emio = std::fs::read_to_string(dir.join("emio.toml")).unwrap();
    let bases = std::path::absolute(d.join("home/media/test-1")).unwrap();
    let want = format!(
        "path = \"{}/DASD/a.3350\"",
        toml_inside(&bases.to_string_lossy())
    );
    assert!(slashes(&emio).contains(&slashes(&want)), "{emio}");
    CpcDirectory::open(&dir).unwrap().emio.devices().unwrap();
    assert!(dir.join("iocds/A0.iocds").is_file());
    remove(&d);
}

#[test]
fn a_release_file_that_differs_is_refused_and_nothing_is_written() {
    let d = scratch("differs");
    let s = test_system(&d);
    let b = d.join("release/DASD/b.3350");
    // One byte changed, the size the same.
    let mut bytes = std::fs::read(&b).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0xFF;
    std::fs::write(&b, &bytes).unwrap();
    let (got, said) = new_in(Some(&s), &d, "ONE", true, None);
    let e = got.unwrap_err();
    let named = format!("{}: SHA-256 ", b.display());
    assert!(slashes(&e).starts_with(&slashes(&named)), "{e}");
    assert!(e.contains("nothing is written"), "{e}");
    // The check, and a.3350 checked first; nothing was placed and no CPC
    // written.
    assert_eq!(ids(&said), ["FE0833I", "FE0826I"], "{said:#?}");
    assert!(!d.join("home/media").exists());
    assert!(!d.join("home/cpcs").exists());
    // A file of another size is refused by its size.
    bytes.push(0);
    std::fs::write(&b, &bytes).unwrap();
    let e = new_in(Some(&s), &d, "ONE", true, None).0.unwrap_err();
    assert!(e.contains(&format!("{} bytes, not ", bytes.len())), "{e}");
    remove(&d);
}

#[test]
fn a_missing_release_file_is_named() {
    let d = scratch("missing");
    let s = test_system(&d);
    let a = d.join("release/DASD/a.3350");
    std::fs::remove_file(&a).unwrap();
    let e = new_in(Some(&s), &d, "ONE", true, None).0.unwrap_err();
    let named = format!("{}: not there", a.display());
    assert!(slashes(&e).starts_with(&slashes(&named)), "{e}");
    assert!(e.contains("DASD/a.3350"), "{e}");
    // Without the release and without the bases, the release is asked
    // for.
    let e = new_in(Some(&s), &d, "ONE", false, None).0.unwrap_err();
    assert!(e.contains("not placed yet: give the directory"), "{e}");
    assert!(!d.join("home/cpcs").exists());
    remove(&d);
}

#[test]
fn a_cpc_directory_that_is_there_is_refused() {
    let d = scratch("there");
    let s = test_system(&d);
    let dir = d.join("home/cpcs/ONE");
    std::fs::create_dir_all(&dir).unwrap();
    for system in [Some(&s), None] {
        let (got, said) = new_in(system, &d, "ONE", true, None);
        let e = got.unwrap_err();
        let named = format!("{}: there already", dir.display());
        assert!(slashes(&e).starts_with(&slashes(&named)), "{e}");
        assert!(said.is_empty(), "{said:#?}");
    }
    assert!(!d.join("home/media").exists());
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    remove(&d);
}

#[test]
fn a_base_that_changed_is_refused() {
    // A base written since it was placed (its permissions changed first)
    // is refused for every new CPC, the file named: its CPCs' shadow files
    // rest on what it was.
    let d = scratch("changed");
    let s = test_system(&d);
    new_in(Some(&s), &d, "ONE", true, None).0.unwrap();
    for name in ["a.3350", "b.3350"] {
        let base = d.join("home/media/test-1/DASD").join(name);
        let mut perm = std::fs::metadata(&base).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(false);
        std::fs::set_permissions(&base, perm).unwrap();
        let before = std::fs::read(&base).unwrap();
        let mut after = before.clone();
        after[100] ^= 1;
        std::fs::write(&base, &after).unwrap();
        let e = new_in(Some(&s), &d, "TWO", true, None).0.unwrap_err();
        let named = format!("{}: SHA-256 ", base.display());
        assert!(slashes(&e).starts_with(&slashes(&named)), "{e}");
        assert!(e.contains("the base has changed"), "{e}");
        std::fs::write(&base, &before).unwrap();
    }
    assert!(!d.join("home/cpcs/TWO").exists());
    // A plain file's base that the record does not name is not taken.
    let bases = d.join("home/media/test-1");
    std::fs::remove_file(bases.join(PLACED)).unwrap();
    let e = new_in(Some(&s), &d, "TWO", true, None).0.unwrap_err();
    assert!(e.contains("not placed by `ferrite cpc new`"), "{e}");
    remove(&d);
}

/// The stamps of the base directory `bases`, as written.
fn stamps_of(bases: &Path) -> Vec<stamp::Stamp> {
    #[derive(serde::Deserialize)]
    struct Stamps {
        base: Vec<stamp::Stamp>,
    }
    let text = std::fs::read_to_string(bases.join(stamp::STAMPS)).unwrap();
    toml::from_str::<Stamps>(&text).unwrap().base
}

/// What the power-on reset's compare says of the base `base`, by a
/// handle of its own.
fn compared(base: &Path) -> stamp::Compared {
    stamp::compare(base, &std::fs::File::open(base).unwrap(), None)
}

/// Checks `base` as an activation does: by its stamp, hashed where that
/// does not vouch for it.
fn verified(base: &Path) -> Result<stamp::Verified, String> {
    stamp::verify(base, false, None, &|| false, &mut |_| {})
}

/// Sets the time of the last write of the read-only `base` to `t`, its
/// contents unchanged.
fn set_modified(base: &Path, t: std::time::SystemTime) {
    let mut perm = std::fs::metadata(base).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perm.set_readonly(false);
    std::fs::set_permissions(base, perm.clone()).unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(base)
        .unwrap()
        .set_modified(t)
        .unwrap();
    perm.set_readonly(true);
    std::fs::set_permissions(base, perm).unwrap();
}

/// Writes `bytes` into the read-only `base`, keeping it read-only, at
/// another time of last write than it had: a write in place keeps the
/// inode, so on any host a stamp does not tell two writes of one size
/// within one tick of its clock apart.
fn rewrite(base: &Path, bytes: &[u8]) {
    let written = || std::fs::metadata(base).unwrap().modified().unwrap();
    let was = written();
    let mut perm = std::fs::metadata(base).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perm.set_readonly(false);
    std::fs::set_permissions(base, perm.clone()).unwrap();
    std::fs::write(base, bytes).unwrap();
    for _ in 0..1000 {
        if written() != was {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
        std::fs::write(base, bytes).unwrap();
    }
    perm.set_readonly(true);
    std::fs::set_permissions(base, perm).unwrap();
}

#[test]
fn the_bases_are_stamped_when_placed() {
    // `ferrite cpc new` stamps each base after it made it read-only, with
    // the SHA-256 it recorded: an activation takes it unread, as does the
    // power-on reset's compare, also without the stamps this process took.
    let d = scratch("stamped");
    let s = test_system(&d);
    new_in(Some(&s), &d, "ONE", true, None).0.unwrap();
    let bases = d.join("home/media/test-1");
    let placed = Placed::read(&bases).unwrap();
    let stamps = stamps_of(&bases);
    assert_eq!(
        stamps.iter().map(|s| s.path.as_str()).collect::<Vec<_>>(),
        ["DASD/a.3350", "DASD/b.3350"]
    );
    for st in &stamps {
        let base = bases.join(&st.path);
        let meta = std::fs::metadata(&base).unwrap();
        assert!(meta.permissions().readonly());
        assert_eq!(st.sha256, placed.get(&st.path).unwrap().sha256);
        assert_eq!(
            *st,
            stamp::Stamp::of(&st.path, &st.sha256, &meta),
            "the stamp is the read-only file's"
        );
        #[cfg(unix)]
        assert!(st.changed.is_some() && st.device.is_some() && st.inode.is_some());
        #[cfg(windows)]
        assert!(st.created.is_some());
        assert_eq!(compared(&base), stamp::Compared::Taken);
        stamp::forget(&base);
        assert_eq!(compared(&base), stamp::Compared::Taken);
        assert_eq!(verified(&base), Ok(stamp::Verified::Stamped));
    }
    // A second CPC of the release leaves the stamps as they are.
    new_in(Some(&s), &d, "TWO", false, None).0.unwrap();
    assert_eq!(stamps_of(&bases), stamps);
    remove(&d);
}

#[test]
fn a_stamp_that_differs_has_the_base_hashed() {
    // A base whose time of last write changed, its contents not: the
    // compare refuses it, an activation hashes it, finds it right and
    // stamps it new, and the compare takes it again.
    let d = scratch("restamp");
    let s = test_system(&d);
    new_in(Some(&s), &d, "ONE", true, None).0.unwrap();
    let bases = d.join("home/media/test-1");
    let base = bases.join("DASD/a.3350");
    let before = stamps_of(&bases);
    set_modified(
        &base,
        std::time::UNIX_EPOCH + std::time::Duration::from_secs(1 << 30),
    );
    let stamp::Compared::Refused(why) = compared(&base) else {
        panic!("not refused");
    };
    assert!(why.contains("not as at the last check"), "{why}");
    assert_eq!(verified(&base), Ok(stamp::Verified::Hashed));
    let after = stamps_of(&bases);
    assert_ne!(after[0], before[0]);
    assert_eq!(after[0].sha256, before[0].sha256);
    // In seconds since 1970; on Windows in units of 100 ns since 1601.
    let modified = if cfg!(windows) {
        (((1u64 << 30) + 11_644_473_600) * 10_000_000).to_string()
    } else {
        "1073741824".to_owned()
    };
    assert!(after[0].modified.starts_with(&modified), "{after:?}");
    assert_eq!(after[1], before[1]);
    stamp::forget(&base);
    assert_eq!(compared(&base), stamp::Compared::Taken);
    // Another file put in its place, of the same contents, size and time
    // of last write: its inode and ctime differ (Unix).
    #[cfg(unix)]
    {
        let copy = bases.join("DASD/a.copy");
        std::fs::copy(&base, &copy).unwrap();
        let t = std::fs::metadata(&base).unwrap().modified().unwrap();
        std::fs::File::open(&copy).unwrap().set_modified(t).unwrap();
        std::fs::rename(&copy, &base).unwrap();
        assert!(matches!(compared(&base), stamp::Compared::Refused(_)));
        assert_eq!(verified(&base), Ok(stamp::Verified::Hashed));
    }
    remove(&d);
}

#[test]
fn a_base_that_changed_is_refused_by_its_hash_then_by_its_stamp() {
    // A base written since it was placed: refused by the compare, found
    // changed by its hash, and stamped so; the stamp refuses it from then
    // on without a hash. Written back as it was, it is hashed right again.
    let d = scratch("changed-stamp");
    let s = test_system(&d);
    new_in(Some(&s), &d, "ONE", true, None).0.unwrap();
    let bases = d.join("home/media/test-1");
    let base = bases.join("DASD/b.3350");
    let want = Placed::read(&bases)
        .unwrap()
        .get("DASD/b.3350")
        .unwrap()
        .sha256
        .clone();
    let was = std::fs::read(&base).unwrap();
    let mut now = was.clone();
    now[100] ^= 1;
    rewrite(&base, &now);
    assert!(matches!(compared(&base), stamp::Compared::Refused(_)));
    let Ok(stamp::Verified::Differs(why)) = verified(&base) else {
        panic!("not found changed");
    };
    assert!(why.contains(&format!("not {want} as placed")), "{why}");
    let got = sha::hex(&sha::file(&base, &mut |_| {}).unwrap().0);
    assert_eq!(stamps_of(&bases)[1].sha256, got, "stamped with what it is");
    for forget in [false, true] {
        if forget {
            stamp::forget(&base);
        }
        let stamp::Compared::Refused(why) = compared(&base) else {
            panic!("not refused");
        };
        assert!(why.contains(&format!("SHA-256 {got}, not {want}")), "{why}");
        assert!(matches!(verified(&base), Ok(stamp::Verified::Differs(_))));
    }
    rewrite(&base, &was);
    assert_eq!(verified(&base), Ok(stamp::Verified::Hashed));
    assert_eq!(compared(&base), stamp::Compared::Taken);
    remove(&d);
}

#[test]
fn the_stamps_are_a_cache() {
    // Stamps that are gone, or that do not read, mean the hash, never a
    // refusal by the activation; a record that does not read refuses the
    // base; a file no record names is not checked.
    let d = scratch("cache");
    let s = test_system(&d);
    new_in(Some(&s), &d, "ONE", true, None).0.unwrap();
    let bases = d.join("home/media/test-1");
    let base = bases.join("DASD/a.3350");
    for garbage in [None, Some("[[base]]\npath = 1\n")] {
        match garbage {
            None => std::fs::remove_file(bases.join(stamp::STAMPS)).unwrap(),
            Some(g) => std::fs::write(bases.join(stamp::STAMPS), g).unwrap(),
        }
        stamp::forget(&base);
        assert!(matches!(compared(&base), stamp::Compared::Refused(_)));
        assert_eq!(verified(&base), Ok(stamp::Verified::Hashed));
        assert_eq!(stamps_of(&bases).len(), 1, "the hashed base's alone");
        assert_eq!(compared(&base), stamp::Compared::Taken);
    }
    let record = std::fs::read(bases.join(PLACED)).unwrap();
    std::fs::write(bases.join(PLACED), "base = 1\n").unwrap();
    let stamp::Compared::Refused(why) = compared(&base) else {
        panic!("not refused");
    };
    assert!(why.contains("cannot be read"), "{why}");
    assert!(verified(&base).is_err());
    std::fs::write(bases.join(PLACED), record).unwrap();
    let plain = d.join("plain.3350");
    std::fs::write(&plain, b"not a base").unwrap();
    assert_eq!(compared(&plain), stamp::Compared::NotRecorded);
    assert_eq!(verified(&plain), Ok(stamp::Verified::NotRecorded));
    remove(&d);
}

#[test]
fn a_check_of_a_cpc_hashes_its_bases_and_can_be_stopped() {
    let d = scratch("check");
    let s = test_system(&d);
    let dir = new_in(Some(&s), &d, "ONE", true, None).0.unwrap();
    let cpc = CpcDirectory::open(&dir).unwrap();
    let bases = d.join("home/media/test-1");
    let before = stamps_of(&bases);
    // In full: each base hashed, whatever its stamp says, once for the
    // drives that read it.
    let checked = stamp::check_cpc(&cpc, true, &|| false, &mut |_| {}).unwrap();
    assert_eq!(
        checked
            .iter()
            .map(|c| c.devices.clone())
            .collect::<Vec<_>>(),
        [vec![0x150], vec![0x151]]
    );
    for c in &checked {
        assert_eq!(c.result, Ok(stamp::Verified::Hashed));
        assert!(c.right());
        let m = c.message().to_string();
        assert!(
            m.starts_with("FE0826I device 150: ") || m.starts_with("FE0826I device 151: "),
            "{m}"
        );
        assert!(m.contains("hashed in full"), "{m}");
    }
    // By the stamps: none hashed.
    let checked = stamp::check_cpc(&cpc, false, &|| false, &mut |_| {}).unwrap();
    assert!(
        checked
            .iter()
            .all(|c| c.result == Ok(stamp::Verified::Stamped))
    );
    // Stopped before it starts, and within a hash: an error, no stamp
    // written.
    let e = stamp::check_cpc(&cpc, true, &|| true, &mut |_| {}).unwrap_err();
    assert_eq!(e, stamp::STOPPED);
    let asked = std::cell::Cell::new(0);
    let stop = || {
        asked.set(asked.get() + 1);
        asked.get() > 1
    };
    let base = bases.join("DASD/a.3350");
    set_modified(
        &base,
        std::time::UNIX_EPOCH + std::time::Duration::from_secs(1 << 29),
    );
    let e = stamp::verify(&base, true, None, &stop, &mut |_| {}).unwrap_err();
    assert!(e.ends_with(stamp::STOPPED), "{e}");
    assert_eq!(stamps_of(&bases)[0].modified, before[0].modified);
    // A base found changed: FE0819E, not right.
    let b = bases.join("DASD/b.3350");
    let mut bytes = std::fs::read(&b).unwrap();
    bytes[100] ^= 1;
    rewrite(&b, &bytes);
    let checked = stamp::check_cpc(&cpc, false, &|| false, &mut |_| {}).unwrap();
    assert!(checked[0].right());
    assert!(!checked[1].right());
    let m = checked[1].message().to_string();
    assert!(m.starts_with("FE0819E device 151: "), "{m}");
    assert!(m.contains("leaves its drives not attached"), "{m}");
    remove(&d);
}

#[test]
fn an_activation_keeps_the_stamps_in_the_cpc_directory() {
    // The bases without stamps, and a directory in the place of theirs,
    // over which no rename goes, whoever runs the test: a base directory
    // that does not take them, as a shared root that is read-only to the
    // CPC's user. An activation writes them in the CPC directory's run/
    // alone, the folder rule (D251 M4): the next process, the CPC's, takes
    // the bases its SE hashed by their stamps (D246).
    let d = scratch("kept");
    let s = test_system(&d);
    let dir = new_in(Some(&s), &d, "ONE", true, None).0.unwrap();
    let cpc = CpcDirectory::open(&dir).unwrap();
    let bases = d.join("home/media/test-1");
    let a = bases.join("DASD/a.3350");
    let b = bases.join("DASD/b.3350");
    std::fs::remove_file(bases.join(stamp::STAMPS)).unwrap();
    std::fs::create_dir(bases.join(stamp::STAMPS)).unwrap();
    let kept = stamp::kept_in(&dir);
    assert_eq!(kept, dir.join("run").join("base-stamps.toml"));
    // The base's full path is the key of its stamp; a message has it as a
    // person writes it, on Windows without the `\\?\` in front.
    let full = std::fs::canonicalize(&a).unwrap();
    let named = format!("FE0836W {}: ", ferrite_se::config::plain(&full).display());
    let another_process = || {
        stamp::forget(&a);
        stamp::forget(&b);
    };
    another_process();
    let mut said = Vec::new();
    let checked =
        stamp::check_cpc(&cpc, false, &|| false, &mut |m| said.push(m.to_string())).unwrap();
    assert!(
        checked
            .iter()
            .all(|c| c.result == Ok(stamp::Verified::Hashed))
    );
    assert!(said.iter().all(|m| !m.starts_with("FE0836W")), "{said:?}");
    let text = std::fs::read_to_string(&kept).unwrap();
    assert!(
        text.starts_with("# The stamps of this CPC's bases"),
        "{text}"
    );
    let keys: toml::Table = text.parse().unwrap();
    assert!(keys["base"].get(full.to_str().unwrap()).is_some(), "{text}");
    another_process();
    let compared_by = |base: &Path, kept: Option<&Path>| {
        stamp::compare(base, &std::fs::File::open(base).unwrap(), kept)
    };
    assert_eq!(compared_by(&a, Some(&kept)), stamp::Compared::Taken);
    assert!(matches!(compared_by(&a, None), stamp::Compared::Refused(_)));
    let checked = stamp::check_cpc(&cpc, false, &|| false, &mut |_| {}).unwrap();
    assert!(
        checked
            .iter()
            .all(|c| c.result == Ok(stamp::Verified::Stamped))
    );
    // A stamp kept counts only for the file it describes.
    set_modified(
        &a,
        std::time::UNIX_EPOCH + std::time::Duration::from_secs(1 << 29),
    );
    another_process();
    assert!(matches!(
        compared_by(&a, Some(&kept)),
        stamp::Compared::Refused(_)
    ));
    // Where run/ does not take it: FE0836W, which names it, not the base
    // directory, which an activation does not write. A check in full tries
    // both and names both.
    std::fs::remove_file(&kept).unwrap();
    std::fs::create_dir(&kept).unwrap();
    another_process();
    let mut said = Vec::new();
    stamp::check_cpc(&cpc, false, &|| false, &mut |m| said.push(m.to_string())).unwrap();
    let warned: Vec<_> = said.iter().filter(|m| m.starts_with("FE0836W")).collect();
    assert_eq!(warned.len(), 2, "{said:?}");
    assert!(warned[0].starts_with(&named), "{named}: {}", warned[0]);
    assert!(!warned[0].contains(stamp::STAMPS), "{}", warned[0]);
    assert!(warned[0].contains("base-stamps.toml"), "{}", warned[0]);
    let mut said = Vec::new();
    stamp::check_cpc(&cpc, true, &|| false, &mut |m| said.push(m.to_string())).unwrap();
    let warned: Vec<_> = said.iter().filter(|m| m.starts_with("FE0836W")).collect();
    assert_eq!(warned.len(), 2, "{said:?}");
    assert!(warned[0].starts_with(&named), "{named}: {}", warned[0]);
    assert!(!warned[0].contains(r"?\"), "{}", warned[0]);
    assert!(warned[0].contains(stamp::STAMPS), "{}", warned[0]);
    assert!(warned[0].contains("base-stamps.toml"), "{}", warned[0]);
    // Where the base directory takes them, an activation leaves it as it
    // is, nothing new in it; the check in full writes there.
    std::fs::remove_dir(bases.join(stamp::STAMPS)).unwrap();
    std::fs::remove_dir(&kept).unwrap();
    let listed = || {
        let mut names: Vec<_> = std::fs::read_dir(&bases)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        names.sort();
        names
    };
    let before = listed();
    another_process();
    stamp::check_cpc(&cpc, false, &|| false, &mut |_| {}).unwrap();
    assert!(kept.is_file());
    assert_eq!(listed(), before);
    stamp::check_cpc(&cpc, true, &|| false, &mut |_| {}).unwrap();
    assert_eq!(stamps_of(&bases).len(), 2);
    remove(&d);
}

#[test]
fn files_that_are_refused_leave_no_cpc() {
    // A template whose IOCP does not build: the check says so before
    // anything is placed. Without a system, the writer refuses it; no CPC
    // directory is put in place, and the writer's own beside it is
    // removed (D234 N1).
    let d = scratch("refused");
    let mut files = test_template_files();
    for (p, t) in &mut files {
        if p == "iocds/A0.iocp" {
            // A control unit that is not defined (ICP225I).
            *t = t.replace("UNIT=3350,CUNUMBR=011", "UNIT=3350,CUNUMBR=099");
        }
    }
    let bad = Template::parse(files, Source::BuiltIn).unwrap();
    let s = test_system(&d);
    let e = new_on(&bad, Some(&s), &d, "ONE", true, None).0.unwrap_err();
    assert!(
        e.contains("iocds/A0.iocp: the IOCDS is not built: ICP"),
        "{e}"
    );
    assert!(!d.join("home/media").exists());
    let e = new_on(&bad, None, &d, "ONE", true, None).0.unwrap_err();
    assert!(
        e.contains("the files of the template test are not accepted"),
        "{e}"
    );
    assert!(e.contains("IOCDS A0"), "{e}");
    assert!(!d.join("home/cpcs/ONE").exists());
    let left: Vec<_> = std::fs::read_dir(d.join("home/cpcs"))
        .map(|r| r.map(|e| e.unwrap().file_name()).collect())
        .unwrap_or_default();
    assert!(left.is_empty(), "{left:?}");
    remove(&d);
}

/// `ferrite cpc new` of `name` from the template `template` alone in the
/// home `d`, its ports as `ports` says (D247 N2).
fn new_ported(
    template: &Template,
    d: &Path,
    name: &str,
    ports: crate::ports::Choice,
) -> (PathBuf, Vec<String>) {
    let req = NewRequest {
        name: name.into(),
        release: None,
        dir: None,
        home: d.join("home"),
        settings: Some(settings_of(d)),
        version: VERSION.into(),
        image: None,
        ports,
        standalone: false,
    };
    let mut said = Vec::new();
    let dir = new_cpc(template, None, &req, &mut |_, _, _| Ok(None), &mut |m| {
        said.push(m.to_string())
    })
    .unwrap();
    (dir, not_of_the_host(said))
}

#[test]
fn a_new_cpc_names_the_ports_another_holds_or_takes_others() {
    use crate::ports::{self, Choice};
    // The test template with a card reader on a port: three ports,
    // [tn3270] port 3270, [se] listen's 9950 and the reader's 3505.
    let mut files = test_template_files();
    for (p, t) in &mut files {
        if p == "emio.toml" {
            t.push_str("[device.\"00C\"]\nbackend = \"socket-reader\"\nport = 3505\n");
        }
    }
    let template = Template::parse(files, Source::BuiltIn).unwrap();
    let d = scratch("ports");
    let ours = |said: &[String]| {
        said.iter()
            .filter(|m| m.starts_with("FE0838W") && m.contains("the CPC "))
            .cloned()
            .collect::<Vec<_>>()
    };

    // The first CPC holds them; a second of the template is told so, each
    // port with ONE's place and directory, and is written all the same.
    let (one, said) = new_ported(&template, &d, "ONE", Choice::Template);
    assert!(ours(&said).is_empty(), "{said:#?}");
    let (_, said) = new_ported(&template, &d, "TWO", Choice::Template);
    assert_eq!(
        ours(&said),
        [format!(
            "FE0838W 3 ports of TWO are the CPC ONE's as well ({}): cpc.toml [tn3270] port 3270; \
             cpc.toml [se] listen 9950; emio.toml [device.\"00C\"] port 3505; the two cannot run \
             at the same time; `--port-offset <n>` or `--free-ports` gives a new \
             CPC other ports",
            one.display()
        )],
        "{said:#?}"
    );
    assert_eq!(said.last().map(|m| &m[..7]), Some("FE0829I"));

    // An offset: each port moved, [se] listen's host kept, and said.
    let (three, said) = new_ported(&template, &d, "THREE", Choice::Offset(10));
    assert!(ours(&said).is_empty(), "{said:#?}");
    let moved = said.iter().find(|m| m.starts_with("FE0839I")).unwrap();
    assert!(
        moved.contains(
            "the ports of THREE moved by 10: cpc.toml [tn3270] port 3270 to 3280; \
                        cpc.toml [se] listen 127.0.0.1:9950 to 127.0.0.1:9960; \
                        emio.toml [device.\"00C\"] port 3505 to 3515"
        ),
        "{moved}"
    );
    let cpc = CpcDirectory::open(&three).unwrap();
    assert_eq!(cpc.cpc.tn3270.port, 3280);
    assert_eq!(cpc.cpc.se.listen, "127.0.0.1:9960");
    let got: BTreeSet<u16> = ports::of_dir(&three)
        .unwrap()
        .iter()
        .map(|p| p.port)
        .collect();
    assert_eq!(got, BTreeSet::from([3280, 9960, 3515]));

    // Free ports: none of them another CPC's under $FERRITE_HOME/cpcs/.
    let (four, said) = new_ported(&template, &d, "FOUR", Choice::Free);
    assert!(ours(&said).is_empty(), "{said:#?}");
    let moved = said.iter().find(|m| m.starts_with("FE0839I")).unwrap();
    assert!(
        moved.contains("(the smallest offset at which none is a port of a CPC"),
        "{moved}"
    );
    let mine: BTreeSet<u16> = ports::of_dir(&four)
        .unwrap()
        .iter()
        .map(|p| p.port)
        .collect();
    for h in ports::holders(&d.join("home"), &four) {
        assert!(
            h.ports.iter().all(|p| !mine.contains(&p.port)),
            "{} {mine:?}",
            h.cpc
        );
    }
    assert!(!mine.contains(&3270));
    remove(&d);
}

/// The check of a test system of the requirements `requires` (and
/// `extra` before them) against the test template's hardware, changed by
/// `change`.
fn check_lines(extra: &str, requires: &str, change: impl Fn(&mut Hardware)) -> Vec<check::Line> {
    let d = scratch("check-lines");
    let s = System::parse(
        &test_manifest(&d, extra, requires),
        Vec::new(),
        Source::BuiltIn,
    )
    .unwrap();
    remove(&d);
    let mut hw = Hardware::read(&test_template().files_for("C")).unwrap();
    change(&mut hw);
    check::check(&s.manifest, &hw, Some("3033"))
}

fn codes(lines: &[check::Line]) -> Vec<(Severity, &'static str)> {
    lines.iter().map(|l| (l.severity, l.code)).collect()
}

#[test]
fn the_check_refuses_what_the_system_needs() {
    use Severity::{Error, Warning};
    // CPUs, storage, a needed facility, a model the system depends on.
    let lines = check_lines(
        "",
        "cpus = { min = 2 }\nstorage = { min = 16 }\nfacilities = [\"tcpip\"]\nmodels = [\"4381\"]",
        |_| {},
    );
    assert_eq!(
        codes(&lines),
        [
            (Error, "cpus"),
            (Error, "storage"),
            (Error, "model"),
            (Error, "facility")
        ],
        "{lines:#?}"
    );
    assert_eq!(lines[0].hint, "cpc.toml: cpus = 2");
    assert_eq!(lines[1].subject, "storage");
    assert_eq!(lines[3].subject, "facility tcpip");
    assert_eq!(lines[3].hint, "cpc.toml: add \"tcpip\" to facilities");
    // The message of a line: FE0831E with its subject, text and hint.
    let m = lines[3].message().to_string();
    assert!(m.starts_with("FE0831E facility tcpip: "), "{m}");
    // Devices: a volume's device missing, of another type, in use; a
    // device of the generation missing, of another type; its control
    // unit's model other.
    let ok = "cpus = { min = 1 }\nstorage = { min = 1 }";
    let lines = check_lines("", ok, |hw| {
        hw.devices.remove(&0x150);
        hw.devices.get_mut(&0x151).unwrap().unit = "3330".into();
        hw.devices.remove(&0x00C);
        hw.devices.get_mut(&0x00E).unwrap().unit = "3211".into();
    });
    assert_eq!(
        codes(&lines),
        [
            (Error, "device-missing"),
            (Error, "device-type"),
            (Error, "device-missing"),
            (Error, "device-type")
        ],
        "{lines:#?}"
    );
    assert_eq!(lines[0].subject, "device 150");
    assert!(
        lines[1]
            .text
            .contains("needs a 3350, the IOCDS A0 has a 3330"),
        "{}",
        lines[1].text
    );
    assert_eq!(
        lines[0].hint,
        "iocds/A0.iocp: IODEVICE ADDRESS=150,UNIT=3350"
    );
    let lines = check_lines("", ok, |hw| {
        hw.attached.insert(0x151);
    });
    assert_eq!(codes(&lines), [(Error, "device-in-use")], "{lines:#?}");
    // The control unit's model: 010's 3274 has none in cpc.toml.
    let s = test_manifest(&scratch("cu"), "", ok)
        .replace("type = \"3278-2\" }", "type = \"3278-2\", cu = \"41D\" }");
    remove(&scratch("cu"));
    let s = System::parse(&s, Vec::new(), Source::BuiltIn).unwrap();
    let mut hw = Hardware::read(&test_template().files_for("C")).unwrap();
    let lines = check::check(&s.manifest, &hw, None);
    assert_eq!(codes(&lines), [(Error, "cu-model")], "{lines:#?}");
    assert_eq!(
        lines[0].hint,
        "cpc.toml: [control-unit.\"002\"] model = \"41D\""
    );
    hw.control_units.insert(0x002, Some("41D".into()));
    assert_eq!(check::check(&s.manifest, &hw, None), []);
    // A range of devices missing is one line, the IOCP's statement with
    // the model named.
    hw.devices.retain(|n, _| *n >= 0x100);
    let lines = check::check(&s.manifest, &hw, None);
    assert_eq!(lines.len(), 3, "{lines:#?}");
    assert_eq!(
        lines[0].hint,
        "iocds/A0.iocp: IODEVICE ADDRESS=00C,UNIT=3505"
    );
    assert_eq!(
        lines[2].hint,
        "iocds/A0.iocp: IODEVICE ADDRESS=010,UNIT=3278,MODEL=2"
    );
    let mut runs = test_manifest(&scratch("runs"), "", ok).replace(
        "{ device = \"010\", type = \"3278-2\" }",
        "{ device = \"200\", count = 32, type = \"3278-2\" }",
    );
    remove(&scratch("runs"));
    runs = runs.replace("{ device = \"00C\", type = \"3505\" },\n", "");
    let s = System::parse(&runs, Vec::new(), Source::BuiltIn).unwrap();
    hw.devices.insert(0x210, hw.devices[&0x150].clone());
    let lines = check::check(&s.manifest, &hw, None);
    let range = lines
        .iter()
        .find(|l| l.subject.starts_with("devices 200"))
        .unwrap();
    assert_eq!(range.subject, "devices 200-20F, 211-21F");
    assert_eq!(
        range.hint,
        "iocds/A0.iocp: IODEVICE ADDRESS=(200,16),UNIT=3278,MODEL=2; \
         IODEVICE ADDRESS=(211,15),UNIT=3278,MODEL=2"
    );
    // Warnings: more CPUs than the system was accepted with, a wanted
    // facility not installed, another model than the template's.
    let lines = check_lines(
        "",
        "cpus = { min = 1, max = 1 }\nstorage = { min = 1 }\n[wants]\nfacilities = [\"diag8\"]",
        |hw| {
            hw.cpus = 2;
            hw.model = "4381".into();
        },
    );
    assert_eq!(
        codes(&lines),
        [
            (Warning, "cpus-max"),
            (Warning, "template-model"),
            (Warning, "facility-wanted")
        ],
        "{lines:#?}"
    );
    assert!(lines[0].message().to_string().starts_with("FE0832W CPUs: "));
}

#[test]
fn a_system_that_does_not_fit_is_refused_before_anything_is_written() {
    let d = scratch("nofit");
    let s = System::parse(
        &test_manifest(
            &d,
            "",
            "cpus = { min = 1 }\nstorage = { min = 1 }\nfacilities = [\"diag8\"]",
        ),
        test_system_files(),
        Source::BuiltIn,
    )
    .unwrap();
    let (got, said) = new_in(Some(&s), &d, "ONE", true, None);
    let e = got.unwrap_err();
    assert!(
        e.contains("does not fit the template test: 1 error (FE0831E)"),
        "{e}"
    );
    assert_eq!(ids(&said), ["FE0831E", "FE0833I"], "{said:#?}");
    assert!(
        said[1].contains("1 error, no warning; the system is refused"),
        "{}",
        said[1]
    );
    assert!(!d.join("home/media").exists());
    assert!(!d.join("home/cpcs").exists());
    // A volume on a device the template's emio.toml gives a host side.
    let s = System::parse(
        &test_manifest(&d, "", "cpus = { min = 1 }\nstorage = { min = 1 }")
            .replace(
                "device = \"151\", type = \"3350\"",
                "device = \"00E\", type = \"1403\"",
            )
            .replace("{ device = \"00E\", type = \"1403\" },\n", ""),
        Vec::new(),
        Source::BuiltIn,
    )
    .unwrap();
    let (got, said) = new_in(Some(&s), &d, "ONE", true, None);
    assert!(got.is_err());
    assert!(said[0].starts_with("FE0831E device 00E: "), "{said:#?}");
    let files = compose::image_files(&s, "TEST1", "/b", None, VERSION);
    assert!(
        compose::cpc_files(&test_template(), Some((&s, &files)), "X")
            .unwrap_err()
            .contains("device 00E has a host side in emio.toml already")
    );
    remove(&d);
}

#[test]
fn a_system_is_checked_when_it_is_read() {
    let d = scratch("read-system");
    let ok = "cpus = { min = 1 }\nstorage = { min = 1 }";
    let good = test_manifest(&d, "", ok);
    System::parse(&good, test_system_files(), Source::BuiltIn).unwrap();
    let bad_manifests = [
        // A path out of the release, an unknown key, a hash that is not one.
        good.replace("path = \"DASD/a.3350\"", "path = \"../a.3350\""),
        good.replace(
            "unpacks_to = \"TEST\"",
            "unpacks_to = \"TEST\"\ncolor = \"red\"",
        ),
        good.replacen("sha256 = \"", "sha256 = \"x", 1),
        // A volume of no release file, a release file of no volume, a
        // device twice.
        good.replace("file = \"DASD/a.3350\"", "file = \"DASD/c.3350\""),
        good.replace(
            "  { device = \"151\", type = \"3350\", file = \"DASD/b.3350\" },\n",
            "",
        ),
        good.replace(
            "{ device = \"00C\", type = \"3505\" }",
            "{ device = \"150\", type = \"3505\" }",
        ),
        good.replace(
            "{ device = \"00C\", type = \"3505\" }",
            "{ device = \"FFF\", count = 2, type = \"3505\" }",
        ),
        good.replace("device = \"150\"", "device = \"1500\""),
        // Names: the system's, the template's, the image's in lower case.
        good.replace("system = \"test\"", "system = \"Test\""),
        good.replace("template = \"test\"", "template = \"../t\""),
        good.replace("image = \"TEST1\"", "image = \"test1\""),
        good.replace("image = \"TEST1\"", "image = \"1TEST\""),
        // The version, a part of the name of the bases' directory.
        good.replace("version = \"1\"", "version = \"1/../../../x\""),
        good.replace("version = \"1\"", "version = \"..\""),
        // Requirements.
        good.replace("architecture = \"S/370\"", "architecture = \"S/390\""),
        good.replace("cpus = { min = 1 }", "cpus = { min = 2, max = 1 }"),
        good.replace("storage = { min = 1 }", "storage = { min = 0 }"),
    ];
    for m in &bad_manifests {
        assert!(
            System::parse(m, test_system_files(), Source::BuiltIn).is_err(),
            "{m}"
        );
    }
    // Its own files: never one of the hardware (Q7), every path relative,
    // a load profile as the load reads it.
    for (p, t) in [
        (
            "cpc.toml",
            "name = \"X\"\nstorage = 1\nfacilities = [\"diag8\"]\n",
        ),
        ("emio.toml", ""),
        ("iocds/A0.iocp", ""),
        ("profiles/reset/default.toml", ""),
        ("template.toml", ""),
        ("../x", ""),
        ("/x", ""),
        ("profiles/load/default.toml", "address = 150\n"),
        ("profiles/load/.x.toml", "address = \"150\"\n"),
    ] {
        let mut files = test_system_files();
        files.retain(|(q, _)| q != p);
        files.push((p.into(), t.into()));
        let e = System::parse(&good, files, Source::BuiltIn).unwrap_err();
        assert!(e.contains(p.trim_start_matches(['.', '/'])), "{p}: {e}");
    }
    remove(&d);
}

#[test]
fn a_template_is_checked_when_it_is_read() {
    let with = |p: &str, t: &str| {
        let mut f = test_template_files();
        f.retain(|(q, _)| q != p);
        f.push((p.into(), t.into()));
        f
    };
    Template::parse(test_template_files(), Source::Path("x".into())).unwrap();
    // DIAGNOSE X'008''s host shell: from the binary only (Q7).
    let shell = "name = \"{name}\"\nstorage = 1\nfacilities = [\"diag8\"]\n[diag8]\nshell = true\n";
    Template::parse(with("cpc.toml", shell), Source::BuiltIn).unwrap();
    for source in [
        Source::Path("x".into()),
        Source::Home("h".into()),
        Source::Release("r".into()),
    ] {
        let e = Template::parse(with("cpc.toml", shell), source).unwrap_err();
        assert!(e.contains("[diag8] shell = true"), "{e}");
    }
    for (p, t, why) in [
        ("cpc.toml", "name = \"X\"\nstorage = 1\n", "not \"{name}\""),
        (
            "emio.toml",
            "[device.\"150\"]\nbackend = \"ckd\"\npath = \"x.3350\"\n",
            "has a medium",
        ),
        (
            "emio.toml",
            "[device.\"150\"]\nbackend = \"ckd\"\npath = \"{base}/x\"\n",
            "{base}",
        ),
        (
            "profiles/load/default.toml",
            "address = \"150\"\n",
            "the system's",
        ),
        ("system.toml", "", "a system's manifest"),
        ("a/../b", "", "not a relative path"),
        (
            "template.toml",
            "name = \"test\"\ntitle = \"T\"\ndescription = \"D\"\narchitecture = \"ESA/390\"\n",
            "Ferrite has S/370",
        ),
        (
            "template.toml",
            "name = \"Test\"\ntitle = \"T\"\ndescription = \"D\"\narchitecture = \"S/370\"\n",
            "lower-case",
        ),
    ] {
        let e = Template::parse(with(p, t), Source::BuiltIn).unwrap_err();
        assert!(e.contains(why), "{p}: {e}");
    }
    let mut no_cpc = test_template_files();
    no_cpc.retain(|(p, _)| p != "cpc.toml");
    assert!(
        Template::parse(no_cpc, Source::BuiltIn)
            .unwrap_err()
            .contains("no cpc.toml")
    );
}

#[test]
fn a_directory_from_outside_is_read_strictly() {
    let d = scratch("outside");
    let t = d.join("t");
    for (p, text) in test_template_files() {
        let path = t.join(&p);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
    }
    // What a CPC directory holds and no copy carries (D248) is left out:
    // the tokens, run/, logs/, dot-files.
    for p in [
        "se.token",
        "run/cpc.token",
        "run/cpc.port",
        "x/cpc.token",
        "logs/run.log",
        "logs/run.log.1",
        ".git/config",
        ".hidden",
    ] {
        let path = t.join(p);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "secret").unwrap();
    }
    // A log is larger than a template's file may be.
    std::fs::write(
        t.join("logs/run.log.1"),
        "secret".repeat(files::MAX_SIZE as usize / 6 + 1),
    )
    .unwrap();
    let read = files::read_dir(&t).unwrap();
    let paths: Vec<&str> = read.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(
        paths,
        [
            "README.md",
            "cpc.toml",
            "emio.toml",
            "iocds/A0.iocp",
            "template.toml"
        ]
    );
    assert!(read.iter().all(|(_, text)| !text.contains("secret")));
    let outside = catalogue::template_dir(&t, Source::Path(t.clone())).unwrap();
    assert_eq!(outside.files, test_template().files);
    // A file that is not text, a file too large.
    std::fs::write(t.join("bin"), [0xFF, 0xFE]).unwrap();
    assert!(files::read_dir(&t).unwrap_err().contains("not UTF-8"));
    std::fs::remove_file(t.join("bin")).unwrap();
    std::fs::write(t.join("big"), vec![b'x'; files::MAX_SIZE as usize + 1]).unwrap();
    assert!(files::read_dir(&t).unwrap_err().contains("more than"));
    std::fs::remove_file(t.join("big")).unwrap();
    // A symbolic link, at any level, and the directory itself.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(t.join("cpc.toml"), t.join("iocds/link")).unwrap();
        let e = files::read_dir(&t).unwrap_err();
        assert!(e.contains("symbolic link"), "{e}");
        std::fs::remove_file(t.join("iocds/link")).unwrap();
        std::os::unix::fs::symlink(&t, d.join("link")).unwrap();
        let e = files::read_dir(&d.join("link")).unwrap_err();
        assert!(e.contains("symbolic link"), "{e}");
    }
    files::read_dir(&t).unwrap();
    remove(&d);
}

#[test]
fn templates_and_systems_are_found_by_name_and_by_path() {
    assert!(catalogue::is_path("./MVSCE"));
    assert!(catalogue::is_path("../x"));
    assert!(catalogue::is_path("a/b"));
    assert!(catalogue::is_path("C:\\x"));
    assert!(!catalogue::is_path("mvsce"));
    assert!(!catalogue::is_path("3033-tk4"));
    let d = scratch("found");
    let home = d.join("home");
    // Built in.
    assert_eq!(
        catalogue::template("3033-tk5", Some(&home)).unwrap().source,
        Source::BuiltIn
    );
    assert_eq!(
        catalogue::system("tk5", None).unwrap().source,
        Source::BuiltIn
    );
    let e = catalogue::system("nosuch", None).unwrap_err();
    assert!(
        e.contains("--from nosuch: no such system") && e.contains("mvsce"),
        "{e}"
    );
    let e = catalogue::template("nosuch", None).unwrap_err();
    assert!(
        e.contains("--template nosuch: no such template") && e.contains("3033-mvsce"),
        "{e}"
    );
    // $FERRITE_HOME's before the built-in one of its name.
    let mine = home.join("templates/3033-tk5");
    for (p, text) in test_template_files() {
        let path = mine.join(&p);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let text = text.replace("name = \"test\"", "name = \"3033-tk5\"");
        std::fs::write(&path, text).unwrap();
    }
    let t = catalogue::template("3033-tk5", Some(&home)).unwrap();
    assert_eq!(t.source, Source::Home(mine.clone()));
    assert_eq!(t.manifest.title, "Test");
    let listed = catalogue::templates(Some(&home)).unwrap();
    assert_eq!(listed.len(), 4);
    assert!(
        listed
            .iter()
            .any(|t| t.as_ref().unwrap().source == Source::Home(mine.clone()))
    );
    // One that does not read is listed by its error.
    std::fs::create_dir_all(home.join("templates/broken")).unwrap();
    let listed = catalogue::templates(Some(&home)).unwrap();
    assert_eq!(listed.iter().filter(|t| t.is_err()).count(), 1);
    // A system by its path, and a release directory that carries its own.
    let sys = d.join("sys");
    std::fs::create_dir_all(sys.join("profiles/load")).unwrap();
    std::fs::write(
        sys.join("system.toml"),
        test_manifest(&d, "", "cpus = { min = 1 }\nstorage = { min = 1 }"),
    )
    .unwrap();
    std::fs::write(
        sys.join("profiles/load/default.toml"),
        "address = \"150\"\n",
    )
    .unwrap();
    let arg = sys.to_string_lossy().into_owned();
    let s = catalogue::system(&arg, Some(&home)).unwrap();
    assert_eq!(s.source, Source::Path(sys.clone()));
    assert_eq!(s.files.len(), 1);
    let release = d.join("release");
    assert!(catalogue::release_system(&release).unwrap().is_none());
    std::fs::copy(sys.join("system.toml"), release.join("ferrite-system.toml")).unwrap();
    std::fs::create_dir_all(release.join("ferrite-system/profiles/load")).unwrap();
    std::fs::write(release.join("ferrite-system/README.md"), "# Mine\n").unwrap();
    let s = catalogue::system(&release.to_string_lossy(), None).unwrap();
    assert_eq!(s.source, Source::Release(release.clone()));
    assert_eq!(s.file("README.md"), Some("# Mine\n"));
    remove(&d);
}

#[test]
fn the_names() {
    for ok in ["MVSCE", "a", "my-mvs_2", &"x".repeat(32)] {
        name::cpc(ok).unwrap();
    }
    for bad in [
        "",
        "-a",
        "_a",
        "a.b",
        "a b",
        "a/b",
        "ä",
        "con",
        "LPT1",
        &"x".repeat(33),
    ] {
        assert!(name::cpc(bad).is_err(), "{bad:?}");
    }
    // An image's name: the rule of a partition's, folded to upper case.
    assert_eq!(name::image("mvs1").unwrap(), "MVS1");
    assert_eq!(name::image("VM1").unwrap(), "VM1");
    assert_eq!(name::image("ABCDEFGH").unwrap(), "ABCDEFGH");
    for bad in ["", "1MVS", "MVS-1", "MVS_1", "ABCDEFGHI", "Ä"] {
        assert!(name::image(bad).is_err(), "{bad:?}");
    }
    for ok in ["mvsce", "3033-tk4", "4381-vm370ce"] {
        name::catalogue(ok).unwrap();
    }
    for bad in ["", "MVSCE", "-x", "a_b", "a.b", "a/b", &"x".repeat(33)] {
        assert!(name::catalogue(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn the_files_get_the_name_and_the_bases() {
    let d = scratch("files");
    let s = test_system(&d);
    let image = compose::image_files(&s, "TEST1", "C:\\Users\\me \"x\"\\media", None, VERSION);
    let files = compose::cpc_files(&test_template(), Some((&s, &image)), "ONE").unwrap();
    let get = |p: &str| files.iter().find(|(q, _)| q == p).unwrap().1.clone();
    assert!(get("cpc.toml").starts_with("name = \"ONE\""));
    let emio = get("emio.toml");
    assert!(
        emio.contains(r#"path = "C:\\Users\\me \"x\"\\media/DASD/a.3350""#),
        "{emio}"
    );
    let parsed: toml::Table = toml::from_str(&emio).unwrap();
    assert_eq!(
        parsed["device"]["150"]["path"].as_str(),
        Some("C:\\Users\\me \"x\"\\media/DASD/a.3350")
    );
    assert_eq!(
        parsed["device"]["00E"]["backend"].as_str(),
        Some("print-file")
    );
    assert_eq!(parsed["device"]["150"]["image"].as_str(), Some("TEST1"));
    assert!(parsed["device"]["00E"].get("image").is_none());
    let shadow = |f: &str| compose::shadow("MVS1", f);
    assert_eq!(shadow("DASD/mvsres.3350"), "images/MVS1/dasd/mvsres_*.3350");
    assert_eq!(shadow("dasd/smp002.14a"), "images/MVS1/dasd/smp002_*.14a");
    assert_eq!(
        shadow("disks/vm50-1.cckd"),
        "images/MVS1/dasd/vm50-1_*.cckd"
    );
    assert_eq!(shadow("disk"), "images/MVS1/dasd/disk_*");
    assert_eq!(shadow("d/.x"), "images/MVS1/dasd/.x_*");
    remove(&d);
}

/// `ferrite image new` of the test system on the CPC `dir`, and the
/// messages it gave.
fn add(
    s: &System,
    d: &Path,
    dir: &Path,
    image: Option<&str>,
    release: bool,
) -> (Result<String, String>, Vec<String>) {
    let req = crate::image::AddRequest {
        image: image.map(str::to_string),
        release: release.then(|| d.join("release")),
        home: d.join("home"),
        settings: Some(settings_of(d)),
        profile: None,
        version: VERSION.into(),
        standalone: false,
    };
    let mut said = Vec::new();
    let r = crate::image::add_image(dir, s, &req, &mut |_, _, _| Ok(None), &mut |m| {
        said.push(m.to_string())
    });
    (r, said)
}

/// `ferrite image remove` of `image`, confirming with `yes`; the
/// messages, and the shadow files it was asked about.
fn take_off(dir: &Path, image: &str, yes: bool) -> (Result<(), String>, Vec<String>, usize) {
    let mut asked = 0;
    let mut said = Vec::new();
    let r = crate::image::remove_image(
        dir,
        image,
        &mut |removal| {
            asked = removal.shadows.len() + removal.others.len() + removal.bases.len();
            yes
        },
        &mut |m| said.push(m.to_string()),
    );
    (r, said, asked)
}

/// `--standalone`: the image has its bases, their record and its shadow
/// files in its own directory whatever storage root is set, and emio.toml
/// names nothing outside the CPC directory, by `cpc new` and `image new`
/// alike; a copy of the directory alone checks as placed; and `image
/// remove` asks before the bases go.
#[test]
fn a_standalone_cpc_has_its_bases_in_its_directory() {
    use ferrite_se::config::{Backend, CpcDirectory};
    let d = scratch("standalone");
    let s = test_system(&d);
    let root = |name: &str| d.join("roots").join(name);
    let mut text = String::from("[storage]\n");
    for name in ["bases", "volumes", "output", "dumps"] {
        text += &format!("{name} = {}\n", quoted(&root(name)));
    }
    settings(&d, &text);
    let warned = std::cell::RefCell::new(Vec::new());
    let new = |name: &str, release: bool| {
        let req = NewRequest {
            name: name.into(),
            release: release.then(|| d.join("release")),
            dir: None,
            home: d.join("home"),
            settings: Some(settings_of(&d)),
            version: VERSION.into(),
            image: None,
            ports: Default::default(),
            standalone: true,
        };
        new_cpc(
            &test_template(),
            Some(&s),
            &req,
            &mut |_, _, _| Ok(None),
            &mut |m| {
                let m = m.to_string();
                if m.starts_with("FE0819") {
                    warned.borrow_mut().push(m);
                }
            },
        )
    };
    let hidden = |dir: &Path| {
        let entries = std::fs::read_dir(dir).unwrap();
        entries
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with('.'))
            .collect::<Vec<_>>()
    };
    // What a standalone CPC directory is.
    let whole = |dir: &Path| {
        let cpc = CpcDirectory::open(dir).unwrap();
        for (number, b) in cpc.emio.devices().unwrap() {
            let (Backend::Ckd { path, .. } | Backend::PrintFile { path }) = &b else {
                continue;
            };
            assert!(Path::new(path).is_relative(), "{number:03X}: {path}");
            assert!(!path.contains(".."), "{number:03X}: {path}");
        }
        assert!(cpc.cpc.diagnostics.dumps.is_none());
        let bases = dir.join("images/TEST1/bases");
        for f in &s.manifest.files {
            let base = bases.join(&f.path);
            assert!(base.metadata().unwrap().permissions().readonly());
        }
        assert!(dir.join("images/TEST1/dasd").is_dir());
        assert_eq!(hidden(&dir.join("images")), [""; 0]);
        let checked = stamp::check_cpc(&cpc, true, &|| false, &mut |_| {}).unwrap();
        assert_eq!(checked.len(), 2);
        assert!(checked.iter().all(stamp::Checked::right));
    };
    // Without the release, nothing is left.
    let e = new("NONE", false).unwrap_err();
    assert!(e.contains("not placed yet"), "{e}");
    assert!(!d.join("home/cpcs").exists());
    let one = new("ONE", true).unwrap();
    whole(&one);
    assert_eq!(hidden(&d.join("home/cpcs")), [""; 0]);
    assert!(!d.join("home/media").exists());
    assert!(!d.join("roots").exists());
    // The copy of the directory, the CPC and the release gone.
    let copy = d.join("elsewhere/COPY");
    copy_dir(&one, &copy);
    crate::place::remove_tree(&one).unwrap();
    whole(&copy);
    // From the bases of the shared media library, without the release.
    let shared = new_in(Some(&s), &d, "SHARED", true, None).0.unwrap();
    assert!(root("bases/test-1/DASD/a.3350").is_file());
    let two = new("TWO", false).unwrap();
    whole(&two);
    // Not from one that has changed there, which is said.
    assert!(warned.borrow().is_empty());
    drop(shared);
    let base = root("bases/test-1/DASD/b.3350");
    let mut mode = std::fs::metadata(&base).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    mode.set_readonly(false);
    std::fs::set_permissions(&base, mode).unwrap();
    std::fs::write(&base, "changed").unwrap();
    assert!(new("THREE", false).is_err());
    assert_eq!(hidden(&d.join("home/cpcs")), [""; 0]);
    let said = warned.take();
    let named = format!("FE0819W {}: SHA-256 ", base.display());
    assert!(
        said.len() == 1 && slashes(&said[0]).starts_with(&slashes(&named)),
        "{said:?}"
    );

    // What a killed one left goes with the next; one at work is left
    // alone, and refuses the next.
    let cpcs = d.join("home/cpcs");
    let left = cpcs.join(".FOUR.bases");
    std::fs::create_dir_all(left.join("DASD")).unwrap();
    std::fs::write(left.join("DASD/old.3350"), "half").unwrap();
    std::fs::write(cpcs.join(".FOUR.bases.lock"), "").unwrap();
    {
        let held = std::fs::File::open(cpcs.join(".FOUR.bases.lock")).unwrap();
        held.try_lock().unwrap();
        let e = new("FOUR", true).unwrap_err();
        assert!(e.contains("being placed here already"), "{e}");
        assert!(left.join("DASD/old.3350").is_file());
        assert!(!cpcs.join("FOUR").exists());
    }
    let four = new("FOUR", true).unwrap();
    whole(&four);
    assert!(!four.join("images/TEST1/bases/DASD/old.3350").exists());
    assert_eq!(hidden(&cpcs), [""; 0]);

    // The files of a host's file manager are nobody's work, and go with
    // the directory.
    for f in [
        ".DS_Store",
        "._image.toml",
        "dasd/._b_1.3350",
        "bases/DASD/Thumbs.db",
    ] {
        std::fs::write(four.join("images/TEST1").join(f), "host").unwrap();
    }
    let (r, said, _) = take_off(&four, "TEST1", true);
    r.unwrap();
    assert!(
        said[0].contains("with 0 shadow files; 2 bases of its own"),
        "{said:?}"
    );
    assert!(!four.join("images/TEST1").exists());

    // The image off and on again.
    let (r, _, asked) = take_off(&two, "TEST1", false);
    let e = r.unwrap_err();
    assert!(e.contains("2 bases of its own in "), "{e}");
    assert_eq!(asked, 2);
    whole(&two);
    let (r, said, _) = take_off(&two, "TEST1", true);
    r.unwrap();
    assert!(
        said[0].contains("; 2 bases of its own, 1 MiB, removed with it"),
        "{said:?}"
    );
    assert!(!two.join("images/TEST1").exists());
    let req = crate::image::AddRequest {
        image: None,
        release: Some(d.join("release")),
        home: d.join("home"),
        settings: Some(settings_of(&d)),
        profile: None,
        version: VERSION.into(),
        standalone: true,
    };
    crate::image::add_image(&two, &s, &req, &mut |_, _, _| Ok(None), &mut |_| {}).unwrap();
    whole(&two);

    // Its bases and its shadow files on a larger disk, by links: the links
    // go alone, without a word on files that stay.
    #[cfg(unix)]
    {
        let image = two.join("images/TEST1");
        std::fs::write(image.join("dasd/b_1.3350"), "changes").unwrap();
        for name in ["bases", "dasd"] {
            let there = d.join(format!("larger-{name}"));
            std::fs::rename(image.join(name), &there).unwrap();
            std::os::unix::fs::symlink(&there, image.join(name)).unwrap();
        }
        let (r, said, asked) = take_off(&two, "TEST1", false);
        r.unwrap();
        assert_eq!(asked, 0);
        assert!(!said[0].contains("removed with it"), "{said:?}");
        for name in ["bases", "dasd"] {
            let there = d.join(format!("larger-{name}")).canonicalize().unwrap();
            let kept = format!("what it leads to, {}, is kept", there.display());
            assert!(said[0].contains(&kept), "{said:?}");
        }
        assert!(!image.exists());
        assert!(d.join("larger-dasd/b_1.3350").is_file());
        let base = d.join("larger-bases/DASD/a.3350");
        assert!(base.metadata().unwrap().permissions().readonly());
    }
    remove(&d);
}

/// Copies the directory `from` with all that is in it to `to`.
fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let at = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &at);
        } else {
            std::fs::copy(entry.path(), &at).unwrap();
        }
    }
}

#[test]
fn an_image_on_a_cpc_of_a_template_and_off_again() {
    // `ferrite image new` on a CPC of the template alone gives the CPC
    // `ferrite cpc new --from` writes (Q4: `--template` and `image new` in
    // one); `image remove` gives back the CPC of the template, its
    // emio.toml as it was, the bases and the system's files at the CPC's
    // level kept; and the image goes on again.
    let d = scratch("image-new");
    let s = test_system(&d);
    let dir = new_in(None, &d, "BARE", false, None).0.unwrap();
    let bare = std::fs::read_to_string(dir.join("emio.toml")).unwrap();
    let (got, said) = add(&s, &d, &dir, None, true);
    assert_eq!(got.unwrap(), "TEST1");
    assert_eq!(
        ids(&said),
        [
            "FE0833I", "FE0826I", "FE0826I", "FE0827I", "FE0827I", "FE0834I"
        ],
        "{said:#?}"
    );
    assert!(said[5].contains("image TEST1 on CPC BARE"), "{}", said[5]);
    assert!(
        said[5].contains("2 placed now and 0 there already"),
        "{}",
        said[5]
    );
    assert!(
        said[5].contains("at the CPC's level: profiles/load/default.toml"),
        "{}",
        said[5]
    );
    // The same drives and files as `cpc new --from`, the bases shared.
    let from = new_in(Some(&s), &d, "FROM", false, None).0.unwrap();
    let a = CpcDirectory::open(&dir).unwrap();
    let b = CpcDirectory::open(&from).unwrap();
    assert_eq!(a.emio, b.emio);
    assert_eq!(a.images().unwrap().names(), ["TEST1"]);
    let files = |p: &Path| {
        files_of(p)
            .into_iter()
            .filter(|f| !f.starts_with("iocds/") && f != "cpc.toml")
            .collect::<BTreeSet<_>>()
    };
    // But the emio.toml it had, kept.
    let mut with_kept = files(&from);
    with_kept.insert("emio.toml.1".into());
    assert_eq!(files(&dir), with_kept);
    let kept = || std::fs::read_to_string(dir.join("emio.toml.1")).unwrap();
    assert_eq!(kept(), bare);
    assert!(dir.join("images/TEST1/dasd").is_dir());
    assert_eq!(
        std::fs::read_to_string(dir.join("images/TEST1/image.toml")).unwrap(),
        std::fs::read_to_string(from.join("images/TEST1/image.toml")).unwrap()
    );
    // A second image: refused on S/370 (H5), the CPC unchanged.
    let emio = std::fs::read_to_string(dir.join("emio.toml")).unwrap();
    let e = add(&s, &d, &dir, Some("OTHER"), false).0.unwrap_err();
    assert!(e.contains("has the image TEST1 already"), "{e}");
    assert_eq!(
        std::fs::read_to_string(dir.join("emio.toml")).unwrap(),
        emio
    );
    // Off again: no shadow file, so no question.
    let (got, said, asked) = take_off(&dir, "test1", false);
    got.unwrap();
    assert_eq!(asked, 0);
    assert_eq!(ids(&said), ["FE0835I"], "{said:#?}");
    assert!(
        said[0].contains("2 entries of emio.toml (devices 150, 151)"),
        "{}",
        said[0]
    );
    assert!(
        said[0].contains("are left: profiles/load/default.toml"),
        "{}",
        said[0]
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("emio.toml")).unwrap(),
        bare
    );
    assert_eq!(kept(), emio);
    assert!(!dir.join("images/TEST1").exists());
    assert!(dir.join("images").is_dir());
    assert!(dir.join("profiles/load/default.toml").is_file());
    assert!(d.join("home/media/test-1/DASD/a.3350").is_file());
    // The system's file at the CPC's level with another text: refused,
    // and nothing written.
    let profile = dir.join("profiles/load/default.toml");
    let text = std::fs::read_to_string(&profile).unwrap();
    std::fs::write(&profile, format!("{text}# mine\n")).unwrap();
    let e = add(&s, &d, &dir, None, false).0.unwrap_err();
    assert!(e.contains("not the system"), "{e}");
    assert_eq!(
        files(&dir).iter().filter(|f| f.contains("TEST1")).count(),
        0
    );
    // On again, from the bases, the system's file at the CPC's level the
    // same, in a directory whose text files have the line ends that Git
    // gives them on Windows (D247 step 7).
    std::fs::write(&profile, &text).unwrap();
    for f in files_of(&dir) {
        let at = dir.join(&f);
        let text = std::fs::read_to_string(&at).unwrap();
        std::fs::write(&at, text.replace('\n', "\r\n")).unwrap();
    }
    let (got, said) = add(&s, &d, &dir, Some("mine"), false);
    assert_eq!(got.unwrap(), "MINE");
    assert_eq!(
        ids(&said),
        ["FE0833I", "FE0826I", "FE0826I", "FE0834I"],
        "{said:#?}"
    );
    let a = CpcDirectory::open(&dir).unwrap();
    assert_eq!(a.emio.devices_of("MINE"), ["150", "151"]);
    let emio = std::fs::read_to_string(dir.join("emio.toml")).unwrap();
    assert!(
        emio.contains("shadow = \"images/MINE/dasd/a_*.3350\""),
        "{emio}"
    );
    remove(&d);
}

#[test]
fn an_image_with_shadow_files_goes_only_when_confirmed() {
    let d = scratch("image-shadows");
    let s = test_system(&d);
    let dir = new_in(Some(&s), &d, "ONE", true, None).0.unwrap();
    let shadow = dir.join("images/TEST1/dasd/b_1.3350");
    std::fs::write(&shadow, b"changes").unwrap();
    let emio = std::fs::read_to_string(dir.join("emio.toml")).unwrap();
    let (got, said, asked) = take_off(&dir, "TEST1", false);
    let e = got.unwrap_err();
    assert_eq!(asked, 1);
    assert!(said.is_empty(), "{said:#?}");
    assert!(e.contains("1 shadow file in"), "{e}");
    assert!(e.contains("nothing is removed"), "{e}");
    assert!(shadow.is_file());
    assert_eq!(
        std::fs::read_to_string(dir.join("emio.toml")).unwrap(),
        emio
    );
    let (got, said, _) = take_off(&dir, "TEST1", true);
    got.unwrap();
    assert!(said[0].contains("with 1 shadow file;"), "{}", said[0]);
    assert!(!shadow.exists());
    // The template's entries are left, and no entry names an image.
    let cpc = CpcDirectory::open(&dir).unwrap();
    assert_eq!(cpc.emio.devices().unwrap().len(), 1);
    assert!(cpc.emio.image.is_empty());
    remove(&d);
}

/// The files in the image's directory that neither Ferrite nor the system
/// put there are asked about with its shadow files, and go with them.
#[test]
fn an_image_with_other_files_goes_only_when_confirmed() {
    let d = scratch("image-others");
    let s = test_system(&d);
    let dir = new_in(Some(&s), &d, "ONE", true, None).0.unwrap();
    let image = dir.join("images/TEST1");
    std::fs::create_dir_all(image.join("tapes")).unwrap();
    std::fs::write(image.join("tapes/a.aws"), b"mine").unwrap();
    std::fs::write(image.join("notes.txt"), b"mine").unwrap();
    let before = files_of(&dir);
    let (got, said, asked) = take_off(&dir, "TEST1", false);
    let e = got.unwrap_err();
    assert_eq!((asked, said.len()), (2, 0));
    assert!(
        slashes(&e).starts_with(&slashes(&format!(
            "image TEST1: 2 other files in {} would go with it; nothing is removed",
            image.display()
        ))),
        "{e}"
    );
    std::fs::write(image.join("dasd/b_1.3350"), b"changes").unwrap();
    let removal = crate::image::removal(&CpcDirectory::open(&dir).unwrap(), "TEST1").unwrap();
    assert_eq!(removal.shadow_names(), [Path::new("b_1.3350")]);
    assert_eq!(
        removal.other_names(),
        [Path::new("notes.txt"), Path::new("tapes/a.aws")]
    );
    let e = take_off(&dir, "TEST1", false).0.unwrap_err();
    assert!(e.contains("hold the changes") && e.contains(", and 2 other files in"));
    std::fs::remove_file(image.join("dasd/b_1.3350")).unwrap();
    assert_eq!(files_of(&dir), before);
    let (got, said, _) = take_off(&dir, "TEST1", true);
    got.unwrap();
    assert!(
        said[0].contains("images/TEST1/ with 0 shadow files and 2 other files;"),
        "{}",
        said[0]
    );
    assert!(!image.exists());
    remove(&d);
}

/// A write that fails at a system's file at the CPC's level, as on a full
/// disk: all is taken back, the file and its directory too, and the image
/// goes on the next time.
#[test]
fn an_image_whose_writing_fails_goes_on_the_next_time() {
    let d = scratch("image-full");
    let s = test_system(&d);
    let dir = new_in(None, &d, "BARE", false, None).0.unwrap();
    let before = files_of(&dir);
    let dirs = |dir: &Path| {
        let all = std::fs::read_dir(dir).unwrap();
        let mut all: Vec<_> = all.map(|e| e.unwrap().file_name()).collect();
        all.sort();
        all
    };
    let top = dirs(&dir);
    for at in [
        "default.toml.new-",
        "emio.toml.1.new-",
        ".emio.toml.new-",
        "image.toml",
    ] {
        crate::image::cut::at(at);
        let e = add(&s, &d, &dir, None, true).0.unwrap_err();
        assert!(e.ends_with(": cut off"), "{at}: {e}");
        assert_eq!(files_of(&dir), before, "{at}");
        assert_eq!(dirs(&dir), top, "{at}");
        assert!(dirs(&dir.join("images")).is_empty(), "{at}");
    }
    add(&s, &d, &dir, None, true).0.unwrap();
    remove(&d);
}

/// A removal cut off at any step, as by the end of the process, is
/// finished by the next, with the shadow files under the storage root
/// `volumes` too.
#[test]
fn a_removal_cut_off_is_finished_by_the_next() {
    let d = scratch("image-cut");
    let s = test_system(&d);
    let r = all_roots(&d);
    let dir = new_in(None, &d, "ONE", false, None).0.unwrap();
    let bare = std::fs::read_to_string(dir.join("emio.toml")).unwrap();
    let steps = [
        "the entries removed",
        "the shadow files removed",
        "the image's files removed",
    ];
    for at in steps {
        add(&s, &d, &dir, None, true).0.unwrap();
        let volumes = r.join("volumes/ONE/TEST1");
        std::fs::write(volumes.join("b_1.3350"), b"changes").unwrap();
        crate::image::cut::at(at);
        let e = take_off(&dir, "TEST1", true).0.unwrap_err();
        assert!(e.contains("remove the image again"), "{at}: {e}");
        assert!(dir.join("images/TEST1/image.toml").is_file(), "{at}");
        assert_eq!(volumes.exists(), at == steps[0], "{at}");
        // Asked again, where the changes are there still.
        let (got, _, asked) = take_off(&dir, "TEST1", true);
        got.unwrap();
        assert_eq!(asked, usize::from(at == steps[0]), "{at}");
        assert!(!dir.join("images/TEST1").exists(), "{at}");
        assert!(!r.join("volumes/ONE").exists(), "{at}");
        let emio = std::fs::read_to_string(dir.join("emio.toml")).unwrap();
        assert_eq!(emio, bare, "{at}");
    }
    remove(&d);
}

/// The same of an image's directory that is a link.
#[cfg(unix)]
#[test]
fn a_removal_of_a_link_cut_off_is_finished_by_the_next() {
    let d = scratch("image-cut-link");
    let s = test_system(&d);
    let dir = new_in(None, &d, "ONE", false, None).0.unwrap();
    let link = dir.join("images/TEST1");
    for (n, at) in ["the image's files removed", "the record removed"]
        .into_iter()
        .enumerate()
    {
        add(&s, &d, &dir, None, true).0.unwrap();
        let elsewhere = d.join(format!("elsewhere-{n}"));
        std::fs::rename(&link, &elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
        crate::image::cut::at(at);
        take_off(&dir, "TEST1", true).0.unwrap_err();
        take_off(&dir, "TEST1", true).0.unwrap();
        assert!(std::fs::symlink_metadata(&link).is_err(), "{at}");
        assert!(!elsewhere.join("dasd").exists(), "{at}");
        assert!(!elsewhere.join("image.toml").exists(), "{at}");
    }
    remove(&d);
}

/// An image's directory linked to other storage is the image's:
/// `ferrite image remove` takes Ferrite's files out of the directory it
/// leads to, that directory where nothing else is in it, and the link.
#[cfg(unix)]
#[test]
fn an_image_on_other_storage_by_a_link() {
    let d = scratch("image-linked");
    let s = test_system(&d);
    for extra in [false, true] {
        let dir = new_in(Some(&s), &d, if extra { "TWO" } else { "ONE" }, true, None)
            .0
            .unwrap();
        let link = dir.join("images/TEST1");
        let elsewhere = d.join(format!("elsewhere-{extra}"));
        std::fs::rename(&link, &elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
        std::fs::write(elsewhere.join("dasd/b_1.3350"), b"changes").unwrap();
        if extra {
            std::fs::write(elsewhere.join("notes.txt"), b"mine").unwrap();
        }
        let cpc = CpcDirectory::open(&dir).unwrap();
        assert_eq!(cpc.images().unwrap().names(), ["TEST1"]);
        let (got, said, asked) = take_off(&dir, "TEST1", true);
        got.unwrap();
        assert_eq!(asked, 1);
        assert!(
            std::fs::symlink_metadata(&link).is_err(),
            "the link is left"
        );
        if extra {
            assert!(
                said[0].contains("a link: the image's files in"),
                "{}",
                said[0]
            );
            let left: Vec<_> = std::fs::read_dir(&elsewhere)
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .collect();
            assert_eq!(left, ["notes.txt"]);
        } else {
            assert!(!said[0].contains("a link"), "{}", said[0]);
            assert!(!elsewhere.exists());
        }
    }
    // The storage not there: the image is refused with how to go on, and
    // another image's name with the entry that cannot be read; nothing is
    // asked or removed.
    {
        let dir = new_in(Some(&s), &d, "GONE", true, None).0.unwrap();
        let link = dir.join("images/TEST1");
        let elsewhere = d.join("offline");
        std::fs::rename(&link, &elsewhere).unwrap();
        std::os::unix::fs::symlink(d.join("unmounted"), &link).unwrap();
        let emio = std::fs::read_to_string(dir.join("emio.toml")).unwrap();
        let (got, said, asked) = take_off(&dir, "test1", true);
        let e = got.unwrap_err();
        for part in [
            "image TEST1 of CPC GONE is unavailable: ",
            &format!("a link to {}: ", d.join("unmounted").display()),
            "nothing is removed. Bring its storage back, or remove the link images/TEST1",
            "image = \"TEST1\"",
        ] {
            assert!(e.contains(part), "{part}: {e}");
        }
        assert!(said.is_empty() && asked == 0);
        let (got, _, _) = take_off(&dir, "OTHER", true);
        assert!(got.unwrap_err().contains("images/TEST1: a link to "));
        assert!(std::fs::symlink_metadata(&link).is_ok());
        assert_eq!(
            std::fs::read_to_string(dir.join("emio.toml")).unwrap(),
            emio
        );
        // The whole images/ on storage that is not there.
        let images = dir.join("images");
        std::fs::rename(&images, dir.join("aside")).unwrap();
        std::os::unix::fs::symlink(d.join("unmounted"), &images).unwrap();
        let e = take_off(&dir, "TEST1", true).0.unwrap_err();
        assert!(
            e.starts_with("the images of CPC GONE are unavailable: "),
            "{e}"
        );
        std::fs::remove_file(&images).unwrap();
        std::fs::rename(dir.join("aside"), &images).unwrap();
        // The storage back: it goes.
        std::fs::rename(&elsewhere, d.join("unmounted")).unwrap();
        take_off(&dir, "TEST1", true).0.unwrap();
    }
    // A link to a directory that holds no image.toml of the image, as one
    // made by mistake to the user's own: only the link goes, nothing is
    // asked, and all it leads to stays; the same where the image.toml
    // there is another image's.
    for other in [false, true] {
        let dir = new_in(None, &d, if other { "FOUR" } else { "THREE" }, false, None)
            .0
            .unwrap();
        let mine = d.join(format!("mine-{other}"));
        std::fs::create_dir_all(mine.join("dasd")).unwrap();
        std::fs::write(mine.join("README.md"), b"mine").unwrap();
        std::fs::write(mine.join("dasd/work.3350"), b"mine").unwrap();
        let mut kept = vec!["README.md", "dasd"];
        if other {
            let m = crate::image::ImageManifest::of(&s, "OTHER", VERSION, Vec::new());
            std::fs::write(mine.join(crate::image::MANIFEST), m.to_text()).unwrap();
            kept.push(crate::image::MANIFEST);
        }
        let link = dir.join("images/TEST1");
        std::os::unix::fs::symlink(&mine, &link).unwrap();
        let (got, said, asked) = take_off(&dir, "TEST1", true);
        got.unwrap();
        assert_eq!(asked, 0);
        assert!(
            said[0].contains("only the link is removed, and nothing it leads to is touched"),
            "{}",
            said[0]
        );
        assert!(
            std::fs::symlink_metadata(&link).is_err(),
            "the link is left"
        );
        let mut left: Vec<_> = std::fs::read_dir(&mine)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        kept.sort();
        assert_eq!(left, kept);
        assert!(mine.join("dasd/work.3350").is_file());
    }
    remove(&d);
}

#[test]
fn what_an_image_command_refuses() {
    let d = scratch("image-refused");
    let s = test_system(&d);
    let dir = new_in(None, &d, "BARE", false, None).0.unwrap();
    let emio = std::fs::read_to_string(dir.join("emio.toml")).unwrap();
    let unchanged = |dir: &Path| {
        assert_eq!(
            std::fs::read_to_string(dir.join("emio.toml")).unwrap(),
            emio
        );
        assert_eq!(std::fs::read_dir(dir.join("images")).unwrap().count(), 0);
    };
    // A name that is not an image's.
    let e = add(&s, &d, &dir, Some("1X"), true).0.unwrap_err();
    assert!(e.contains("an image's name is"), "{e}");
    // No image to remove.
    let e = take_off(&dir, "TEST1", true).0.unwrap_err();
    assert!(e.contains("has no image TEST1; it has none"), "{e}");
    // A system that does not fit: refused by the check, before a file is
    // read or written.
    let big = System::parse(
        &test_manifest(&d, "", "cpus = { min = 4 }\nstorage = { min = 1 }"),
        test_system_files(),
        Source::BuiltIn,
    )
    .unwrap();
    let (got, said) = add(&big, &d, &dir, None, true);
    let e = got.unwrap_err();
    assert!(e.contains("does not fit the CPC BARE: 1 error"), "{e}");
    assert_eq!(ids(&said), ["FE0831E", "FE0833I"], "{said:#?}");
    assert!(!d.join("home/media").exists());
    unchanged(&dir);
    // A file of the system's at the CPC's level that is there with
    // another text: refused before a base is placed.
    let profile = dir.join("profiles/load/default.toml");
    std::fs::create_dir_all(profile.parent().unwrap()).unwrap();
    std::fs::write(&profile, "address = \"151\"\n").unwrap();
    let e = add(&s, &d, &dir, None, true).0.unwrap_err();
    let named = format!("{}: there already", profile.display());
    assert!(slashes(&e).starts_with(&slashes(&named)), "{e}");
    assert!(!d.join("home/media").exists());
    unchanged(&dir);
    std::fs::remove_file(&profile).unwrap();
    // A CPC that is operating: its CPC process answers on its port.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::fs::create_dir_all(dir.join("run")).unwrap();
    std::fs::write(dir.join("run/cpc.port"), format!("{port}\n")).unwrap();
    let e = add(&s, &d, &dir, None, true).0.unwrap_err();
    assert!(e.contains(&format!("answers on port {port}")), "{e}");
    assert!(e.contains("the CPC is operating"), "{e}");
    unchanged(&dir);
    drop(listener);
    // A port that no process answers on any more is a CPC process that
    // ended: the image goes on.
    add(&s, &d, &dir, None, true).0.unwrap();
    std::fs::remove_dir_all(dir.join("run")).unwrap();
    // A CPC that is operating: a shadow file of its drives is locked.
    let shadow = dir.join("images/TEST1/dasd/a_1.3350");
    let held = std::fs::File::create(&shadow).unwrap();
    held.lock().unwrap();
    let e = take_off(&dir, "TEST1", true).0.unwrap_err();
    assert!(
        slashes(&e).contains(&slashes(&format!(
            "{} of device 150 is in use by another process",
            shadow.display()
        ))),
        "{e}"
    );
    assert!(dir.join("images/TEST1").is_dir());
    drop(held);
    take_off(&dir, "TEST1", true).0.unwrap();
    // A CPC directory without images/, as D234's and the import's: one
    // image of the CPC's name, whose devices are the CPC's (Q9); neither
    // command touches it.
    std::fs::remove_dir(dir.join("images")).unwrap();
    let cpc = CpcDirectory::open(&dir).unwrap();
    assert_eq!(
        cpc.images().unwrap(),
        ferrite_se::config::Images::Own("BARE".into())
    );
    let e = add(&s, &d, &dir, None, true).0.unwrap_err();
    assert!(e.contains("no images/ directory"), "{e}");
    let e = take_off(&dir, "BARE", true).0.unwrap_err();
    assert!(e.contains("its one image, BARE, is the CPC's"), "{e}");
    remove(&d);
}

#[test]
fn the_check_of_a_system_against_a_cpc() {
    // `ferrite image check`: the hardware of a CPC that is there, its
    // devices in use among it.
    let d = scratch("image-check");
    let s = test_system(&d);
    let dir = new_in(None, &d, "BARE", false, None).0.unwrap();
    let mut said = Vec::new();
    let errors = crate::image::check(&dir, &s, &mut |m| said.push(m.to_string())).unwrap();
    assert_eq!(errors, 0);
    assert_eq!(ids(&said), ["FE0833I"], "{said:#?}");
    add(&s, &d, &dir, None, true).0.unwrap();
    said.clear();
    let errors = crate::image::check(&dir, &s, &mut |m| said.push(m.to_string())).unwrap();
    assert_eq!(errors, 2);
    assert_eq!(ids(&said), ["FE0831E", "FE0831E", "FE0833I"], "{said:#?}");
    assert!(said[0].starts_with("FE0831E device 150: "), "{}", said[0]);
    remove(&d);
}

#[test]
fn the_entries_of_an_image_are_cut_from_the_text() {
    use crate::image::without_entries;
    let set = |v: &[&str]| v.iter().map(|s| (*s).to_string()).collect::<BTreeSet<_>>();
    let text = "# The CPC's devices.\n[device.\"009\"]\nbackend = \"console\"\n\n\
                # The image MVS1: its volumes.\n# Two lines.\n[device.\"150\"]\nimage = \"MVS1\"\n\
                backend = \"ckd\"\npath = \"a\"\n[device.\"151\"]\nimage = \"MVS1\"\n\
                backend = \"ckd\"\npath = \"b\"\n\n# The printer.\n[device.'00E']\n\
                backend = \"print-file\"\npath = \"p\"\n";
    assert_eq!(
        without_entries(text, &set(&["150", "151"])),
        "# The CPC's devices.\n[device.\"009\"]\nbackend = \"console\"\n\n\
         # The printer.\n[device.'00E']\nbackend = \"print-file\"\npath = \"p\"\n"
    );
    assert_eq!(
        without_entries(text, &set(&["00E"])),
        "# The CPC's devices.\n[device.\"009\"]\nbackend = \"console\"\n\n\
         # The image MVS1: its volumes.\n# Two lines.\n[device.\"150\"]\nimage = \"MVS1\"\n\
         backend = \"ckd\"\npath = \"a\"\n[device.\"151\"]\nimage = \"MVS1\"\n\
         backend = \"ckd\"\npath = \"b\"\n"
    );
    assert_eq!(without_entries(text, &set(&[])), text);
    assert_eq!(
        without_entries(
            "[device.\"150\"]\nbackend = \"ckd\"\npath = \"a\"\n",
            &set(&["150"])
        ),
        ""
    );
    // Entries the cut cannot take, as an inline table: the file is
    // written again from what it says, without its comments.
    let d = scratch("image-inline");
    let s = test_system(&d);
    let dir = new_in(Some(&s), &d, "ONE", true, None).0.unwrap();
    let emio = dir.join("emio.toml");
    let inline = "# Mine.\n[device]\n\"00E\" = { backend = \"print-file\", path = \"p\" }\n\
                  \"150\" = { image = \"TEST1\", backend = \"ckd\", path = \"a\" }\n";
    std::fs::write(&emio, inline).unwrap();
    let (got, said, _) = take_off(&dir, "TEST1", true);
    got.unwrap();
    assert!(
        said[0].contains("the file written again without its comments"),
        "{}",
        said[0]
    );
    let cpc = CpcDirectory::open(&dir).unwrap();
    assert_eq!(cpc.emio.device.keys().collect::<Vec<_>>(), ["00E"]);
    remove(&d);
}

/// The `ferrite.toml` of a test in `d`, in a configuration directory of
/// the test's own.
fn settings_of(d: &Path) -> PathBuf {
    d.join("config").join(crate::storage::SETTINGS)
}

/// Writes [`settings_of`] of the test in `d`.
fn settings(d: &Path, text: &str) {
    std::fs::create_dir_all(d.join("config")).unwrap();
    std::fs::write(settings_of(d), text).unwrap();
}

/// `p` as the value of a TOML basic string.
fn quoted(p: &Path) -> String {
    format!("\"{}\"", toml_inside(&p.to_string_lossy()))
}

#[test]
fn the_storage_roots_are_read_strictly() {
    use crate::storage::Roots;
    let d = scratch("roots");
    let home = d.join("home");
    let file = settings_of(&d);
    // No place for a file, no file, or no [storage]: each part in its
    // place.
    assert_eq!(Roots::read(None, &home).unwrap(), Roots::default());
    let none = Roots::read(Some(&file), &home).unwrap();
    assert_eq!(none, Roots::default());
    assert_eq!(none.bases(&home), home.join("media"));
    assert_eq!(none.downloads(&home), home.join("downloads"));
    assert_eq!(none.volumes_of("ONE", "TEST1"), None);
    assert_eq!(none.output_of("ONE"), None);
    assert_eq!(none.dumps_of("ONE"), None);
    settings(&d, "# Nothing set.\n");
    assert_eq!(Roots::read(Some(&file), &home).unwrap(), Roots::default());
    // Each root set, absolute.
    let r = d.join("roots");
    let keys = ["bases", "volumes", "output", "tapes", "dumps", "downloads"];
    let text: String = keys
        .iter()
        .map(|k| format!("{k} = {}\n", quoted(&r.join(k))))
        .collect();
    settings(&d, &format!("[storage]\n{text}"));
    let all = Roots::read(Some(&file), &home).unwrap();
    assert_eq!(all.bases(&home), r.join("bases"));
    assert_eq!(all.downloads(&home), r.join("downloads"));
    assert_eq!(all.tapes, Some(r.join("tapes")));
    assert_eq!(
        all.volumes_of("ONE", "TEST1"),
        Some(r.join("volumes/ONE/TEST1"))
    );
    assert_eq!(all.output_of("ONE"), Some(r.join("output/ONE")));
    assert_eq!(all.dumps_of("ONE"), Some(r.join("dumps/ONE")));
    // Refused: a relative root, each named; a key or a table not known.
    for k in keys {
        settings(&d, &format!("[storage]\n{k} = \"rel/{k}\"\n"));
        let e = Roots::read(Some(&file), &home).unwrap_err();
        assert!(
            e.contains(&format!(
                "[storage] {k} = \"rel/{k}\": not an absolute path"
            )),
            "{e}"
        );
    }
    for text in [
        format!("[storage]\nshadows = {}\n", quoted(&r)),
        "[other]\nx = 1\n".to_string(),
        "[storage\n".to_string(),
    ] {
        settings(&d, &text);
        let e = Roots::read(Some(&file), &home).unwrap_err();
        assert!(e.contains(crate::storage::SETTINGS), "{e}");
    }
    remove(&d);
}

#[test]
fn the_dumps_are_named_in_cpc_toml() {
    let dumps = Path::new("/srv/dumps/ONE");
    let named = |cpc: &str| {
        let mut files = vec![("cpc.toml".to_string(), cpc.to_string())];
        compose::dumps_to(&mut files, dumps).map(|added| (added, files.remove(0).1))
    };
    let base = "name = \"ONE\"\nstorage = 1\n";
    let value = quoted(dumps);
    // No [diagnostics]: the table at the end, with or without the last
    // newline.
    for text in [base, base.trim_end()] {
        assert_eq!(
            named(text).unwrap(),
            (true, format!("{base}\n[diagnostics]\ndumps = {value}\n"))
        );
    }
    // The template's [diagnostics]: the key under its header, the rest
    // kept.
    let with = format!("{base}[diagnostics] # mine\ndump_on_disabled_wait = \"w\"\n[tcpip]\n");
    let (added, text) = named(&with).unwrap();
    assert!(added);
    assert_eq!(
        text,
        format!(
            "{base}[diagnostics] # mine\ndumps = {value}\ndump_on_disabled_wait = \"w\"\n[tcpip]\n"
        )
    );
    let cpc: ferrite_se::config::Cpc = toml::from_str(&text).unwrap();
    assert_eq!(cpc.diagnostics.dumps.as_deref(), Some("/srv/dumps/ONE"));
    assert_eq!(cpc.diagnostics.dump_on_disabled_wait.as_deref(), Some("w"));
    // A template that names its dumps keeps them.
    let own = format!("{base}[diagnostics]\ndumps = \"d\"\n");
    assert_eq!(named(&own).unwrap(), (false, own.clone()));
    // An inline table that a key cannot be added to: refused.
    let e = named(&format!(
        "{base}diagnostics = {{ dump_on_disabled_wait = \"w\" }}\n"
    ))
    .unwrap_err();
    assert!(e.contains("is not a table of its own"), "{e}");
}

/// The roots of the test home `d`: bases, volumes, output and dumps under
/// `d/roots/`.
fn all_roots(d: &Path) -> PathBuf {
    let r = std::path::absolute(d.join("roots")).unwrap();
    let text: String = ["bases", "volumes", "output", "dumps"]
        .iter()
        .map(|k| format!("{k} = {}\n", quoted(&r.join(k))))
        .collect();
    settings(d, &format!("# The test's roots.\n[storage]\n{text}"));
    r
}

#[test]
fn a_cpc_and_its_image_under_the_storage_roots() {
    let d = scratch("roots-cpc");
    let s = test_system(&d);
    let r = all_roots(&d);
    let (got, said) = new_in(Some(&s), &d, "ONE", true, None);
    let dir = got.unwrap();
    assert_eq!(dir, d.join("home/cpcs/ONE"));
    // The bases under `bases`, none in the shared media library.
    let bases = r.join("bases/test-1");
    assert!(bases.join("DASD/a.3350").is_file());
    assert!(!d.join("home/media").exists());
    // The bases, the shadow files and the printer by their absolute
    // paths; the directories outside made, those inside not.
    let volumes = r.join("volumes").join("ONE").join("TEST1");
    let output = r.join("output").join("ONE");
    let emio = std::fs::read_to_string(dir.join("emio.toml")).unwrap();
    for want in [
        format!(
            "path = \"{}/DASD/a.3350\"",
            toml_inside(&bases.to_string_lossy())
        ),
        format!(
            "shadow = \"{}/b_*.3350\"",
            toml_inside(&volumes.to_string_lossy())
        ),
        format!("path = {}", quoted(&output.join("printers/prt00e.txt"))),
    ] {
        assert!(
            slashes(&emio).contains(&slashes(&want)),
            "{want} not in {emio}"
        );
    }
    let cpc = CpcDirectory::open(&dir).unwrap();
    cpc.emio.devices().unwrap();
    assert!(volumes.is_dir() && output.join("printers").is_dir());
    assert!(!dir.join("printers").exists());
    assert!(!dir.join("images/TEST1/dasd").exists());
    // The dumps' directory named in cpc.toml, made at the first dump.
    let dumps = r.join("dumps").join("ONE");
    assert_eq!(
        cpc.cpc.diagnostics.dumps.as_deref(),
        Some(&*dumps.to_string_lossy())
    );
    assert!(!dumps.exists());
    let image = crate::image::ImageManifest::read(&dir.join("images").join("TEST1"))
        .unwrap()
        .unwrap();
    assert_eq!(image.volumes.as_deref(), Some(&*volumes));
    let last = said.last().unwrap();
    for part in [
        format!("the image's shadow files in {}", volumes.display()),
        format!("print and punch files in {}", output.display()),
        format!("dumps in {}, made at the first", dumps.display()),
    ] {
        assert!(last.contains(&part), "{part} not in {last}");
    }

    // The image off: its shadow files counted and asked about where they
    // are, then removed with their directory and the CPC's above it.
    std::fs::write(volumes.join("b_1.3350"), b"changes").unwrap();
    let (got, _, asked) = take_off(&dir, "TEST1", false);
    assert!(
        got.unwrap_err()
            .contains(&format!("1 shadow file in {} hold", volumes.display()))
    );
    assert_eq!(asked, 1);
    let (got, said, _) = take_off(&dir, "TEST1", true);
    got.unwrap();
    assert!(
        said[0].contains(&format!(
            "images/TEST1/, and 1 shadow file in {}",
            volumes.display()
        )),
        "{}",
        said[0]
    );
    assert!(!r.join("volumes").join("ONE").exists() && r.join("volumes").is_dir());

    // On again: the directory made again, and named.
    let (got, said) = add(&s, &d, &dir, None, false);
    got.unwrap();
    assert!(volumes.is_dir());
    assert!(
        said.last()
            .unwrap()
            .contains(&format!("their shadow files in {}/", volumes.display())),
        "{said:#?}"
    );
    // An image.toml that names another directory than the image's under
    // the root: that directory is not touched.
    let other = r.join("volumes/ONE/OTHER");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("keep.3350"), b"mine").unwrap();
    let manifest = dir.join("images/TEST1/image.toml");
    let text = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(&manifest, text.replace(&quoted(&volumes), &quoted(&other))).unwrap();
    let (got, _, asked) = take_off(&dir, "TEST1", true);
    got.unwrap();
    assert_eq!(asked, 0);
    assert!(other.join("keep.3350").is_file());
    std::fs::remove_dir_all(r.join("volumes").join("ONE")).unwrap();

    // Refused where another CPC or image of the name has files under a
    // root, before anything is written: image new by its shadow files'
    // directory, cpc new by that and by its print files' and dumps'.
    std::fs::create_dir_all(&volumes).unwrap();
    std::fs::write(volumes.join("a_1.3350"), b"another's").unwrap();
    let emio = std::fs::read_to_string(dir.join("emio.toml")).unwrap();
    let e = add(&s, &d, &dir, None, false).0.unwrap_err();
    assert!(
        e.contains("there already, and not empty: the shadow files"),
        "{e}"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("emio.toml")).unwrap(),
        emio
    );
    assert_eq!(std::fs::read_dir(dir.join("images")).unwrap().count(), 0);
    let elsewhere = d.join("mine/one");
    let e = new_in(Some(&s), &d, "ONE", false, Some(elsewhere.clone()))
        .0
        .unwrap_err();
    assert!(e.contains("the shadow files of another CPC"), "{e}");
    std::fs::remove_dir_all(r.join("volumes").join("ONE")).unwrap();
    let e = new_in(Some(&s), &d, "ONE", false, Some(elsewhere.clone()))
        .0
        .unwrap_err();
    assert!(
        e.contains("the print and punch files of another CPC"),
        "{e}"
    );
    assert!(!elsewhere.exists() && !r.join("volumes").join("ONE").exists());
    std::fs::create_dir_all(r.join("dumps").join("TWO")).unwrap();
    std::fs::write(r.join("dumps/TWO/dump-001.txt"), b"a dump").unwrap();
    let e = new_in(None, &d, "TWO", false, None).0.unwrap_err();
    assert!(e.contains("the dumps of another CPC"), "{e}");
    assert!(!d.join("home/cpcs/TWO").exists() && !r.join("output").join("TWO").exists());

    // A CPC of the template alone: its printer and its dumps outside.
    let dir = new_in(None, &d, "THREE", false, None).0.unwrap();
    assert!(r.join("output/THREE/printers").is_dir());
    assert!(!dir.join("printers").exists());
    let cpc = CpcDirectory::open(&dir).unwrap();
    assert_eq!(
        cpc.cpc.diagnostics.dumps.as_deref(),
        Some(&*r.join("dumps").join("THREE").to_string_lossy())
    );
    remove(&d);
}

/// The catalogue with the downloads (Q7), as the SE lists it: each name
/// once, the later place winning, by name.
#[test]
fn the_catalogue_with_the_releases() {
    let d = scratch("entries");
    let (home, downloads) = (d.join("home"), d.join("downloads"));
    let ok = "cpus = { min = 1 }\nstorage = { min = 1 }";
    let good = test_manifest(&d, "", ok);
    let named = |name: &str, version: &str| {
        good.replace("system = \"test\"", &format!("system = \"{name}\""))
            .replace("version = \"1\"", &format!("version = \"{version}\""))
    };
    let write = |path: PathBuf, text: &str| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    let list = || {
        catalogue::entries(Some(&home), Some(&downloads))
            .unwrap()
            .into_iter()
            .map(|e| (e.name, e.source, e.system.map(|s| s.manifest.version)))
            .collect::<Vec<_>>()
    };
    let of = |name: &str| {
        let all: Vec<_> = list().into_iter().filter(|(n, ..)| n == name).collect();
        assert_eq!(all.len(), 1, "{name}: {all:?}");
        let (_, source, version) = all.into_iter().next().unwrap();
        (source, version)
    };
    // Neither directory is there.
    let names: Vec<String> = list().into_iter().map(|(n, ..)| n).collect();
    assert_eq!(names, ["mvsce", "tk4", "tk5", "vm370ce"]);
    // The home's replaces the built-in one, the release's both.
    write(home.join("systems/tk5/system.toml"), &named("tk5", "h"));
    let at = Source::Home(home.join("systems/tk5"));
    assert_eq!(of("tk5"), (at, Ok("h".into())));
    write(
        downloads.join("New/ferrite-system.toml"),
        &named("tk5", "r"),
    );
    let at = Source::Release(downloads.join("New"));
    assert_eq!(of("tk5"), (at, Ok("r".into())));
    // Two releases of one name: neither, until one is gone.
    write(
        downloads.join("Newer/ferrite-system.toml"),
        &named("tk5", "s"),
    );
    let why = of("tk5").1.unwrap_err();
    assert!(why.contains("New") && why.contains("Newer"), "{why}");
    std::fs::remove_dir_all(downloads.join("New")).unwrap();
    assert_eq!(of("tk5").1, Ok("s".into()));
    // One that does not read is listed, and replaces nothing.
    write(downloads.join("Tk4/ferrite-system.toml"), "x");
    assert_eq!(of("tk4").0, Source::BuiltIn);
    write(downloads.join("Odd/ferrite-system.toml"), "x");
    assert!(of("odd").1.is_err());
    // A release that a system describes, an archive, a dot-directory.
    let before = list().len();
    write(downloads.join("MVSCE/README"), "");
    write(downloads.join("x.zip"), "");
    write(downloads.join(".part/ferrite-system.toml"), "x");
    assert_eq!(list().len(), before);
    // A home's system of another name than its directory's.
    write(home.join("systems/a/system.toml"), &named("b", "1"));
    assert!(of("a").1.unwrap_err().contains("names b, not a"));
    // The command's list has no downloads.
    let own = catalogue::systems(Some(&home)).unwrap();
    assert_eq!(own.len(), 5);
    assert_eq!(own.iter().filter(|s| s.is_err()).count(), 1);
    remove(&d);
}

/// Whether a system needs its release no more, by the bases' record.
#[test]
fn the_bases_of_a_system_are_all_placed() {
    let d = scratch("all-placed");
    let s = test_system(&d);
    let root = d.join("home/media");
    assert!(!crate::place::all_placed(&s, &root));
    new_in(Some(&s), &d, "ONE", true, None).0.unwrap();
    assert!(crate::place::all_placed(&s, &root));
    // Another release of the same version.
    let mut other = s.clone();
    other.manifest.files[0].sha256 = "0".repeat(64);
    assert!(!crate::place::all_placed(&other, &root));
    // A plain image's base without its record is not known as it.
    let bases = root.join(s.base_name());
    std::fs::remove_file(bases.join(PLACED)).unwrap();
    assert!(!crate::place::all_placed(&s, &root));
    remove(&d);
}

/// The hardware with another reset profile than `default`.
#[test]
fn the_hardware_of_a_reset_profile() {
    let d = scratch("of-profile");
    let dir = new_in(None, &d, "BARE", false, None).0.unwrap();
    assert_eq!(Hardware::of_dir(&dir).unwrap().slot, "A0");
    let e = Hardware::of_profile(&dir, "other").unwrap_err();
    assert!(e.contains("no profiles/reset/other.toml"), "{e}");
    let profiles = dir.join("profiles/reset");
    std::fs::create_dir_all(&profiles).unwrap();
    std::fs::write(profiles.join("other.toml"), "iocds = \"A1\"\n").unwrap();
    let e = Hardware::of_profile(&dir, "other").unwrap_err();
    assert!(e.contains("no iocds/A1.iocp"), "{e}");
    std::fs::copy(dir.join("iocds/A0.iocp"), dir.join("iocds/A1.iocp")).unwrap();
    assert_eq!(Hardware::of_profile(&dir, "other").unwrap().slot, "A1");
    assert_eq!(Hardware::of_dir(&dir).unwrap().slot, "A0");
    remove(&d);
}
