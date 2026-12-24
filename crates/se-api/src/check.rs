//! The strict reading of a request (draft.5): what [`Check`] refuses,
//! and where.

use serde::{Deserialize, Serialize};

/// An RFC 6901 pointer into a request's body: `""` the body itself,
/// `/file/path` a member of a member, `/topics/2` an element.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pointer(String);

impl Pointer {
    /// The body itself.
    pub fn root() -> Self {
        Self(String::new())
    }

    /// A member, its name escaped (`~` as `~0`, `/` as `~1`).
    pub fn child(&self, name: &str) -> Self {
        let mut s = String::with_capacity(self.0.len() + 1 + name.len());
        s.push_str(&self.0);
        s.push('/');
        for c in name.chars() {
            match c {
                '~' => s.push_str("~0"),
                '/' => s.push_str("~1"),
                c => s.push(c),
            }
        }
        Self(s)
    }

    /// An element of an array.
    pub fn index(&self, i: usize) -> Self {
        Self(format!("{}/{i}", self.0))
    }

    /// The pointer as RFC 6901 writes it.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// One refused member or parameter of a request, an element of a
/// problem's `errors` (422 `invalid`, draft.5).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldError {
    /// Where in the body: an RFC 6901 pointer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pointer: Option<String>,
    /// Or which query or path parameter, by its name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameter: Option<String>,
    /// What is wrong with it.
    pub detail: String,
}

impl FieldError {
    /// A member of the body.
    pub fn member(at: &Pointer, detail: impl Into<String>) -> Self {
        Self {
            pointer: Some(at.as_str().to_owned()),
            parameter: None,
            detail: detail.into(),
        }
    }

    /// A query or path parameter.
    pub fn parameter(name: &str, detail: impl Into<String>) -> Self {
        Self {
            pointer: None,
            parameter: Some(name.to_owned()),
            detail: detail.into(),
        }
    }
}

/// The strict reading of a request: members and values this version does
/// not know, and values outside their pattern or range.
pub trait Check {
    /// Adds what is wrong with `self`, found at `at`, to `errors`.
    fn check_at(&self, at: &Pointer, errors: &mut Vec<FieldError>);

    /// What is wrong with `self` as a request's body; nothing for a body
    /// the SE takes.
    fn check(&self) -> Result<(), Vec<FieldError>> {
        let mut errors = Vec::new();
        self.check_at(&Pointer::root(), &mut errors);
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

impl<T: Check> Check for Option<T> {
    fn check_at(&self, at: &Pointer, errors: &mut Vec<FieldError>) {
        if let Some(value) = self {
            value.check_at(at, errors);
        }
    }
}

impl<T: Check> Check for Vec<T> {
    fn check_at(&self, at: &Pointer, errors: &mut Vec<FieldError>) {
        for (i, value) in self.iter().enumerate() {
            value.check_at(&at.index(i), errors);
        }
    }
}

/// Values without a pattern: any value of the type is taken.
macro_rules! unchecked {
    ($($t:ty),*) => {
        $(impl Check for $t {
            fn check_at(&self, _: &Pointer, _: &mut Vec<FieldError>) {}
        })*
    };
}

unchecked!(String, bool, u8, u16, u32, u64, i64, toml::Table);

/// [`Check`] for a request's struct: its unknown members (the field
/// `extra`), then each named field at its member.
macro_rules! check_members {
    ($ty:ty { $($field:ident => $name:literal),* $(,)? }) => {
        impl $crate::check::Check for $ty {
            fn check_at(
                &self,
                at: &$crate::check::Pointer,
                errors: &mut Vec<$crate::check::FieldError>,
            ) {
                self.extra.check_at(at, errors);
                $( self.$field.check_at(&at.child($name), errors); )*
            }
        }
    };
}

pub(crate) use check_members;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointers() {
        let p = Pointer::root().child("file").child("a/b~c").index(3);
        assert_eq!(p.as_str(), "/file/a~1b~0c/3");
        assert_eq!(Pointer::root().as_str(), "");
    }
}
