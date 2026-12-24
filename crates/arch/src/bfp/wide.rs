//! Unsigned integers of 256 bits, for the exact intermediate values of
//! the binary floating point: the product of two extended fractions has
//! 226 bits.

/// An unsigned integer of 256 bits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct U256 {
    hi: u128,
    lo: u128,
}

impl U256 {
    pub(super) const ZERO: Self = Self { hi: 0, lo: 0 };

    pub(super) const fn from(lo: u128) -> Self {
        Self { hi: 0, lo }
    }

    pub(super) const fn is_zero(self) -> bool {
        self.hi == 0 && self.lo == 0
    }

    /// The low-order 128 bits.
    pub(super) const fn low(self) -> u128 {
        self.lo
    }

    /// The number of bits up to the leftmost one; 0 for zero.
    pub(super) const fn bits(self) -> u32 {
        if self.hi != 0 {
            256 - self.hi.leading_zeros()
        } else {
            128 - self.lo.leading_zeros()
        }
    }

    /// Bit `n`, counted from the right; zero beyond the 256.
    pub(super) const fn bit(self, n: u32) -> bool {
        match n {
            0..=127 => self.lo >> n & 1 != 0,
            128..=255 => self.hi >> (n - 128) & 1 != 0,
            _ => false,
        }
    }

    /// Whether the `n` rightmost bits are zeros.
    pub(super) const fn low_bits_zero(self, n: u32) -> bool {
        match n {
            0 => true,
            1..=127 => self.lo & ((1 << n) - 1) == 0,
            128 => self.lo == 0,
            129..=255 => self.lo == 0 && self.hi & ((1 << (n - 128)) - 1) == 0,
            _ => self.is_zero(),
        }
    }

    /// Shifted left by `n` bits; what leaves the 256 is lost.
    pub(super) const fn shl(self, n: u32) -> Self {
        match n {
            0 => self,
            1..=127 => Self {
                hi: self.hi << n | self.lo >> (128 - n),
                lo: self.lo << n,
            },
            128..=255 => Self {
                hi: self.lo << (n - 128),
                lo: 0,
            },
            _ => Self::ZERO,
        }
    }

    /// Shifted right by `n` bits.
    pub(super) const fn shr(self, n: u32) -> Self {
        match n {
            0 => self,
            1..=127 => Self {
                hi: self.hi >> n,
                lo: self.lo >> n | self.hi << (128 - n),
            },
            128..=255 => Self {
                hi: 0,
                lo: self.hi >> (n - 128),
            },
            _ => Self::ZERO,
        }
    }

    /// The sum; a carry out of the 256 bits is lost.
    pub(super) const fn add(self, other: Self) -> Self {
        let (lo, carry) = self.lo.overflowing_add(other.lo);
        Self {
            hi: self.hi.wrapping_add(other.hi).wrapping_add(carry as u128),
            lo,
        }
    }

    /// The difference; `other` is not the greater.
    pub(super) const fn sub(self, other: Self) -> Self {
        let (lo, borrow) = self.lo.overflowing_sub(other.lo);
        Self {
            hi: self.hi.wrapping_sub(other.hi).wrapping_sub(borrow as u128),
            lo,
        }
    }

    /// The product of two integers of 128 bits.
    pub(super) const fn product(a: u128, b: u128) -> Self {
        const HALF: u128 = (1 << 64) - 1;
        let (a1, a0) = (a >> 64, a & HALF);
        let (b1, b0) = (b >> 64, b & HALF);
        let (middle, carry) = (a0 * b1).overflowing_add(a1 * b0);
        let (lo, low_carry) = (a0 * b0).overflowing_add(middle << 64);
        Self {
            hi: a1 * b1 + (middle >> 64) + ((carry as u128) << 64) + low_carry as u128,
            lo,
        }
    }

    /// The quotient and the remainder of a division by `divisor`, which
    /// is not zero and less than 2^127.
    pub(super) fn div_rem(self, divisor: u128) -> (Self, u128) {
        if self.hi == 0 {
            return (Self::from(self.lo / divisor), self.lo % divisor);
        }
        let (mut quotient, mut remainder) = (Self::ZERO, 0u128);
        for n in (0..self.bits()).rev() {
            remainder = remainder << 1 | u128::from(self.bit(n));
            quotient = quotient.shl(1);
            if remainder >= divisor {
                remainder -= divisor;
                quotient.lo |= 1;
            }
        }
        (quotient, remainder)
    }

