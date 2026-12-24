//! The message-security assist: what its instructions do with their
//! parameter block and operands, as functions of the storage and the
//! registers' values, without the CPU's type. The decoding, the
//! function codes that a configuration has, and the registers are the
//! CPU's.
//!
//! Cut 1 has the assist's base and its DEA facility, as ESA/390 defines
//! them (SA22-7201-08, pp. 7-26 to 7-35 and 7-55 to 7-66): CIPHER
//! MESSAGE ([`cipher_message`]), CIPHER MESSAGE WITH CHAINING (the same,
//! with `chaining`), COMPUTE MESSAGE AUTHENTICATION CODE
//! ([`compute_mac`]), COMPUTE INTERMEDIATE MESSAGE DIGEST
//! ([`intermediate_digest`]) and COMPUTE LAST MESSAGE DIGEST
//! ([`last_digest`]), with the DEA and TDEA ([`dea`]) and SHA-1
//! ([`sha1`]).
//!
//! Each function processes the second operand block by block, from its
//! left end, up to `limit` bytes, the CPU-determined amount of one
//! execution, and ends with condition code 0 when the operand is done
//! or 3 when bytes are left. Its accesses come in this order: the
//! parameter block first, whole (the store of a chaining value checked
//! before any is fetched), then for each block the second operand's
//! bytes and then the first operand's. An access that fails ends the
//! execution with the fault and, when blocks were processed before it,
//! where the instruction stands after them, the chaining value stored
//! for them ([`Stopped`]); the CPU decides whether that is the end of
//! an execution with condition code 3 or an interruption. The chaining
//! value is stored once, at the end of an execution.
//!
//! The functions with an encrypted key of extension 3 (`wrapping`, the
//! machine's [`wrap::Keys`]) find the wrapped key where the clear key
//! would be and the wrapping key's verification pattern behind it. They
//! fetch the parameter block whole as the others do, then compare the
//! pattern with the machine's: on a mismatch they end with condition
//! code 1 and access neither operand, as on the oracle (where the manual
//! leaves it unpredictable, SA22-7832-12, chapter 7, KM and KMC), and the
//! chaining value of KMC and KMAC counts as stored back unchanged; on a
//! match they unwrap the key and go on as with the clear key.

pub mod aes;
pub mod dea;
pub mod drng;
pub mod gf128;
pub mod sha1;
pub mod sha256;
pub mod sha512;
pub mod wrap;

use crate::general::AddressingMode;
use crate::strings::{Operand, Stopped};

/// Storage as the assist's instructions access it.
pub trait Storage {
    /// What an access ends with when it is not allowed: the family's
    /// access exception.
    type Fault;

    /// The bytes from an address on, all of them or none.
    fn fetch(&mut self, address: u64, buf: &mut [u8]) -> Result<(), Self::Fault>;

    /// Stores bytes from an address on, or none of them when the access
    /// to one of them is not allowed.
    fn store(&mut self, address: u64, bytes: &[u8]) -> Result<(), Self::Fault>;

    /// Whether `length` bytes from an address may be stored; nothing is
    /// stored.
    fn check_store(&mut self, address: u64, length: u64) -> Result<(), Self::Fault>;

    /// The `length` bytes at `address` count as stored, unchanged, without
    /// being written: their change bits and PER's storage alteration as
    /// for a store, the contents as they are.
    fn store_unchanged(&mut self, address: u64, length: u64) -> Result<(), Self::Fault>;

    /// Whether the stores made so far ask the execution to end with the
    /// block just stored: a storage-alteration event of PER, for which
    /// "fewer than 4K additional bytes are stored into the
    /// first-operand locations before the event is reported"
    /// (SA22-7201-08, p. 7-29).
    fn ends_execution(&self) -> bool;
}

/// How an execution ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct End {
    /// 0 when the second operand is done, 3 when bytes are left.
    pub cc: u8,
    /// The bytes of the second operand processed, by which the
    /// addresses advance and the length decreases.
    pub processed: u64,
}

/// The address `n` bytes after `address` in the mode.
const fn advance(address: u64, n: u64, mode: AddressingMode) -> u64 {
    address.wrapping_add(n) & mode.mask()
}

/// The end of an execution after `processed` bytes of `second`.
const fn end(second: Operand, processed: u64) -> End {
    End {
        cc: if processed == second.length { 0 } else { 3 },
        processed,
    }
}

/// The function of a cipher instruction: its algorithm, and what its
/// parameter block holds after the chaining value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Function {
    /// DEA with one key of 8 bytes.
    Dea,
    /// TDEA with two keys.
    Tdea128,
    /// TDEA with three keys.
    Tdea192,
    /// AES with a key of 16 bytes (message-security-assist extension 1).
    Aes128,
    /// AES with a key of 24 bytes (message-security-assist extension 2).
    Aes192,
    /// AES with a key of 32 bytes (message-security-assist extension 2).
    Aes256,
    /// KMC's pseudo-random-number generator with TDEA's three keys
    /// (message-security-assist extension 1).
    Prng,
}

impl Function {
    /// The bytes of the keys.
    pub const fn key_bytes(self) -> u64 {
        match self {
            Self::Dea => 8,
            Self::Tdea128 | Self::Aes128 => 16,
            Self::Tdea192 | Self::Prng | Self::Aes192 => 24,
            Self::Aes256 => 32,
        }
    }

    /// The bytes of a data block, and of the chaining value.
    pub const fn block_bytes(self) -> u64 {
        match self {
            Self::Aes128 | Self::Aes192 | Self::Aes256 => 16,
            _ => 8,
        }
    }

    /// The bytes of the wrapping key's verification pattern behind the
    /// wrapped key of the function with an encrypted key (extension 3):
    /// the DEA pattern's 24 for DEA and TDEA, the AES pattern's 32.
    pub const fn pattern_bytes(self) -> u64 {
        match self {
            Self::Aes128 | Self::Aes192 | Self::Aes256 => 32,
            _ => 24,
        }
    }
}

/// A function's cipher, with its keys.
enum Engine {
    Dea(dea::Cipher),
    Aes(aes::Cipher),
}

impl Engine {
    /// The block in `b` enciphered: its first 8 bytes for DEA and TDEA,
    /// all 16 for AES.
    fn encipher(&self, b: &mut [u8; 16]) {
        match self {
            Self::Dea(c) => {
                let x = c.encipher(u64::from_be_bytes(b[..8].try_into().unwrap()));
                b[..8].copy_from_slice(&x.to_be_bytes());
            }
            Self::Aes(c) => c.encipher(b),
        }
    }

    /// The same deciphered.
    fn decipher(&self, b: &mut [u8; 16]) {
        match self {
            Self::Dea(c) => {
                let x = c.decipher(u64::from_be_bytes(b[..8].try_into().unwrap()));
                b[..8].copy_from_slice(&x.to_be_bytes());
            }
            Self::Aes(c) => c.decipher(b),
        }
    }
}

/// The exclusive or of `b` into `a`.
fn xor(a: &mut [u8; 16], b: &[u8; 16]) {
    for (x, y) in a.iter_mut().zip(b) {
        *x ^= y;
    }
}

/// Fetches the keys at `address`.
fn cipher_at<S: Storage>(
    s: &mut S,
    function: Function,
    address: u64,
    wrapping: Option<&wrap::Keys>,
    mode: AddressingMode,
) -> Result<Option<Engine>, S::Fault> {
    let mut keys = [0u8; 32];
    let n = function.key_bytes();
    let keys = &mut keys[..n as usize];
    s.fetch(address, keys)?;
    let aes = matches!(
        function,
        Function::Aes128 | Function::Aes192 | Function::Aes256
    );
    if let Some(w) = wrapping {
        // The wrapped key, then the pattern of the wrapping key that
        // wrapped it: on a mismatch, no key.
        let mut pattern = [0u8; 32];
        let pattern = &mut pattern[..function.pattern_bytes() as usize];
        s.fetch(advance(address, n, mode), pattern)?;
        let current: &[u8] = if aes { &w.aes_pattern } else { &w.dea_pattern };
        if pattern != current {
            return Ok(None);
        }
        if aes {
            wrap::unwrap_aes(&w.aes, keys);
        } else {
            wrap::unwrap_dea(&w.dea, keys);
        }
    }
    Ok(Some(if aes {
        Engine::Aes(aes::Cipher::new(keys))
    } else {
        Engine::Dea(dea::Cipher::new(keys))
    }))
}

/// The end of an execution whose verification pattern does not match the
/// machine's: condition code 1, nothing processed.
const MISMATCH: End = End {
    cc: 1,
    processed: 0,
};

/// A mismatch's chaining value of KMC or KMAC, which counts as stored
/// back unchanged, without a write that could undo another CPU's store:
/// its store was checked at the start, before the compare (the priority
/// lists' 11.A.1), and "alteration is considered to take place whenever
/// storing is considered to take place for purposes of indicating
/// protection exceptions", the same value stored too (SA22-7832-12,
/// "Storage Alteration" of PER). So the change bit and PER's event come
/// as for a store, as on the oracle.
fn mismatch<S: Storage>(s: &mut S, parameters: u64, cv: &[u8]) -> Result<(), S::Fault> {
    s.store_unchanged(parameters, cv.len() as u64)
}

/// Fetches the chaining value of `n` bytes at `address` into `cv`, after
/// the check that it may be stored.
fn chaining_value<S: Storage>(s: &mut S, address: u64, cv: &mut [u8]) -> Result<(), S::Fault> {
    s.check_store(address, cv.len() as u64)?;
    s.fetch(address, cv)
}

/// CIPHER MESSAGE (KM) and, with `chaining`, CIPHER MESSAGE WITH
/// CHAINING (KMC): the second operand's blocks of 8 bytes (DEA, TDEA) or
/// 16 (AES) enciphered, or deciphered, into the first operand's
/// locations. KM's parameter block is the keys; KMC's is the chaining
/// value of a block's length and then the keys, and the chaining value
/// is the last ciphertext block processed, in deciphering too
/// (SA22-7201-08, figures 7-9 to 7-27; SA22-7832-12, figures 7-27 to
/// 7-30 and 7-60 to 7-63).
///
/// KMC's pseudo-random-number generator ([`Function::Prng`], which only
/// KMC has) ignores `decipher`: of each block P of the second operand
/// it makes T = TDEA(P), the block R = TDEA(T xor V) of the first
/// operand, and the next chaining value V = TDEA(R xor T)
/// (SA22-7832-12, figure 7-73; ANSI X9.17's generator with P in the
/// place of its date and time).
///
/// The second operand's length is a multiple of the block; when it is
/// zero, nothing is accessed.
#[allow(clippy::too_many_arguments)]
pub fn cipher_message<S: Storage>(
    s: &mut S,
    function: Function,
    wrapping: Option<&wrap::Keys>,
    decipher: bool,
    chaining: bool,
    parameters: u64,
    first: u64,
    second: Operand,
    limit: u64,
    mode: AddressingMode,
) -> Result<End, Stopped<S::Fault, End>> {
    let chain = if chaining { Mode::Cbc } else { Mode::Ecb };
    cipher(
        s, function, chain, wrapping, decipher, parameters, first, second, limit, mode,
    )
}

/// How a cipher instruction chains its blocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// KM: each block alone.
    Ecb,
    /// KMC: cipher-block chaining (and KMC's generator).
    Cbc,
    /// KMF: cipher feedback in segments of the given number of bytes,
    /// 1 to the block's (message-security-assist extension 4).
    Cfb(u64),
    /// KMO: output feedback (extension 4).
    Ofb,
    /// KMCTR: the counter blocks of the third operand at the given
    /// address (extension 4).
    Ctr(u64),
    /// KM's XTS functions: the XTS parameter after the key (extension 4).
    Xts,
}

