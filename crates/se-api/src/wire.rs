//! The API's scalar types and the enumerations' pattern.

use std::collections::BTreeSet;
use std::fmt;

use serde::de::{IgnoredAny, MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::check::{Check, FieldError, Pointer};

/// An enumeration of the API: its values as the wire spells them, and
/// `Unknown` for one this version does not know (D220 Q8). Deserializing
/// takes any string; [`Check`] refuses `Unknown`, naming the value.
macro_rules! wire_enum {
    (
        $(#[$meta:meta])*
        pub enum $name:ident {
            $( $(#[$vmeta:meta])* $variant:ident = $wire:literal, )+
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq, Eq, Hash)]
        pub enum $name {
            $( $(#[$vmeta])* $variant, )+
            /// A value this version does not know: kept as sent, read as
            /// "other" (D220 Q8), refused in a request.
            Unknown(String),
        }

        impl $name {
            /// The values this version knows, as the wire spells them.
            pub const NAMES: &'static [&'static str] = &[$($wire),+];

            /// The value a wire name stands for; `Unknown` if it is none
            /// of [`Self::NAMES`].
            pub fn from_name(name: &str) -> Self {
                match name {
                    $( $wire => Self::$variant, )+
                    other => Self::Unknown(other.to_owned()),
                }
            }

            /// The value's wire name.
            pub fn name(&self) -> &str {
                match self {
                    $( Self::$variant => $wire, )+
                    Self::Unknown(name) => name,
                }
            }

            /// Whether this version knows the value.
            pub fn is_known(&self) -> bool {
                !matches!(self, Self::Unknown(_))
            }
        }

        impl ::std::fmt::Display for $name {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                f.write_str(self.name())
            }
        }

        impl ::serde::Serialize for $name {
            fn serialize<S: ::serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(self.name())
            }
        }

        impl<'de> ::serde::Deserialize<'de> for $name {
            fn deserialize<D: ::serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                d.deserialize_str($crate::wire::NameVisitor(Self::from_name))
            }
        }

        impl $crate::check::Check for $name {
            fn check_at(
                &self,
                at: &$crate::check::Pointer,
                errors: &mut Vec<$crate::check::FieldError>,
            ) {
                if let Self::Unknown(value) = self {
                    errors.push($crate::check::FieldError::member(
                        at,
                        $crate::wire::unknown_value(value, Self::NAMES),
                    ));
                }
            }
        }

        impl $crate::query::QueryValue for $name {
            fn from_query(text: &str) -> Result<Self, String> {
                match Self::from_name(text) {
                    Self::Unknown(value) => Err($crate::wire::unknown_value(&value, Self::NAMES)),
                    known => Ok(known),
                }
            }

            fn to_query(&self) -> String {
                self.name().to_owned()
            }
        }
    };
}

/// Deserializes a wire enumeration from any string.
pub(crate) struct NameVisitor<T>(pub(crate) fn(&str) -> T);

impl<T> Visitor<'_> for NameVisitor<T> {
    type Value = T;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a string")
    }

    fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<T, E> {
        Ok((self.0)(value))
    }
}

/// The detail of an unknown enumeration value.
pub(crate) fn unknown_value(value: &str, known: &[&str]) -> String {
    format!("unknown value `{value}` (known: {})", known.join(", "))
}

/// Hexadecimal digits (`Hex`): an address, data, a PSW, a register.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Hex(pub String);

impl Hex {
    /// The digits, as given.
    pub fn new(digits: impl Into<String>) -> Self {
        Self(digits.into())
    }

    /// Two upper-case digits a byte.
    pub fn from_bytes(bytes: &[u8]) -> Self {
        use fmt::Write;
        let mut s = String::with_capacity(bytes.len() * 2);
        for b in bytes {
            let _ = write!(s, "{b:02X}");
        }
        Self(s)
    }

    /// A number in upper-case digits, without leading zeros.
    pub fn from_u64(value: u64) -> Self {
        Self(format!("{value:X}"))
    }

    /// Whether it matches the pattern: one digit or more, nothing else.
    pub fn is_valid(&self) -> bool {
        !self.0.is_empty() && self.0.bytes().all(|b| b.is_ascii_hexdigit())
    }

