//! The download of a release (D247 Q8), against a server of the test's
//! own on this host, over plain HTTP, and over TLS with the certificates
//! in `tls/`: the host's own are not tested here.

use std::cell::Cell;
use std::io::{BufRead, BufReader, Cursor, Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ferrite_media::sha256 as sha;

use super::*;
use crate::fetch::{self, Caller, Error, Pace, Server, fetch_with, locked, names, refusal};
use crate::space;

/// What the server answers to the requests, one after the other: each a
/// whole response. It ends after the last.
fn serve(answers: Vec<Vec<u8>>) -> (String, std::thread::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let mut requests = Vec::new();
        for answer in answers {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = String::new();
            for line in BufReader::new(stream.try_clone().unwrap()).lines() {
                let line = line.unwrap();
                if line.is_empty() {
                    break;
                }
                request.push_str(&line);
                request.push('\n');
            }
            requests.push(request);
            // A client that ends early closes the connection.
            let _ = stream.write_all(&answer);
        }
        requests
    });
    (at, server)
}

fn ok(body: &[u8]) -> Vec<u8> {
    let mut answer = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    answer.extend(body);
    answer
}

/// The archive of the test's release in `d` under `top`, a directory of
/// the archive's own (N4), beside a file the system does not name; with
/// `spoil` the bytes of its first volume are changed.
fn archive(d: &Path, zipped: bool, top: &str, spoil: bool) -> Vec<u8> {
    let mut files = vec![(format!("{top}README"), b"the publisher's".to_vec())];
    for name in ["a.3350", "b.3350"] {
        let mut bytes = std::fs::read(d.join("release/DASD").join(name)).unwrap();
        if spoil && name == "a.3350" {
            bytes[600] ^= 1;
        }
        files.push((format!("{top}DASD/{name}"), bytes));
    }
    if zipped {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        // Executable in the archive, as a release's files may be.
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .unix_permissions(0o4755);
        for (name, bytes) in &files {
            zip.start_file(name.as_str(), options).unwrap();
            zip.write_all(bytes).unwrap();
        }
        return zip.finish().unwrap().into_inner();
    }
    let mut tar = tar::Builder::new(Vec::new());
    for (name, bytes) in &files {
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o4755);
        tar.append_data(&mut header, name, &bytes[..]).unwrap();
    }
    tar.into_inner().unwrap()
}

/// The test's system with the archive `bytes` at `url`.
fn with_archive(d: &Path, bytes: &[u8], zipped: bool, top: Option<&str>, url: &str) -> System {
    let mut s = test_system(d);
    s.manifest.archive = if zipped { "test.zip" } else { "test.tar" }.into();
    s.manifest.archive_sha256 = sha::hex(&sha::digest(bytes));
    s.manifest.archive_size = Some(bytes.len() as u64);
    s.manifest.archive_dir = top.map(str::to_string);
    s.manifest.url = Some(format!("{url}/{}", s.manifest.archive));
    s
}

/// The fetch of `s` into `d/home/downloads`, its messages and the last of its
/// progress; cancelled once more than `cancel` bytes are there.
fn get(s: &System, d: &Path, cancel: u64) -> (Result<PathBuf, Error>, Vec<String>, u64) {
    get_from(s, d, cancel, Server::Plain)
}

/// [`get`] from `server`.
fn get_from(
    s: &System,
    d: &Path,
    cancel: u64,
    server: Server,
) -> (Result<PathBuf, Error>, Vec<String>, u64) {
    let mut said = Vec::new();
    let last = Cell::new(0);
    let r = fetch_with(
        s,
        &d.join("home/downloads"),
        &mut Caller {
            version: VERSION,
            cancelled: &|| last.get() > cancel,
            progress: &mut |done, all| {
                assert!(done <= all);
                last.set(done);
            },
            out: &mut |m| said.push(m.to_string()),
        },
        server,
    );
    (r, said, last.get())
}

