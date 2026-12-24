//! A CPC directory's files from a template, with a system's volumes on
//! it as its image (D247 Q1, Q2, Q4, Q6).
//!
//! The template's files come with the CPC's name in `cpc.toml`, and the
//! directory `images/` of the CPC's images. A system put on it as the
//! image `<IMAGE>` ([`ImageFiles`]) adds:
//!
//! - in `emio.toml`, after the template's entries, one per volume: the
//!   image's name (`image`, which `ferrite image remove` goes by), the
//!   backend by the release file's form (`ckd` or `fba`), `path` the base
//!   in the shared media library, or with `--standalone` the image's own
//!   in `images/<IMAGE>/bases/`, `readonly = true`, and `shadow` the
//!   shadow files of the image's own in `images/<IMAGE>/dasd/`, named
//!   after the release file (`images/MVS1/dasd/mvsres_*.3350` for
//!   `DASD/mvsres.3350`, D133, D234), or under the storage root
//!   `volumes` where it is set ([`crate::storage`]), by its absolute path;
//! - its own files but the README (load profiles, scripts) at the CPC's
//!   level, where the Support Element reads them;
//! - `images/<IMAGE>/`: `image.toml`, the record of the system put on it
//!   ([`crate::image::ImageManifest`]), the system's README, and `dasd/`.

use crate::system::System;
use crate::template::Template;

/// `s` as the inside of a TOML basic string.
pub fn toml_inside(s: &str) -> String {
    let mut o = String::new();
    for c in s.chars() {
        match c {
            '\\' => o.push_str("\\\\"),
            '"' => o.push_str("\\\""),
            c if c.is_control() => o.push_str(&format!("\\u{:04X}", c as u32)),
            c => o.push(c),
        }
    }
    o
}

/// The directory of an image's shadow files, in the CPC directory.
pub fn image_dasd(image: &str) -> String {
    format!("{}/{image}/dasd", ferrite_se::config::IMAGES)
}

/// The directory of an image's bases of its own (`--standalone`), in the
/// CPC directory.
pub fn image_bases(image: &str) -> String {
    format!("{}/{image}/bases", ferrite_se::config::IMAGES)
}

/// The shadow files' name of the release file `file` for the image
/// `image` (D133): in `images/<IMAGE>/dasd/`, its name with `_*` before
/// its extension.
pub fn shadow(image: &str, file: &str) -> String {
    shadow_in(&image_dasd(image), file)
}

/// The shadow files' name of the release file `file` in the directory
/// `dasd`, as `emio.toml` names it ([`shadow`]).
pub fn shadow_in(dasd: &str, file: &str) -> String {
    let name = file.rsplit('/').next().unwrap_or(file);
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => format!("{dasd}/{stem}_*.{ext}"),
        _ => format!("{dasd}/{name}_*"),
    }
}

/// The `emio.toml` entries of the system's volumes as the image `image`'s,
/// their bases in the directory `base_ref`, their shadow files in `dasd`:
/// a comment that names them, then one table each.
pub fn volume_entries(system: &System, image: &str, base_ref: &str, dasd: &str) -> String {
    let m = &system.manifest;
    let mut out = format!(
        "\n# The image {image}: the volumes of {} {} (the system {}), each\n\
         # read from its read-only base in {}\n\
         # and written to shadow files of the image's own in {}/, so that\n\
         # removing them gives the volumes as released. `ferrite image remove\n\
         # {image}` takes the entries that name the image.\n",
        m.title,
        m.version,
        m.system,
        if base_ref == image_bases(image) {
            "the image's own directory"
        } else {
            "the shared media library"
        },
        dasd
    );
    for v in &m.volumes {
        let f = system.release_file(v);
        out.push_str(&format!(
            "[device.\"{}\"]\nimage = \"{image}\"\nbackend = \"{}\"\npath = \"{}/{}\"\nreadonly = true\n\
             shadow = \"{}\"\n",
            v.device,
            if f.form.fba() { "fba" } else { "ckd" },
            toml_inside(base_ref),
            toml_inside(&v.file),
            toml_inside(&shadow_in(dasd, &v.file))
        ));
    }
    out
}

