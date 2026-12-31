//! `facilities` in `cpc.toml` (D56): without it the standard facilities;
//! the optional assists for MVS install, the ones a facility requires
//! with it (FE0108I), the members of one too, with a warning for each
//! member that is not modelled (FE0109W); an unknown facility,
//! one that is not modelled, and the removal of one that Ferrite cannot
//! do without stop the power-on reset.

#[path = "common/scratch.rs"]
mod scratch;

use scratch::Scratch;
use std::path::Path;

use ferrite::power_on_reset;
use ferrite_se::config::CpcDirectory;

/// A CPC directory with one CPU, a card reader at 00C and the line
/// `facilities` (none if empty) in `cpc.toml`.
fn cpc(name: &str, facilities: &str) -> (Scratch, CpcDirectory) {
    sized(name, 1, facilities)
}

/// [`cpc`] with `storage` MiB.
fn sized(name: &str, storage: u32, facilities: &str) -> (Scratch, CpcDirectory) {
    let d = Scratch::new(&format!("facilities-{name}"));
    std::fs::create_dir_all(d.join("iocds")).unwrap();
    std::fs::write(
        d.join("cpc.toml"),
        format!(
            "name = \"FACILITIES\"\nmodel = \"3033\"\nstorage = {storage}\n{facilities}\n\n\
             [tn3270]\nport = 0\nbind = \"127.0.0.1\"\n"
        ),
    )
    .unwrap();
    std::fs::write(d.join("emio.toml"), "").unwrap();
    let cu = |head: &str, tail: &str| format!("{head:<71}X\n{:15}{tail}\n", "");
    let iocp = [
        "         ID    MSG1='FACILITIES'\n".to_string(),
        "         CHPID PATH=((00,0,0)),TYPE=BY\n".to_string(),
        cu(
            "         CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,",
            "UNITADD=((0C,1))",
        ),
        "         IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000\n".to_string(),
    ]
    .concat();
    std::fs::write(d.join("iocds/A0.iocp"), iocp).unwrap();
    let dir = CpcDirectory::open(Path::new(&d)).unwrap();
    (d, dir)
}

fn reset(name: &str, facilities: &str) -> Result<(), String> {
    notes(name, facilities).map(drop)
}

/// The messages of the power-on reset.
fn notes(name: &str, facilities: &str) -> Result<Vec<String>, String> {
    notes_sized(name, 1, facilities)
}

/// [`notes`] with `storage` MiB. The new directory's slot is built at
/// the power-on reset (D223); its FE0116I is not a facility's note and is
/// left out.
fn notes_sized(name: &str, storage: u32, facilities: &str) -> Result<Vec<String>, String> {
    let (d, dir) = sized(name, storage, facilities);
    let r = power_on_reset(&dir, "default", std::sync::mpsc::channel().0).map(|on| {
        on.notes
            .iter()
            .map(|m| m.to_string())
            .filter(|m| !m.starts_with("FE0116I "))
            .collect()
    });
    let _ = std::fs::remove_dir_all(d);
    r
}

#[test]
fn an_installed_facility_with_limits_says_so() {
    // Without the assists, nothing; with them, a line for each facility
    // with limits: the 3033 extension's page-fault assist. The assists
    // themselves have none since their complete forms ran with MVS/SP on
    // two CPUs.
    assert_eq!(notes("plain", "").unwrap(), Vec::<String>::new());
    let lines = notes(
        "limits",
        "facilities = [\"mvs-assists\", \"mvs-assists-3033x\"]",
    )
    .unwrap();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(
        lines[0],
        "FE0107I facility mvs-assists-3033x: the page-fault assist, which belongs to it, is not \
         done: MVS resolves every page fault itself"
    );
    // The CP assist names the CP it is for, as the wrong one can damage
    // storage (D272).
    let lines = notes(
        "cp",
        "facilities = [\"vm-assist\", \"vm-timer-assist\", \"cp-assist\", \"expanded-vm-assist\"]",
    )
    .unwrap();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with(
            "FE0107I facility cp-assist: it is for the CP of VM/370 only, a CP of the VM/SP line \
             (VM/SP, VM/ESA 370) takes cp-assist-vmsp in its place"
        ),
        "{lines:?}"
    );
}