/// The cipher instructions of every mode: KM, KMC ([`cipher_message`]),
/// and of extension 4 CIPHER MESSAGE WITH CIPHER FEEDBACK (KMF), WITH
/// OUTPUT FEEDBACK (KMO), WITH COUNTER (KMCTR), and KM's XTS functions
/// (SA22-7832-12, the instructions' figures). The parameter block of
/// KMC, KMF and KMO is the chaining value of a block's length and then
/// the key; KM's and KMCTR's the key alone; XTS's the key and then the
/// XTS parameter of 16 bytes; an encrypted key has the pattern behind it.
///
/// - CFB (`s` bytes a segment, the forward cipher both ways): the input
///   block I, first the chaining value, is enciphered, the leftmost `s`
///   bytes of the result added to the segment; the next input block is
///   I's rightmost b - s bytes and the ciphertext segment (the second
///   operand's when deciphering); the chaining value stored is the next
///   input block.
/// - OFB: the chaining value enciphered, added to the block, and kept as
///   the next chaining value.
/// - CTR: each counter block of the third operand enciphered and added;
///   nothing is stored in the parameter block.
/// - XTS: with T the XTS parameter, E(P xor T) xor T, deciphering with
///   the inverse cipher; T times 2 for the next block, and the next
///   block's T stored ([`gf128::xts_double`]).
///
/// The unit of an execution is the segment for CFB and the block
/// otherwise; one execution processes `limit` bytes, for CFB the least
/// multiple of the segment not below it, as on the oracle. The field that
/// is stored, the chaining value or the XTS parameter, has its store
/// checked first; when the pattern of an encrypted key is not the
/// machine's, it counts as stored unchanged ([`Storage::store_unchanged`])
/// and nothing is processed.
#[allow(clippy::too_many_arguments)]
pub fn cipher<S: Storage>(
    s: &mut S,
    function: Function,
    chain: Mode,
    wrapping: Option<&wrap::Keys>,
    decipher: bool,
    parameters: u64,
    first: u64,
    second: Operand,
    limit: u64,
    mode: AddressingMode,
) -> Result<End, Stopped<S::Fault, End>> {
    let second = second.in_mode(mode);
    if second.length == 0 {
        return Ok(end(second, 0));
    }
    let parameters = parameters & mode.mask();
    let start = |fault| Stopped {
        fault,
        before: None,
    };
    let n = function.block_bytes();
    let k = n as usize;
    // The field stored at the end: its address and length.
    let chained = matches!(chain, Mode::Cbc | Mode::Cfb(_) | Mode::Ofb);
    let keys = if chained {
        advance(parameters, n, mode)
    } else {
        parameters
    };
    let stored = match chain {
        Mode::Cbc | Mode::Cfb(_) | Mode::Ofb => Some((parameters, k)),
        Mode::Xts => {
            let pattern = if wrapping.is_some() {
                function.pattern_bytes()
            } else {
                0
            };
            Some((advance(keys, function.key_bytes() + pattern, mode), 16))
        }
        Mode::Ecb | Mode::Ctr(_) => None,
    };
    let mut cv = [0u8; 16];
    if let Some((address, length)) = stored {
        chaining_value(s, address, &mut cv[..length]).map_err(start)?;
    }
    let Some(cipher) = cipher_at(s, function, keys, wrapping, mode).map_err(start)? else {
        if let Some((address, length)) = stored {
            mismatch(s, address, &cv[..length]).map_err(start)?;
        }
        return Ok(MISMATCH);
    };
    let unit = match chain {
        Mode::Cfb(segment) => segment,
        _ => n,
    };
    let amount = second.length.min(limit.next_multiple_of(unit));
    let mut done = 0;
    let mut fault = None;
    while done < amount {
        let u = unit as usize;
        let mut input = [0u8; 16];
        if let Err(f) = s.fetch(advance(second.address, done, mode), &mut input[..u]) {
            fault = Some(f);
            break;
        }
        let mut output = input;
        let mut next = cv;
        match (chain, function, decipher) {
            (Mode::Cbc, Function::Prng, _) => {
                let mut t = input;
                cipher.encipher(&mut t);
                output = t;
                xor(&mut output, &cv);
                cipher.encipher(&mut output);
                next = output;
                xor(&mut next, &t);
                cipher.encipher(&mut next);
            }
            (Mode::Ecb, _, false) => cipher.encipher(&mut output),
            (Mode::Ecb, _, true) => cipher.decipher(&mut output),
            (Mode::Cbc, _, false) => {
                xor(&mut output, &cv);
                cipher.encipher(&mut output);
                next = output;
            }
            (Mode::Cbc, _, true) => {
                cipher.decipher(&mut output);
                xor(&mut output, &cv);
                next = input;
            }
            (Mode::Cfb(_), _, _) => {
                let mut o = cv;
                cipher.encipher(&mut o);
                for (x, y) in output[..u].iter_mut().zip(o) {
                    *x ^= y;
                }
                let segment = if decipher { &input } else { &output };
                next[..k - u].copy_from_slice(&cv[u..k]);
                next[k - u..k].copy_from_slice(&segment[..u]);
            }
            (Mode::Ofb, _, _) => {
                cipher.encipher(&mut next);
                xor(&mut output, &next);
            }
            (Mode::Ctr(third), _, _) => {
                let mut r = [0u8; 16];
                if let Err(f) = s.fetch(advance(third, done, mode), &mut r[..k]) {
                    fault = Some(f);
                    break;
                }
                cipher.encipher(&mut r);
                xor(&mut output, &r);
            }
            (Mode::Xts, _, _) => {
                xor(&mut output, &cv);
                if decipher {
                    cipher.decipher(&mut output);
                } else {
                    cipher.encipher(&mut output);
                }
                xor(&mut output, &cv);
                next = gf128::xts_double(cv);
            }
        }
        if let Err(f) = s.store(advance(first, done, mode), &output[..u]) {
            fault = Some(f);
            break;
        }
        cv = next;
        done += unit;
        if s.ends_execution() {
            break;
        }
    }
    finish(
        s,
        stored.map(|(address, length)| (address, &cv[..length])),
        second,
        done,
        fault,
    )
}

/// COMPUTE MESSAGE AUTHENTICATION CODE (KMAC) with a DEA function: the
/// chaining value enciphered with each block of 8 bytes of the second
/// operand added (SA22-7201-08, figures 7-54 to 7-59). The parameter
/// block is the chaining value and then the keys. The second operand's
/// length is a multiple of 8; when it is zero, nothing is accessed.
pub fn compute_mac<S: Storage>(
    s: &mut S,
    function: Function,
    wrapping: Option<&wrap::Keys>,
    parameters: u64,
    second: Operand,
    limit: u64,
    mode: AddressingMode,
) -> Result<End, Stopped<S::Fault, End>> {
    let second = second.in_mode(mode);
    if second.length == 0 {
        return Ok(end(second, 0));
    }
    let parameters = parameters & mode.mask();
    let start = |fault| Stopped {
        fault,
        before: None,
    };
    let n = function.block_bytes();
    let k = n as usize;
    let mut cv = [0u8; 16];
    chaining_value(s, parameters, &mut cv[..k]).map_err(start)?;
    let Some(cipher) =
        cipher_at(s, function, advance(parameters, n, mode), wrapping, mode).map_err(start)?
    else {
        mismatch(s, parameters, &cv[..k]).map_err(start)?;
        return Ok(MISMATCH);
    };
    let amount = second.length.min(limit);
    let mut done = 0;
    let mut fault = None;
    while done < amount {
        let mut b = [0u8; 16];
        if let Err(f) = s.fetch(advance(second.address, done, mode), &mut b[..k]) {
            fault = Some(f);
            break;
        }
        xor(&mut cv, &b);
        cipher.encipher(&mut cv);
        done += n;
    }
    finish(s, Some((parameters, &cv[..k])), second, done, fault)
}

/// COMPUTE INTERMEDIATE MESSAGE DIGEST's GHASH (KIMD, the code 65;
/// message-security-assist extension 4): the chaining value Y, then
/// for each block M of 16 bytes Y = (Y xor M) times the hash subkey H,
/// in SP 800-38D's multiplication ([`gf128::gcm_multiply`];
/// SA22-7832-12, Figure 7-231). The parameter block is the chaining
/// value and then H. The second operand's length is a multiple of 16;
/// when it is zero, nothing is accessed.
pub fn ghash<S: Storage>(
    s: &mut S,
    parameters: u64,
    second: Operand,
    limit: u64,
    mode: AddressingMode,
) -> Result<End, Stopped<S::Fault, End>> {
    let second = second.in_mode(mode);
    if second.length == 0 {
        return Ok(end(second, 0));
    }
    let parameters = parameters & mode.mask();
    let start = |fault| Stopped {
        fault,
        before: None,
    };
    let mut y = [0u8; 16];
    chaining_value(s, parameters, &mut y).map_err(start)?;
    let mut h = [0u8; 16];
    s.fetch(advance(parameters, 16, mode), &mut h)
        .map_err(start)?;
    let amount = second.length.min(limit);
    let mut done = 0;
    let mut fault = None;
    while done < amount {
        let mut m = [0u8; 16];
        if let Err(f) = s.fetch(advance(second.address, done, mode), &mut m) {
            fault = Some(f);
            break;
        }
        xor(&mut y, &m);
        y = gf128::gcm_multiply(y, h);
        done += 16;
    }
    finish(s, Some((parameters, &y)), second, done, fault)
}

/// The condition code of PERFORM CRYPTOGRAPHIC COMPUTATION (PCC) when
/// its function is done: 0 done, 1 the pattern of an encrypted key not
/// the machine's, 2 the message length or the bit index out of range.
/// PCC changes no register.
pub type Pcc<F> = Result<u8, F>;

/// The last block's CMAC by a DEA, TDEA or AES function of PCC
/// (SA22-7832-12, pp. 7-320 to 7-328): the parameter block is the
/// message length ML in bits (a byte), 7 bytes not used, the message
/// block, the chaining value, and the key (or the wrapped key and the
/// pattern). With L the key's encryption of zeros, Kx = L << 1 and Ky = Kx
/// << 1, each with R (27 for a block of 8 bytes, 135 for 16) added when
/// the bit shifted out is one, the CMAC is the encryption of the block
/// (ML bits, then a one and zeros when fewer than the block's) with Kx
/// (a whole block) or Ky added, and the chaining value; it is stored over
/// the chaining value. An ML above the block's bits is condition code 2.
///
/// The chaining value's store is checked first; when condition code 1 or
/// 2 ends the function, it counts as stored unchanged, as on the oracle.
pub fn last_block_cmac<S: Storage>(
    s: &mut S,
    function: Function,
    wrapping: Option<&wrap::Keys>,
    parameters: u64,
    mode: AddressingMode,
) -> Pcc<S::Fault> {
    let parameters = parameters & mode.mask();
    let n = function.block_bytes();
    let k = n as usize;
    let icv_at = advance(parameters, 8 + n, mode);
    let mut icv = [0u8; 16];
    chaining_value(s, icv_at, &mut icv[..k])?;
    let mut head = [0u8; 24];
    s.fetch(parameters, &mut head[..8 + k])?;
    let Some(cipher) = cipher_at(s, function, advance(icv_at, n, mode), wrapping, mode)? else {
        s.store_unchanged(icv_at, n)?;
        return Ok(1);
    };
    let ml = u64::from(head[0]);
    if ml > 8 * n {
        s.store_unchanged(icv_at, n)?;
        return Ok(2);
    }
    let r: u8 = if k == 8 { 27 } else { 135 };
    let shift = |v: [u8; 16]| -> [u8; 16] {
        let mut o = [0u8; 16];
        for i in 0..k {
            o[i] = v[i] << 1 | if i + 1 < k { v[i + 1] >> 7 } else { 0 };
        }
        if v[0] & 0x80 != 0 {
            o[k - 1] ^= r;
        }
        o
    };
    let mut l = [0u8; 16];
    cipher.encipher(&mut l);
    let kx = shift(l);
    let ky = shift(kx);
    let mut m = [0u8; 16];
    m[..k].copy_from_slice(&head[8..8 + k]);
    if ml == 8 * n {
        xor(&mut m, &kx);
    } else {
        // The ML leftmost bits, a one, zeros.
        let bits = ml as usize;
        for (i, byte) in m.iter_mut().enumerate().take(k) {
            let keep = bits.saturating_sub(8 * i).min(8);
            *byte &= !(0xFFu8.checked_shr(keep as u32).unwrap_or(0));
            if bits / 8 == i {
                *byte |= 0x80 >> (bits % 8);
            }
        }
        xor(&mut m, &ky);
    }
    xor(&mut m, &icv);
    cipher.encipher(&mut m);
    s.store(icv_at, &m[..k])?;
    Ok(0)
}