/// The names in `d/home/downloads`; none where it is not there.
fn left(d: &Path) -> Option<Vec<String>> {
    let rd = std::fs::read_dir(d.join("home/downloads")).ok()?;
    let mut names: Vec<String> = rd
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    Some(names)
}

/// A zip and a tar, with a directory of their own and without: the files
/// the system names, and only those, each without the archive's mode; the
/// CPC is made of them without a release directory; a second fetch is
/// refused.
#[test]
fn a_release_fetched_and_placed() {
    for (zipped, top) in [(true, None), (true, Some("TEST")), (false, Some("TEST"))] {
        let d = scratch(&format!("fetch-{zipped}-{}", top.is_some()));
        test_system(&d);
        let prefix = top.map_or(String::new(), |t| format!("{t}/"));
        let bytes = archive(&d, zipped, &prefix, false);
        // By a redirect, as GitHub's.
        let (url, server) = serve(vec![
            b"HTTP/1.1 302 Found\r\nLocation: /elsewhere\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                .to_vec(),
            ok(&bytes),
        ]);
        let s = with_archive(&d, &bytes, zipped, top, &url);
        // What a killed fetch left is written over.
        std::fs::create_dir_all(d.join("home/downloads/.test-1.new/DASD")).unwrap();
        std::fs::write(d.join("home/downloads/.test-1.new/DASD/a.3350"), "part").unwrap();
        std::fs::write(
            d.join("home/downloads/.test-1.part"),
            vec![7; bytes.len() + 99],
        )
        .unwrap();
        let (got, said, progress) = get(&s, &d, u64::MAX);
        let dir = got.unwrap();
        assert_eq!(progress, bytes.len() as u64);
        assert_eq!(dir, d.join("home/downloads/test-1"));
        assert_eq!(
            fetch::fetched(&s, &d.join("home/downloads")),
            Some(dir.clone())
        );
        assert_eq!(left(&d).unwrap(), ["test-1"]);
        assert_eq!(ids(&said), ["FE0830I", "FE0830I"]);
        assert!(said[0].contains("test: fetching test."), "{}", said[0]);
        assert!(
            said[1].contains("may be removed once the bases are placed"),
            "{}",
            said[1]
        );
        let requests = server.join().unwrap();
        assert!(requests[1].starts_with("GET /elsewhere "));
        for r in &requests {
            let r = r.to_lowercase();
            assert!(
                r.contains(&format!("user-agent: ferrite/{VERSION}\n")),
                "{r}"
            );
        }
        let mut names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        names.extend(
            std::fs::read_dir(dir.join("DASD"))
                .unwrap()
                .map(|e| e.unwrap().file_name()),
        );
        names.sort();
        assert_eq!(names, ["DASD", "a.3350", "b.3350"]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join("DASD/a.3350"))
                .unwrap()
                .permissions();
            assert_eq!(mode.mode() & 0o7111, 0);
        }
        // Fetched once: no server is asked again.
        let (again, _, _) = get(&s, &d, u64::MAX);
        assert_eq!(again.unwrap_err(), Error::There(dir.clone()));
        // The CPC without a release directory.
        let (cpc, said) = new_in(Some(&s), &d, "ONE", false, None);
        cpc.unwrap();
        let from = slashes(&dir.join("DASD/a.3350").display().to_string());
        assert!(said.iter().any(|m| slashes(m).contains(&from)), "{said:?}");
        remove(&d);
    }
}

