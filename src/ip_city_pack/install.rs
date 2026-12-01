use super::{PackedIpCityError, PagedPackedIpCityLookup};
use std::{
    fs::{self, File},
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
};

/// Installs a completed, app-owned `NAME.bin.zst` download beside the archive.
/// Returns the path to `NAME.bin`. The caller must finish writing the download
/// before calling and must not replace that path while installation is running.
///
/// Range indexes, zones, and all city blocks are decoded before the atomic
/// replacement. A decode or replacement failure keeps the download and the
/// previous database. The archive is removed only after the new file is in place.
///
/// # Errors
///
/// Returns an error for an invalid filename or pack, concurrent use of the
/// download, or an I/O failure. A cleanup failure after the replacement leaves
/// the installed database available; the same download can be retried.
pub fn install_paged_download(download: impl AsRef<Path>) -> Result<PathBuf, PackedIpCityError> {
    let download = download.as_ref();
    let destination = download.with_extension("");
    if download.extension().is_none_or(|ext| ext != "zst")
        || destination.extension().is_none_or(|ext| ext != "bin")
    {
        return Err(
            io::Error::new(io::ErrorKind::InvalidInput, "expected a .bin.zst download").into(),
        );
    }
    let directory = download
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let archive = File::open(download)?;
    // Two installers must not consume the same completed download simultaneously.
    archive.try_lock().map_err(io::Error::from)?;
    #[cfg(unix)]
    let parent = File::open(directory)?;
    let mut staged = tempfile::NamedTempFile::new_in(directory)?;
    {
        let mut decoder = zstd::stream::read::Decoder::new(&archive)?;
        let mut writer = BufWriter::new(staged.as_file_mut());
        io::copy(&mut decoder, &mut writer)?;
        writer.flush()?;
    }
    {
        let lookup = PagedPackedIpCityLookup::from_file_with_cache_capacity(staged.path(), 0)?;
        for block in 0..lookup.db().block_count {
            lookup.decode_city_block_uncached(block)?;
        }
    }
    staged.as_file().sync_all()?;
    staged.persist(&destination).map_err(|e| e.error)?;
    // Persist the new directory entry before discarding the recovery copy.
    #[cfg(unix)]
    parent.sync_all()?;
    fs::remove_file(download).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!(
                "installed {}, but could not remove {}: {error}",
                destination.display(),
                download.display()
            ),
        )
    })?;
    #[cfg(unix)]
    parent.sync_all()?;
    Ok(destination)
}
