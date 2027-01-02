//! zstd frames (spec 237): one start's data on a server, and the many records of a block. Both are of
//! level 3, with the size of what they hold and a checksum of it, and open the same way.

use std::io::Result;

use zstd::bulk::Compressor;

/// The largest window a zstd reader takes without being told to, as a power of two: 128 MB.
pub(super) const WINDOW_LOG: u32 = 27;

fn compressor() -> Result<Compressor<'static>> {
    let mut compressor = Compressor::new(3)?;
    compressor.include_checksum(true)?;
    Ok(compressor)
}

/// `data` as one frame of its own.
pub(crate) fn framed(data: &[u8]) -> Result<Vec<u8>> {
    compressor()?.compress(data)
}

/// `data` as one frame that finds what it repeats however far back that is, up to the window.
pub(crate) fn framed_long(data: &[u8]) -> Result<Vec<u8>> {
    let mut compressor = compressor()?;
    compressor.long_distance_matching(true)?;
    compressor.window_log(WINDOW_LOG)?;
    compressor.compress(data)
}

/// Whether `data` opens as every zstd frame does.
pub(crate) fn is_frame(data: &[u8]) -> bool {
    data.starts_with(&zstd::zstd_safe::MAGICNUMBER.to_le_bytes())
}

/// The data [`framed`] or [`framed_long`] made `frame` of, or an error where the frame is cut short or
/// its checksum does not hold.
pub(crate) fn opened(frame: &[u8]) -> Result<Vec<u8>> {
    zstd::stream::decode_all(frame)
}
