//! The fake SE's media libraries and dumps of D246 step 4 through
//! se-client: the files listed, downloaded, uploaded (`100 Continue`
//! after the checks that need no body) and deleted with their ETags, the
//! DASD jobs, a CPC's dumps, with the refusals a client tells apart.

use std::io::{self, Read};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ferrite_se_api::{
    CpcStateName, DasdCheck, DasdCopy, DasdFormat, DasdInit, DasdType, DeviceNumber, DumpReason,
    Extra, InUse, Job, JobState, ListMediaQuery, MediaFile, MediaFileQuery, MediaKind,
    MediaLibrary, MediaRef, Method, Problem, ProblemType, operation,
};
use ferrite_se_client::{Client, Error, Options, Precondition, Request, Tcp};
use ferrite_se_fake::{FakeDump, FakeMedium, FakeSe, World};

fn client(se: &FakeSe) -> Client {
    Client::new(
        Arc::new(Tcp::new(se.address())),
        Options {
            token: Some(se.token()),
            read_timeout: Duration::from_secs(5),
            // A fake SE that never sent `100 Continue` would make each
            // upload wait this long.
            continue_wait: Duration::from_secs(30),
            ..Options::default()
        },
    )
}

fn problem<T: std::fmt::Debug>(r: Result<T, Error>) -> Problem {
    match r {
        Err(Error::Status {
            problem: Some(p), ..
        }) => *p,
        other => panic!("{other:?}"),
    }
}

fn kind(p: &Problem) -> Option<ProblemType> {
    p.kind.as_deref().and_then(ProblemType::from_urn)
}

fn file(library: MediaLibrary, path: &str) -> MediaFileQuery {
    MediaFileQuery {
        library: Some(library),
        path: path.into(),
    }
}

fn cpc_file(path: &str) -> MediaFileQuery {
    file(MediaLibrary::Cpc, path)
}

fn listed(c: &Client, library: Option<MediaLibrary>) -> Vec<MediaFile> {
    c.list_media("MVS1", &ListMediaQuery { library }).unwrap()
}

fn downloaded(c: &Client, q: &MediaFileQuery) -> (Vec<u8>, String) {
    let mut d = c.download_medium("MVS1", q).unwrap();
    let tag = d.etag().unwrap().to_owned();
    let mut bytes = Vec::new();
    d.read_to_end(&mut bytes).unwrap();
    (bytes, tag)
}

/// A body that says whether it was read.
struct Watched<'a> {
    bytes: &'a [u8],
    read: bool,
}

impl Read for Watched<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.read = true;
        self.bytes.read(buf)
    }
}

fn upload(
    c: &Client,
    q: &MediaFileQuery,
    p: &Precondition,
    bytes: &[u8],
) -> (Result<ferrite_se_client::Response, Error>, bool) {
    let mut body = Watched { bytes, read: false };
    let r = c.upload_medium("MVS1", q, p, &mut body, bytes.len() as u64);
    (r, body.read)
}

