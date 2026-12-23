//! File-based detection convenience wrapper (requires the `std` feature).
//!
//! This is the only part of the crate that performs I/O. It reads bytes and
//! delegates to [`crate::detect`]; it never executes or mutates the file.

use crate::detect::{detect, DetectionOutcome};
use std::io;
use std::path::Path;

/// Maximum file size accepted by [`detect_file`].
///
/// Files larger than this are rejected with an explicit I/O error instead of
/// being partially read and misclassified. A streaming detector for very large
/// installers/disk images is a future milestone.
pub const MAX_DETECTION_FILE_SIZE: u64 = 256 * 1024 * 1024;

/// Read `path` and detect its format from content.
///
/// The file extension is never consulted. Returns an I/O error if the file
/// cannot be read, is not a regular file, or exceeds
/// [`MAX_DETECTION_FILE_SIZE`].
pub fn detect_file(path: &Path) -> io::Result<DetectionOutcome> {
    let metadata = std::fs::metadata(path)?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "AUR detection requires a regular file (application bundles are not unpacked yet)",
        ));
    }
    if metadata.len() > MAX_DETECTION_FILE_SIZE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file exceeds the AUR detection size limit",
        ));
    }
    let bytes = std::fs::read(path)?;
    Ok(detect(&bytes))
}
