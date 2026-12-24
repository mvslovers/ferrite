//! A connection whose reader and writer share its one handle.
//!
//! On Windows a process that the SE starts inherits each socket that
//! `TcpStream::try_clone` made, although std asks for one that is not
//! inherited (measured on Windows 11, build 26200; Wine does as std asks).
//! The CPC process outlives its SE, so each connection cloned before the
//! CPC process was started stayed open after the SE's end, and its client
//! waited on. A connection is therefore never cloned here, which this
//! crate's `clippy.toml` watches over. To clear the flag of a clone would
//! leave a moment in which a process started meanwhile inherits it.

use std::io::{self, IoSlice, Read, Write};
use std::net::TcpStream;
use std::ops::Deref;
use std::sync::Arc;

/// A connection, shared by its clones; it closes with the last of them.
#[derive(Clone, Debug)]
pub(crate) struct Socket(Arc<TcpStream>);

impl From<TcpStream> for Socket {
    fn from(stream: TcpStream) -> Self {
        Self(Arc::new(stream))
    }
}

impl Deref for Socket {
    type Target = TcpStream;

    fn deref(&self) -> &TcpStream {
        &self.0
    }
}

impl Read for Socket {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        (&*self.0).read(buf)
    }
}

impl Write for Socket {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        (&*self.0).write(buf)
    }

    fn write_vectored(&mut self, bufs: &[IoSlice<'_>]) -> io::Result<usize> {
        (&*self.0).write_vectored(bufs)
    }

    fn flush(&mut self) -> io::Result<()> {
        (&*self.0).flush()
    }
}