    /// The bytes, two digits each; `None` if not valid or of an odd
    /// number of digits.
    pub fn to_bytes(&self) -> Option<Vec<u8>> {
        if !self.is_valid() || !self.0.len().is_multiple_of(2) {
            return None;
        }
        (0..self.0.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&self.0[i..i + 2], 16).ok())
            .collect()
    }

    /// The number; `None` if not valid or above 64 bits.
    pub fn to_u64(&self) -> Option<u64> {
        if !self.is_valid() {
            return None;
        }
        u64::from_str_radix(&self.0, 16).ok()
    }
}

impl fmt::Display for Hex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Check for Hex {
    fn check_at(&self, at: &Pointer, errors: &mut Vec<FieldError>) {
        if !self.is_valid() {
            errors.push(FieldError::member(
                at,
                format!("not hexadecimal: `{}`", self.0),
            ));
        }
    }
}

/// A device number as the IOCP and the commands write it
/// (`DeviceNumber`): three or four hexadecimal digits, after a channel
/// set and a colon where there are channel sets (D213): `00C`, `0150`,
/// `1:0E0`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DeviceNumber(pub String);

impl DeviceNumber {
    /// The number as the commands write it: three digits at least.
    pub fn new(channel_set: Option<u8>, number: u16) -> Self {
        match channel_set {
            Some(set) => Self(format!("{set}:{number:03X}")),
            None => Self(format!("{number:03X}")),
        }
    }

    /// The channel set (if written) and the number; `None` if it does
    /// not match the pattern.
    pub fn parse(&self) -> Option<(Option<u8>, u16)> {
        let (set, digits) = match self.0.split_once(':') {
            Some((set, digits)) => {
                let set = set.as_bytes();
                if set.len() != 1 || !set[0].is_ascii_digit() {
                    return None;
                }
                (Some(set[0] - b'0'), digits)
            }
            None => (None, self.0.as_str()),
        };
        if !(3..=4).contains(&digits.len()) || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        Some((set, u16::from_str_radix(digits, 16).ok()?))
    }

    /// Whether it matches the pattern.
    pub fn is_valid(&self) -> bool {
        self.parse().is_some()
    }
}

impl fmt::Display for DeviceNumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Check for DeviceNumber {
    fn check_at(&self, at: &Pointer, errors: &mut Vec<FieldError>) {
        if !self.is_valid() {
            errors.push(FieldError::member(
                at,
                format!("not a device number: `{}`", self.0),
            ));
        }
    }
}

/// A CPU's address (`CpuAddress`), 0 to 15.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct CpuAddress(pub u8);

impl CpuAddress {
    /// The highest address.
    pub const MAX: u8 = 15;

    /// Whether it is 0 to 15.
    pub fn is_valid(self) -> bool {
        self.0 <= Self::MAX
    }
}

impl fmt::Display for CpuAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl Check for CpuAddress {
    fn check_at(&self, at: &Pointer, errors: &mut Vec<FieldError>) {
        if !self.is_valid() {
            errors.push(FieldError::member(
                at,
                format!("not a CPU address (0 to 15): {}", self.0),
            ));
        }
    }
}

/// A DASD type as `ferrite dasd` takes it (`DasdType`): the CKD models,
/// Hercules' names for them, and the FBA models.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DasdType(pub String);

impl DasdType {
    /// The types this version knows, as openapi.yaml lists them.
    pub const KNOWN: &'static [&'static str] = &[
        "2314", "3330", "3330-11", "3340-35", "3340-70", "3350", "3375", "3380", "3380-D",
        "3380-E", "3380-J", "3380-K", "3390", "3390-2", "3390-3", "3390-9", "3340", "3340-1",
        "3340-2", "3380-1", "3380-2", "3380-3", "3390-1", "3370", "3370-A1", "3370-A2", "3370-B1",
        "3370-B2", "3370-1", "3370-2", "0671", "0671-1", "0671-04", "0671-08", "9332", "9332-400",
        "9332-600", "9335", "9335-1", "9336", "9336-10", "9336-20", "9336-25", "3310", "3310-1",
    ];

    /// Whether this version knows the type.
    pub fn is_known(&self) -> bool {
        Self::KNOWN.contains(&self.0.as_str())
    }

    /// Whether the type is an FBA model, sized in blocks (D140, D142,
    /// D146): the 3310, 3370, 9332, 9335, 9336 and 0671 and their
    /// models; a CKD model, sized in cylinders, otherwise.
    pub fn is_fba(&self) -> bool {
        ["3310", "3370", "9332", "9335", "9336", "0671"]
            .iter()
            .any(|m| self.0 == *m || self.0.strip_prefix(m).is_some_and(|r| r.starts_with('-')))
    }
}

