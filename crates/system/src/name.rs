//! The names of CPCs, images, templates and systems (D234, D247 Q5).

/// Whether `name` can name a CPC of `ferrite cpc new` (D234): the rule of
/// [`ferrite_media::name::cpc`].
pub fn cpc(name: &str) -> Result<(), String> {
    ferrite_media::name::cpc(name)
}

/// The image name `name` as an image has it (D247 Q5, H4): 1 to 8
/// letters A to Z and digits, the first a letter; lower case folded to
/// upper case. The one parse is `emio.toml`'s, which reads an entry's
/// `image` by it.
pub fn image(name: &str) -> Result<String, String> {
    ferrite_se::config::image_name(name)
}

/// Whether `version` can be a system's version: 1 to 32 letters, digits,
/// `.`, `_`, `+` and `-` of ASCII, not a dot at its end. With the
/// system's name it names directories, `<system>-<version>`, so that it
/// holds nothing that leads out of them on any host.
pub fn version(version: &str) -> Result<(), String> {
    let ok = (1..=32).contains(&version.len())
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '-'))
        && !version.ends_with('.');
    if ok {
        Ok(())
    } else {
        Err(format!(
            "{version:?}: a system's version is 1 to 32 letters, digits, ., _, + and -, not a \
             dot at its end"
        ))
    }
}

/// Whether `name` can name a template or a system: 1 to 32 lower-case
/// letters, digits and `-` of ASCII, the first a letter or a digit. It is
/// the directory's name in `cpc-templates/`, `cpc-systems/` and
/// `$FERRITE_HOME`, so that a name is the same on every host's file
/// system.
pub fn catalogue(name: &str) -> Result<(), String> {
    let ok = (1..=32).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if ok {
        Ok(())
    } else {
        Err(format!(
            "{name:?}: a template's or system's name is 1 to 32 lower-case letters, digits \
             and -, the first a letter or a digit"
        ))
    }
}