/// `multiprocessing` has no limits since the check-stop state and the
/// malfunction alert are built (D118): nothing is told, with one CPU
/// or with two.
#[test]
fn multiprocessing_has_no_limits() {
    assert_eq!(notes("one-cpu", "cpus = 1").unwrap(), Vec::<String>::new());
    assert_eq!(notes("two-cpus", "cpus = 2").unwrap(), Vec::<String>::new());
}

#[test]
fn a_facility_brings_the_optional_ones_it_requires() {
    // The extension alone: the twelve with it, said so, then the limits
    // of the extension; the twelve have none.
    let lines = notes("with", "facilities = [\"mvs-assists-3033x\"]").unwrap();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(
        lines[0],
        "FE0108I facility mvs-assists-3033x requires mvs-assists: installed with it"
    );
    assert!(lines[1].starts_with("FE0107I facility mvs-assists-3033x:"));
}

#[test]
fn one_name_for_hercules_extension_installs_what_is_built_and_names_the_rest() {
    // The members that are built, said so; the others, each with a
    // warning; then what the name does not cover yet.
    let lines = notes("x370", "facilities = [\"hercules-370-extension\"]").unwrap();
    assert_eq!(
        lines[..40],
        [
            "FE0108I facility hercules-370-extension includes immediate-and-relative: \
             installed with it",
            "FE0108I facility hercules-370-extension includes n3-instructions: \
             installed with it",
            "FE0108I facility hercules-370-extension includes long-displacement: \
             installed with it",
            "FE0108I facility hercules-370-extension includes hercules-bsm-bassm: \
             installed with it",
            "FE0108I facility hercules-370-extension includes hercules-cfc-upt: \
             installed with it",
            "FE0108I facility hercules-370-extension includes hercules-cuse: \
             installed with it",
            "FE0108I facility hercules-370-extension includes hercules-halfword-immediates: \
             installed with it",
            "FE0108I facility hercules-370-extension includes extended-immediate: \
             installed with it",
            "FE0108I facility hercules-370-extension includes general-instructions-extension: \
             installed with it",
            "FE0108I facility hercules-370-extension includes execute-extensions: \
             installed with it",
            "FE0108I facility hercules-370-extension includes distinct-operands: \
             installed with it",
            "FE0108I facility hercules-370-extension includes load-store-on-condition-1: \
             installed with it",
            "FE0108I facility hercules-370-extension includes interlocked-access-1: \
             installed with it",
            "FE0108I facility hercules-370-extension includes compare-and-swap-and-store: \
             installed with it",
            "FE0108I facility hercules-370-extension includes compare-and-move-extended: \
             installed with it",
            "FE0108I facility hercules-370-extension includes string-instruction: \
             installed with it",
            "FE0108I facility hercules-370-extension includes checksum: \
             installed with it",
            "FE0108I facility hercules-370-extension includes extended-translation-1: \
             installed with it",
            "FE0108I facility hercules-370-extension includes extended-translation-2: \
             installed with it",
            "FE0108I facility hercules-370-extension includes etf2-enhancement: \
             installed with it",
            "FE0108I facility hercules-370-extension includes extended-translation-3: \
             installed with it",
            "FE0108I facility hercules-370-extension includes parsing-enhancement: \
             installed with it",
            "FE0108I facility hercules-370-extension includes square-root: \
             installed with it",
            "FE0108I facility hercules-370-extension includes \
             basic-floating-point-extensions: installed with it",
            "FE0108I facility hercules-370-extension includes fps-sign-handling: \
             installed with it",
            "FE0108I facility hercules-370-extension includes \
             hfp-multiply-add-subtract: installed with it",
            "FE0108I facility hercules-370-extension includes \
             hfp-unnormalized-extensions: installed with it",
            "FE0108I facility hercules-370-extension includes hfp-extensions: \
             installed with it",
            "FE0108I facility hercules-370-extension includes binary-floating-point: \
             installed with it",
            "FE0108I facility hercules-370-extension includes \
             ieee-exception-simulation: installed with it",
            "FE0108I facility hercules-370-extension includes floating-point-extension: \
             installed with it",
            "FE0108I facility hercules-370-extension includes message-security-assist: \
             installed with it",
            "FE0108I facility hercules-370-extension includes msa-dea: installed with it",
            "FE0108I facility hercules-370-extension includes msa-extension-1: \
             installed with it",
            "FE0108I facility hercules-370-extension includes msa-extension-2: \
             installed with it",
            "FE0108I facility hercules-370-extension includes msa-extension-3: \
             installed with it",
            "FE0108I facility hercules-370-extension includes msa-extension-4: \
             installed with it",
            "FE0108I facility hercules-370-extension includes msa-extension-5: \
             installed with it",
            "FE0108I facility hercules-370-extension includes msa-extension-7: \
             installed with it",
            "FE0108I facility hercules-370-extension includes compression: \
             installed with it",
        ],
        "{lines:?}"
    );
    // What is installed and not whole says so, in the catalogue's order.
    assert_eq!(lines.len(), 50, "{lines:?}");
    for (line, starts) in lines[40..].iter().zip([
        "basic-floating-point-extensions: store status",
        "long-displacement: nineteen",
        "extended-immediate: seventeen",
        "general-instructions-extension: thirty-nine",
        "distinct-operands: its thirteen",
        "load-store-on-condition-1: its three",
        "interlocked-access-1: its six",
        "compare-and-swap-and-store: the function code 0",
        "floating-point-extension: the conversions",
        "hercules-370-extension: IUCV and MVCRL",
    ]) {
        let starts = format!("FE0107I facility {starts}");
        assert!(line.starts_with(&starts), "{starts}: {line}");
    }
    assert!(
        lines
            .iter()
            .all(|line| !line.contains("facility compression:"))
    );
    // The facilities by their own names: nothing to say.
    let lines = notes(
        "x370-own",
        "facilities = [\"immediate-and-relative\", \"hercules-ipm-dxr\", \"hercules-bsm-bassm\"]",
    )
    .unwrap();
    assert_eq!(lines, Vec::<String>::new());
}