/// The XTS parameter by an AES function of PCC (SA22-7832-12, pp. 7-328
/// to 7-333): the parameter block is the key (or the wrapped key and the
/// pattern), the tweak i, the block sequential number j, the
/// intermediate bit index t and the XTS parameter, 16 bytes each. The XTS
/// parameter is the encryption of i times 2 to the power j
/// ([`gf128::xts_power`]); with j zero it is the encryption of i. A t from
/// 1 to 127 continues from the XTS parameter in the block with j's bits
/// from t on; a t above 127 with j nonzero is condition code 2.
///
/// Model choices, as on the oracle: all of j's bits in one execution, so
/// condition code 3 is not set; t is set to 128 when the function is done,
/// j zero too. The XTS parameter's store is checked first, then the
/// block is fetched; t's store is checked with the result's, or when
/// condition code 1 or 2 ends the function and both count as stored
/// unchanged (the oracle checks t only before it stores the result:
/// H99).
pub fn xts_parameter<S: Storage>(
    s: &mut S,
    function: Function,
    wrapping: Option<&wrap::Keys>,
    parameters: u64,
    mode: AddressingMode,
) -> Pcc<S::Fault> {
    let parameters = parameters & mode.mask();
    let pattern = if wrapping.is_some() {
        function.pattern_bytes()
    } else {
        0
    };
    let key = function.key_bytes() + pattern;
    let i_at = advance(parameters, key, mode);
    let t_at = advance(i_at, 32, mode);
    s.check_store(advance(t_at, 16, mode), 16)?;
    let mut block = [0u8; 128];
    s.fetch(parameters, &mut block[..key as usize + 64])?;
    let mut fields = [0u8; 64];
    fields.copy_from_slice(&block[key as usize..key as usize + 64]);
    let Some(cipher) = cipher_at(s, function, parameters, wrapping, mode)? else {
        s.store_unchanged(t_at, 32)?;
        return Ok(1);
    };
    let word = |at: usize| u128::from_be_bytes(fields[at..at + 16].try_into().unwrap());
    let (j, t) = (word(16), word(32));
    if j != 0 && t > 127 {
        s.store_unchanged(t_at, 32)?;
        return Ok(2);
    }
    let mut x: [u8; 16] = fields[..16].try_into().unwrap();
    if j == 0 || t == 0 {
        cipher.encipher(&mut x);
    } else {
        x = fields[48..].try_into().unwrap();
    }
    if j != 0 {
        // The bits of j from t on: 0 is the leftmost.
        let e = j & (u128::MAX >> t);
        x = gf128::xts_multiply(x, gf128::xts_power(e));
    }
    let mut out = [0u8; 32];
    out[15] = 128;
    out[16..].copy_from_slice(&x);
    s.store(t_at, &out)?;
    Ok(0)
}

/// The end of an execution: the chaining value stored when blocks were
/// processed, and the fault, if one came, with where the instruction
/// stands before it. The chaining value's store was checked before
/// anything was fetched.
fn finish<S: Storage>(
    s: &mut S,
    chaining: Option<(u64, &[u8])>,
    second: Operand,
    done: u64,
    fault: Option<S::Fault>,
) -> Result<End, Stopped<S::Fault, End>> {
    if done != 0
        && let Some((address, cv)) = chaining
        && let Err(f) = s.store(address, cv)
    {
        return Err(Stopped {
            fault: f,
            before: None,
        });
    }
    match fault {
        Some(fault) => Err(Stopped {
            fault,
            before: (done != 0).then(|| end(second, done)),
        }),
        None => Ok(end(second, done)),
    }
}

/// The function of a digest instruction: the block digest algorithm, its
/// chaining value, H0-H4 or H0-H7 of 4 bytes each or H0-H7 of 8, its
/// block, and the message bit length of KLMD's parameter block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Digest {
    /// SHA-1 (the assist's base).
    Sha1,
    /// SHA-256 (message-security-assist extension 1).
    Sha256,
    /// SHA-512 (message-security-assist extension 2).
    Sha512,
}

impl Digest {
    /// The bytes of the chaining value, which the message bit length
    /// follows in KLMD's parameter block.
    pub const fn value_bytes(self) -> u64 {
        match self {
            Self::Sha1 => 20,
            Self::Sha256 => 32,
            Self::Sha512 => 64,
        }
    }

    /// The bytes of a message block.
    pub const fn block_bytes(self) -> u64 {
        match self {
            Self::Sha512 => 128,
            _ => 64,
        }
    }

    /// The bytes of the message bit length.
    pub const fn length_bytes(self) -> u64 {
        match self {
            Self::Sha512 => 16,
            _ => 8,
        }
    }

    /// The chaining value `h`, in bytes, after the block in `block`.
    fn block(self, h: &mut [u8; 64], block: &[u8; 128]) {
        self.with_words(h, |words| match words {
            Words::Sha1(w) => sha1::block(w, block[..64].try_into().unwrap()),
            Words::Sha256(w) => sha256::block(w, block[..64].try_into().unwrap()),
            Words::Sha512(w) => sha512::block(w, block),
        });
    }

    /// The chaining value `h` after the last part of a message and its
    /// padding by `bits`.
    fn pad(self, h: &mut [u8; 64], last: &[u8], bits: u128) {
        self.with_words(h, |words| match words {
            Words::Sha1(w) => sha1::pad(w, last, bits as u64),
            Words::Sha256(w) => sha256::pad(w, last, bits as u64),
            Words::Sha512(w) => sha512::pad(w, last, bits),
        });
    }

    /// `f` on the words of the chaining value in `h`.
    fn with_words(self, h: &mut [u8; 64], f: impl FnOnce(Words)) {
        let word =
            |h: &[u8; 64], i: usize| u32::from_be_bytes(h[4 * i..4 * i + 4].try_into().unwrap());
        match self {
            Self::Sha1 => {
                let mut w: [u32; 5] = core::array::from_fn(|i| word(h, i));
                f(Words::Sha1(&mut w));
                for (i, x) in w.iter().enumerate() {
                    h[4 * i..4 * i + 4].copy_from_slice(&x.to_be_bytes());
                }
            }
            Self::Sha256 => {
                let mut w: [u32; 8] = core::array::from_fn(|i| word(h, i));
                f(Words::Sha256(&mut w));
                for (i, x) in w.iter().enumerate() {
                    h[4 * i..4 * i + 4].copy_from_slice(&x.to_be_bytes());
                }
            }
            Self::Sha512 => {
                let mut w: [u64; 8] = core::array::from_fn(|i| {
                    u64::from_be_bytes(h[8 * i..8 * i + 8].try_into().unwrap())
                });
                f(Words::Sha512(&mut w));
                for (i, x) in w.iter().enumerate() {
                    h[8 * i..8 * i + 8].copy_from_slice(&x.to_be_bytes());
                }
            }
        }
    }
}

