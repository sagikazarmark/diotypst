use super::{
    PackageArchive, PackageArchiveError as Error, PackageArchiveLimits, check, member_path,
    read_record,
};
use std::io::Cursor;
use zip::{CompressionMethod, ZipArchive};

fn invalid(error: impl ToString) -> Error {
    Error::Zip {
        message: error.to_string(),
    }
}

impl PackageArchive {
    /// Expand a stored or deflated package ZIP into memory, without extracting
    /// it to disk. The input bound applies before reading the ZIP directory.
    pub fn from_zip(bytes: &[u8], limits: PackageArchiveLimits) -> Result<Self, Error> {
        check(
            bytes.len() as u64,
            limits.max_archive_bytes,
            "archive bytes",
        )?;
        let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(invalid)?;
        check(archive.len() as u64, limits.max_entries, "entries")?;
        // Also catches raw duplicates hidden by ZipArchive's name index.
        archive.validate_header_consistency().map_err(invalid)?;
        let mut files = Vec::new();
        let mut total = 0;
        for index in 0..archive.len() {
            let entry = archive.by_index_data(index).map_err(invalid)?;
            let size = entry.size();
            limits.charge(&mut total, size)?;
            let dir = entry.is_dir();
            let name = entry.name().map_err(invalid)?;
            let path = member_path(name.as_bytes(), dir)?;
            match (dir, entry.unix_mode().map(|mode| mode & 0o170000)) {
                (true, None | Some(0 | 0o040000)) => continue,
                (false, None | Some(0 | 0o100000)) => {}
                _ => return Err(invalid("unsupported ZIP member type")),
            }
            if !matches!(
                entry.compression(),
                CompressionMethod::Stored | CompressionMethod::Deflated
            ) {
                return Err(invalid("unsupported ZIP compression method"));
            }
            check(size, limits.max_file_bytes, "file bytes")?;
            let reader = archive.by_index(index).map_err(invalid)?;
            files.push((path, read_record(reader, size).map_err(invalid)?));
        }
        Self::new(files)
    }
}
