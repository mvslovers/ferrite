//! Query strings: the operations' parameters, read strictly and written
//! for a client.

use crate::check::FieldError;
use crate::model::{MediaLibrary, Severity, Space};
use crate::wire::{CpuAddress, Hex};

/// A parameter's value type.
pub trait QueryValue: Sized {
    /// The value of a parameter's text, or what is wrong with it.
    fn from_query(text: &str) -> Result<Self, String>;

    /// The parameter's text.
    fn to_query(&self) -> String;
}

impl QueryValue for String {
    fn from_query(text: &str) -> Result<Self, String> {
        Ok(text.to_owned())
    }

    fn to_query(&self) -> String {
        self.clone()
    }
}

macro_rules! decimal {
    ($($t:ty),*) => {
        $(impl QueryValue for $t {
            fn from_query(text: &str) -> Result<Self, String> {
                if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(format!("not a decimal number: `{text}`"));
                }
                text.parse().map_err(|_| format!("too large: {text}"))
            }

            fn to_query(&self) -> String {
                self.to_string()
            }
        })*
    };
}

decimal!(u32, u64);

impl QueryValue for Hex {
    fn from_query(text: &str) -> Result<Self, String> {
        let hex = Hex::new(text);
        if hex.is_valid() {
            Ok(hex)
        } else {
            Err(format!("not hexadecimal: `{text}`"))
        }
    }

    fn to_query(&self) -> String {
        self.0.clone()
    }
}

impl QueryValue for CpuAddress {
    fn from_query(text: &str) -> Result<Self, String> {
        match u8::from_query(text) {
            Ok(a) if CpuAddress(a).is_valid() => Ok(CpuAddress(a)),
            _ => Err(format!("not a CPU address (0 to 15): `{text}`")),
        }
    }

    fn to_query(&self) -> String {
        self.0.to_string()
    }
}

decimal!(u8);

impl QueryValue for bool {
    fn from_query(text: &str) -> Result<Self, String> {
        match text {
            "true" => Ok(true),
            "false" => Ok(false),
            _ => Err(format!("not true or false: `{text}`")),
        }
    }

    fn to_query(&self) -> String {
        self.to_string()
    }
}

/// A query string's parameters, decoded (`+` is a space, `%XX` a byte,
/// UTF-8), in their order.
pub fn parse_query(raw: &str) -> Result<Vec<(String, String)>, FieldError> {
    let mut pairs = Vec::new();
    for piece in raw.split('&').filter(|p| !p.is_empty()) {
        let (name, value) = piece.split_once('=').unwrap_or((piece, ""));
        let bad = || FieldError::parameter(name, "not percent-encoded UTF-8");
        let name = decode(name).ok_or_else(bad)?;
        let value = decode(value).ok_or_else(bad)?;
        pairs.push((name, value));
    }
    Ok(pairs)
}

fn decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' => {
                let hex = text.get(i + 1..i + 3)?;
                if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return None;
                }
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 2;
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8(out).ok()
}