/// What fails leaves nothing, not the downloads' directory either where
/// the fetch made it: an archive changed under its name, longer, shorter
/// or cut off; a status; a file that is not the system's; one not there;
/// a cancel.
#[test]
fn a_fetch_that_fails_leaves_nothing() {
    let d = scratch("fetch-fails");
    test_system(&d);
    let good = archive(&d, true, "", false);
    let mut changed = good.clone();
    changed[40] ^= 1;
    let mut longer = good.clone();
    longer.push(0);
    let unsized_ = |body: &[u8]| {
        let mut a = b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_vec();
        a.extend(body);
        a
    };
    let mut cut = ok(&good);
    cut.truncate(cut.len() - 100);
    let cases: Vec<(&str, Vec<u8>, &str)> = vec![
        ("changed", ok(&changed), "SHA-256 "),
        ("longer", ok(&longer), "another archive than the system's"),
        ("longer, no length", unsized_(&longer), "more than "),
        (
            "shorter, no length",
            unsized_(&good[..500]),
            "ended after 500 of ",
        ),
        ("cut off", cut, "fetch it again from the start"),
        (
            "status",
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
            "404",
        ),
    ];
    for (what, answer, says) in cases {
        let (url, server) = serve(vec![answer]);
        let s = with_archive(&d, &good, true, None, &url);
        let (got, _, _) = get(&s, &d, u64::MAX);
        let Err(Error::Failed(e)) = got else {
            panic!("{what}: {got:?}");
        };
        assert!(e.contains(says), "{what}: {e}");
        assert_eq!(left(&d), None, "{what}");
        server.join().unwrap();
    }
    // The archive as the system names it, its files not.
    for zipped in [true, false] {
        for (bytes, top, says) in [
            (
                archive(&d, zipped, "", true),
                None,
                "DASD/a.3350 in the archive: ",
            ),
            (archive(&d, zipped, "", false), Some("TEST"), "TEST/DASD/"),
        ] {
            let (url, server) = serve(vec![ok(&bytes)]);
            let s = with_archive(&d, &bytes, zipped, top, &url);
            let e = get(&s, &d, u64::MAX).0.unwrap_err().to_string();
            assert!(e.contains(says), "{e}");
            assert_eq!(left(&d), None);
            server.join().unwrap();
        }
    }
    // Cancelled before it asks a server (none answers), and at its end.
    let s = with_archive(&d, &good, true, None, "http://127.0.0.1:1");
    let mut out = |_| {};
    let r = fetch_with(
        &s,
        &d.join("home/downloads"),
        &mut Caller {
            version: VERSION,
            cancelled: &|| true,
            progress: &mut |_, _| {},
            out: &mut out,
        },
        Server::Plain,
    );
    assert_eq!(r.unwrap_err(), Error::Cancelled);
    assert_eq!(left(&d), None);
    let (url, server) = serve(vec![ok(&good)]);
    let s = with_archive(&d, &good, true, None, &url);
    assert_eq!(get(&s, &d, 0).0.unwrap_err(), Error::Cancelled);
    assert_eq!(left(&d), None);
    server.join().unwrap();
    // Without an address: the publisher's page.
    let e = get(&test_system(&d), &d, 0).0.unwrap_err();
    assert!(matches!(&e, Error::NotFetchable(t) if t.contains("https://example.invalid/")));
    remove(&d);
}

/// A second fetch of the release while one runs is refused, and the part
/// file of the first stays.
#[test]
fn one_fetch_at_a_time() {
    let d = scratch("fetch-busy");
    test_system(&d);
    let good = archive(&d, true, "", false);
    let s = with_archive(&d, &good, true, None, "http://127.0.0.1:1");
    std::fs::create_dir_all(d.join("home/downloads")).unwrap();
    let part = std::fs::File::create(d.join("home/downloads/.test-1.part")).unwrap();
    part.try_lock().unwrap();
    assert!(matches!(get(&s, &d, u64::MAX).0, Err(Error::Busy(_))));
    assert_eq!(left(&d).unwrap(), [".test-1.part"]);
    drop(part);
    remove(&d);
}

