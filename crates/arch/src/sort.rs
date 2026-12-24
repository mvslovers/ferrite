//! The meaning of the two sort instructions, UPDATE TREE and COMPARE
//! AND FORM CODEWORD (D101). Both are interruptible: they proceed in
//! units of operation, and an access that fails ends a function with
//! the family's fault while the state that the caller passed is as the
//! completed units left it, so that the instruction resumes there when
//! it is executed again.
//!
//! No CPU type: the CPU of a family checks what the instructions
//! specify, passes its storage as a [`Storage`] and its registers'
//! contents, and places the results.
//!
//! Source: SA22-7201-08 (ESA/390 Principles of Operation), pp. 7-36 to
//! 7-39 (CFC) and 7-141 to 7-143 (UPT). 370-XA (SA22-7085-1, pp. 7-15
//! and 7-49) has the same CFC, and for UPT two methods of which
//! ESA/390's is one.

use crate::general::AddressingMode;
use crate::strings::Storage;

/// The registers of UPDATE TREE that a unit of operation changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tree {
    /// General register 0: the value that is compared with the nodes'
    /// first words.
    pub key: u32,
    /// General register 1: what goes with it.
    pub value: u32,
    /// General register 5: the index of the node last examined.
    pub index: u32,
}

/// What UPDATE TREE ends with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeEnd {
    /// Condition code 0: the first word of a node equals the key; the
    /// node's two words, for general registers 2 and 3.
    Equal(u32, u32),
    /// Condition code 1: the path came to the root without an equal
    /// compare value, or no comparison was made.
    Root,
    /// Condition code 3: the index is not zero and the key is negative.
    Negative,
}

/// The eight bytes at an address, as two words.
fn fetch_node<S: Storage>(
    s: &mut S,
    address: u64,
    mode: AddressingMode,
) -> Result<(u32, u32), S::Fault> {
    let mut bytes = [0u8; 8];
    for (i, b) in bytes.iter_mut().enumerate() {
        *b = s.fetch(address.wrapping_add(i as u64) & mode.mask())?;
    }
    let [a, b, c, d, e, f, g, h] = bytes;
    Ok((
        u32::from_be_bytes([a, b, c, d]),
        u32::from_be_bytes([e, f, g, h]),
    ))
}

/// UPDATE TREE: the nodes of doublewords on the path from the node of
/// the index towards the root of the tree at `base` are examined, and
/// the pair of key and value is exchanged with a node whose first word
/// is logically higher, so that the key becomes the highest on the
/// path.
///
/// A unit of operation shifts the index right by one bit and sets its
/// bit 29 to zero. An index of zero ends the instruction; so does a key
/// whose bit 0 is one, with the index shifted. Otherwise the node at
/// `base` plus the index is fetched and its first word compared with
/// the key: equal ends the instruction with the node, a higher node is
/// exchanged with the pair, a lower one is left as it is, and it is not
/// stored back. The index is the shifted one once the node is fetched:
/// a unit whose fetch fails leaves it, and one whose store fails has it
/// (p. 7-141 and Figure 7-73).
pub fn update_tree<S: Storage>(
    s: &mut S,
    tree: &mut Tree,
    base: u32,
    mode: AddressingMode,
) -> Result<TreeEnd, S::Fault> {
    loop {
        let index = (tree.index >> 1) & !0x4;
        if index == 0 {
            tree.index = 0;
            return Ok(TreeEnd::Root);
        }
        if tree.key & 0x8000_0000 != 0 {
            tree.index = index;
            return Ok(TreeEnd::Negative);
        }
        let address = u64::from(base.wrapping_add(index)) & mode.mask();
        let node = fetch_node(s, address, mode)?;
        tree.index = index;
        match tree.key.cmp(&node.0) {
            std::cmp::Ordering::Equal => return Ok(TreeEnd::Equal(node.0, node.1)),
            std::cmp::Ordering::Less => {
                let mut bytes = [0u8; 8];
                bytes[..4].copy_from_slice(&tree.key.to_be_bytes());
                bytes[4..].copy_from_slice(&tree.value.to_be_bytes());
                s.store(address, &bytes)?;
                (tree.key, tree.value) = node;
            }
            std::cmp::Ordering::Greater => {}
        }
    }
}