    /// The greatest integer whose square is not greater, and whether its
    /// square is equal.
    pub(super) fn sqrt(self) -> (u128, bool) {
        if self.hi == 0 {
            let root = self.lo.isqrt();
            return (root, root * root == self.lo);
        }
        // Digit by digit, from the greatest power of four in the number.
        let (mut rest, mut root) = (self, Self::ZERO);
        let mut power = Self::from(1).shl((self.bits() - 1) & !1);
        while !power.is_zero() {
            let trial = root.add(power);
            root = root.shr(1);
            if rest >= trial {
                rest = rest.sub(trial);
                root = root.add(power);
            }
            power = power.shr(2);
        }
        (root.lo, rest.is_zero())
    }
}

#[cfg(test)]
mod tests {
    use super::U256;

    const A: u128 = 0x0123_4567_89AB_CDEF_FEDC_BA98_7654_3210;
    const B: u128 = 0xFFFF_FFFF_0000_0001_8000_0000_7FFF_FFFF;

    #[test]
    fn shifts_bits_and_order() {
        let one = U256::from(1);
        assert_eq!(U256::ZERO.bits(), 0);
        assert_eq!(one.bits(), 1);
        assert_eq!(one.shl(127).bits(), 128);
        assert_eq!(one.shl(128).bits(), 129);
        assert_eq!(one.shl(255).bits(), 256);
        assert_eq!(one.shl(256), U256::ZERO);
        for n in [0, 1, 63, 64, 127, 128, 129, 200, 255] {
            let x = one.shl(n);
            assert!(x.bit(n) && !x.bit(n + 1) && (n == 0 || !x.bit(n - 1)));
            assert_eq!(x.shr(n), one, "{n}");
            assert!(x.low_bits_zero(n) && !x.low_bits_zero(n + 1), "{n}");
            assert!(x > x.sub(one) && x < x.add(one));
        }
        let x = U256::from(A).shl(100);
        assert_eq!(x.shr(100).low(), A);
        assert_eq!(x.shr(101).low(), A >> 1);
        assert_eq!(x.shr(220).low(), A >> 120);
        assert_eq!(x.shr(256), U256::ZERO);
        // A shift in two steps is the shift by the sum, across the
        // halves in both directions.
        assert_eq!(x.shl(30), U256::from(A).shl(130));
        assert_eq!(x.shl(30).shr(20).shr(10), x);
        assert_eq!(U256::from(A).shl(130).shr(20).shr(10), x);
        assert!(!one.bit(256) && U256::ZERO.low_bits_zero(300));
        assert!(!one.low_bits_zero(300));
        // Carries and borrows between the halves.
        let top = U256::from(u128::MAX);
        assert_eq!(top.add(one), one.shl(128));
        assert_eq!(one.shl(128).sub(one), top);
        assert_eq!(one.shl(200).sub(one).bits(), 200);
    }

    #[test]
    fn products_quotients_and_roots() {
        // (2^128 - 1)^2 = 2^256 - 2^129 + 1.
        let square = U256::product(u128::MAX, u128::MAX);
        assert_eq!(
            square,
            U256::ZERO.sub(U256::from(1).shl(129)).add(U256::from(1))
        );
        let p = U256::product(A, B);
        assert_eq!(U256::product(B, A), p);
        assert_eq!(p.low(), A.wrapping_mul(B));
        // The product divided by a factor is the other, and nothing is
        // left; with something added, that is left.
        let d = A >> 16;
        let p = U256::product(B, d);
        assert_eq!(p.div_rem(d), (U256::from(B), 0));
        assert_eq!(p.add(U256::from(12345)).div_rem(d), (U256::from(B), 12345));
        assert_eq!(p.sub(U256::from(1)).div_rem(d), (U256::from(B - 1), d - 1));
        assert_eq!(U256::from(100).div_rem(7), (U256::from(14), 2));
        // Roots: of a square, of one less and of one more.
        for root in [B, A, 1 << 127, (1 << 100) + 1] {
            let square = U256::product(root, root);
            assert_eq!(square.sqrt(), (root, true));
            assert_eq!(square.sub(U256::from(1)).sqrt(), (root - 1, false));
            assert_eq!(square.add(U256::from(1)).sqrt(), (root, false));
        }
        assert_eq!(U256::from(16).sqrt(), (4, true));
        assert_eq!(U256::from(17).sqrt(), (4, false));
        assert_eq!(U256::ZERO.sqrt(), (0, true));
        assert_eq!(U256::from(1).shl(254).sqrt(), (1 << 127, true));
        assert!(!U256::from(1).shl(255).sqrt().1);
    }
}