#[test]
fn without_a_list_or_with_standard_facilities_the_reset_goes_on() {
    reset("none", "").unwrap();
    reset("empty", "facilities = []").unwrap();
    reset("standard", "facilities = [\"base\", \"floating-point\"]").unwrap();
    reset(
        "assists",
        "facilities = [\"mvs-assists\", \"mvs-assists-3033x\"]",
    )
    .unwrap();
}

#[test]
fn facilities_that_cannot_be_had_stop_the_reset() {
    for (name, list, expected) in [
        (
            "unknown",
            "facilities = [\"decimal-floating-point\"]",
            "cpc.toml: facilities: facility \"decimal-floating-point\" is not known (known: base, ",
        ),
        (
            "absent",
            "facilities = [\"direct-control\"]",
            "cpc.toml: facilities: facility \"direct-control\" is not modelled yet",
        ),
        // The facilities of Appendix D without instructions of their own
        // (D115): absent ones are not modelled, standard ones stay.
        (
            "absent-signals",
            "facilities = [\"external-signals\"]",
            "cpc.toml: facilities: facility \"external-signals\" is not modelled yet",
        ),
        (
            "absent-vector",
            "facilities = [\"vector\"]",
            "cpc.toml: facilities: facility \"vector\" is not modelled yet",
        ),
        (
            "segment-protection-removed",
            "facilities = [\"-segment-protection\"]",
            "cpc.toml: facilities: facility \"segment-protection\" cannot be removed",
        ),
        (
            "required-removed",
            "facilities = [\"mvs-assists-3033x\", \"-dual-address-space\"]",
            "cpc.toml: facilities: facility \"mvs-assists-3033x\" requires \
             \"dual-address-space\", which the configuration removes",
        ),
        (
            "removal",
            "facilities = [\"-translation\"]",
            "cpc.toml: facilities: facility \"translation\" cannot be removed",
        ),
    ] {
        let e = reset(name, list).unwrap_err();
        assert!(e.starts_with(expected), "{name}: {e}");
    }
}