fn ended(c: &Client, id: &str) -> Job {
    let start = Instant::now();
    loop {
        let job: Job = c.get(&format!("/api/v1/jobs/{id}")).unwrap();
        if job.state != JobState::Running {
            return job;
        }
        assert!(start.elapsed() < Duration::from_secs(5), "{job:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn world() -> World {
    let mut w = World::default().with_cpc("MVS1", 1).with_cpc("VM1", 1);
    w.media
        .push(FakeMedium::of_cpc("MVS1", "mvs/MVSRES.cckd", b"volume"));
    w.media
        .push(FakeMedium::of_cpc("VM1", "vm/VMRES.cckd", b"other"));
    w.media.push(FakeMedium::shared("tapes/T1.aws", b"tape"));
    w
}

fn mref(path: &str) -> MediaRef {
    MediaRef::new(MediaLibrary::Cpc, path)
}

/// The files of the CPC's library first, then the shared one's, each
/// with its ETag; a download gives the bytes and the same ETag; an
/// upload makes a file (201) or replaces one (200), its new ETag in the
/// answer, the body sent after `100 Continue`; a delete takes the ETag.
#[test]
fn files_listed_downloaded_uploaded_and_deleted() {
    let se = FakeSe::start(world()).unwrap();
    let c = client(&se);
    let all = listed(&c, None);
    let paths: Vec<_> = all.iter().map(|f| f.path.clone()).collect();
    assert_eq!(paths, ["mvs/MVSRES.cckd", "tapes/T1.aws"]);
    assert_eq!(all[0].kind, MediaKind::Dasd);
    assert_eq!(all[1].kind, MediaKind::Tape);
    assert_eq!(all[0].size, 6);
    assert_eq!(listed(&c, Some(MediaLibrary::Shared)).len(), 1);

    let (bytes, tag) = downloaded(&c, &cpc_file("mvs/MVSRES.cckd"));
    assert_eq!(bytes, b"volume");
    assert_eq!(tag, all[0].etag);

    // A new file, then the same name again with `If-None-Match: *`.
    let start = Instant::now();
    let (r, read) = upload(
        &c,
        &cpc_file("decks/job.jcl"),
        &Precondition::Absent,
        b"//JOB",
    );
    let r = r.unwrap();
    assert!(read);
    assert!(start.elapsed() < Duration::from_secs(10), "no 100 Continue");
    assert_eq!(r.status, 201);
    let new_tag = r.etag().unwrap().to_owned();
    let (r, read) = upload(&c, &cpc_file("decks/job.jcl"), &Precondition::Absent, b"x");
    assert_eq!(kind(&problem(r)), Some(ProblemType::Changed));
    assert!(!read, "a refusal comes before the body");

    // Replaced with the tag read; the same bytes give a new tag.
    let (r, _) = upload(
        &c,
        &cpc_file("mvs/MVSRES.cckd"),
        &Precondition::Matches(tag.clone()),
        b"volume",
    );
    let r = r.unwrap();
    assert_eq!(r.status, 200);
    let replaced = r.etag().unwrap().to_owned();
    assert_ne!(replaced, tag);
    let (r, read) = upload(
        &c,
        &cpc_file("mvs/MVSRES.cckd"),
        &Precondition::Matches(tag.clone()),
        b"stale",
    );
    let p = problem(r);
    assert_eq!(
        (p.status, kind(&p)),
        (Some(412), Some(ProblemType::Changed))
    );
    assert!(!read);

    // Without a precondition: 428.
    let q = ferrite_se_api::encode_query(&[("path", "decks/other.jcl".into())]);
    let mut body: &[u8] = b"x";
    let r = c.upload(
        Request::new(Method::Put, format!("/api/v1/cpcs/MVS1/media/files?{q}")),
        "application/octet-stream",
        &mut body,
        1,
    );
    assert_eq!(kind(&problem(r)), Some(ProblemType::PreconditionRequired));

    // A delete: 428 without If-Match, 412 with an old tag, 204.
    let delete = Request::new(
        Method::Delete,
        "/api/v1/cpcs/MVS1/media/files?path=decks%2Fjob.jcl",
    );
    assert_eq!(
        kind(&problem(c.send(delete))),
        Some(ProblemType::PreconditionRequired)
    );
    let p = problem(c.delete_medium("MVS1", &cpc_file("decks/job.jcl"), &tag));
    assert_eq!(p.status, Some(412));
    let r = c
        .delete_medium("MVS1", &cpc_file("decks/job.jcl"), &new_tag)
        .unwrap();
    assert_eq!(r.status, 204);
    let p = problem(c.download_medium("MVS1", &cpc_file("decks/job.jcl")));
    assert_eq!(p.status, Some(404));
    assert_eq!(listed(&c, Some(MediaLibrary::Cpc)).len(), 1);
}

/// The library of the CPC's image: 404 while that is the CPC's own, and
/// left out of the list; with a system put on it its files without its
/// record, the base of a shadow file in the shared library; a DASD job in
/// it; gone with the image.
#[test]
fn the_images_library() {
    let mut w = world();
    let mut shadow = FakeMedium::of_image("MVS1", "dasd/res_1.cckd", b"delta");
    shadow.kind = MediaKind::Shadow;
    shadow.base = Some("mvs/RES.cckd".into());
    w.media.extend([
        shadow,
        FakeMedium::of_image("MVS1", "README.md", b"read me"),
        FakeMedium::shared("mvs/RES.cckd", b"base"),
    ]);
    let se = FakeSe::start(w).unwrap();
    let c = client(&se);
    let image = |path: &str| file(MediaLibrary::Image, path);
    let in_image = |files: &[MediaFile]| {
        let files = files.iter();
        files
            .filter(|f| f.library == MediaLibrary::Image)
            .map(|f| f.path.clone())
            .collect::<Vec<_>>()
    };

    let own = "is its own";
    let p = problem(c.download_medium("MVS1", &image("README.md")));
    assert_eq!(kind(&p), Some(ProblemType::NotFound));
    assert!(p.detail.unwrap().contains(own));
    let library = Some(MediaLibrary::Image);
    let p = problem(c.list_media("MVS1", &ListMediaQuery { library }));
    assert!(p.status == Some(404) && p.detail.unwrap().contains(own));
    assert!(in_image(&listed(&c, None)).is_empty());

    se.world().cpcs[0].state = CpcStateName::NoPower;
    for i in se.world().cpcs[0].images.iter_mut().flatten() {
        i.name = "MVS".into();
        i.system = Some("mvs38j".into());
    }
    let files = listed(&c, None);
    assert_eq!(in_image(&files), ["README.md", "dasd/res_1.cckd"]);
    assert_eq!(files.last().unwrap().base.as_deref(), Some("mvs/RES.cckd"));
    assert_eq!(listed(&c, Some(MediaLibrary::Image)).len(), 2);
    assert_eq!(downloaded(&c, &image("README.md")).0, b"read me");
    let p = problem(c.download_medium("MVS1", &image("Image.toml")));
    assert_eq!(kind(&p), Some(ProblemType::OutsideMediaLibrary));
    let base = file(MediaLibrary::Shared, "mvs/RES.cckd");
    let (_, tag) = downloaded(&c, &base);
    let over = Precondition::Matches(tag.clone());
    let refused = |expected: ProblemType| {
        let p = problem(c.delete_medium("MVS1", &base, &tag));
        assert_eq!(kind(&p), Some(expected.clone()));
        let (r, read) = upload(&c, &base, &over, b"new");
        assert_eq!(kind(&problem(r)), Some(expected));
        assert!(!read);
    };
    refused(ProblemType::HasShadows);
    // A base that a system's record names, whoever has shadow files on it.
    for m in &mut se.world().media {
        m.placed = m.path == "mvs/RES.cckd";
    }
    refused(ProblemType::WrongState);
    let (r, _) = upload(&c, &image("notes.txt"), &Precondition::Absent, b"x");
    r.unwrap();
    assert_eq!(listed(&c, Some(MediaLibrary::Image)).len(), 3);

    let request = Request::operation(operation("removeImage").unwrap(), &["MVS1", "MVS"]);
    let job: Job = c.send(request).unwrap().json().unwrap();
    assert_eq!(job.operation, "removeImage");
    let end = Instant::now() + Duration::from_secs(5);
    while in_image(&listed(&c, None)) != Vec::<String>::new() {
        assert!(Instant::now() < end, "the image's files stay");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        se.world()
            .media
            .iter()
            .all(|m| m.library != MediaLibrary::Image)
    );
}

/// A file attached, or held by another process, is not downloaded,
/// written over or deleted (409 `in-use`); one only read downloads; a
/// base image with shadow files is not deleted; a name that differs from
/// one only in case is `exists`; names outside the library are 403, and
/// what no host takes 422.
#[test]
fn files_in_use_shadows_and_names() {
    let mut w = world();
    let mut attached = FakeMedium::of_cpc("MVS1", "mvs/WORK01.cckd", b"work");
    attached.in_use_by = vec![InUse {
        cpc: "MVS1".into(),
        device: DeviceNumber("0A80".into()),
    }];
    let mut read_only = FakeMedium::of_cpc("MVS1", "mvs/BASE.cckd", b"base");
    read_only.in_use_by = attached.in_use_by.clone();
    read_only.read_only = true;
    let mut locked = FakeMedium::shared("tapes/HELD.aws", b"held");
    locked.locked = true;
    let mut shadow = FakeMedium::of_cpc("MVS1", "mvs/BASE.cckd_1", b"delta");
    shadow.kind = MediaKind::Shadow;
    shadow.base = Some("mvs/BASE.cckd".into());
    w.media.extend([attached, read_only, locked, shadow]);
    let se = FakeSe::start(w).unwrap();
    let c = client(&se);

    let p = problem(c.download_medium("MVS1", &cpc_file("mvs/WORK01.cckd")));
    assert_eq!(kind(&p), Some(ProblemType::InUse));
    assert_eq!(p.in_use_by.unwrap()[0].device.0, "0A80");
    let (bytes, tag) = downloaded(&c, &cpc_file("mvs/BASE.cckd"));
    assert_eq!(bytes, b"base");
    let (r, read) = upload(
        &c,
        &cpc_file("mvs/BASE.cckd"),
        &Precondition::Matches(tag.clone()),
        b"new",
    );
    assert_eq!(kind(&problem(r)), Some(ProblemType::HasShadows));
    assert!(!read);
    let (r, read) = upload(
        &c,
        &cpc_file("mvs/WORK01.cckd"),
        &Precondition::Matches("*".into()),
        b"new",
    );
    assert_eq!(kind(&problem(r)), Some(ProblemType::InUse));
    assert!(!read);
    let p = problem(c.download_medium("MVS1", &file(MediaLibrary::Shared, "tapes/HELD.aws")));
    assert_eq!(kind(&p), Some(ProblemType::InUse));
    assert_eq!(p.in_use_by, None);
    let p = problem(c.delete_medium("MVS1", &cpc_file("mvs/BASE.cckd"), &tag));
    assert_eq!(kind(&p), Some(ProblemType::HasShadows));

    let (r, _) = upload(
        &c,
        &cpc_file("mvs/mvsres.CCKD"),
        &Precondition::Absent,
        b"x",
    );
    let p = problem(r);
    assert_eq!(kind(&p), Some(ProblemType::Exists));
    assert!(p.detail.unwrap().contains("mvs/MVSRES.cckd"));

    for (path, status) in [
        ("/etc/passwd", 403),
        ("mvs/.hidden", 403),
        ("cpc.toml", 403),
        ("IOCDS/A0", 403),
        // The images are the image's library, not the CPC's (D247).
        ("images/MVS/README.md", 403),
        ("emio.toml.1", 403),
        ("mvs//x", 422),
        ("mvs/a:b", 422),
    ] {
        let (r, _) = upload(&c, &cpc_file(path), &Precondition::Absent, b"x");
        assert_eq!(problem(r).status, Some(status), "{path}");
    }
    // The shared library has no control entries.
    let (r, _) = upload(
        &c,
        &file(MediaLibrary::Shared, "cpc.toml"),
        &Precondition::Absent,
        b"x",
    );
    assert_eq!(r.unwrap().status, 201);
}

/// An upload longer than the bound is refused by its length, before its
/// body; the requests seen have no body of it.
#[test]
fn an_upload_beyond_the_bound() {
    let mut w = world();
    w.upload_limit = 4;
    let se = FakeSe::start(w).unwrap();
    let c = client(&se);
    let (r, read) = upload(&c, &cpc_file("big.bin"), &Precondition::Absent, b"12345");
    assert_eq!(problem(r).status, Some(413));
    assert!(!read);
    let (r, _) = upload(&c, &cpc_file("small.bin"), &Precondition::Absent, b"1234");
    assert_eq!(r.unwrap().status, 201);
    // Nor one without room on the SE's host.
    se.world().free = Some(3);
    let (r, read) = upload(&c, &cpc_file("full.bin"), &Precondition::Absent, b"1234");
    let p = problem(r);
    assert_eq!(
        (p.status, kind(&p)),
        (Some(507), Some(ProblemType::NoSpace))
    );
    assert!(!read);
    // Beyond 64 MiB, 1 GiB more is to stay free.
    let volume = vec![0; (64 << 20) + 1];
    {
        let mut w = se.world();
        w.upload_limit = 1 << 30;
        w.free = Some((1 << 30) + (64 << 20));
    }
    let (r, read) = upload(&c, &cpc_file("v.cckd"), &Precondition::Absent, &volume);
    let detail = problem(r).detail.unwrap();
    assert_eq!(
        detail,
        "v.cckd: the upload needs 65 MiB, and 1024 MiB more stay free for the CPCs' shadow \
         files, but 1088 MiB are free there"
    );
    assert!(!read);
    let seen: Vec<_> = se
        .seen()
        .into_iter()
        .filter(|s| s.operation == Some("uploadMedium"))
        .map(|s| s.body)
        .collect();
    let none = Vec::new;
    assert_eq!(seen, [none(), b"1234".to_vec(), none(), none()]);
}

fn init(path: &str, kind: &str) -> DasdInit {
    DasdInit {
        file: mref(path),
        kind: DasdType(kind.into()),
        cylinders: None,
        blocks: None,
        format: None,
        compress: None,
        volser: Some("WORK02".into()),
        vtoc: None,
        raw: None,
        extra: Extra::default(),
    }
}

fn check(path: &str, repair: bool) -> DasdCheck {
    DasdCheck {
        file: mref(path),
        shadow: None,
        repair: repair.then_some(true),
        extra: Extra::default(),
    }
}

fn copy(from: &str, to: &str) -> DasdCopy {
    DasdCopy {
        from: mref(from),
        to: mref(to),
        shadow: None,
        format: None,
        compress: None,
        extra: Extra::default(),
    }
}

/// The DASD jobs: a volume made, checked (a check's result its job's,
/// a repair's done) and copied, the job's target the file; each refused
/// as the real SE refuses it, and a file a running job holds is
/// `object-busy` for anyone else, the job named.
#[test]
fn the_dasd_jobs() {
    let mut w = world();
    let mut warned = FakeMedium::of_cpc("MVS1", "mvs/OLD.cckd", b"old");
    warned.check_code = 4;
    let mut locked = FakeMedium::of_cpc("MVS1", "mvs/HELD.cckd", b"held");
    locked.locked = true;
    w.media.extend([warned, locked]);
    let se = FakeSe::start(w).unwrap();
    let c = client(&se);

    let job = c
        .new_dasd("MVS1", &init("mvs/WORK02.cckd", "3390-3"))
        .unwrap();
    assert_eq!(
        job.target.as_deref(),
        Some("/api/v1/cpcs/MVS1/media/files?library=cpc&path=mvs%2FWORK02.cckd")
    );
    assert_eq!(ended(&c, &job.id).state, JobState::Succeeded);
    let (bytes, _) = downloaded(&c, &cpc_file("mvs/WORK02.cckd"));
    assert_eq!(bytes, b"3390-3 WORK02\n");
    let p = problem(c.new_dasd("MVS1", &init("mvs/work02.CCKD", "3390-3")));
    assert_eq!(kind(&p), Some(ProblemType::Exists));
    let mut fba = init("mvs/F.cfba", "9336-20");
    fba.cylinders = Some(10);
    let p = problem(c.new_dasd("MVS1", &fba));
    assert_eq!(p.errors.unwrap()[0].pointer.as_deref(), Some("/cylinders"));
    let mut host = init("x.cckd", "3390");
    host.file = mref("/tmp/x.cckd");
    assert_eq!(problem(c.new_dasd("MVS1", &host)).status, Some(403));

    // A check: its result; a repair makes the next one clean.
    let result = |job: &Job| {
        let j = ended(&c, &job.id);
        assert_eq!(j.state, JobState::Succeeded);
        serde_json::to_value(j.result.unwrap()).unwrap()
    };
    let job = c.check_dasd("MVS1", &check("mvs/OLD.cckd", false)).unwrap();
    let r = result(&job);
    assert_eq!(
        (r["exit_code"].as_u64(), r["meaning"].as_str()),
        (Some(4), Some("warnings"))
    );
    let job = c.check_dasd("MVS1", &check("mvs/OLD.cckd", true)).unwrap();
    assert_eq!(result(&job)["repaired"], true);
    let job = c.check_dasd("MVS1", &check("mvs/OLD.cckd", false)).unwrap();
    assert_eq!(result(&job)["exit_code"], 0);
    let job = c
        .check_dasd("MVS1", &check("mvs/HELD.cckd", false))
        .unwrap();
    assert_eq!(result(&job)["meaning"], "locked");
    let p = problem(c.check_dasd("MVS1", &check("mvs/HELD.cckd", true)));
    assert_eq!(kind(&p), Some(ProblemType::InUse));
    let mut chain = check("mvs/OLD.cckd", true);
    chain.shadow = Some(mref("mvs/OLD.cckd_*"));
    assert_eq!(problem(c.check_dasd("MVS1", &chain)).status, Some(422));
    let p = problem(c.check_dasd("MVS1", &check("mvs/NONE.cckd", false)));
    assert_eq!(p.status, Some(404));

    // A copy; its files held while it runs, in the real SE's words. The
    // file it only reads downloads, as the real SE's shared lock lets it.
    se.world().job_time = Duration::from_secs(60);
    let job = c
        .copy_dasd("MVS1", &copy("mvs/OLD.cckd", "mvs/NEW.cckd"))
        .unwrap();
    assert_eq!(downloaded(&c, &cpc_file("mvs/OLD.cckd")).0, b"old");
    let (r, read) = upload(&c, &cpc_file("mvs/NEW.cckd"), &Precondition::Absent, b"x");
    let p = problem(r);
    assert_eq!(
        (kind(&p), p.job.as_deref()),
        (Some(ProblemType::ObjectBusy), Some(job.id.as_str()))
    );
    let id = &job.id;
    assert_eq!(
        p.detail.unwrap(),
        format!(
            "mvs/NEW.cckd: the job {id} (copyDasd) holds it: wait for its end \
             (/api/v1/jobs/{id})"
        )
    );
    assert!(!read);
    let p = problem(c.check_dasd("MVS1", &check("mvs/OLD.cckd", false)));
    assert_eq!(kind(&p), Some(ProblemType::ObjectBusy));
    se.world().end_job(&job.id);
    assert_eq!(ended(&c, &job.id).state, JobState::Succeeded);
    let (bytes, _) = downloaded(&c, &cpc_file("mvs/NEW.cckd"));
    assert_eq!(bytes, b"old");
    let p = problem(c.copy_dasd("MVS1", &copy("mvs/OLD.cckd", "mvs/NEW.cckd")));
    assert_eq!(kind(&p), Some(ProblemType::Exists));
    let p = problem(c.copy_dasd("MVS1", &copy("mvs/HELD.cckd", "mvs/H2.cckd")));
    assert_eq!(kind(&p), Some(ProblemType::InUse));

    // A repair writes its volume under an exclusive lock: no download
    // while it runs, as from the real SE.
    let job = c.check_dasd("MVS1", &check("mvs/OLD.cckd", true)).unwrap();
    let p = problem(c.download_medium("MVS1", &cpc_file("mvs/OLD.cckd")));
    assert_eq!((kind(&p), p.in_use_by), (Some(ProblemType::InUse), None));
    assert_eq!(
        p.detail.unwrap(),
        "mvs/OLD.cckd: a CPC of this host has it attached (its lock is held)"
    );
    se.world().end_job(&job.id);
    assert_eq!(ended(&c, &job.id).state, JobState::Succeeded);
}

/// A new volume's request: its device type, a change to it, the member
/// refused and the refusal's detail.
type Case = (&'static str, fn(&mut DasdInit), &'static str, &'static str);

/// 422 for the body's member `member`.
fn at_member(p: &Problem, member: &str) -> String {
    assert_eq!((p.status, kind(p)), (Some(422), Some(ProblemType::Invalid)));
    let errors = p.errors.clone().unwrap();
    assert_eq!(errors[0].pointer.as_deref(), Some(member));
    errors[0].detail.clone()
}

/// A request with more than one fault meets the refusal the real SE gives
/// it, its checks in the real SE's order and in its words (D246 step 4):
/// a query's library other than cpc or shared 422 at `library`; a body's
/// host path 403; a new volume's members before its name; a DASD job's
/// file found before its shadow's name, a new name's `exists` before a
/// job's hold, a hold before a device's.
#[test]
fn refusals_in_the_real_order() {
    let mut w = world();
    let device = vec![InUse {
        cpc: "MVS1".into(),
        device: DeviceNumber("0A80".into()),
    }];
    let mut attached = FakeMedium::of_cpc("MVS1", "mvs/WORK01.cckd", b"work");
    attached.in_use_by = device.clone();
    let mut read_only = FakeMedium::of_cpc("MVS1", "mvs/BASE.cckd", b"base");
    read_only.in_use_by = device;
    read_only.read_only = true;
    w.media.extend([attached, read_only]);
    let se = FakeSe::start(w).unwrap();
    let c = client(&se);

    // G2: a query's library, refused as the real SE refuses it: by the
    // query's own parse, which knows only cpc, shared and image.
    for (method, library) in [
        (Method::Get, "host"),
        (Method::Delete, "host"),
        (Method::Get, "tape"),
    ] {
        let url = format!("/api/v1/cpcs/MVS1/media/files?library={library}&path=x");
        let p = problem(c.send(Request::new(method, url.as_str())));
        assert_eq!(p.status, Some(422), "{url}");
        let errors = p.errors.unwrap();
        assert_eq!(errors[0].parameter.as_deref(), Some("library"), "{url}");
        assert_eq!(
            errors[0].detail,
            format!("unknown value `{library}` (known: cpc, shared, image)")
        );
    }
    let host = ferrite_se_api::encode_query(&[("library", "host".into()), ("path", "x".into())]);
    let mut body: &[u8] = b"x";
    let r = c.upload(
        Request::new(Method::Put, format!("/api/v1/cpcs/MVS1/media/files?{host}"))
            .header("If-None-Match", "*"),
        "application/octet-stream",
        &mut body,
        1,
    );
    assert_eq!(problem(r).status, Some(422));

    // `host` is where a device's medium may be, no library of a request.
    let mut new = init("x.cckd", "3390");
    new.file = MediaRef::new(MediaLibrary::from_name("host"), "/tmp/x.cckd");
    assert_eq!(
        at_member(&problem(c.new_dasd("MVS1", &new)), "/file/library"),
        "unknown value `host` (known: cpc, shared, image)"
    );

    // G3: a new volume's members first, a path outside the library or a
    // name that is there after them.
    let mut fba = init("mvs/BASE.cckd", "9336-20");
    fba.file = mref("/tmp/x.cfba");
    fba.cylinders = Some(10);
    assert_eq!(
        at_member(&problem(c.new_dasd("MVS1", &fba)), "/cylinders"),
        "for a CKD volume"
    );
    let cases: [Case; 7] = [
        (
            "3390-3",
            |r| r.blocks = Some(8),
            "/blocks",
            "for an FBA volume",
        ),
        (
            "3390-3",
            |r| r.cylinders = Some(0),
            "/cylinders",
            "1 to 65535",
        ),
        (
            "3390-3",
            |r| r.cylinders = Some(65536),
            "/cylinders",
            "1 to 65535",
        ),
        (
            "9336-20",
            |r| r.blocks = Some(0),
            "/blocks",
            "1 to 4294967295",
        ),
        ("9336-20", |r| r.vtoc = Some(1), "/vtoc", "for a CKD volume"),
        ("3390-3", |r| r.vtoc = Some(0), "/vtoc", "1 to 65535 tracks"),
        (
            "3390-3",
            |r| r.format = Some(DasdFormat::Cfba),
            "/format",
            "ckd, cckd or cckd64 for a CKD volume",
        ),
    ];
    for (device, change, member, detail) in cases {
        let mut r = init("mvs/BASE.cckd", device);
        change(&mut r);
        assert_eq!(at_member(&problem(c.new_dasd("MVS1", &r)), member), detail);
    }
    let mut fba = init("mvs/F.cfba", "9336-20");
    fba.format = Some(DasdFormat::Cckd);
    let detail = at_member(&problem(c.new_dasd("MVS1", &fba)), "/format");
    assert_eq!(detail, "fba or cfba for an FBA volume");
    let p = problem(c.new_dasd("MVS1", &init("mvs/BASE.cckd", "3390-3")));
    assert_eq!(kind(&p), Some(ProblemType::Exists));

    // G4: the file found before its shadow's name.
    let mut missing = check("mvs/NONE.cckd", false);
    missing.shadow = Some(mref("/tmp/NONE.cckd_*"));
    assert_eq!(problem(c.check_dasd("MVS1", &missing)).status, Some(404));
    let mut repair = check("mvs/WORK01.cckd", true);
    let p = problem(c.check_dasd("MVS1", &repair));
    assert_eq!(
        p.detail.unwrap(),
        "mvs/WORK01.cckd: a device of the CPC has it attached: no repair"
    );
    repair.file = mref("mvs/BASE.cckd");
    let p = problem(c.check_dasd("MVS1", &repair));
    assert_eq!(kind(&p), Some(ProblemType::InUse), "attached read-only");

    // G4: a copy reads a volume a device only reads; refused one a device
    // writes; a new name's `exists` before a job's hold.
    let mut copied = copy("mvs/NONE.cckd", "x");
    copied.to = mref("/tmp/x.cckd");
    assert_eq!(problem(c.copy_dasd("MVS1", &copied)).status, Some(404));
    let p = problem(c.copy_dasd("MVS1", &copy("mvs/WORK01.cckd", "mvs/W2.cckd")));
    assert_eq!(
        p.detail.unwrap(),
        "mvs/WORK01.cckd: a device of the CPC writes it: no copy"
    );
    se.world().job_time = Duration::from_secs(60);
    let job = c
        .copy_dasd("MVS1", &copy("mvs/BASE.cckd", "mvs/B2.cckd"))
        .unwrap();
    let p = problem(c.copy_dasd("MVS1", &copy("mvs/BASE.cckd", "mvs/WORK01.cckd")));
    assert_eq!(kind(&p), Some(ProblemType::Exists));
    let p = problem(c.copy_dasd("MVS1", &copy("mvs/BASE.cckd", "mvs/B3.cckd")));
    assert_eq!(kind(&p), Some(ProblemType::ObjectBusy));
    // G3: a new volume's name a job holds (the copy's new image).
    let p = problem(c.new_dasd("MVS1", &init("mvs/B2.cckd", "3390-3")));
    assert_eq!(kind(&p), Some(ProblemType::ObjectBusy));
    se.world().end_job(&job.id);
    assert_eq!(ended(&c, &job.id).state, JobState::Succeeded);
}

/// A CPC's dumps: the operator's, then those at a disabled wait, by
/// their ids, with their size.
#[test]
fn the_dumps_listed() {
    let mut w = world();
    let dump = |id: &str, reason: DumpReason| FakeDump {
        id: id.into(),
        reason,
        storage: vec![0; 4096],
        keys: vec![0; 2],
        cpus: String::new(),
        trace: None,
    };
    w.machines[0].dumps.extend([
        dump("wait-001", DumpReason::DisabledWait),
        dump("dump-002", DumpReason::Operator),
        dump("dump-001", DumpReason::Operator),
    ]);
    let se = FakeSe::start(w).unwrap();
    let c = client(&se);
    let list: Vec<ferrite_se_api::Dump> = c.get("/api/v1/cpcs/MVS1/images/MVS1/dumps").unwrap();
    let ids: Vec<_> = list.iter().map(|d| d.id.clone()).collect();
    assert_eq!(ids, ["dump-001", "dump-002", "wait-001"]);
    assert_eq!(list[2].reason, DumpReason::DisabledWait);
    assert_eq!(list[0].size, 4096);
    let p = problem(c.get::<serde_json::Value>("/api/v1/cpcs/MVS1/images/NONE/dumps"));
    assert_eq!(p.status, Some(404));
}