/// The lock is the lock of the file that has the name: one that the fetch
/// before removed under a waiting one is not taken for it.
#[test]
fn the_part_file_locked_is_the_one_named() {
    let d = scratch("fetch-part");
    let path = d.join(".test-1.part");
    let first = locked(&path, "busy").unwrap();
    assert!(names(&path, &first).unwrap());
    assert!(matches!(locked(&path, "busy"), Err(Error::Busy(_))));
    #[cfg(unix)]
    {
        // The first fetch ends; what was opened before that names nothing.
        std::fs::remove_file(&path).unwrap();
        assert!(!names(&path, &first).unwrap());
        let second = locked(&path, "busy").unwrap();
        assert!(!names(&path, &first).unwrap());
        assert!(names(&path, &second).unwrap());
    }
    drop(first);
    remove(&d);
}

/// Nothing is written through a link in the part file's place, whether it
/// leads to a file or nowhere, nor is a directory there taken.
#[test]
fn a_part_file_is_a_plain_file() {
    let d = scratch("fetch-link");
    test_system(&d);
    let good = archive(&d, true, "", false);
    let s = with_archive(&d, &good, true, None, "http://127.0.0.1:1");
    let part = d.join("home/downloads/.test-1.part");
    std::fs::create_dir_all(&part).unwrap();
    let refused = |what: &str| {
        let e = get(&s, &d, u64::MAX).0.unwrap_err().to_string();
        assert!(e.contains("not a plain file"), "{what}: {e}");
    };
    refused("a directory");
    std::fs::remove_dir(&part).unwrap();
    #[cfg(unix)]
    {
        let theirs = d.join("theirs");
        std::fs::write(&theirs, "theirs").unwrap();
        std::os::unix::fs::symlink(&theirs, &part).unwrap();
        refused("a link to a file");
        assert_eq!(std::fs::read(&theirs).unwrap(), b"theirs");
        std::fs::remove_file(&theirs).unwrap();
        refused("a link to nothing");
        assert!(!theirs.exists());
    }
    remove(&d);
}

/// A cancel ends the fetch at once where the server takes the connection
/// and says nothing.
#[test]
fn a_silent_server_does_not_hold_a_cancel() {
    let d = scratch("fetch-silent");
    test_system(&d);
    let good = archive(&d, true, "", false);
    // The host takes the connection; nobody answers it.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let s = with_archive(&d, &good, true, None, &url);
    let begin = Instant::now();
    let r = fetch_with(
        &s,
        &d.join("home/downloads"),
        &mut Caller {
            version: VERSION,
            cancelled: &|| begin.elapsed() > Duration::from_millis(300),
            progress: &mut |_, _| {},
            out: &mut |_| {},
        },
        Server::Plain,
    );
    assert_eq!(r.unwrap_err(), Error::Cancelled);
    assert!(begin.elapsed() < Duration::from_secs(20));
    assert_eq!(left(&d), None);
    remove(&d);
}

/// A server that sends a little now and then is too slow; one that sends
/// a MiB a minute is not.
#[test]
fn a_fetch_has_a_least_pace() {
    let t = Instant::now();
    let at = |s: u64| t + Duration::from_secs(s);
    let mut trickle = Pace::new(t);
    assert!((1..60).all(|s| !trickle.slow(1000, at(s))));
    assert!(trickle.slow(1000, at(60)));
    let mut enough = Pace::new(t);
    for minute in 0..3 {
        assert!(!enough.slow(1 << 20, at(minute * 60 + 1)));
        assert!(!enough.slow(0, at(minute * 60 + 60)));
    }
    assert!(!enough.slow(0, at(239)));
    assert!(enough.slow(0, at(240)));
}

/// A server like [`serve`]'s over TLS, with the certificate of `tls/`.
fn serve_tls(answers: Vec<Vec<u8>>) -> (String, std::thread::JoinHandle<usize>) {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    let cert = CertificateDer::from_pem_slice(include_bytes!("tls/leaf.pem")).unwrap();
    let key = PrivateKeyDer::from_pem_slice(include_bytes!("tls/key.pem")).unwrap();
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)
        .unwrap();
    let config = Arc::new(config);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = format!("https://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let mut answered = 0;
        for answer in answers {
            let (stream, _) = listener.accept().unwrap();
            let connection = rustls::ServerConnection::new(Arc::clone(&config)).unwrap();
            let mut tls = rustls::StreamOwned::new(connection, stream);
            let mut request = Vec::new();
            let mut byte = [0];
            while !request.ends_with(b"\r\n\r\n") && matches!(tls.read(&mut byte), Ok(1)) {
                request.push(byte[0]);
            }
            if request.is_empty() {
                continue;
            }
            answered += 1;
            let _ = tls.write_all(&answer);
            tls.conn.send_close_notify();
            let _ = tls.flush();
        }
        answered
    });
    (at, server)
}