/// What a system adds to a CPC directory as its image (Q4, Q6).
#[derive(Clone, Debug)]
pub struct ImageFiles {
    /// The image's name, folded to upper case.
    pub image: String,
    /// The entries of `emio.toml`, after the CPC's own.
    pub entries: String,
    /// The system's files at the CPC's level, by their paths in the CPC
    /// directory: its load profiles and scripts.
    pub cpc: Vec<(String, String)>,
    /// The image's own files, by their paths in the CPC directory: in
    /// `images/<IMAGE>/`, `image.toml` and the system's README.
    pub own: Vec<(String, String)>,
    /// The directories made in the CPC directory: `images/<IMAGE>/dasd`
    /// where it has volumes and the storage root `volumes` is not set.
    pub dirs: Vec<String>,
    /// The directory of the shadow files as `emio.toml` names it:
    /// `images/<IMAGE>/dasd`, or the absolute path under the storage root
    /// `volumes`.
    pub dasd: String,
    /// The directory of the shadow files under the storage root
    /// `volumes`, made outside the CPC directory, where it is set and the
    /// system has volumes.
    pub volumes: Option<std::path::PathBuf>,
}

/// The files of the system `system` as the image `image` of a CPC, its
/// bases in `base_ref`, its shadow files in `volumes` where the storage
/// root is set ([`crate::storage::Roots::volumes_of`]), else in
/// `images/<IMAGE>/dasd/`, put on by Ferrite `version`.
pub fn image_files(
    system: &System,
    image: &str,
    base_ref: &str,
    volumes: Option<&std::path::Path>,
    version: &str,
) -> ImageFiles {
    let dir = format!("{}/{image}", ferrite_se::config::IMAGES);
    let mut cpc = Vec::new();
    let mut own = Vec::new();
    for (p, t) in &system.files {
        if p == "README.md" {
            own.push((format!("{dir}/README.md"), t.clone()));
        } else {
            cpc.push((p.clone(), t.clone()));
        }
    }
    let has_volumes = !system.manifest.volumes.is_empty();
    let volumes = volumes.filter(|_| has_volumes).map(|v| v.to_path_buf());
    let dasd = match &volumes {
        Some(v) => v.to_string_lossy().into_owned(),
        None => image_dasd(image),
    };
    let mut manifest = crate::image::ImageManifest::of(
        system,
        image,
        version,
        cpc.iter().map(|(p, _)| p.clone()).collect(),
    );
    manifest.volumes = volumes.clone();
    own.insert(
        0,
        (
            format!("{dir}/{}", crate::image::MANIFEST),
            manifest.to_text(),
        ),
    );
    let dirs = if has_volumes && volumes.is_none() {
        vec![image_dasd(image)]
    } else {
        Vec::new()
    };
    ImageFiles {
        image: image.to_string(),
        entries: volume_entries(system, image, base_ref, &dasd),
        cpc,
        own,
        dirs,
        dasd,
        volumes,
    }
}

/// The print and punch files of the `emio.toml` among `files` moved under
/// `out`, the directory of the CPC under the storage root `output`
/// ([`crate::storage::Roots::output_of`]): each print or punch entry with
/// a relative path gets `<out>/<path>`, the rest of the file kept as
/// written. Returns the directories of the paths moved, relative, each
/// once, in their order.
pub fn output_to(
    files: &mut [(String, String)],
    out: &std::path::Path,
) -> Result<Vec<String>, String> {
    use ferrite_se::config::{Backend, Emio};
    let Some((_, text)) = files.iter_mut().find(|(p, _)| p == "emio.toml") else {
        return Ok(Vec::new());
    };
    let mut want: Emio = toml::from_str(text).map_err(|e| format!("emio.toml: {e}"))?;
    let mut moved: Vec<(String, String)> = Vec::new();
    let mut dirs: Vec<String> = Vec::new();
    for backend in want.device.values_mut() {
        let (Backend::PrintFile { path } | Backend::PunchFile { path, .. }) = backend else {
            continue;
        };
        if std::path::Path::new(path.as_str()).has_root() {
            continue;
        }
        let to = out.join(path.as_str()).to_string_lossy().into_owned();
        if !moved.iter().any(|(from, _)| from == path) {
            moved.push((path.clone(), to.clone()));
        }
        if let Some((d, _)) = path.rsplit_once('/')
            && !dirs.iter().any(|x| x == d)
        {
            dirs.push(d.to_string());
        }
        *path = to;
    }
    let mut new = text.clone();
    for (from, to) in &moved {
        new = new.replace(
            &format!("\"{}\"", toml_inside(from)),
            &format!("\"{}\"", toml_inside(to)),
        );
    }
    if toml::from_str::<Emio>(&new).ok().as_ref() != Some(&want) {
        return Err(format!(
            "emio.toml: its print and punch files cannot be moved under {} (the storage root \
             `output`): a path of theirs is also another key's value",
            out.display()
        ));
    }
    *text = new;
    Ok(dirs)
}