/// The first lines of a report's entries: id, state and, with a CPC
/// directory, whether it is installed, then the name.
fn entries(report: &str) -> Vec<&str> {
    report
        .lines()
        .take_while(|l| !l.is_empty())
        .filter(|l| !l.starts_with(' '))
        .collect()
}

#[test]
fn ferrite_facilities_shows_the_catalogue_and_what_a_cpc_installs() {
    let all = ferrite::facilities_report(None).unwrap();
    // A line for each facility, in the catalogue's order; what installing
    // one asks for below it.
    let ids: Vec<&str> = entries(&all)
        .iter()
        .map(|l| l.split(' ').next().unwrap())
        .collect();
    let catalogue: Vec<&str> = ferrite_arch_s370::S370_FACILITIES
        .iter()
        .map(|f| f.id)
        .collect();
    assert_eq!(ids, catalogue);
    for expected in [
        "\nmvs-assists                        optional  Assists for MVS\n\
         mvs-assists-3033x                  optional  Assists for MVS, 3033 extension\n\
         \x20   requires: mvs-assists, dual-address-space\n",
        "\ncp-assist-vmsp                     optional  CP assist for the VM/SP line\n\
         \x20   requires: vm-timer-assist\n    not with: cp-assist\n",
        "\nvector                             absent    Vector\n",
        "\nstorage-key-instruction-extension  standard  Storage-key-instruction extensions\n",
        // A long list goes on under its first name.
        "\n    includes: immediate-and-relative, n3-instructions, long-displacement,\n\
         \x20             hercules-bsm-bassm, ",
        "\n              msa-extension-5, msa-extension-7, compression\n",
    ] {
        assert!(all.contains(expected), "{expected}:\n{all}");
    }
    assert!(
        all.ends_with("\n\nWhat each facility is: docs/reference/facilities.md\n"),
        "{all}"
    );
    // The virtual-machine extended-facility assist is part of
    // `mvs-assists` (D119), not an entry of its own.
    assert!(!all.contains("vm-extended-facility-assist"));
    // Neither the manuals' pages nor what the page says of each.
    for absent in ["GA22-", "used by", "limits"] {
        assert!(!all.contains(absent), "{absent}:\n{all}");
    }

    let (d, dir) = cpc(
        "report",
        "facilities = [\"mvs-assists-3033x\", \"-31-bit-idaws\"]",
    );
    let report = ferrite::facilities_report(Some(&dir)).unwrap();
    let _ = std::fs::remove_dir_all(d);
    assert_eq!(entries(&report).len(), catalogue.len());
    for expected in [
        "mvs-assists                        optional  installed      Assists for MVS\n\
         \x20   installed with: mvs-assists-3033x\n",
        "mvs-assists-3033x                  optional  installed      Assists for MVS, 3033 ",
        "\nbranch-and-save                    standard  installed      Branch and save\n",
        "\n31-bit-idaws                       standard  not installed  31-bit IDAWs\n",
        "\nvector                             absent    not installed  Vector\n",
    ] {
        assert!(report.contains(expected), "{expected}:\n{report}");
    }
}

