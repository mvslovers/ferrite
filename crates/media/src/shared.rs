//! One open file for several media, each with a position of its own: the
//! FBA devices on parts of one plain image (N57). On Windows a lock keeps
//! every other handle from the file, one of this process too, so that they
//! all have to use the one that holds it ([`crate::lock`]).

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::sync::Arc;

/// A file read and written at a position of this handle's own, whatever
/// others do with the same open file. Each read and each write names its
/// position to the system, so that nothing comes between the two.
#[derive(Debug)]
pub struct Positioned {
    file: Arc<File>,
    at: u64,
}

impl Positioned {
    /// `file`, from its start.
    pub fn new(file: Arc<File>) -> Self {
        Self { file, at: 0 }
    }
}

#[cfg(unix)]
fn read_at(file: &File, buf: &mut [u8], at: u64) -> io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(file, buf, at)
}

#[cfg(unix)]
fn write_at(file: &File, buf: &[u8], at: u64) -> io::Result<usize> {
    std::os::unix::fs::FileExt::write_at(file, buf, at)
}

// These move the file's own position too, which nobody uses.
#[cfg(windows)]
fn read_at(file: &File, buf: &mut [u8], at: u64) -> io::Result<usize> {
    std::os::windows::fs::FileExt::seek_read(file, buf, at)
}

#[cfg(windows)]
fn write_at(file: &File, buf: &[u8], at: u64) -> io::Result<usize> {
    std::os::windows::fs::FileExt::seek_write(file, buf, at)
}

impl Read for Positioned {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = read_at(&self.file, buf, self.at)?;
        self.at += n as u64;
        Ok(n)
    }
}

impl Write for Positioned {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = write_at(&self.file, buf, self.at)?;
        self.at += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        (&*self.file).flush()
    }
}

impl Seek for Positioned {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            // By the file's own position, which nobody uses: the size in the
            // metadata of a block device, such as a partition, is 0.
            SeekFrom::End(by) => (&*self.file).seek(SeekFrom::End(0))?.checked_add_signed(by),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
        };
        self.at = at.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "a position before the file's start",
            )
        })?;
        Ok(self.at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lock;
    use std::thread;

    /// A new file of `bytes` in the host's directory of temporary files,
    /// locked exclusively.
    fn file(name: &str, bytes: &[u8]) -> (std::path::PathBuf, Arc<File>) {
        let path = std::env::temp_dir().join(format!("ferrite-{name}-{}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        let file = lock::open(&path, true, false).unwrap();
        (path, Arc::new(file))
    }

    /// Two on one locked file, each at its own position.
    #[test]
    fn each_has_its_own_position() {
        let (path, file) = file("positions", b"0123456789");
        let mut a = Positioned::new(Arc::clone(&file));
        let mut b = Positioned::new(file);
        let mut two = [0; 2];
        a.read_exact(&mut two).unwrap();
        assert_eq!(&two, b"01");
        b.seek(SeekFrom::Start(6)).unwrap();
        b.write_all(b"xy").unwrap();
        a.read_exact(&mut two).unwrap();
        assert_eq!(&two, b"23");
        assert_eq!(b.stream_position().unwrap(), 8);
        b.read_exact(&mut two).unwrap();
        assert_eq!(&two, b"89");
        assert_eq!(b.read(&mut two).unwrap(), 0);
        assert_eq!(a.seek(SeekFrom::End(-4)).unwrap(), 6);
        a.read_exact(&mut two).unwrap();
        assert_eq!(&two, b"xy");
        assert_eq!(a.seek(SeekFrom::Current(-7)).unwrap(), 1);
        let e = a.seek(SeekFrom::Current(-2)).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
        // Written beyond the end, the file grows, as a file does.
        a.seek(SeekFrom::End(0)).unwrap();
        a.write_all(b"ab").unwrap();
        a.flush().unwrap();
        drop((a, b));
        assert_eq!(std::fs::read(&path).unwrap(), b"012345xy89ab");
        std::fs::remove_file(path).unwrap();
    }

    /// Two threads, as two CPUs on two devices: neither reads or writes
    /// where the other does.
    #[test]
    fn two_threads_do_not_meet() {
        const PART: usize = 64 << 10;
        let (path, file) = file("threads", &vec![0; 2 * PART]);
        thread::scope(|s| {
            for n in 0..2u8 {
                let mut f = Positioned::new(Arc::clone(&file));
                s.spawn(move || {
                    let from = (n as usize * PART) as u64;
                    for round in 0..50u8 {
                        let ours = 2 * round + n + 1;
                        f.seek(SeekFrom::Start(from)).unwrap();
                        for _ in 0..PART / 512 {
                            f.write_all(&[ours; 512]).unwrap();
                        }
                        f.seek(SeekFrom::Start(from)).unwrap();
                        let mut block = [0; 512];
                        for _ in 0..PART / 512 {
                            f.read_exact(&mut block).unwrap();
                            assert_eq!(block, [ours; 512]);
                        }
                    }
                });
            }
        });
        drop(file);
        std::fs::remove_file(path).unwrap();
    }
}