/// What COMPARE AND FORM CODEWORD ends with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodewordEnd {
    /// Condition code 0: the operands are equal up to the index limit.
    /// General register 2 gets general register 3 with bit 0 set to one.
    Equal,
    /// Condition code 1 or 2: a pair of halfwords is unequal.
    Unequal {
        /// The condition code.
        cc: u8,
        /// The codeword, for general register 2: the index after the
        /// unequal halfword in bits 0-15, and in bits 16-31 the higher
        /// halfword's complement or the lower halfword.
        codeword: u32,
        /// Whether the bases of the operands, general registers 1 and
        /// 3, are interchanged.
        interchange: bool,
    },
}

/// COMPARE AND FORM CODEWORD: the first and third operands at the bases
/// `first` and `third` are compared halfword by halfword from the index
/// in bits 16-31 of `index_register` (general register 2) on, until a
/// pair is unequal or the index is above `limit`.
///
/// A unit of operation compares one pair: equal halfwords add 2 to the
/// register. An unequal pair ends the instruction with the register
/// plus 2, shifted left by 16 bits, and a halfword in its right half:
/// with `low` zero (the operand-control bit) the complement of the
/// higher halfword, and the bases are interchanged if the first operand
/// was higher (condition code 2, else 1); with `low` one the lower
/// halfword, and the bases are interchanged if the first operand was
/// lower (condition code 2, else 1). An index above the limit accesses
/// nothing (p. 7-36 and Figure 7-29).
pub fn compare_and_form_codeword<S: Storage>(
    s: &mut S,
    first: u32,
    third: u32,
    index_register: &mut u32,
    limit: u16,
    low: bool,
    mode: AddressingMode,
) -> Result<CodewordEnd, S::Fault> {
    loop {
        let index = *index_register & 0xFFFF;
        if index > u32::from(limit) {
            return Ok(CodewordEnd::Equal);
        }
        let mut halfword = |base: u32| -> Result<u16, S::Fault> {
            let address = u64::from(base.wrapping_add(index)) & mode.mask();
            let next = address.wrapping_add(1) & mode.mask();
            Ok(u16::from_be_bytes([s.fetch(address)?, s.fetch(next)?]))
        };
        let (h1, h3) = (halfword(first)?, halfword(third)?);
        let next = index_register.wrapping_add(2);
        if h1 == h3 {
            *index_register = next;
            continue;
        }
        let left = next << 16;
        let first_high = h1 > h3;
        let (halfword, interchange) = if low {
            (if first_high { h3 } else { h1 }, !first_high)
        } else {
            (!if first_high { h1 } else { h3 }, first_high)
        };
        return Ok(CodewordEnd::Unequal {
            cc: if interchange { 2 } else { 1 },
            codeword: left | u32::from(halfword),
            interchange,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use AddressingMode::Bits24;

    /// Storage of a few bytes from address 0, where an access at or
    /// beyond `fence` fails with the address, a fetch in `hole` and a
    /// store below `read_only` too.
    struct Bytes {
        bytes: Vec<u8>,
        fence: u64,
        hole: std::ops::Range<u64>,
        read_only: u64,
        stored: Vec<u64>,
    }

    impl Bytes {
        fn words(words: &[u32]) -> Self {
            let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_be_bytes()).collect();
            Self {
                fence: bytes.len() as u64,
                bytes,
                hole: 0..0,
                read_only: 0,
                stored: Vec::new(),
            }
        }

        fn word(&self, at: usize) -> u32 {
            u32::from_be_bytes(self.bytes[at..at + 4].try_into().unwrap())
        }
    }

    impl Storage for Bytes {
        type Fault = u64;

        fn fetch(&mut self, address: u64) -> Result<u8, u64> {
            if address >= self.fence || self.hole.contains(&address) {
                return Err(address);
            }
            Ok(self.bytes[address as usize])
        }

        fn store(&mut self, address: u64, bytes: &[u8]) -> Result<(), u64> {
            let end = address + bytes.len() as u64;
            if end > self.fence || address < self.read_only {
                return Err(address);
            }
            self.stored.push(address);
            self.bytes[address as usize..end as usize].copy_from_slice(bytes);
            Ok(())
        }
    }

    /// A tree at 0: nodes at 8, X'10' and X'20' on the path from the
    /// index X'40'.
    fn tree(n8: (u32, u32), n10: (u32, u32), n20: (u32, u32)) -> Bytes {
        Bytes::words(&[0, 0, n8.0, n8.1, n10.0, n10.1, 0, 0, n20.0, n20.1])
    }

    fn pair(key: u32, index: u32) -> Tree {
        Tree {
            key,
            value: 0x77,
            index,
        }
    }

    #[test]
    fn a_tree_is_updated_on_the_path_to_its_root() {
        // The nodes 5 (lower: left), 9 (higher: exchanged), 3 (lower).
        let mut s = tree((3, 0x33), (9, 0x99), (5, 0x55));
        let mut t = pair(7, 0x40);
        assert_eq!(update_tree(&mut s, &mut t, 0, Bits24), Ok(TreeEnd::Root));
        assert_eq!(
            t,
            Tree {
                key: 9,
                value: 0x99,
                index: 0
            }
        );
        assert_eq!((s.word(0x10), s.word(0x14)), (7, 0x77));
        // A node that is not exchanged is not stored.
        assert_eq!(s.stored, [0x10]);
        assert_eq!((s.word(0x20), s.word(0x08)), (5, 3));
        // An equal first word ends it with the node, the index at it.
        let mut s = tree((3, 0x33), (7, 0xAB), (5, 0x55));
        let mut t = pair(7, 0x40);
        assert_eq!(
            update_tree(&mut s, &mut t, 0, Bits24),
            Ok(TreeEnd::Equal(7, 0xAB))
        );
        assert_eq!(t, pair(7, 0x10));
        assert!(s.stored.is_empty());
        // The comparison is logical: X'80000001' is higher than 7, and
        // the key that is negative then ends the next unit.
        let mut s = tree((3, 0x33), (9, 0x99), (0x8000_0001, 0x55));
        let mut t = pair(7, 0x40);
        assert_eq!(
            update_tree(&mut s, &mut t, 0, Bits24),
            Ok(TreeEnd::Negative)
        );
        assert_eq!(
            t,
            Tree {
                key: 0x8000_0001,
                value: 0x55,
                index: 0x10
            }
        );
        assert_eq!(s.stored, [0x20]);
        // A negative key at the start: the index is shifted, no node is
        // fetched.
        let mut s = tree((3, 0x33), (9, 0x99), (5, 0x55));
        s.fence = 0;
        let mut t = pair(0x8000_0007, 0x40);
        assert_eq!(
            update_tree(&mut s, &mut t, 0, Bits24),
            Ok(TreeEnd::Negative)
        );
        assert_eq!(t, pair(0x8000_0007, 0x20));
    }

    #[test]
    fn the_index_of_a_tree_is_shifted_and_its_bit_29_cleared() {
        // An index of zero, and one that becomes zero: no comparison,
        // and the key's sign is not looked at.
        for index in [0, 8] {
            for key in [7, 0x8000_0007] {
                let mut s = tree((9, 0x99), (9, 0x99), (9, 0x99));
                s.fence = 0;
                let mut t = pair(key, index);
                assert_eq!(update_tree(&mut s, &mut t, 0, Bits24), Ok(TreeEnd::Root));
                assert_eq!(t, pair(key, 0));
            }
        }
        // X'10' becomes 8: the root at 8 is examined.
        let mut s = tree((9, 0x99), (1, 0x11), (1, 0x11));
        let mut t = pair(7, 0x10);
        assert_eq!(update_tree(&mut s, &mut t, 0, Bits24), Ok(TreeEnd::Root));
        assert_eq!((t.key, s.word(8)), (9, 7));
        // X'48' becomes X'24', and with bit 29 cleared X'20'.
        let mut s = tree((1, 0x11), (1, 0x11), (7, 0xAB));
        let mut t = pair(7, 0x48);
        assert_eq!(
            update_tree(&mut s, &mut t, 0, Bits24),
            Ok(TreeEnd::Equal(7, 0xAB))
        );
        assert_eq!(t.index, 0x20);
        // The base is added, and the address wraps in the mode: the
        // base X'FFFFF0' and the index X'20' are location X'10'.
        let mut s = tree((1, 0x11), (7, 0xCD), (1, 0x11));
        let mut t = pair(7, 0x40);
        assert_eq!(
            update_tree(&mut s, &mut t, 0x00FF_FFF0, Bits24),
            Ok(TreeEnd::Equal(7, 0xCD))
        );
        // So for a node that is exchanged: it is stored at X'10', and
        // the node at location 0 is the next.
        let mut s = Bytes::words(&[9, 0xAA, 0, 0, 9, 0x99, 0, 0, 1, 0x11]);
        let mut t = pair(7, 0x40);
        assert_eq!(
            update_tree(&mut s, &mut t, 0x00FF_FFF0, Bits24),
            Ok(TreeEnd::Equal(9, 0xAA))
        );
        assert_eq!((t.index, s.word(0x10), s.word(0x14)), (0x10, 7, 0x77));
        assert_eq!(s.stored, [0x10]);
        // A node whose second word is beyond the top of storage has it
        // at location 0.
        let mut storage = vec![0u8; 1 << 24];
        storage[..4].copy_from_slice(&0xCDu32.to_be_bytes());
        storage[0x00FF_FFFC..].copy_from_slice(&7u32.to_be_bytes());
        let mut s = Bytes {
            fence: 1 << 24,
            bytes: storage,
            hole: 0..0,
            read_only: 0,
            stored: Vec::new(),
        };
        let mut t = pair(7, 0x40);
        assert_eq!(
            update_tree(&mut s, &mut t, 0x00FF_FFDC, Bits24),
            Ok(TreeEnd::Equal(7, 0xCD))
        );
        // Ones in bits 0-6 of the index take part: X'80000040' becomes
        // X'40000020', whose node is at X'20' in the 24-bit mode.
        let mut s = tree((1, 0x11), (1, 0x11), (7, 0xAB));
        let mut t = pair(7, 0x8000_0040);
        assert_eq!(
            update_tree(&mut s, &mut t, 0, Bits24),
            Ok(TreeEnd::Equal(7, 0xAB))
        );
        assert_eq!(t.index, 0x4000_0020);
    }

    #[test]
    fn a_unit_of_a_tree_that_fails_leaves_the_units_before_it() {
        // The node at X'10' cannot be fetched: the index is the first
        // unit's, and that unit's exchange stays.
        let mut s = tree((3, 0x33), (9, 0x99), (8, 0x88));
        s.hole = 0x10..0x18;
        let mut t = pair(7, 0x40);
        assert_eq!(update_tree(&mut s, &mut t, 0, Bits24), Err(0x10));
        assert_eq!(
            t,
            Tree {
                key: 8,
                value: 0x88,
                index: 0x20
            }
        );
        assert_eq!((s.word(0x20), s.word(0x24)), (7, 0x77));
        // The node at X'20' is higher but cannot be stored: the index
        // is the unit's, the pair is not exchanged.
        let mut s = tree((3, 0x33), (9, 0x99), (8, 0x88));
        s.read_only = 0x28;
        let mut t = pair(7, 0x40);
        assert_eq!(update_tree(&mut s, &mut t, 0, Bits24), Err(0x20));
        assert_eq!(t, pair(7, 0x20));
        assert_eq!((s.word(0x20), s.word(0x24)), (8, 0x88));
    }

    /// Two operands of four halfwords at 0 and at X'10'.
    fn operands(first: [u16; 4], third: [u16; 4]) -> Bytes {
        let mut bytes: Vec<u8> = first.iter().flat_map(|h| h.to_be_bytes()).collect();
        bytes.resize(0x10, 0);
        bytes.extend(third.iter().flat_map(|h| h.to_be_bytes()));
        Bytes {
            fence: bytes.len() as u64,
            bytes,
            hole: 0..0,
            read_only: 0,
            stored: Vec::new(),
        }
    }

    fn cfc(s: &mut Bytes, index: &mut u32, limit: u16, low: bool) -> Result<CodewordEnd, u64> {
        compare_and_form_codeword(s, 0, 0x10, index, limit, low, Bits24)
    }

    #[test]
    fn a_codeword_is_formed_from_the_first_unequal_halfwords() {
        let unequal = |cc, codeword, interchange| {
            Ok(CodewordEnd::Unequal {
                cc,
                codeword,
                interchange,
            })
        };
        let text = [0x1122, 0x3344, 0x5566, 0x7788];
        // Equal to the limit: the index is past it.
        let mut s = operands(text, text);
        let mut index = 0;
        assert_eq!(cfc(&mut s, &mut index, 6, false), Ok(CodewordEnd::Equal));
        assert_eq!(index, 8);
        // The first operand low in its last halfword: from the high
        // operand, the complement of the third's halfword; from the low
        // one, the first's halfword and the bases interchanged.
        let mut s = operands([0x1122, 0x3344, 0x5566, 0x7780], text);
        let mut index = 0;
        assert_eq!(
            cfc(&mut s, &mut index, 6, false),
            unequal(1, 0x0008_8877, false)
        );
        assert_eq!(index, 6);
        let mut index = 0;
        assert_eq!(
            cfc(&mut s, &mut index, 6, true),
            unequal(2, 0x0008_7780, true)
        );
        // The first operand high.
        let mut s = operands([0x1122, 0x3344, 0x5566, 0x7790], text);
        let mut index = 0;
        assert_eq!(
            cfc(&mut s, &mut index, 6, false),
            unequal(2, 0x0008_886F, true)
        );
        let mut index = 0;
        assert_eq!(
            cfc(&mut s, &mut index, 6, true),
            unequal(1, 0x0008_7788, false)
        );
        // Unequal at the first halfword, and at the limit itself.
        let mut s = operands([0x0102, 0, 0, 0], [0x0103, 0, 0, 0]);
        let mut index = 0;
        assert_eq!(
            cfc(&mut s, &mut index, 6, false),
            unequal(1, 0x0002_FEFC, false)
        );
        let mut s = operands([0x1122, 0x3344, 0x5566, 0x7780], text);
        let mut index = 6;
        assert_eq!(
            cfc(&mut s, &mut index, 6, false),
            unequal(1, 0x0008_8877, false)
        );
        // What is unequal beyond the limit is not compared.
        let mut index = 0;
        assert_eq!(cfc(&mut s, &mut index, 4, false), Ok(CodewordEnd::Equal));
        assert_eq!(index, 6);
        // The halfwords are compared as unsigned numbers: X'8001' is
        // higher than X'7FFF'.
        let mut s = operands([0x8001, 0, 0, 0], [0x7FFF, 0, 0, 0]);
        let mut index = 0;
        assert_eq!(
            cfc(&mut s, &mut index, 6, false),
            unequal(2, 0x0002_7FFE, true)
        );
        let mut index = 0;
        assert_eq!(
            cfc(&mut s, &mut index, 6, true),
            unequal(1, 0x0002_7FFF, false)
        );
        // An index above the limit accesses nothing.
        s.fence = 0;
        let mut index = 8;
        assert_eq!(cfc(&mut s, &mut index, 6, true), Ok(CodewordEnd::Equal));
        assert_eq!(index, 8);
        // The index is bits 16-31 of the register; what is on its left
        // is counted with it and shifted out of the codeword.
        let mut s = operands([0x1122, 0x3344, 0x5566, 0x7780], text);
        let mut index = 0xABCD_0000;
        assert_eq!(
            cfc(&mut s, &mut index, 6, false),
            unequal(1, 0x0008_8877, false)
        );
        assert_eq!(index, 0xABCD_0006);
    }

    #[test]
    fn a_unit_of_a_comparison_that_fails_leaves_the_units_before_it() {
        // The third operand ends after two halfwords: the index is at
        // the third pair, which was not compared.
        let mut s = operands([1, 2, 3, 4], [1, 2, 3, 4]);
        s.fence = 0x14;
        let mut index = 0;
        assert_eq!(cfc(&mut s, &mut index, 6, false), Err(0x14));
        assert_eq!(index, 4);
        // A halfword whose second byte is beyond the top of storage has
        // it at location 0.
        let mut storage = vec![0u8; 1 << 24];
        storage[0] = 0x34;
        storage[0x00FF_FFFF] = 0x12;
        storage[0x100..0x102].copy_from_slice(&[0x12, 0x35]);
        let mut s = Bytes {
            fence: 1 << 24,
            bytes: storage,
            hole: 0..0,
            read_only: 0,
            stored: Vec::new(),
        };
        let mut index = 0;
        assert_eq!(
            compare_and_form_codeword(&mut s, 0x00FF_FFFF, 0x100, &mut index, 0, false, Bits24),
            Ok(CodewordEnd::Unequal {
                cc: 1,
                codeword: 0x0002_EDCA,
                interchange: false
            })
        );
        // The bases wrap in the mode with the index.
        let mut s = operands([1, 2, 3, 4], [1, 2, 3, 5]);
        let mut index = 0;
        assert_eq!(
            compare_and_form_codeword(
                &mut s,
                0xFF00_0000,
                0x0100_0010,
                &mut index,
                6,
                false,
                Bits24
            ),
            Ok(CodewordEnd::Unequal {
                cc: 1,
                codeword: 0x0008_FFFA,
                interchange: false
            })
        );
    }
}
