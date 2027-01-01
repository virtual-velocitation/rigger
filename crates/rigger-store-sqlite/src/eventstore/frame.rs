//! zstd frames (spec 237): one start's data on a server. Each is of level 3, with the size of what it
//! holds and a checksum of it.

use std::io::Result;

use zstd::bulk::Compressor;

/// `data` as one frame of its own.
pub(crate) fn framed(data: &[u8]) -> Result<Vec<u8>> {
    let mut compressor = Compressor::new(3)?;
    compressor.include_checksum(true)?;
    compressor.compress(data)
}

/// The data [`framed`] made `frame` of, or an error where the frame is cut short or its checksum does
/// not hold.
pub(crate) fn opened(frame: &[u8]) -> Result<Vec<u8>> {
    zstd::stream::decode_all(frame)
}
