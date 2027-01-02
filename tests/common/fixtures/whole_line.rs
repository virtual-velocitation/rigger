//! The double through which a test proving a line is said in one write reads its stream.

use std::io::{self, Write};

/// The writes a stream took, each as the bytes it carried.
#[derive(Default)]
struct Writes(Vec<Vec<u8>>);

impl Write for Writes {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.push(buf.to_vec());
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The writes `say` hands its stream, each as the bytes it carried.
pub fn writes_of(say: impl FnOnce(&mut dyn Write) -> io::Result<()>) -> Vec<Vec<u8>> {
    let mut out = Writes::default();
    say(&mut out).unwrap();
    out.0
}