/// Names the directory `dumps` under the storage root `dumps` in the new
/// CPC's `cpc.toml` as `[diagnostics] dumps` (D247 Q6): the key added
/// under the template's `[diagnostics]`, or that table added at the end,
/// the rest of the text kept and the result checked by reading it. A
/// template that names its dumps itself keeps them (false).
pub fn dumps_to(files: &mut [(String, String)], dumps: &std::path::Path) -> Result<bool, String> {
    use ferrite_se::config::Cpc;
    let Some((_, text)) = files.iter_mut().find(|(p, _)| p == "cpc.toml") else {
        return Ok(false);
    };
    let mut want: Cpc = toml::from_str(text).map_err(|e| format!("cpc.toml: {e}"))?;
    if want.diagnostics.dumps.is_some() {
        return Ok(false);
    }
    let value = dumps.to_string_lossy().into_owned();
    let line = format!("dumps = \"{}\"\n", toml_inside(&value));
    want.diagnostics.dumps = Some(value);
    let mut new = String::with_capacity(text.len() + line.len() + 16);
    let mut added = false;
    for l in text.split_inclusive('\n') {
        new.push_str(l);
        if !added && l.trim_start().starts_with("[diagnostics]") {
            if !l.ends_with('\n') {
                new.push('\n');
            }
            new.push_str(&line);
            added = true;
        }
    }
    if !added {
        if !new.is_empty() && !new.ends_with('\n') {
            new.push('\n');
        }
        new.push_str("\n[diagnostics]\n");
        new.push_str(&line);
    }
    if toml::from_str::<Cpc>(&new).ok().as_ref() != Some(&want) {
        return Err(format!(
            "cpc.toml: its dumps cannot be named under {} (the storage root `dumps`): its \
             [diagnostics] is not a table of its own",
            dumps.display()
        ));
    }
    *text = new;
    Ok(true)
}

/// The directories made in a new CPC directory: the template's, `images/`,
/// and the image's.
pub fn directories(template: &Template, image: Option<&ImageFiles>) -> Vec<String> {
    let mut d = template.manifest.directories.clone();
    d.push(ferrite_se::config::IMAGES.into());
    if let Some(i) = image {
        d.extend(i.dirs.iter().cloned());
    }
    d
}

/// The CPC directory's files: the template's for the CPC `name`, with the
/// system `system` on it as the image of `image`'s files. Refused: a
/// volume's device that the template's `emio.toml` gives a host side
/// already, a system's file that is the template's too.
pub fn cpc_files(
    template: &Template,
    image: Option<(&System, &ImageFiles)>,
    name: &str,
) -> Result<Vec<(String, String)>, String> {
    let mut files = template.files_for(name);
    let Some((system, image)) = image else {
        return Ok(files);
    };
    let m = &system.manifest;
    if let Some(emio) = template.file("emio.toml") {
        let emio: ferrite_se::config::Emio =
            toml::from_str(emio).map_err(|e| format!("emio.toml: {e}"))?;
        let attached = emio.devices()?;
        for v in &m.volumes {
            if attached.contains_key(&v.device.0) {
                return Err(format!(
                    "template {}: device {} has a host side in emio.toml already; the system {} \
                     puts its volume {} there",
                    template.manifest.name, v.device, m.system, v.file
                ));
            }
        }
    }
    match files.iter_mut().find(|(p, _)| p == "emio.toml") {
        Some((_, t)) => *t = with_entries(t, &image.entries),
        None => files.push(("emio.toml".into(), with_entries("", &image.entries))),
    }
    for (p, t) in image.cpc.iter().chain(&image.own) {
        if files.iter().any(|(q, _)| q == p) {
            return Err(format!(
                "{p}: a file of the template {} and of the system {}",
                template.manifest.name, m.system
            ));
        }
        files.push((p.clone(), t.clone()));
    }
    Ok(files)
}

/// The text of `emio.toml` `text` with the image's entries `entries`
/// after its own.
pub fn with_entries(text: &str, entries: &str) -> String {
    if text.trim().is_empty() {
        return entries.trim_start().to_string();
    }
    let mut t = text.to_string();
    if !t.ends_with('\n') {
        t.push('\n');
    }
    t.push_str(entries);
    t
}