impl Check for DasdType {
    fn check_at(&self, at: &Pointer, errors: &mut Vec<FieldError>) {
        if !self.is_known() {
            errors.push(FieldError::member(
                at,
                format!("unknown DASD type `{}`", self.0),
            ));
        }
    }
}

/// The members of a request that this version does not know, by name
/// (their values are skipped). A type that requests carry has one,
/// flattened: deserializing keeps the names, so that one type is
/// lenient for a client that reads it and strict for the SE that
/// [checks](Check) it. It is never serialized: what a client sends is
/// what it knows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Extra(pub BTreeSet<String>);

impl Extra {
    /// Whether no unknown member was read.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl<'de> Deserialize<'de> for Extra {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Names;

        impl<'de> Visitor<'de> for Names {
            type Value = Extra;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("members")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Extra, A::Error> {
                let mut names = BTreeSet::new();
                while let Some(name) = map.next_key::<String>()? {
                    map.next_value::<IgnoredAny>()?;
                    names.insert(name);
                }
                Ok(Extra(names))
            }
        }

        d.deserialize_map(Names)
    }
}

impl Serialize for Extra {
    /// Nothing: flattened, it adds no member.
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_map(Some(0))?.end()
    }
}

impl Check for Extra {
    fn check_at(&self, at: &Pointer, errors: &mut Vec<FieldError>) {
        for name in &self.0 {
            errors.push(FieldError::member(&at.child(name), "unknown member"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex() {
        assert_eq!(Hex::from_bytes(&[0x00, 0x0a, 0xff]).0, "000AFF");
        assert_eq!(Hex::from_u64(0x1000).0, "1000");
        assert_eq!(Hex::new("0aFF").to_bytes(), Some(vec![0x0a, 0xff]));
        assert_eq!(Hex::new("abc").to_bytes(), None);
        assert_eq!(Hex::new("abc").to_u64(), Some(0xabc));
        assert_eq!(Hex::new("1".repeat(17)).to_u64(), None);
        assert!(!Hex::new("").is_valid());
        assert!(!Hex::new("0x10").is_valid());
        assert!(!Hex::new("+1").is_valid());
    }

    #[test]
    fn device_numbers() {
        assert_eq!(DeviceNumber::new(None, 0xc).0, "00C");
        assert_eq!(DeviceNumber::new(Some(1), 0xe0).0, "1:0E0");
        assert_eq!(DeviceNumber::new(None, 0x1150).0, "1150");
        assert_eq!(DeviceNumber("0150".into()).parse(), Some((None, 0x150)));
        assert_eq!(DeviceNumber("1:0e0".into()).parse(), Some((Some(1), 0xe0)));
        for bad in [
            "", "0C", "01500", "G00", "10:0E0", ":0E0", "1:", "a:0E0", "1:0E0:",
        ] {
            assert!(!DeviceNumber(bad.into()).is_valid(), "{bad}");
        }
    }

    #[test]
    fn cpu_addresses() {
        assert!(CpuAddress(15).check().is_ok());
        let e = CpuAddress(16).check().unwrap_err();
        assert_eq!(e[0].pointer.as_deref(), Some(""));
    }

    #[test]
    fn dasd_types() {
        assert!(DasdType("3390-3".into()).is_known());
        assert!(DasdType("9336-25".into()).is_known());
        assert!(!DasdType("3390-27".into()).is_known());
        assert!(DasdType("3370-A1".into()).is_fba());
        assert!(DasdType("0671-08".into()).is_fba());
        assert!(!DasdType("3390-3".into()).is_fba());
        assert!(!DasdType("33700".into()).is_fba());
        assert_eq!(DasdType::KNOWN.len(), 45);
    }
}