/// Over TLS: a certificate by an authority that is trusted, and no other;
/// a redirect to HTTPS is followed, one to plain HTTP is not, and nobody
/// is asked there.
#[test]
fn a_redirect_stays_on_https() {
    use rustls::pki_types::CertificateDer;
    use rustls::pki_types::pem::PemObject;
    let d = scratch("fetch-tls");
    test_system(&d);
    let good = archive(&d, true, "", false);
    let ca = CertificateDer::from_pem_slice(include_bytes!("tls/ca.pem")).unwrap();
    let ours = Server::Root(ca.to_vec());
    let to = |location: &str| {
        format!(
            "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .into_bytes()
    };
    // To plain HTTP.
    let plain = TcpListener::bind("127.0.0.1:0").unwrap();
    plain.set_nonblocking(true).unwrap();
    let elsewhere = format!("http://{}/test.zip", plain.local_addr().unwrap());
    let (url, server) = serve_tls(vec![to(&elsewhere)]);
    let s = with_archive(&d, &good, true, None, &url);
    let e = get_from(&s, &d, u64::MAX, ours.clone()).0.unwrap_err();
    assert!(e.to_string().to_lowercase().contains("https"), "{e}");
    assert_eq!(server.join().unwrap(), 1);
    assert!(plain.accept().is_err(), "asked over plain HTTP");
    assert_eq!(left(&d), None);
    // An authority the host does not trust.
    let (url, server) = serve_tls(vec![ok(&good)]);
    let s = with_archive(&d, &good, true, None, &url);
    let other = CertificateDer::from_pem_slice(include_bytes!("tls/leaf.pem")).unwrap();
    let e = get_from(&s, &d, u64::MAX, Server::Root(other.to_vec())).0;
    assert!(matches!(e, Err(Error::Failed(_))), "{e:?}");
    assert_eq!(server.join().unwrap(), 0);
    // To HTTPS.
    let (url, server) = serve_tls(vec![to("/elsewhere"), ok(&good)]);
    let s = with_archive(&d, &good, true, None, &url);
    get_from(&s, &d, u64::MAX, ours).0.unwrap();
    assert_eq!(server.join().unwrap(), 2);
    remove(&d);
}

/// A release or bases larger than the disk are refused before a server is
/// asked or anything is written, with what is needed and what is free.
#[test]
fn a_disk_with_too_little_room() {
    let d = scratch("fetch-room");
    test_system(&d);
    let good = archive(&d, true, "", false);
    let mut s = with_archive(&d, &good, true, None, "http://127.0.0.1:1");
    let unpacked = fetch::unpacked(&s);
    s.manifest.archive_size = Some((1 << 60) - unpacked);
    let downloads = d.join("home/downloads");
    let needs = |mib: u64| {
        format!(
            "{}: the release of test needs {mib} MiB, and ",
            downloads.display()
        )
    };
    let e = fetch::room(&s, &downloads).unwrap_err();
    assert!(e.starts_with(&needs(1 << 40)), "{e}");
    let (got, said, _) = get(&s, &d, u64::MAX);
    let e = got.unwrap_err().to_string();
    assert!(e.starts_with(&needs(1 << 40)), "{e}");
    assert!(e.ends_with("free there; nothing is written"), "{e}");
    assert!(said.is_empty(), "{said:?}");
    assert_eq!(left(&d), None);
    // What a killed fetch left is room for the next, and goes even so.
    std::fs::create_dir_all(downloads.join(".test-1.new/DASD")).unwrap();
    for file in [".test-1.part", ".test-1.new/DASD/a.3350"] {
        std::fs::write(downloads.join(file), vec![7; 1 << 20]).unwrap();
    }
    let e = fetch::room(&s, &downloads).unwrap_err();
    assert!(e.starts_with(&needs((1 << 40) - 2)), "{e}");
    get(&s, &d, u64::MAX).0.unwrap_err();
    assert_eq!(left(&d).unwrap(), Vec::<String>::new());

    // The bases: before the release is asked for.
    let mut s = test_system(&d);
    s.manifest.files[0].form = Form::Cckd;
    s.manifest.files[0].size = 1 << 60;
    let mut fetch = |_: &System, _: &Path, _: &Path| panic!("asked for the release");
    let home = d.join("home");
    let roots = crate::storage::Roots::default();
    let e = crate::place::place_bases(&s, None, &home, &roots, None, &mut fetch, &mut |_| ());
    let e = e.unwrap_err();
    let place = format!(
        "{}: placing the bases of test needs ",
        home.join("media").display()
    );
    assert!(e.starts_with(&place), "{e}");
    assert!(!home.join("media").exists());
    // Those of an image's own (`--standalone`) on the disk of its CPC.
    let (cpcs, to) = (home.join("cpcs"), home.join("cpcs/ONE/images/TEST1/bases"));
    let own = crate::place::Own::new(&cpcs, "ONE", to.clone()).unwrap();
    let e = crate::place::place_bases(&s, None, &home, &roots, Some(&own), &mut fetch, &mut |_| ());
    let place = format!("{}: placing the bases of test needs ", to.display());
    let e = e.unwrap_err();
    assert!(e.starts_with(&place), "{e}");
    drop(own);
    assert!(!cpcs.exists());
    remove(&d);
}

/// With the bases on the same disk, what is unpacked and the bases copied
/// from it need room together, once the archive is gone: refused before
/// the download, though each alone fits.
#[test]
fn a_disk_with_room_for_the_release_or_the_bases() {
    let d = scratch("fetch-both");
    let mut s = test_system(&d);
    let spare = space::free(&d).unwrap().saturating_sub(space::RESERVE);
    for f in &mut s.manifest.files {
        f.size = 0;
    }
    s.manifest.files[0].form = Form::Cckd;
    s.manifest.files[0].size = spare / 4 * 3;
    s.manifest.archive_size = Some(1);
    let (downloads, bases) = (d.join("home/downloads"), d.join("home/media"));
    fetch::room(&s, &downloads).unwrap();
    crate::place::room(&s, &bases).unwrap();
    let e = crate::place::room_to_fetch(&s, &downloads, &bases).unwrap_err();
    let start = format!(
        "{}: the release of test with its bases, {} MiB of them, needs {} MiB, and 1024 MiB ",
        downloads.display(),
        space::mib(spare / 4 * 3),
        space::mib(spare / 4 * 3 * 2)
    );
    assert!(e.starts_with(&start), "{e}");
    // The base is there: only the release needs room.
    let base = bases.join(s.base_name()).join(&s.manifest.files[0].path);
    std::fs::create_dir_all(base.parent().unwrap()).unwrap();
    std::fs::write(&base, "").unwrap();
    crate::place::room_to_fetch(&s, &downloads, &bases).unwrap();
    remove(&d);
}

/// HTTPS only: `fetch` itself refuses the test's server before it asks
/// it.
#[test]
fn https_only() {
    let d = scratch("fetch-https");
    test_system(&d);
    let good = archive(&d, true, "", false);
    let s = with_archive(&d, &good, true, None, "http://127.0.0.1:1");
    let e = fetch::fetch(
        &s,
        &d.join("home/downloads"),
        &mut Caller {
            version: VERSION,
            cancelled: &|| false,
            progress: &mut |_, _| {},
            out: &mut |_| {},
        },
    )
    .unwrap_err()
    .to_string();
    assert!(e.to_lowercase().contains("https"), "{e}");
    remove(&d);
}

/// The release is asked for only where a base of it is not placed and no
/// directory of it is known.
#[test]
fn a_release_is_asked_for_when_needed() {
    let d = scratch("fetch-asked");
    let s = test_system(&d);
    let asked = Cell::new(0);
    let make = |name: &str, give: bool| {
        let req = NewRequest {
            name: name.into(),
            release: None,
            dir: None,
            home: d.join("home"),
            settings: None,
            version: VERSION.into(),
            image: None,
            ports: Default::default(),
            standalone: false,
        };
        let mut fetch = |_: &System, downloads: &Path, bases: &Path| {
            asked.set(asked.get() + 1);
            assert_eq!(downloads, d.join("home/downloads"));
            assert_eq!(bases, d.join("home/media"));
            Ok(give.then(|| d.join("release")))
        };
        new_cpc(&test_template(), Some(&s), &req, &mut fetch, &mut |_| {})
    };
    let e = make("ONE", false).unwrap_err();
    assert!(e.contains("not placed yet"), "{e}");
    assert!(!e.contains("--fetch"), "{e}");
    assert_eq!(asked.get(), 1);
    make("ONE", true).unwrap();
    assert_eq!(asked.get(), 2);
    // Every base placed: not asked.
    make("TWO", false).unwrap();
    assert_eq!(asked.get(), 2);
    // A base that has changed is told of before the other is asked for.
    let base = |name: &str| d.join("home/media/test-1/DASD").join(name);
    let write = |p: &Path, f: &dyn Fn(&Path)| {
        let mut mode = std::fs::metadata(p).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        mode.set_readonly(false);
        std::fs::set_permissions(p, mode).unwrap();
        f(p);
    };
    write(&base("a.3350"), &|p| std::fs::remove_file(p).unwrap());
    write(&base("b.3350"), &|p| std::fs::write(p, "changed").unwrap());
    let e = make("THREE", true).unwrap_err();
    assert!(e.contains("the base has changed"), "{e}");
    assert_eq!(asked.get(), 2);
    remove(&d);
}

/// `url` and `archive_size` come together, the address is HTTPS and has
/// no user in it, the archive is one Ferrite unpacks; each built-in system
/// names them.
#[test]
fn the_address_of_a_release() {
    let d = scratch("fetch-manifest");
    let text = test_manifest(&d, "", "cpus = { min = 1 }\nstorage = { min = 1 }");
    let parse = |extra: &str| {
        let text = text.replacen("unpacks_to", &format!("{extra}\nunpacks_to"), 1);
        System::parse(&text, test_system_files(), Source::BuiltIn)
    };
    let url = "url = \"https://example.invalid/x/test.tar\"";
    let s = parse(&format!("{url}\narchive_size = 9\narchive_dir = \"TEST\"")).unwrap();
    assert!(fetch::fetchable(&s));
    assert_eq!(fetch::host(&s), Some("example.invalid"));
    for bad in [
        url,
        "archive_size = 9",
        "url = \"http://example.invalid/test.tar\"\narchive_size = 9",
        "url = \"https:///test.tar\"\narchive_size = 9",
        "url = \"https://me:pw@example.invalid/test.tar\"\narchive_size = 9",
        "url = \"https://example.invalid/a b\"\narchive_size = 9",
        "url = \"https://example.invalid/test.tar\"\narchive_size = 0",
        "archive_dir = \"../x\"",
    ] {
        assert!(parse(bad).is_err(), "{bad}");
    }
    let other = parse(&format!("{url}\narchive_size = 9"))
        .map(|_| text.replace("test.tar", "test.7z"))
        .unwrap();
    let other = other.replacen(
        "unpacks_to",
        &format!("{url}\narchive_size = 9\nunpacks_to"),
        1,
    );
    let e = System::parse(&other, test_system_files(), Source::BuiltIn).unwrap_err();
    assert!(e.contains(".zip or a .tar"), "{e}");
    for s in catalogue::built_in_systems().unwrap() {
        assert!(fetch::fetchable(&s), "{}", s.manifest.system);
        // The directory it unpacks to is its own, or the user's.
        if let Some(dir) = &s.manifest.archive_dir {
            assert_eq!(dir, &s.manifest.unpacks_to);
        }
    }
    remove(&d);
}

/// A system from someone else: its version names directories, and its
/// texts are shown on the terminal that asks before a download.
#[test]
fn a_system_names_no_directory_and_forges_no_text() {
    let d = scratch("fetch-forged");
    let text = test_manifest(&d, "", "cpus = { min = 1 }\nstorage = { min = 1 }");
    let with = |key: &str, value: &str| {
        let line = text
            .lines()
            .find(|l| l.starts_with(&format!("{key} = ")))
            .unwrap_or_else(|| panic!("no {key}"));
        let text = text.replacen(line, &format!("{key} = \"{value}\""), 1);
        System::parse(&text, test_system_files(), Source::BuiltIn)
    };
    for good in ["1", "4.1.2", "update-6", "1.8+sp_2"] {
        assert_eq!(with("version", good).unwrap().manifest.version, good);
    }
    for bad in [
        "",
        "..",
        "1.",
        "1/../../../evil",
        "1\\\\..",
        "a b",
        "1:x",
        "\u{e9}",
        "123456789012345678901234567890123",
    ] {
        let e = with("version", bad).unwrap_err();
        assert!(e.contains("version"), "{bad}: {e}");
    }
    // Nor a file that Windows takes for a device.
    for bad in ["NUL", "DASD/com1.3350", "aux/a.3350"] {
        assert!(crate::files::relative(bad).is_err(), "{bad}");
    }
    for key in ["title", "publisher", "page", "archive", "unpacks_to"] {
        with(key, "J\u{fc}rgen's").unwrap();
        for bad in ["\\u001b[2K\\rx", "a\\nb", "a\\u202Eb", "a\\u009Bb"] {
            let e = with(key, bad).unwrap_err();
            assert!(e.contains("the character U+"), "{key}: {e}");
            assert!(!e.contains('\u{1b}'), "{key}: {e:?}");
        }
    }
    // Nor does an error quote one: a key that there is not, and a line
    // that is no TOML.
    for (line, there) in [
        ("\"\\u001b[2Kx\" = 1\n", "the character U+001B"),
        ("# \u{1b}[2Kx\n", "# U+001B[2Kx"),
    ] {
        let text = format!("{line}{text}");
        let e = System::parse(&text, test_system_files(), Source::BuiltIn).unwrap_err();
        assert!(e.contains(there), "{e:?}");
        assert!(!e.contains('\u{1b}'), "{e:?}");
    }
    remove(&d);
}

/// TLS is rustls with ring: no aws-lc in the binary (D247), nor OpenSSL.
#[test]
fn the_lock_has_ring_alone() {
    let mut lock = String::new();
    std::fs::File::open(concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.lock"))
        .unwrap()
        .read_to_string(&mut lock)
        .unwrap();
    assert!(lock.contains("name = \"ring\""));
    for name in [
        "aws-lc-rs",
        "aws-lc-sys",
        "openssl",
        "openssl-sys",
        "native-tls",
    ] {
        assert!(!lock.contains(&format!("name = \"{name}\"")), "{name}");
    }
}

#[test]
fn a_host_without_certificates_is_told_so() {
    let said =
        refusal("rustls: unexpected error: No CA certificates were loaded from the system".into());
    assert!(
        said.starts_with("this host has no CA certificates"),
        "{said}"
    );
    assert!(
        said.contains("ca-certificates") && !said.contains("rustls"),
        "{said}"
    );
    assert_eq!(refusal("host not found".into()), "host not found");
}