/// The words of a chaining value.
enum Words<'a> {
    Sha1(&'a mut [u32; 5]),
    Sha256(&'a mut [u32; 8]),
    Sha512(&'a mut [u64; 8]),
}

/// Fetches the chaining value at `address`, after the check that it may
/// be stored.
fn digest_value<S: Storage>(s: &mut S, digest: Digest, address: u64) -> Result<[u8; 64], S::Fault> {
    let mut h = [0u8; 64];
    let n = digest.value_bytes();
    s.check_store(address, n)?;
    s.fetch(address, &mut h[..n as usize])?;
    Ok(h)
}

/// The second operand's whole blocks, up to `amount` bytes, into the
/// chaining value: the bytes processed, and the fault that ended them
/// early.
fn digest_blocks<S: Storage>(
    s: &mut S,
    digest: Digest,
    h: &mut [u8; 64],
    second: Operand,
    amount: u64,
    mode: AddressingMode,
) -> (u64, Option<S::Fault>) {
    let n = digest.block_bytes();
    let mut done = 0;
    while done < amount {
        let mut b = [0u8; 128];
        if let Err(f) = s.fetch(advance(second.address, done, mode), &mut b[..n as usize]) {
            return (done, Some(f));
        }
        digest.block(h, &b);
        done += n;
    }
    (done, None)
}

/// COMPUTE INTERMEDIATE MESSAGE DIGEST (KIMD) with SHA-1, SHA-256 or
/// SHA-512: the second operand's blocks of 64 or 128 bytes into the
/// chaining value of the parameter block (SA22-7201-08, figures 7-40 to
/// 7-42; SA22-7832-12, figures 7-216 to 7-219). The length is a
/// multiple of the block; when it is zero, nothing is accessed.
pub fn intermediate_digest<S: Storage>(
    s: &mut S,
    digest: Digest,
    parameters: u64,
    second: Operand,
    limit: u64,
    mode: AddressingMode,
) -> Result<End, Stopped<S::Fault, End>> {
    let second = second.in_mode(mode);
    if second.length == 0 {
        return Ok(end(second, 0));
    }
    let parameters = parameters & mode.mask();
    let mut h = digest_value(s, digest, parameters).map_err(|fault| Stopped {
        fault,
        before: None,
    })?;
    let (done, fault) = digest_blocks(s, digest, &mut h, second, second.length.min(limit), mode);
    let n = digest.value_bytes() as usize;
    finish(s, Some((parameters, &h[..n])), second, done, fault)
}

/// COMPUTE LAST MESSAGE DIGEST (KLMD) with SHA-1, SHA-256 or SHA-512:
/// the second operand's whole blocks into the chaining value, and then
/// the rest of it with the padding by the message bit length, of 8 bytes
/// or of 16 for SHA-512, that follows the chaining value in the
/// parameter block (SA22-7201-08, figures 7-43 to 7-47; SA22-7832-12,
/// figures 7-241 to 7-250). The length need not be a multiple of the
/// block.
///
/// An execution processes whole blocks, up to `limit` bytes. When fewer
/// bytes than a block are left after them, it pads them and ends with
/// condition code 0; when more are left, with condition code 3. With
/// `alone`, the padding of bytes left after whole blocks is an
/// execution of its own: the execution that processed whole blocks ends
/// with condition code 3. When the whole blocks end the operand, the
/// padding comes in the same execution in any case: the manual has
/// "after all bytes in the second operand ... have been processed, the
/// padding operation is performed, and then normal completion occurs",
/// and condition code 3 only with a length left that is not zero
/// (SA22-7201-08, p. 7-57).
pub fn last_digest<S: Storage>(
    s: &mut S,
    digest: Digest,
    parameters: u64,
    second: Operand,
    limit: u64,
    alone: bool,
    mode: AddressingMode,
) -> Result<End, Stopped<S::Fault, End>> {
    let second = second.in_mode(mode);
    let parameters = parameters & mode.mask();
    let start = |fault| Stopped {
        fault,
        before: None,
    };
    let mut h = digest_value(s, digest, parameters).map_err(start)?;
    let n = digest.value_bytes();
    let mut mbl = [0u8; 16];
    let length = digest.length_bytes() as usize;
    s.fetch(advance(parameters, n, mode), &mut mbl[16 - length..])
        .map_err(start)?;
    let bits = u128::from_be_bytes(mbl);
    let n = n as usize;
    let block = digest.block_bytes();
    let whole = second.length - second.length % block;
    let (done, fault) = digest_blocks(s, digest, &mut h, second, whole.min(limit), mode);
    let rest = second.length - done;
    if fault.is_some() || rest >= block || (alone && done != 0 && rest != 0) {
        return finish(s, Some((parameters, &h[..n])), second, done, fault);
    }
    let mut last = [0u8; 127];
    let last = &mut last[..rest as usize];
    if !last.is_empty()
        && let Err(fault) = s.fetch(advance(second.address, done, mode), last)
    {
        return finish(s, Some((parameters, &h[..n])), second, done, Some(fault));
    }
    digest.pad(&mut h, last, bits);
    s.store(parameters, &h[..n]).map_err(start)?;
    Ok(end(second, second.length))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Storage of the 24-bit addressing mode with 64K bytes at the
    /// bottom and 64K at the top, from which an operand wraps to the
    /// bottom; an address beyond 24 bits is a fault. With a range whose
    /// accesses fail, one whose stores fail, and one whose stores end an
    /// execution; the stores are counted.
    struct Mem {
        bytes: Vec<u8>,
        bad: core::ops::Range<u64>,
        read_only: core::ops::Range<u64>,
        event: core::ops::Range<u64>,
        seen: bool,
        stores: usize,
    }

    impl Mem {
        fn new() -> Self {
            Self {
                bytes: vec![0; 0x20000],
                bad: 0..0,
                read_only: 0..0,
                event: 0..0,
                seen: false,
                stores: 0,
            }
        }
        /// The place of an address of 24 bits.
        fn index(a: u64) -> usize {
            if a >= 0xFF_0000 {
                (a - 0xFF_0000) as usize + 0x10000
            } else {
                a as usize
            }
        }
        fn put(&mut self, address: u64, data: &[u8]) {
            for (i, &d) in data.iter().enumerate() {
                let k = Self::index((address + i as u64) & 0xFF_FFFF);
                self.bytes[k] = d;
            }
        }
        fn get(&self, address: u64, n: usize) -> Vec<u8> {
            (0..n as u64)
                .map(|i| self.bytes[Self::index((address + i) & 0xFF_FFFF)])
                .collect()
        }
        fn check(&self, address: u64, n: u64, store: bool) -> Result<(), u64> {
            if address > 0xFF_FFFF {
                return Err(address);
            }
            for i in 0..n {
                let a = (address + i) & 0xFF_FFFF;
                if self.bad.contains(&a)
                    || store && self.read_only.contains(&a)
                    || (0x10000..0xFF_0000).contains(&a)
                {
                    return Err(a);
                }
            }
            Ok(())
        }
    }

    impl Storage for Mem {
        type Fault = u64;
        fn fetch(&mut self, address: u64, buf: &mut [u8]) -> Result<(), u64> {
            self.check(address, buf.len() as u64, false)?;
            buf.copy_from_slice(&self.get(address, buf.len()));
            Ok(())
        }
        fn store(&mut self, address: u64, bytes: &[u8]) -> Result<(), u64> {
            self.check(address, bytes.len() as u64, true)?;
            self.put(address, bytes);
            self.stores += 1;
            let n = bytes.len() as u64;
            if self.event.start < address + n && address < self.event.end {
                self.seen = true;
            }
            Ok(())
        }
        fn check_store(&mut self, address: u64, length: u64) -> Result<(), u64> {
            self.check(address, length, true)
        }
        fn store_unchanged(&mut self, address: u64, length: u64) -> Result<(), u64> {
            self.check(address, length, true)?;
            self.stores += 1;
            Ok(())
        }
        fn ends_execution(&self) -> bool {
            self.seen
        }
    }

    const M: AddressingMode = AddressingMode::Bits24;
    const NOW: [u8; 24] = *b"Now is the time for all ";
    const KEY: [u8; 8] = 0x0123_4567_89AB_CDEFu64.to_be_bytes();

    fn op(address: u64, length: u64) -> Operand {
        Operand { address, length }
    }

    #[test]
    fn cipher_message_and_chaining() {
        let mut m = Mem::new();
        m.put(0x100, &KEY);
        m.put(0x1000, &NOW);
        let e = cipher_message(
            &mut m,
            Function::Dea,
            None,
            false,
            false,
            0x100,
            0x2000,
            op(0x1000, 24),
            0x4000,
            M,
        );
        assert_eq!(
            e,
            Ok(End {
                cc: 0,
                processed: 24
            })
        );
        assert_eq!(m.get(0x2000, 8), 0x3FA4_0E8A_984D_4815u64.to_be_bytes());
        // FIPS 81's CBC example, with its initialization vector.
        m.put(0x200, &0x1234_5678_90AB_CDEFu64.to_be_bytes());
        m.put(0x208, &KEY);
        let e = cipher_message(
            &mut m,
            Function::Dea,
            None,
            false,
            true,
            0x200,
            0x3000,
            op(0x1000, 24),
            0x4000,
            M,
        );
        assert_eq!(
            e,
            Ok(End {
                cc: 0,
                processed: 24
            })
        );
        let c = [
            0xE5C7_CDDE_872B_F27Cu64,
            0x43E9_3400_8C38_9C0F,
            0x6837_8849_9A7C_05F6,
        ];
        for (i, c) in c.iter().enumerate() {
            assert_eq!(m.get(0x3000 + 8 * i as u64, 8), c.to_be_bytes());
        }
        assert_eq!(m.get(0x200, 8), c[2].to_be_bytes());
        // Deciphered back, the chaining value is the last ciphertext block.
        m.put(0x200, &0x1234_5678_90AB_CDEFu64.to_be_bytes());
        let e = cipher_message(
            &mut m,
            Function::Dea,
            None,
            true,
            true,
            0x200,
            0x4000,
            op(0x3000, 24),
            0x4000,
            M,
        );
        assert_eq!(
            e,
            Ok(End {
                cc: 0,
                processed: 24
            })
        );
        assert_eq!(m.get(0x4000, 24), NOW);
        assert_eq!(m.get(0x200, 8), c[2].to_be_bytes());
    }

    #[test]
    fn chaining_over_two_executions_is_one() {
        let mut m = Mem::new();
        m.put(0x200, &[0; 8]);
        m.put(0x208, &KEY);
        m.put(0x1000, &NOW);
        let one = cipher_message(
            &mut m,
            Function::Dea,
            None,
            false,
            true,
            0x200,
            0x2000,
            op(0x1000, 24),
            8,
            M,
        );
        assert_eq!(
            one,
            Ok(End {
                cc: 3,
                processed: 8
            })
        );
        let two = cipher_message(
            &mut m,
            Function::Dea,
            None,
            false,
            true,
            0x200,
            0x2008,
            op(0x1008, 16),
            8,
            M,
        );
        assert_eq!(
            two,
            Ok(End {
                cc: 3,
                processed: 8
            })
        );
        let three = cipher_message(
            &mut m,
            Function::Dea,
            None,
            false,
            true,
            0x200,
            0x2010,
            op(0x1010, 8),
            8,
            M,
        );
        assert_eq!(
            three,
            Ok(End {
                cc: 0,
                processed: 8
            })
        );
        let split = m.get(0x2000, 24).to_vec();
        m.put(0x200, &[0; 8]);
        let whole = cipher_message(
            &mut m,
            Function::Dea,
            None,
            false,
            true,
            0x200,
            0x3000,
            op(0x1000, 24),
            0x4000,
            M,
        );
        assert_eq!(
            whole,
            Ok(End {
                cc: 0,
                processed: 24
            })
        );
        assert_eq!(m.get(0x3000, 24), split);
        // KMAC is the last block of the chain from zero.
        m.put(0x300, &[0; 8]);
        m.put(0x308, &KEY);
        assert_eq!(
            compute_mac(
                &mut m,
                Function::Dea,
                None,
                0x300,
                op(0x1000, 24),
                0x4000,
                M
            ),
            Ok(End {
                cc: 0,
                processed: 24
            })
        );
        assert_eq!(m.get(0x300, 8), &split[16..]);
    }

    #[test]
    fn a_fault_in_the_middle_keeps_what_came_before() {
        let mut m = Mem::new();
        m.put(0x200, &[0; 8]);
        m.put(0x208, &KEY);
        m.bad = 0x2010..0x2011;
        let e = cipher_message(
            &mut m,
            Function::Dea,
            None,
            false,
            true,
            0x200,
            0x2000,
            op(0x1000, 32),
            0x4000,
            M,
        );
        assert_eq!(
            e,
            Err(Stopped {
                fault: 0x2010,
                before: Some(End {
                    cc: 3,
                    processed: 16
                })
            })
        );
        assert_eq!(m.get(0x200, 8), m.get(0x2008, 8).to_vec());
        // At the first block nothing is stored.
        m.put(0x200, &[0xEE; 8]);
        let e = cipher_message(
            &mut m,
            Function::Dea,
            None,
            false,
            true,
            0x200,
            0x2010,
            op(0x1000, 32),
            0x4000,
            M,
        );
        assert_eq!(
            e,
            Err(Stopped {
                fault: 0x2010,
                before: None
            })
        );
        assert_eq!(m.get(0x200, 8), [0xEE; 8]);
        // The chaining value's store comes first.
        m.bad = 0x204..0x205;
        let e = compute_mac(
            &mut m,
            Function::Dea,
            None,
            0x200,
            op(0x1000, 32),
            0x4000,
            M,
        );
        assert_eq!(
            e,
            Err(Stopped {
                fault: 0x204,
                before: None
            })
        );
    }

    #[test]
    fn a_per_event_ends_the_execution_with_its_block() {
        let mut m = Mem::new();
        m.put(0x100, &KEY);
        m.event = 0x2010..0x2011;
        let e = cipher_message(
            &mut m,
            Function::Dea,
            None,
            false,
            false,
            0x100,
            0x2000,
            op(0x1000, 64),
            0x4000,
            M,
        );
        assert_eq!(
            e,
            Ok(End {
                cc: 3,
                processed: 24
            })
        );
    }

    #[test]
    fn length_zero_accesses_nothing_but_klmd_pads() {
        let mut m = Mem::new();
        m.bad = 0..0x10000;
        for f in [Function::Dea, Function::Tdea128, Function::Tdea192] {
            assert_eq!(
                cipher_message(&mut m, f, None, false, true, 0, 0, op(0, 0), 0x4000, M),
                Ok(End {
                    cc: 0,
                    processed: 0
                })
            );
            assert_eq!(
                compute_mac(&mut m, f, None, 0, op(0, 0), 0x4000, M),
                Ok(End {
                    cc: 0,
                    processed: 0
                })
            );
        }
        assert_eq!(
            intermediate_digest(&mut m, Digest::Sha1, 0, op(0, 0), 0x4000, M),
            Ok(End {
                cc: 0,
                processed: 0
            })
        );
        assert_eq!(
            last_digest(&mut m, Digest::Sha1, 0x40, op(0, 0), 0x4000, true, M),
            Err(Stopped {
                fault: 0x40,
                before: None
            })
        );
        m.bad = 0..0;
        let mut p = [0u8; 28];
        for (i, w) in sha1::INITIAL.iter().enumerate() {
            p[4 * i..4 * i + 4].copy_from_slice(&w.to_be_bytes());
        }
        m.put(0x40, &p);
        assert_eq!(
            last_digest(&mut m, Digest::Sha1, 0x40, op(0, 0), 0x4000, true, M),
            Ok(End {
                cc: 0,
                processed: 0
            })
        );
        assert_eq!(m.get(0x40, 4), [0xDA, 0x39, 0xA3, 0xEE]);
    }

    /// The executions of KLMD over `message`, each after the one before
    /// as a program that branches back on condition code 3 has them;
    /// the first with `alone`. The ends and the digest.
    fn digest_of(message: &[u8], limit: u64, alone: bool) -> (Vec<(u8, u64)>, [u8; 20]) {
        let mut m = Mem::new();
        let mut p = [0u8; 28];
        for (i, w) in sha1::INITIAL.iter().enumerate() {
            p[4 * i..4 * i + 4].copy_from_slice(&w.to_be_bytes());
        }
        p[20..].copy_from_slice(&(message.len() as u64 * 8).to_be_bytes());
        m.put(0x40, &p);
        m.put(0x1000, message);
        let mut ends = Vec::new();
        let mut o = op(0x1000, message.len() as u64);
        let mut alone = alone;
        loop {
            let e = last_digest(&mut m, Digest::Sha1, 0x40, o, limit, alone, M).unwrap();
            ends.push((e.cc, e.processed));
            o.address += e.processed;
            o.length -= e.processed;
            if e.cc == 0 {
                break;
            }
            alone = true;
        }
        (ends, m.get(0x40, 20).try_into().unwrap())
    }

    #[test]
    fn last_digest_pads_with_its_whole_blocks_or_alone() {
        let abc = digest_of(b"abc", 0x4000, true);
        assert_eq!(abc.0, [(0, 3)]);
        assert_eq!(abc.1[..4], [0xA9, 0x99, 0x3E, 0x36]);
        // 119 bytes: a whole block and the padding of 55 in one
        // execution, or in two.
        let m: Vec<u8> = (0..119).map(|i| i as u8).collect();
        let (ends, d) = digest_of(&m, 0x4000, false);
        assert_eq!(ends, [(0, 119)]);
        let (ends, e) = digest_of(&m, 0x4000, true);
        assert_eq!(ends, [(3, 64), (0, 55)]);
        assert_eq!(d, e);
        // 128 bytes: the padding with the last whole block, in any case.
        let m: Vec<u8> = (0..128).map(|i| i as u8).collect();
        let (ends, d) = digest_of(&m, 0x4000, true);
        assert_eq!(ends, [(0, 128)]);
        // The same digest when the limit cuts it after the first block.
        let (ends, e) = digest_of(&m, 64, false);
        assert_eq!(ends, [(3, 64), (0, 64)]);
        assert_eq!(d, e);
        // More than 63 bytes left after the limit: condition code 3, and
        // the executions after it pad alone.
        let m: Vec<u8> = (0..200).map(|i| i as u8).collect();
        let (ends, d) = digest_of(&m, 64, false);
        assert_eq!(ends, [(3, 64), (3, 64), (3, 64), (0, 8)]);
        let whole = digest_of(&m, 0x4000, false);
        assert_eq!(whole.0, [(0, 200)]);
        assert_eq!(d, whole.1);
    }

    #[test]
    fn addresses_are_of_the_mode() {
        // Bits beyond the 24 of the mode do not count, and an operand
        // wraps from the top of storage to the bottom.
        let mut m = Mem::new();
        m.put(0x100, &[0, 0, 0, 0, 0, 0, 0, 0]);
        m.put(0x108, &KEY);
        m.put(0xFF_FFFC, &NOW[..16]);
        let e = cipher_message(
            &mut m,
            Function::Dea,
            None,
            false,
            true,
            0xAB00_0100,
            0xCD00_2000,
            op(0xEFFF_FFFC, 16),
            0x4000,
            M,
        );
        assert_eq!(
            e,
            Ok(End {
                cc: 0,
                processed: 16
            })
        );
        let mut n = Mem::new();
        n.put(0x108, &KEY);
        n.put(0x1000, &NOW[..16]);
        let f = cipher_message(
            &mut n,
            Function::Dea,
            None,
            false,
            true,
            0x100,
            0x3000,
            op(0x1000, 16),
            0x4000,
            M,
        );
        assert_eq!(
            f,
            Ok(End {
                cc: 0,
                processed: 16
            })
        );
        assert_eq!(m.get(0x2000, 16), n.get(0x3000, 16));
        assert_eq!(m.get(0x100, 8), n.get(0x100, 8));
        // The first operand wraps too, and the digests' parameter blocks.
        m.put(0x100, &[0; 8]);
        let e = cipher_message(
            &mut m,
            Function::Dea,
            None,
            false,
            true,
            0x100,
            0xFF_FFF8,
            op(0xFF_FFFC, 16),
            0x4000,
            M,
        );
        assert_eq!(
            e,
            Ok(End {
                cc: 0,
                processed: 16
            })
        );
        assert_eq!(m.get(0xFF_FFF8, 16), n.get(0x3000, 16));
        for (p, f) in [(0x0100_0040u64, false), (0x0100_0040, true)] {
            let mut m = Mem::new();
            let mut parameters = [0u8; 28];
            for (i, w) in sha1::INITIAL.iter().enumerate() {
                parameters[4 * i..4 * i + 4].copy_from_slice(&w.to_be_bytes());
            }
            m.put(0x40, &parameters);
            m.put(0x1000, &[b'a'; 64]);
            let e = if f {
                last_digest(
                    &mut m,
                    Digest::Sha1,
                    p,
                    op(0x0100_1000, 0),
                    0x4000,
                    false,
                    M,
                )
            } else {
                intermediate_digest(&mut m, Digest::Sha1, p, op(0x0100_1000, 64), 0x4000, M)
            };
            assert!(e.is_ok(), "{e:?}");
        }
    }

    #[test]
    fn the_chaining_values_store_is_checked_first_and_alone() {
        // A chaining value that cannot be stored: nothing is done.
        for (op_is, cv) in [(0u8, 8u64), (1, 8), (2, 20), (3, 20)] {
            for byte in [0, cv - 1] {
                let mut m = Mem::new();
                m.put(0x108, &KEY);
                m.put(0x1000, &NOW);
                m.read_only = 0x100 + byte..0x101 + byte;
                m.bad = 0x1000..0x1001;
                let o = op(0x1000, if op_is >= 2 { 64 } else { 24 });
                let e = match op_is {
                    0 => cipher_message(
                        &mut m,
                        Function::Dea,
                        None,
                        false,
                        true,
                        0x100,
                        0x3000,
                        o,
                        0x4000,
                        M,
                    ),
                    1 => compute_mac(&mut m, Function::Dea, None, 0x100, o, 0x4000, M),
                    2 => intermediate_digest(&mut m, Digest::Sha1, 0x100, o, 0x4000, M),
                    _ => last_digest(&mut m, Digest::Sha1, 0x100, o, 0x4000, false, M),
                };
                assert_eq!(
                    e,
                    Err(Stopped {
                        fault: 0x100 + byte,
                        before: None
                    }),
                    "{op_is} {byte}"
                );
                assert_eq!(m.stores, 0);
            }
        }
        // The keys and the message bit length need only be fetched.
        let mut m = Mem::new();
        m.put(0x108, &KEY);
        m.read_only = 0x108..0x118;
        assert!(
            cipher_message(
                &mut m,
                Function::Dea,
                None,
                false,
                true,
                0x100,
                0x3000,
                op(0x1000, 8),
                0x4000,
                M
            )
            .is_ok()
        );
        assert!(compute_mac(&mut m, Function::Dea, None, 0x100, op(0x1000, 8), 0x4000, M).is_ok());
        m.read_only = 0x114..0x11C;
        assert!(last_digest(&mut m, Digest::Sha1, 0x100, op(0x1000, 3), 0x4000, false, M).is_ok());
        // A fault at the first block stores nothing, the chaining value
        // neither.
        for op_is in 0..4u8 {
            let mut m = Mem::new();
            m.bad = 0x1000..0x1001;
            let o = op(0x1000, 64);
            let e = match op_is {
                0 => cipher_message(
                    &mut m,
                    Function::Dea,
                    None,
                    false,
                    true,
                    0x100,
                    0x3000,
                    o,
                    0x4000,
                    M,
                ),
                1 => compute_mac(&mut m, Function::Dea, None, 0x100, o, 0x4000, M),
                2 => intermediate_digest(&mut m, Digest::Sha1, 0x100, o, 0x4000, M),
                _ => last_digest(&mut m, Digest::Sha1, 0x100, o, 0x4000, false, M),
            };
            assert_eq!(
                e,
                Err(Stopped {
                    fault: 0x1000,
                    before: None
                }),
                "{op_is}"
            );
            assert_eq!(m.stores, 0, "{op_is}");
        }
    }

    #[test]
    fn kmac_and_klmd_in_the_mode_and_klmd_stopped_in_its_padding() {
        let mut m = Mem::new();
        m.put(0x108, &KEY);
        m.put(0x1000, &NOW);
        let e = compute_mac(
            &mut m,
            Function::Dea,
            None,
            0xAB00_0100,
            op(0x1000, 24),
            0x4000,
            M,
        );
        assert_eq!(
            e,
            Ok(End {
                cc: 0,
                processed: 24
            })
        );
        // KLMD whose bytes after the whole blocks cannot be fetched: the
        // whole block's chaining value is stored, and the fault comes
        // after it.
        let mut m = Mem::new();
        let mut p = [0u8; 28];
        for (i, w) in sha1::INITIAL.iter().enumerate() {
            p[4 * i..4 * i + 4].copy_from_slice(&w.to_be_bytes());
        }
        m.put(0x40, &p);
        m.bad = 0x1050..0x1051;
        let e = last_digest(
            &mut m,
            Digest::Sha1,
            0x40,
            op(0x1000, 100),
            0x4000,
            false,
            M,
        );
        assert_eq!(
            e,
            Err(Stopped {
                fault: 0x1050,
                before: Some(End {
                    cc: 3,
                    processed: 64
                })
            })
        );
        let mut h = sha1::INITIAL;
        sha1::block(&mut h, &[0; 64]);
        let stored: Vec<u8> = h.iter().flat_map(|w| w.to_be_bytes()).collect();
        assert_eq!(m.get(0x40, 20), stored);
    }

    fn hex(s: &str) -> Vec<u8> {
        let s: Vec<char> = s.chars().filter(|c| !c.is_whitespace()).collect();
        (0..s.len() / 2)
            .map(|i| {
                u8::from_str_radix(&s[2 * i..2 * i + 2].iter().collect::<String>(), 16).unwrap()
            })
            .collect()
    }

    #[test]
    fn aes_128_by_km_and_kmc() {
        // SP 800-38A, F.1.1 and F.2.1: ECB and CBC with AES-128; the
        // chaining value is the last ciphertext block, deciphering too.
        let key = hex("2b7e151628aed2a6abf7158809cf4f3c");
        let p = hex(
            "6bc1bee22e409f96e93d7e117393172a ae2d8a571e03ac9c9eb76fac45af8e51
             30c81c46a35ce411e5fbc1191a0a52ef f69f2445df4f9b17ad2b417be66c3710",
        );
        let cbc = hex(
            "7649abac8119b246cee98e9b12e9197d 5086cb9b507219ee95db113a917678b2
             73bed6b8e3c1743b7116e69e22229516 3ff1caa1681fac09120eca307586e1a7",
        );
        let mut m = Mem::new();
        m.put(0x100, &key);
        m.put(0x1000, &p);
        let e = cipher_message(
            &mut m,
            Function::Aes128,
            None,
            false,
            false,
            0x100,
            0x2000,
            op(0x1000, 64),
            0x4000,
            M,
        );
        assert_eq!(
            e,
            Ok(End {
                cc: 0,
                processed: 64
            })
        );
        assert_eq!(m.get(0x2000, 16), hex("3ad77bb40d7a3660a89ecaf32466ef97"));
        m.put(0x200, &hex("000102030405060708090a0b0c0d0e0f"));
        m.put(0x210, &key);
        let e = cipher_message(
            &mut m,
            Function::Aes128,
            None,
            false,
            true,
            0x200,
            0x3000,
            op(0x1000, 64),
            0x4000,
            M,
        );
        assert_eq!(
            e,
            Ok(End {
                cc: 0,
                processed: 64
            })
        );
        assert_eq!(m.get(0x3000, 64), cbc);
        assert_eq!(m.get(0x200, 16), cbc[48..]);
        m.put(0x200, &hex("000102030405060708090a0b0c0d0e0f"));
        let e = cipher_message(
            &mut m,
            Function::Aes128,
            None,
            true,
            true,
            0x200,
            0x4000,
            op(0x3000, 64),
            0x4000,
            M,
        );
        assert_eq!(
            e,
            Ok(End {
                cc: 0,
                processed: 64
            })
        );
        assert_eq!(m.get(0x4000, 64), p);
        assert_eq!(m.get(0x200, 16), cbc[48..]);
        // A block of 16 bytes across the limit of an execution.
        m.put(0x200, &hex("000102030405060708090a0b0c0d0e0f"));
        let e = cipher_message(
            &mut m,
            Function::Aes128,
            None,
            false,
            true,
            0x200,
            0x5000,
            op(0x1000, 64),
            32,
            M,
        );
        assert_eq!(
            e,
            Ok(End {
                cc: 3,
                processed: 32
            })
        );
        assert_eq!(m.get(0x200, 16), cbc[16..32]);
    }

    #[test]
    fn kmc_prng() {
        // The oracle's answers: the chaining value X'1122334455667788'
        // and SP 800-67's three keys, FIPS 81's text; the modifier and
        // an operand in place change nothing.
        let mut m = Mem::new();
        let parameters = hex("1122334455667788 0123456789ABCDEF 23456789ABCDEF01 456789ABCDEF0123");
        for (decipher, first) in [(false, 0x2000u64), (true, 0x2000), (false, 0x1000)] {
            m.put(0x100, &parameters);
            m.put(0x1000, &NOW);
            let e = cipher_message(
                &mut m,
                Function::Prng,
                None,
                decipher,
                true,
                0x100,
                first,
                op(0x1000, 24),
                0x4000,
                M,
            );
            assert_eq!(
                e,
                Ok(End {
                    cc: 0,
                    processed: 24
                })
            );
            assert_eq!(
                m.get(first, 24),
                hex("F0D7A9678F62145F 03DCE7F740A83FD9 2360702433245453")
            );
            assert_eq!(m.get(0x100, 8), hex("F90E0E54FFFFA8EF"));
            assert_eq!(m.get(0x108, 24), parameters[8..]);
        }
        m.put(0x100, &parameters);
        m.put(0x1000, &[0; 32]);
        let e = cipher_message(
            &mut m,
            Function::Prng,
            None,
            false,
            true,
            0x100,
            0x2000,
            op(0x1000, 32),
            0x4000,
            M,
        );
        assert_eq!(
            e,
            Ok(End {
                cc: 0,
                processed: 32
            })
        );
        assert_eq!(
            m.get(0x2000, 32),
            hex("19CE3B4A54107508 C5B594F6BC38BACE 634F2F85BF7630D0 0013B5F2C29A2DB4")
        );
        assert_eq!(m.get(0x100, 8), hex("33261F78889A07D2"));
    }

    #[test]
    fn sha_256_by_kimd_and_klmd() {
        let iv = hex("6A09E667BB67AE853C6EF372A54FF53A510E527F9B05688C1F83D9AB5BE0CD19");
        let mut m = Mem::new();
        m.put(0x40, &iv);
        m.put(0x60, &24u64.to_be_bytes());
        m.put(0x1000, b"abc");
        let e = last_digest(
            &mut m,
            Digest::Sha256,
            0x40,
            op(0x1000, 3),
            0x4000,
            false,
            M,
        );
        assert_eq!(
            e,
            Ok(End {
                cc: 0,
                processed: 3
            })
        );
        assert_eq!(
            m.get(0x40, 32),
            hex("BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD")
        );
        assert_eq!(m.get(0x60, 8), 24u64.to_be_bytes());
        // KIMD of 64 times "a": the oracle's answer.
        m.put(0x40, &iv);
        m.put(0x1000, &[b'a'; 64]);
        let e = intermediate_digest(&mut m, Digest::Sha256, 0x40, op(0x1000, 64), 0x4000, M);
        assert_eq!(
            e,
            Ok(End {
                cc: 0,
                processed: 64
            })
        );
        assert_eq!(
            m.get(0x40, 32),
            hex("DF5BB81CE81E0626FB45A8944FD40F31B25E6816D6D499C1AB90492900635E66")
        );
        // The chaining value's store is checked over its 32 bytes.
        m.read_only = 0x5F..0x60;
        m.bad = 0x1000..0x1001;
        let e = intermediate_digest(&mut m, Digest::Sha256, 0x40, op(0x1000, 64), 0x4000, M);
        assert_eq!(
            e,
            Err(Stopped {
                fault: 0x5F,
                before: None
            })
        );
    }

    #[test]
    fn extension_2_by_the_instructions() {
        // The oracle's answers: KMC-AES-256 of SP 800-38A's first two
        // blocks, KIMD-SHA-512 of 128 times "a", KLMD-SHA-512 of "abc"
        // with a one in the message bit length's high half, and of 112
        // bytes, whose padding takes two blocks.
        let mut m = Mem::new();
        m.put(0x200, &hex("000102030405060708090A0B0C0D0E0F"));
        m.put(
            0x210,
            &hex("603DEB1015CA71BE2B73AEF0857D77811F352C073B6108D72D9810A30914DFF4"),
        );
        m.put(
            0x1000,
            &hex("6BC1BEE22E409F96E93D7E117393172A AE2D8A571E03AC9C9EB76FAC45AF8E51"),
        );
        let e = cipher_message(
            &mut m,
            Function::Aes256,
            None,
            false,
            true,
            0x200,
            0x2000,
            op(0x1000, 32),
            0x4000,
            M,
        );
        assert_eq!(
            e,
            Ok(End {
                cc: 0,
                processed: 32
            })
        );
        assert_eq!(m.get(0x2000, 16), hex("F58C4C04D6E5F1BA779EABFB5F7BFBD6"));
        assert_eq!(m.get(0x200, 16), hex("9CFC4E967EDB808D679F777BC6702C7D"));
        let iv = hex(
            "6A09E667F3BCC908BB67AE8584CAA73B3C6EF372FE94F82BA54FF53A5F1D36F1
             510E527FADE682D19B05688C2B3E6C1F1F83D9ABFB41BD6B5BE0CD19137E2179",
        );
        m.put(0x400, &iv);
        m.put(0x3000, &[b'a'; 128]);
        let e = intermediate_digest(&mut m, Digest::Sha512, 0x400, op(0x3000, 128), 0x4000, M);
        assert_eq!(
            e,
            Ok(End {
                cc: 0,
                processed: 128
            })
        );
        assert_eq!(m.get(0x400, 8), hex("03BF7C6E55C11B04"));
        m.put(0x400, &iv);
        m.put(0x440, &[0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 24]);
        m.put(0x3000, b"abc");
        let e = last_digest(
            &mut m,
            Digest::Sha512,
            0x400,
            op(0x3000, 3),
            0x4000,
            false,
            M,
        );
        assert_eq!(
            e,
            Ok(End {
                cc: 0,
                processed: 3
            })
        );
        assert_eq!(m.get(0x400, 8), hex("CC17042D5409A6E8"));
        let text = b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmno\
                     ijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu";
        m.put(0x400, &iv);
        m.put(0x440, &(112u128 * 8).to_be_bytes());
        m.put(0x3000, text);
        let e = last_digest(
            &mut m,
            Digest::Sha512,
            0x400,
            op(0x3000, 112),
            0x4000,
            false,
            M,
        );
        assert_eq!(
            e,
            Ok(End {
                cc: 0,
                processed: 112
            })
        );
        assert_eq!(m.get(0x400, 8), hex("8E959B75DAE313DA"));
        // From condition code 3, 239 bytes are a whole block and then the
        // padding of 111; X'4040' are 16K bytes and then 64, which pad
        // with them from another condition code.
        m.put(0x3000, &[0x11; 239]);
        let e = last_digest(
            &mut m,
            Digest::Sha512,
            0x400,
            op(0x3000, 239),
            0x4000,
            true,
            M,
        );
        assert_eq!(
            e,
            Ok(End {
                cc: 3,
                processed: 128
            })
        );
        let e = last_digest(
            &mut m,
            Digest::Sha512,
            0x400,
            op(0x1000, 0x4040),
            0x4000,
            false,
            M,
        );
        assert_eq!(
            e,
            Ok(End {
                cc: 0,
                processed: 0x4040
            })
        );
    }

    #[test]
    fn encrypted_keys() {
        // A key wrapped by the machine's keys, its pattern behind it, gives
        // the clear key's answers (FIPS 81 by KM, KMC and KMAC; FIPS 197 by
        // KM-AES-256), with the parameter block as long as the clear one's
        // and the pattern's bytes.
        let w = wrap::Keys::derive(&[3; 32], 0);
        let mut m = Mem::new();
        let mut k = KEY;
        wrap::wrap_dea(&w.dea, &mut k);
        m.put(0x200, &k);
        m.put(0x208, &w.dea_pattern);
        m.put(0x1000, &NOW[..8]);
        let e = cipher_message(
            &mut m,
            Function::Dea,
            Some(&w),
            false,
            false,
            0x200,
            0x2000,
            op(0x1000, 8),
            0x4000,
            M,
        );
        assert_eq!(
            e,
            Ok(End {
                cc: 0,
                processed: 8
            })
        );
        assert_eq!(m.get(0x2000, 8), 0x3FA4_0E8A_984D_4815u64.to_be_bytes());
        // KMC: the chaining value, then the wrapped key and the pattern.
        m.put(0x300, &0x1234_5678_90AB_CDEFu64.to_be_bytes());
        m.put(0x308, &k);
        m.put(0x310, &w.dea_pattern);
        let e = cipher_message(
            &mut m,
            Function::Dea,
            Some(&w),
            false,
            true,
            0x300,
            0x2000,
            op(0x1000, 8),
            0x4000,
            M,
        );
        assert_eq!(
            e,
            Ok(End {
                cc: 0,
                processed: 8
            })
        );
        assert_eq!(m.get(0x2000, 8), 0xE5C7_CDDE_872B_F27Cu64.to_be_bytes());
        assert_eq!(m.get(0x300, 8), 0xE5C7_CDDE_872B_F27Cu64.to_be_bytes());
        // KMAC likewise, the MAC of one block from a zero ICV.
        m.put(0x400, &[0; 8]);
        m.put(0x408, &k);
        m.put(0x410, &w.dea_pattern);
        let e = compute_mac(
            &mut m,
            Function::Dea,
            Some(&w),
            0x400,
            op(0x1000, 8),
            0x4000,
            M,
        );
        assert_eq!(
            e,
            Ok(End {
                cc: 0,
                processed: 8
            })
        );
        assert_eq!(m.get(0x400, 8), 0x3FA4_0E8A_984D_4815u64.to_be_bytes());
        // AES-256 with the AES wrapping key and its pattern of 32 bytes.
        let mut k: Vec<u8> = (0..32).collect();
        wrap::wrap_aes(&w.aes, &mut k);
        m.put(0x500, &k);
        m.put(0x520, &w.aes_pattern);
        m.put(0x1100, &(0..16).map(|i| i * 0x11).collect::<Vec<u8>>());
        let e = cipher_message(
            &mut m,
            Function::Aes256,
            Some(&w),
            false,
            false,
            0x500,
            0x2100,
            op(0x1100, 16),
            0x4000,
            M,
        );
        assert_eq!(
            e,
            Ok(End {
                cc: 0,
                processed: 16
            })
        );
        assert_eq!(
            m.get(0x2100, 16),
            [
                0x8E, 0xA2, 0xB7, 0xCA, 0x51, 0x67, 0x45, 0xBF, 0xEA, 0xFC, 0x49, 0x90, 0x4B, 0x49,
                0x60, 0x89
            ]
        );
        // The other machine's pattern: the DEA pattern for AES.
        m.put(0x520, &w.dea_pattern);
        m.put(0x538, &w.aes_pattern[24..]);
        let e = cipher_message(
            &mut m,
            Function::Aes256,
            Some(&w),
            false,
            false,
            0x500,
            0x2100,
            op(0x1100, 16),
            0x4000,
            M,
        );
        assert_eq!(e, Ok(MISMATCH));
    }

    #[test]
    fn a_mismatch_accesses_no_operand() {
        // A pattern of another generation: condition code 1, no operand
        // accessed (both are out of storage here), the chaining value
        // stored back as it was;
        // with a zero length condition code 0 before any access; the
        // parameter block's accesses come before the compare, the store of
        // KMC's chaining value checked too.
        let w = wrap::Keys::derive(&[3; 32], 0);
        let old = wrap::Keys::derive(&[3; 32], 1);
        let mut m = Mem::new();
        m.put(0x208, &old.dea_pattern);
        m.put(0x310, &old.dea_pattern);
        m.bad = 0x8000..0x9000;
        for chaining in [false, true] {
            let p = if chaining { 0x300 } else { 0x200 };
            let e = cipher_message(
                &mut m,
                Function::Dea,
                Some(&w),
                false,
                chaining,
                p,
                0x8000,
                op(0x8000, 8),
                0x4000,
                M,
            );
            assert_eq!(e, Ok(MISMATCH));
        }
        let e = compute_mac(
            &mut m,
            Function::Dea,
            Some(&w),
            0x308 - 8,
            op(0x8000, 8),
            0x4000,
            M,
        );
        assert_eq!(e, Ok(MISMATCH));
        // KMC's and KMAC's chaining value stored back unchanged, KM's none.
        assert_eq!(m.stores, 2);
        assert_eq!(m.get(0x300, 8), [0; 8]);
        let e = cipher_message(
            &mut m,
            Function::Dea,
            Some(&w),
            false,
            false,
            0x8000,
            0x8000,
            op(0x1000, 0),
            0x4000,
            M,
        );
        assert_eq!(
            e,
            Ok(End {
                cc: 0,
                processed: 0
            })
        );
        // The pattern's fetch fails: the fault, not condition code 1.
        m.bad = 0x210..0x211;
        let e = cipher_message(
            &mut m,
            Function::Dea,
            Some(&w),
            false,
            false,
            0x200,
            0x2000,
            op(0x1000, 8),
            0x4000,
            M,
        );
        assert_eq!(
            e,
            Err(Stopped {
                fault: 0x210,
                before: None
            })
        );
        m.bad = 0..0;
        // KMC's chaining value not to be stored: the fault before the
        // compare.
        m.read_only = 0x300..0x301;
        let e = cipher_message(
            &mut m,
            Function::Dea,
            Some(&w),
            false,
            true,
            0x300,
            0x2000,
            op(0x1000, 8),
            0x4000,
            M,
        );
        assert_eq!(
            e,
            Err(Stopped {
                fault: 0x300,
                before: None
            })
        );
        let e = compute_mac(
            &mut m,
            Function::Dea,
            Some(&w),
            0x300,
            op(0x1000, 8),
            0x4000,
            M,
        );
        assert_eq!(
            e,
            Err(Stopped {
                fault: 0x300,
                before: None
            })
        );
    }

    fn h(s: &str) -> Vec<u8> {
        let s: Vec<char> = s.chars().filter(|c| !c.is_whitespace()).collect();
        (0..s.len() / 2)
            .map(|i| {
                u8::from_str_radix(&s[2 * i..2 * i + 2].iter().collect::<String>(), 16).unwrap()
            })
            .collect()
    }

    const K128: &str = "2B7E151628AED2A6ABF7158809CF4F3C";
    const IV16: &str = "000102030405060708090A0B0C0D0E0F";
    const P38: &str = "6BC1BEE22E409F96E93D7E117393172A AE2D8A571E03AC9C9EB76FAC45AF8E51 30C81C46A35CE411E5FBC1191A0A52EF F69F2445DF4F9B17AD2B417BE66C3710";

    /// One execution of `cipher` with the chaining value and key at X'200',
    /// the data at X'1000', the result to X'2000'.
    fn run(
        chain: Mode,
        function: Function,
        decipher: bool,
        parameters: &[u8],
        data: &[u8],
    ) -> (Mem, Result<End, Stopped<u64, End>>) {
        let mut m = Mem::new();
        m.put(0x200, parameters);
        m.put(0x1000, data);
        let e = cipher(
            &mut m,
            function,
            chain,
            None,
            decipher,
            0x200,
            0x2000,
            op(0x1000, data.len() as u64),
            0x4000,
            M,
        );
        (m, e)
    }

    #[test]
    fn extension_4_cipher_modes() {
        // The oracle's answers, with SP 800-38A's and FIPS 81's.
        let p38 = h(P38);
        let cv_key = |cv: &str, key: &str| [h(cv), h(key)].concat();
        let (m, e) = run(
            Mode::Cfb(1),
            Function::Aes128,
            false,
            &cv_key(IV16, K128),
            &p38[..18],
        );
        assert_eq!(
            e,
            Ok(End {
                cc: 0,
                processed: 18
            })
        );
        assert_eq!(m.get(0x2000, 18), h("3B79424C9C0DD436BACE9E0ED4586A4F32B9"));
        assert_eq!(m.get(0x200, 16), h("424C9C0DD436BACE9E0ED4586A4F32B9"));
        let (m, _) = run(
            Mode::Cfb(1),
            Function::Aes128,
            true,
            &cv_key(IV16, K128),
            &h("3B79424C9C0DD436BACE9E0ED4586A4F32B9"),
        );
        assert_eq!(m.get(0x2000, 18), p38[..18]);
        assert_eq!(m.get(0x200, 16), h("424C9C0DD436BACE9E0ED4586A4F32B9"));
        let (m, _) = run(
            Mode::Cfb(16),
            Function::Aes128,
            false,
            &cv_key(IV16, K128),
            &p38,
        );
        assert_eq!(m.get(0x2000, 16), h("3B3FD92EB72DAD20333449F8E83CFB4A"));
        assert_eq!(m.get(0x200, 16), h("C04B05357C5D1C0EEAC4C66F9FF7F2E6"));
        let (m, _) = run(
            Mode::Cfb(5),
            Function::Aes128,
            false,
            &cv_key(IV16, K128),
            &p38[..20],
        );
        assert_eq!(
            m.get(0x2000, 20),
            h("3B3FD92EB792374ADB09D91244E50894DDFE151B")
        );
        assert_eq!(m.get(0x200, 16), h("B792374ADB09D91244E50894DDFE151B"));
        let now = b"Now is the time for all ";
        let (m, _) = run(
            Mode::Cfb(8),
            Function::Dea,
            false,
            &h("1234567890ABCDEF 0123456789ABCDEF"),
            now,
        );
        assert_eq!(
            m.get(0x2000, 24),
            h("F3096249C7F46E51A69E839B1A92F78403467133898EA622")
        );
        assert_eq!(m.get(0x200, 8), h("03467133898EA622"));
        let (m, _) = run(
            Mode::Cfb(3),
            Function::Dea,
            false,
            &h("1234567890ABCDEF 0123456789ABCDEF"),
            &now[..12],
        );
        assert_eq!(m.get(0x2000, 12), h("F30962EBBF1B67E2A4A1B13D"));
        // OFB: the chaining value after is the last output block.
        let (m, _) = run(
            Mode::Ofb,
            Function::Aes128,
            false,
            &cv_key(IV16, K128),
            &p38,
        );
        assert_eq!(
            m.get(0x2000, 32),
            h("3B3FD92EB72DAD20333449F8E83CFB4A 7789508D16918F03F53C52DAC54ED825")
        );
        assert_eq!(m.get(0x200, 16), h("C6D3416D29165C6FCB8E51A227BA994E"));
        let (m, _) = run(
            Mode::Ofb,
            Function::Dea,
            true,
            &h("1234567890ABCDEF 0123456789ABCDEF"),
            now,
        );
        assert_eq!(
            m.get(0x2000, 24),
            h("F3096249C7F46E5135F24A242EEB3D3F3D6D5BE3255AF8C3")
        );
        // CTR: the counters at X'3000'; the parameter block unchanged.
        let mut m = Mem::new();
        m.put(0x200, &h(K128));
        m.put(0x1000, &p38);
        m.put(0x3000, &h("F0F1F2F3F4F5F6F7F8F9FAFBFCFDFEFF F0F1F2F3F4F5F6F7F8F9FAFBFCFDFF00 F0F1F2F3F4F5F6F7F8F9FAFBFCFDFF01 F0F1F2F3F4F5F6F7F8F9FAFBFCFDFF02"));
        let e = cipher(
            &mut m,
            Function::Aes128,
            Mode::Ctr(0x3000),
            None,
            false,
            0x200,
            0x2000,
            op(0x1000, 64),
            0x4000,
            M,
        );
        assert_eq!(
            e,
            Ok(End {
                cc: 0,
                processed: 64
            })
        );
        assert_eq!(
            m.get(0x2000, 32),
            h("874D6191B620E3261BEF6864990DB6CE 9806F66B7970FDFF8617187BB9FFFDFF")
        );
        assert_eq!(m.stores, 4);
        // XTS: IEEE 1619's vector 1, the tweak AES(0, 0); the next
        // block's parameter stored.
        let (m, _) = run(
            Mode::Xts,
            Function::Aes128,
            false,
            &[&[0u8; 16][..], &h("66E94BD4EF8A2C3B884CFA59CA342B2E")].concat(),
            &[0; 32],
        );
        assert_eq!(
            m.get(0x2000, 32),
            h("917CF69EBD68B2EC9B9FE9A3EADDA692CD43D2F59598ED858C02C2652FBF922E")
        );
        assert_eq!(m.get(0x210, 16), h("98A52F51BF2BB2EC2032E96729D3ACB8"));
        let (m, _) = run(
            Mode::Xts,
            Function::Aes128,
            true,
            &[&[0u8; 16][..], &h("66E94BD4EF8A2C3B884CFA59CA342B2E")].concat(),
            &h("917CF69EBD68B2EC9B9FE9A3EADDA692CD43D2F59598ED858C02C2652FBF922E"),
        );
        assert_eq!(m.get(0x2000, 32), [0; 32]);
    }

    #[test]
    fn a_feedback_execution_ends_on_a_segment() {
        // 16K bytes an execution, for CFB the least multiple of the
        // segment not below it (the oracle's 4001 for s = 5).
        let mut m = Mem::new();
        m.bytes = vec![0; 0x20000];
        let e = cipher(
            &mut m,
            Function::Aes128,
            Mode::Cfb(5),
            None,
            false,
            0x200,
            0x8000,
            op(0x4000, 0x5000),
            0x4000,
            M,
        );
        assert_eq!(
            e,
            Ok(End {
                cc: 3,
                processed: 0x4001
            })
        );
        let e = cipher(
            &mut m,
            Function::Dea,
            Mode::Cfb(3),
            None,
            false,
            0x200,
            0x8000,
            op(0x4000, 0x6000),
            0x4000,
            M,
        );
        assert_eq!(
            e,
            Ok(End {
                cc: 3,
                processed: 0x4002
            })
        );
        let e = cipher(
            &mut m,
            Function::Dea,
            Mode::Ofb,
            None,
            false,
            0x200,
            0x8000,
            op(0x4000, 0x6000),
            0x4000,
            M,
        );
        assert_eq!(
            e,
            Ok(End {
                cc: 3,
                processed: 0x4000
            })
        );
    }

    #[test]
    fn ghash_and_kmac_aes() {
        // GCM's test case 2; KMAC-AES-128 of FIPS 197's block.
        let mut m = Mem::new();
        m.put(
            0x200,
            &[&[0u8; 16][..], &h("66E94BD4EF8A2C3B884CFA59CA342B2E")].concat(),
        );
        m.put(
            0x1000,
            &h("0388DACE60B6A392F328C2B971B2FE78 00000000000000000000000000000080"),
        );
        let e = ghash(&mut m, 0x200, op(0x1000, 32), 0x4000, M);
        assert_eq!(
            e,
            Ok(End {
                cc: 0,
                processed: 32
            })
        );
        assert_eq!(m.get(0x200, 16), h("F38CBB1AD69223DCC3457AE5B6B0F885"));
        let mut m = Mem::new();
        m.put(
            0x200,
            &[&[0u8; 16][..], &h("000102030405060708090A0B0C0D0E0F")].concat(),
        );
        m.put(0x1000, &h("00112233445566778899AABBCCDDEEFF"));
        let e = compute_mac(
            &mut m,
            Function::Aes128,
            None,
            0x200,
            op(0x1000, 16),
            0x4000,
            M,
        );
        assert_eq!(
            e,
            Ok(End {
                cc: 0,
                processed: 16
            })
        );
        assert_eq!(m.get(0x200, 16), h("69C4E0D86A7B0430D8CDB78070B4C55A"));
    }

    #[test]
    fn ghash_in_parts() {
        // GCM's test case 2 in two executions: the ICV of the first goes
        // on; the parameter block's address in the 24-bit mode; at most
        // `limit` bytes, condition code 3; an operand fetch that fails
        // after a block; nothing accessed for a zero length.
        let mut m = Mem::new();
        m.put(
            0x200,
            &[&[0u8; 16][..], &h("66E94BD4EF8A2C3B884CFA59CA342B2E")].concat(),
        );
        m.put(
            0x1000,
            &h("0388DACE60B6A392F328C2B971B2FE78 00000000000000000000000000000080"),
        );
        let e = ghash(&mut m, 0xAB00_0200, op(0x1000, 32), 16, M);
        assert_eq!(
            e,
            Ok(End {
                cc: 3,
                processed: 16
            })
        );
        let e = ghash(&mut m, 0x200, op(0x1010, 16), 0x4000, M);
        assert_eq!(e.map(|e| e.cc), Ok(0));
        assert_eq!(m.get(0x200, 16), h("F38CBB1AD69223DCC3457AE5B6B0F885"));
        m.bad = 0x1010..0x1011;
        let e = ghash(&mut m, 0x200, op(0x1000, 32), 0x4000, M);
        assert_eq!(
            e,
            Err(Stopped {
                fault: 0x1010,
                before: Some(End {
                    cc: 3,
                    processed: 16
                })
            })
        );
        m.bad = 0x200..0x220;
        let e = ghash(&mut m, 0x200, op(0x1000, 0), 0x4000, M);
        assert_eq!(
            e,
            Ok(End {
                cc: 0,
                processed: 0
            })
        );
    }

    #[test]
    fn pcc_cmac() {
        // SP 800-38B's examples, as on the oracle.
        let aes = |ml: u8, msg: &str| {
            let mut b = vec![ml, 0, 0, 0, 0, 0, 0, 0];
            let mut m = h(msg);
            m.resize(16, 0);
            b.extend(m);
            b.extend([0u8; 16]);
            b.extend(h(K128));
            b
        };
        for (ml, msg, cc, mac) in [
            (0u8, "", 0u8, "BB1D6929E95937287FA37D129B756746"),
            (
                128,
                "6BC1BEE22E409F96E93D7E117393172A",
                0,
                "070A16B46B4D4144F79BDD9DD04A287C",
            ),
            (
                1,
                "6BC1BEE22E409F96E93D7E117393172A",
                0,
                "AF85EC54B8FDAAC0C6D7437E97AE629F",
            ),
            (
                127,
                "6BC1BEE22E409F96E93D7E117393172A",
                0,
                "8617BB57B07CCEBB66F29807383445ED",
            ),
            (
                129,
                "6BC1BEE22E409F96E93D7E117393172A",
                2,
                "00000000000000000000000000000000",
            ),
        ] {
            let mut m = Mem::new();
            m.put(0x200, &aes(ml, msg));
            assert_eq!(
                last_block_cmac(&mut m, Function::Aes128, None, 0x200, M),
                Ok(cc),
                "{ml}"
            );
            assert_eq!(m.get(0x218, 16), h(mac), "{ml}");
        }
        let mut b = vec![0u8; 24];
        b.extend(h("8AA83BF8CBDA1062 0BC1BF19FBB6CD58 BC313D4A371CA8B5"));
        let mut m = Mem::new();
        m.put(0x200, &b);
        assert_eq!(
            last_block_cmac(&mut m, Function::Tdea192, None, 0x200, M),
            Ok(0)
        );
        assert_eq!(m.get(0x210, 8), h("B7A688E122FFAF95"));
        // The chaining value may not be stored: the fault, before ML's 2.
        let mut m = Mem::new();
        m.put(0x200, &aes(200, ""));
        m.read_only = 0x218..0x219;
        assert_eq!(
            last_block_cmac(&mut m, Function::Aes128, None, 0x200, M),
            Err(0x218)
        );
        // ML above the block's bits, and a pattern that is not the
        // machine's: the chaining value counts as stored, unchanged.
        let mut m = Mem::new();
        m.put(0x200, &aes(200, ""));
        assert_eq!(
            last_block_cmac(&mut m, Function::Aes128, None, 0x200, M),
            Ok(2)
        );
        assert_eq!(m.stores, 1);
        let keys = wrap::Keys::derive(&[7; 32], 0);
        let mut m = Mem::new();
        assert_eq!(
            last_block_cmac(&mut m, Function::Aes128, Some(&keys), 0x200, M),
            Ok(1)
        );
        assert_eq!(m.stores, 1);
        // SP 800-38B's example 3, 40 bytes: KMAC over the first 32, then
        // the last block from its chaining value; the parameter block's
        // address in the 24-bit mode.
        let mut m = Mem::new();
        m.put(0x200, &[&[0u8; 16][..], &h(K128)].concat());
        m.put(
            0x1000,
            &h("6BC1BEE22E409F96E93D7E117393172A AE2D8A571E03AC9C9EB76FAC45AF8E51"),
        );
        let e = compute_mac(
            &mut m,
            Function::Aes128,
            None,
            0x200,
            op(0x1000, 32),
            0x4000,
            M,
        );
        assert_eq!(e.map(|e| e.cc), Ok(0));
        let mut b = aes(64, "30C81C46A35CE411");
        b[24..40].copy_from_slice(&m.get(0x200, 16));
        m.put(0x300, &b);
        assert_eq!(
            last_block_cmac(&mut m, Function::Aes128, None, 0xAB00_0300, M),
            Ok(0)
        );
        assert_eq!(m.get(0x318, 16), h("DFA66747DE9AE63030CA32611497C827"));
    }

    #[test]
    fn pcc_xts_parameter() {
        // The oracle's answers: j 0 (t set to 128), j 1, j 2, t 5 from the
        // partial value, t 128 with j nonzero condition code 2.
        let block = |j: u128, t: u128, x: [u8; 16]| {
            [
                &[0u8; 32][..],
                &j.to_be_bytes()[..],
                &t.to_be_bytes()[..],
                &x[..],
            ]
            .concat()
        };
        for (j, t, x, cc, out) in [
            (
                0u128,
                0u128,
                [0xEE; 16],
                0u8,
                "66E94BD4EF8A2C3B884CFA59CA342B2E",
            ),
            (0, 128, [0xEE; 16], 0, "66E94BD4EF8A2C3B884CFA59CA342B2E"),
            (1, 0, [0xEE; 16], 0, "CCD297A8DF1559761099F4B39469565C"),
            (2, 0, [0xEE; 16], 0, "98A52F51BF2BB2EC2032E96729D3ACB8"),
            (
                1 << 127,
                0,
                [0xEE; 16],
                0,
                "FCEE4AFE0CD4F87D3A95094EEB500B41",
            ),
            (
                u128::MAX,
                0,
                [0xEE; 16],
                0,
                "66E94BD4EF8A2C3B884CFA59CA342B2E",
            ),
            (1, 5, [0xEE; 16], 0, "5BDDDDDDDDDDDDDDDDDDDDDDDDDDDDDD"),
            (1, 127, [0xEE; 16], 0, "5BDDDDDDDDDDDDDDDDDDDDDDDDDDDDDD"),
            (1, 128, [0xEE; 16], 2, "EEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEE"),
        ] {
            let mut m = Mem::new();
            m.put(0x200, &block(j, t, x));
            assert_eq!(
                xts_parameter(&mut m, Function::Aes128, None, 0x200, M),
                Ok(cc),
                "{j:X} {t}"
            );
            assert_eq!(m.get(0x240, 16), h(out), "{j:X} {t}");
            if cc == 0 {
                assert_eq!(m.get(0x230, 16), 128u128.to_be_bytes());
            }
        }
        // The address in the 24-bit mode; condition codes 2 and 1 count t
        // and the XTS parameter as stored, unchanged, after the XTS
        // parameter's check and the block's fetch.
        let mut m = Mem::new();
        m.put(0x200, &block(1, 0, [0xEE; 16]));
        assert_eq!(
            xts_parameter(&mut m, Function::Aes128, None, 0xAB00_0200, M),
            Ok(0)
        );
        assert_eq!(m.get(0x240, 16), h("CCD297A8DF1559761099F4B39469565C"));
        let mut m = Mem::new();
        m.put(0x200, &block(1, 128, [0xEE; 16]));
        m.read_only = 0x230..0x231;
        assert_eq!(
            xts_parameter(&mut m, Function::Aes128, None, 0x200, M),
            Err(0x230)
        );
        let keys = wrap::Keys::derive(&[7; 32], 0);
        let mut m = Mem::new();
        assert_eq!(
            xts_parameter(&mut m, Function::Aes128, Some(&keys), 0x200, M),
            Ok(1)
        );
        assert_eq!(m.stores, 1);
        m.read_only = 0x260..0x261;
        assert_eq!(
            xts_parameter(&mut m, Function::Aes128, Some(&keys), 0x200, M),
            Err(0x260)
        );
        m.read_only = 0..0;
        m.bad = 0x200..0x201;
        assert_eq!(
            xts_parameter(&mut m, Function::Aes128, Some(&keys), 0x200, M),
            Err(0x200)
        );
    }
}