/// A query string of parameters, each byte but the unreserved ones
/// (RFC 3986) percent-encoded.
pub fn encode_query(pairs: &[(&str, String)]) -> String {
    fn push(out: &mut String, text: &str) {
        for b in text.bytes() {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
                out.push(b as char);
            } else {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    let mut out = String::new();
    for (i, (name, value)) in pairs.iter().enumerate() {
        if i > 0 {
            out.push('&');
        }
        push(&mut out, name);
        out.push('=');
        push(&mut out, value);
    }
    out
}

/// An operation's query parameters.
pub trait Query: Sized {
    /// The parameters, as the operation table lists them.
    const NAMES: &'static [&'static str];

    /// The parameters from decoded pairs: a parameter not in
    /// [`Self::NAMES`], one given twice, a required one missing or a
    /// value outside its type or range is refused, each named.
    fn from_pairs(pairs: &[(String, String)]) -> Result<Self, Vec<FieldError>>;

    /// The parameters given, in the order of [`Self::NAMES`].
    fn pairs(&self) -> Vec<(&'static str, String)>;

    /// The parameters from a query string (without its `?`).
    fn parse(raw: &str) -> Result<Self, Vec<FieldError>> {
        let pairs = parse_query(raw).map_err(|e| vec![e])?;
        Self::from_pairs(&pairs)
    }

    /// The query string (without its `?`).
    fn encode(&self) -> String {
        encode_query(&self.pairs())
    }
}

/// Reads parameters, collecting what is wrong.
struct Reader<'a> {
    pairs: &'a [(String, String)],
    errors: Vec<FieldError>,
}

impl<'a> Reader<'a> {
    fn new(pairs: &'a [(String, String)], names: &[&str]) -> Self {
        let mut errors = Vec::new();
        for (i, (name, _)) in pairs.iter().enumerate() {
            if !names.contains(&name.as_str()) {
                errors.push(FieldError::parameter(name, "unknown parameter"));
            } else if pairs[..i].iter().any(|(n, _)| n == name) {
                errors.push(FieldError::parameter(name, "given more than once"));
            }
        }
        Self { pairs, errors }
    }

    fn get<T: QueryValue>(&mut self, name: &str) -> Option<T> {
        let (_, text) = self.pairs.iter().find(|(n, _)| n == name)?;
        match T::from_query(text) {
            Ok(value) => Some(value),
            Err(detail) => {
                self.errors.push(FieldError::parameter(name, detail));
                None
            }
        }
    }

    fn required<T: QueryValue>(&mut self, name: &str) -> Option<T> {
        if !self.pairs.iter().any(|(n, _)| n == name) {
            self.errors.push(FieldError::parameter(name, "required"));
            return None;
        }
        self.get(name)
    }

    fn within(&mut self, name: &str, low: u32, high: u32) -> Option<u32> {
        let value = self.get::<u32>(name)?;
        if (low..=high).contains(&value) {
            Some(value)
        } else {
            let detail = format!("{value} is outside {low} to {high}");
            self.errors.push(FieldError::parameter(name, detail));
            None
        }
    }

    fn finish(self) -> Vec<FieldError> {
        self.errors
    }
}

/// Adds a parameter given to a list of pairs.
fn put<T: QueryValue>(out: &mut Vec<(&'static str, String)>, name: &'static str, v: &Option<T>) {
    if let Some(v) = v {
        out.push((name, v.to_query()));
    }
}

/// `displayStorage`'s parameters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorageQuery {
    /// The address's space.
    pub space: Space,
    /// The address.
    pub address: Hex,
    /// The bytes, 1 to 65536; default 256.
    pub length: Option<u32>,
    /// The CPU whose prefix or translation applies.
    pub cpu: Option<CpuAddress>,
}

impl Query for StorageQuery {
    const NAMES: &'static [&'static str] = &["space", "address", "length", "cpu"];

    fn from_pairs(pairs: &[(String, String)]) -> Result<Self, Vec<FieldError>> {
        let mut r = Reader::new(pairs, Self::NAMES);
        let space = r.required("space");
        let address = r.required("address");
        let length = r.within("length", 1, 65536);
        let cpu = r.get("cpu");
        let errors = r.finish();
        match (space, address) {
            (Some(space), Some(address)) if errors.is_empty() => Ok(Self {
                space,
                address,
                length,
                cpu,
            }),
            _ => Err(errors),
        }
    }

    fn pairs(&self) -> Vec<(&'static str, String)> {
        let mut out = vec![
            ("space", self.space.to_query()),
            ("address", self.address.to_query()),
        ];
        put(&mut out, "length", &self.length);
        put(&mut out, "cpu", &self.cpu);
        out
    }
}

/// `displayKeys`'s parameters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeysQuery {
    /// The address.
    pub address: Hex,
    /// The bytes, 1 to 65536; default 256.
    pub length: Option<u32>,
}