#[test]
fn the_operator_hears_of_an_instruction_of_a_facility_not_installed() {
    let facility = |id: &str| {
        ferrite_arch_s370::S370_FACILITIES
            .iter()
            .copied()
            .find(|f| f.id == id)
            .unwrap()
    };
    let note = ferrite_arch_s370::NotInstalled {
        facility: facility("mvs-assists"),
        address: 0x0B_6C22,
        text: vec![0xE5, 0x09, 0x70, 0x24, 0x80, 0x88],
    };
    assert_eq!(
        ferrite::not_installed(0, 1, &note).to_string(),
        "FE0213I E509 7024 8088 at 0B6C22, an operation exception: an instruction of \
         mvs-assists (Assists for MVS), the optional facility, not installed: `facilities` \
         in cpc.toml installs it"
    );
    // READ DIRECT on CPU 1 of two.
    let note = ferrite_arch_s370::NotInstalled {
        facility: facility("direct-control"),
        address: 0x1000,
        text: vec![0x85, 0x01, 0x02, 0x00],
    };
    assert_eq!(
        ferrite::not_installed(1, 2, &note).to_string(),
        "FE0213I CPU 1: 8501 0200 at 001000, an operation exception: an instruction of \
         direct-control (Direct control), a facility Ferrite does not model yet"
    );
}

/// X'75': `[tcpip] bind` wants the facility tcpip and an IPv4
/// address.
#[test]
fn tcpip_bind_wants_the_facility_and_an_address() {
    let e = reset("tcpip1", "\n[tcpip]\nbind = \"127.0.0.1\"").unwrap_err();
    assert!(
        e.contains("[tcpip] bind, but the facility tcpip is not installed"),
        "{e}"
    );
    let e = reset(
        "tcpip2",
        "facilities = [\"tcpip\"]\n[tcpip]\nbind = \"localhost\"",
    )
    .unwrap_err();
    assert!(e.contains("\"localhost\" is not an IPv4 address"), "{e}");
    reset(
        "tcpip3",
        "facilities = [\"tcpip\"]\n[tcpip]\nbind = \"127.0.0.1\"",
    )
    .unwrap();
}

/// Dual address space is standard and removable, as it was an option of
/// the 3033, but not from a model that always had it.
#[test]
fn dual_address_space_is_removed_from_a_3033_and_not_from_a_4381() {
    const WITHOUT: &str = "facilities = [\"mvs-assists\", \"-dual-address-space\"]";
    let lines = notes("das-off", WITHOUT).unwrap();
    assert_eq!(
        lines,
        ["FE0112I facility dual-address-space removed: the machine is without it"]
    );
    let (d, _) = cpc("das-4381", WITHOUT);
    let file = d.join("cpc.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, text.replace("\"3033\"", "\"4381\"")).unwrap();
    let dir = CpcDirectory::open(Path::new(&d)).unwrap();
    let refused = "cpc.toml: facilities: facility \"dual-address-space\" cannot be removed \
                   from a 4381, which has it as standard";
    let reset = power_on_reset(&dir, "default", std::sync::mpsc::channel().0);
    assert_eq!(reset.err().unwrap(), refused);
    assert_eq!(ferrite::facilities_report(Some(&dir)).unwrap_err(), refused);
    let _ = std::fs::remove_dir_all(d);
}

/// Extended real addressing and the 31-bit IDAWs are standard and
/// removable (D137): removed, the power-on reset says so (FE0112I). The
/// storage is 1 to 64 MiB with extended real addressing, 16 MiB at most
/// without it (GA22-7000-10, pp. 1-1, 1-2).
#[test]
fn the_removable_facilities_and_the_storage() {
    assert_eq!(notes_sized("era-64", 64, "").unwrap(), Vec::<String>::new());
    let e = notes_sized("era-65", 65, "").unwrap_err();
    assert!(e.contains("storage must be 1 to 64 MiB"), "{e}");
    let lines = notes_sized(
        "era-off",
        16,
        "facilities = [\"-extended-real-addressing\", \"-31-bit-idaws\"]",
    )
    .unwrap();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[0].starts_with("FE0112I facility extended-real-addressing removed"));
    assert!(lines[1].starts_with("FE0112I facility 31-bit-idaws removed"));
    let e = notes_sized(
        "era-off-17",
        17,
        "facilities = [\"-extended-real-addressing\"]",
    )
    .unwrap_err();
    assert!(e.contains("storage must be 1 to 16 MiB"), "{e}");
}
