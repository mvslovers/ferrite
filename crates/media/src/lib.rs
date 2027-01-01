//! Media formats and code pages of Ferrite. So far: the EBCDIC code page
//! for card decks and print files in text form, Hercules' list-directed IPL
//! format, its CKD DASD images (uncompressed, CCKD and CCKD64), its FBA
//! DASD images (plain and CFBA) and its AWSTAPE and HET tape images; the
//! advisory locks on the files of media, and one open file for several; the names of media files in a
//! media library; and the SHA-256 of a file, which a recipe's release files
//! are checked by (D234).

mod cckd;
pub mod ckd;
pub mod ebcdic;
#[cfg(test)]
mod faults;
pub mod fba;
pub mod ldipl;
pub mod lock;
pub mod name;
pub mod sha256;
pub mod shared;
pub mod tape;