impl Query for KeysQuery {
    const NAMES: &'static [&'static str] = &["address", "length"];

    fn from_pairs(pairs: &[(String, String)]) -> Result<Self, Vec<FieldError>> {
        let mut r = Reader::new(pairs, Self::NAMES);
        let address = r.required("address");
        let length = r.within("length", 1, 65536);
        let errors = r.finish();
        match address {
            Some(address) if errors.is_empty() => Ok(Self { address, length }),
            _ => Err(errors),
        }
    }

    fn pairs(&self) -> Vec<(&'static str, String)> {
        let mut out = vec![("address", self.address.to_query())];
        put(&mut out, "length", &self.length);
        out
    }
}

/// Defines a query of optional parameters only.
macro_rules! optional_query {
    (
        $(#[$meta:meta])*
        $name:ident { $( $(#[$fmeta:meta])* $field:ident: $t:ty $(=> $low:literal..=$high:literal)?, )+ }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Debug, Default, PartialEq, Eq)]
        pub struct $name {
            $( $(#[$fmeta])* pub $field: Option<$t>, )+
        }

        impl Query for $name {
            const NAMES: &'static [&'static str] = &[$(stringify!($field)),+];

            fn from_pairs(pairs: &[(String, String)]) -> Result<Self, Vec<FieldError>> {
                let mut r = Reader::new(pairs, Self::NAMES);
                let value = Self {
                    $( $field: optional_query!(@get r, $field $(, $low, $high)?), )+
                };
                let errors = r.finish();
                if errors.is_empty() { Ok(value) } else { Err(errors) }
            }

            fn pairs(&self) -> Vec<(&'static str, String)> {
                let mut out = Vec::new();
                $( put(&mut out, stringify!($field), &self.$field); )+
                out
            }
        }
    };
    (@get $r:ident, $field:ident) => { $r.get(stringify!($field)) };
    (@get $r:ident, $field:ident, $low:literal, $high:literal) => {
        $r.within(stringify!($field), $low, $high)
    };
}

optional_query! {
    /// `displayTrace`'s parameters.
    TraceQuery {
        /// The last entries, 1 to 20000; default 50.
        last: u32 => 1..=20000,
    }
}

optional_query! {
    /// `clearFaults`'s parameters.
    ClearFaultsQuery {
        /// As the command's PLACE; absent: all.
        place: String,
    }
}

optional_query! {
    /// `listMedia`'s parameters.
    ListMediaQuery {
        /// One library; absent: both.
        library: MediaLibrary,
    }
}

optional_query! {
    /// `getLog`'s parameters.
    LogQuery {
        /// The entries at or after this time (RFC 3339).
        since: String,
        /// The entries of this severity or worse (I < W < E < F).
        severity: Severity,
        /// The last entries, 1 to 100000, after `since` and `severity`
        /// (D244 Q1).
        last: u32 => 1..=100000,
    }
}

optional_query! {
    /// `removeImage`'s parameters (D247 Q4).
    RemoveImageQuery {
        /// Remove the image's shadow files with it; default false.
        discard_changes: bool,
    }
}

optional_query! {
    /// `consoleOutput`'s parameters.
    SinceQuery {
        /// An event sequence number.
        since: u64,
        /// The SE's instance whose event `since` is.
        instance: String,
    }
}

/// `listJobs`' parameters (draft.5).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListJobsQuery {
    /// Only the job of this `Ferrite-Request-Id`.
    pub request_id: Option<String>,
}

impl Query for ListJobsQuery {
    const NAMES: &'static [&'static str] = &["request_id"];

    fn from_pairs(pairs: &[(String, String)]) -> Result<Self, Vec<FieldError>> {
        let mut r = Reader::new(pairs, Self::NAMES);
        let request_id: Option<String> = r.get("request_id");
        let mut errors = r.finish();
        if request_id
            .as_deref()
            .is_some_and(|id| !crate::is_request_id(id))
        {
            errors.push(FieldError::parameter("request_id", "not a request id"));
        }
        if errors.is_empty() {
            Ok(Self { request_id })
        } else {
            Err(errors)
        }
    }

    fn pairs(&self) -> Vec<(&'static str, String)> {
        let mut out = Vec::new();
        put(&mut out, "request_id", &self.request_id);
        out
    }
}

/// `downloadMedium`'s, `uploadMedium`'s and `deleteMedium`'s parameters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaFileQuery {
    /// The library; default cpc.
    pub library: Option<MediaLibrary>,
    /// The path, relative to the library.
    pub path: String,
}

impl Query for MediaFileQuery {
    const NAMES: &'static [&'static str] = &["library", "path"];

    fn from_pairs(pairs: &[(String, String)]) -> Result<Self, Vec<FieldError>> {
        let mut r = Reader::new(pairs, Self::NAMES);
        let library = r.get("library");
        let path = r.required("path");
        let errors = r.finish();
        match path {
            Some(path) if errors.is_empty() => Ok(Self { library, path }),
            _ => Err(errors),
        }
    }

    fn pairs(&self) -> Vec<(&'static str, String)> {
        let mut out = Vec::new();
        put(&mut out, "library", &self.library);
        out.push(("path", self.path.clone()));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(errors: Vec<FieldError>) -> Vec<String> {
        errors.into_iter().map(|e| e.parameter.unwrap()).collect()
    }

    #[test]
    fn decoding() {
        let p = parse_query("a=1+2&b=%41%c3%a4&&c&d=").unwrap();
        let p: Vec<_> = p.iter().map(|(n, v)| (n.as_str(), v.as_str())).collect();
        assert_eq!(p, [("a", "1 2"), ("b", "Aä"), ("c", ""), ("d", "")]);
        assert!(parse_query("a=%4").is_err());
        assert!(parse_query("a=%zz").is_err());
        assert!(parse_query("a=%ff").is_err());
    }

    #[test]
    fn storage() {
        let q = StorageQuery::parse("space=real&address=1000&length=16&cpu=1").unwrap();
        assert_eq!(q.space, Space::Real);
        assert_eq!(q.length, Some(16));
        assert_eq!(q.encode(), "space=real&address=1000&length=16&cpu=1");
        let e = StorageQuery::parse("space=logical&length=0&cpu=16&x=1&cpu=2").unwrap_err();
        assert_eq!(names(e), ["x", "cpu", "space", "address", "length", "cpu"]);
    }

    #[test]
    fn optional_queries() {
        assert_eq!(TraceQuery::parse("").unwrap(), TraceQuery::default());
        assert_eq!(
            names(TraceQuery::parse("last=20001").unwrap_err()),
            ["last"]
        );
        assert_eq!(names(TraceQuery::parse("last=-1").unwrap_err()), ["last"]);
        let q = MediaFileQuery::parse("path=mvs/MVS%20RES.cckd&library=shared").unwrap();
        assert_eq!(q.path, "mvs/MVS RES.cckd");
        assert_eq!(q.encode(), "library=shared&path=mvs%2FMVS%20RES.cckd");
        assert_eq!(
            names(MediaFileQuery::parse("library=host").unwrap_err()),
            ["library", "path"]
        );
        assert_eq!(
            names(ListJobsQuery::parse("request_id=a%20b").unwrap_err()),
            ["request_id"]
        );
        assert_eq!(
            LogQuery::parse("severity=W").unwrap().severity,
            Some(Severity::Warning)
        );
        let q = RemoveImageQuery::parse("discard_changes=true").unwrap();
        assert_eq!(q.discard_changes, Some(true));
        assert_eq!(q.encode(), "discard_changes=true");
        assert_eq!(
            names(RemoveImageQuery::parse("discard_changes=yes").unwrap_err()),
            ["discard_changes"]
        );
    }
}
