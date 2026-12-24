//! The `Arch` trait, PSW abstraction and facility sets shared by all
//! architecture families.

pub mod bfp;
pub mod cmpsc;
pub mod decimal;
pub mod etf3;
pub mod fps;
pub mod general;
pub mod hfp;
pub mod hfpx;
pub mod msa;
pub mod sort;
pub mod strings;

/// The facilities installed in a configuration, as a set of indices into
/// the facility catalogue of its architecture family (D5, D56). An
/// instruction of a facility that is not installed is an operation
/// exception (GA22-7000-10, "Operation Exception", p. 6-21).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FacilitySet {
    bits: [u64; 4],
}

impl FacilitySet {
    /// The set of the facilities with these bits, as the catalogue's
    /// build script writes it.
    pub const fn from_bits(bits: [u64; 4]) -> Self {
        Self { bits }
    }

    /// Whether the facility with catalogue index `index` is installed.
    #[inline]
    pub const fn contains(&self, index: u8) -> bool {
        self.bits[(index >> 6) as usize] & (1 << (index & 63)) != 0
    }

    /// Installs the facility with catalogue index `index`.
    pub fn insert(&mut self, index: u8) {
        self.bits[usize::from(index >> 6)] |= 1 << (index & 63);
    }

    /// Removes the facility with catalogue index `index`.
    pub fn remove(&mut self, index: u8) {
        self.bits[usize::from(index >> 6)] &= !(1 << (index & 63));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_facility_set_holds_256_indices() {
        let mut s = FacilitySet::default();
        for i in [0u8, 1, 63, 64, 127, 128, 200, 255] {
            assert!(!s.contains(i));
            s.insert(i);
            assert!(s.contains(i), "{i}");
        }
        assert!(!s.contains(2) && !s.contains(65) && !s.contains(254));
        s.remove(64);
        assert!(!s.contains(64) && s.contains(63) && s.contains(127));
        assert_eq!(FacilitySet::from_bits([1, 0, 0, 1 << 63]), {
            let mut t = FacilitySet::default();
            t.insert(0);
            t.insert(255);
            t
        });
    }
}
