use super::{
    PackageArchive, PackageArchiveError as Error, PackageArchiveLimits, check, member_path,
    read_record,
};
use std::io::Read;

impl PackageArchive {
    /// Expand a registry tarball without assigning a spec. Counts raw headers,
    /// including directories, GNU names and PAX records. Extension payloads
    /// are limited to 64 KiB each, effective paths to 4096 UTF-8 bytes.
    pub fn from_tar_gz(bytes: &[u8], limits: PackageArchiveLimits) -> Result<Self, Error> {
        check(
            bytes.len() as u64,
            limits.max_archive_bytes,
            "archive bytes",
        )?;
        // Header and padding per record, plus the first end-of-archive block.
        let stream_limit = limits
            .max_total_bytes
            .saturating_add(limits.max_entries.saturating_mul(1024))
            .saturating_add(512);
        let decoder = flate2::read::GzDecoder::new(bytes).take(stream_limit);
        let mut archive = tar::Archive::new(decoder);
        let mut files = Vec::new();
        let mut total = 0;
        let mut long_name = None;
        let mut pax = None;

        // Cooked entries buffer extension records before we can check sizes
        // and can substitute a PAX size for the actual header's size.
        let records = archive.entries().map_err(Error::malformed)?.raw(true);
        for (index, record) in records.enumerate() {
            let entry = record.map_err(Error::malformed)?;
            check(index as u64 + 1, limits.max_entries, "entries")?;
            let size = entry.size();
            let kind = entry.header().entry_type();
            limits.charge(&mut total, size)?;
            if kind.is_gnu_longname()
                || kind.is_pax_local_extensions()
                || kind.is_pax_global_extensions()
            {
                check(size, 64 << 10, "extension bytes")?;
                if kind.is_pax_global_extensions() {
                    // Archive metadata, e.g. git's commit ID.
                    continue;
                }
                let slot = if kind.is_gnu_longname() {
                    &mut long_name
                } else {
                    &mut pax
                };
                if slot.is_some() {
                    return Err(Error::malformed("repeated tar extension for one member"));
                }
                *slot = Some(read_record(entry, size).map_err(Error::malformed)?);
                continue;
            }
            if !kind.is_dir() && !kind.is_file() {
                return Err(Error::malformed("unsupported tar member type"));
            }
            let name = long_name.take();
            let extensions = pax.take();
            let path = effective_path(
                &entry,
                name.as_deref(),
                extensions.as_deref().unwrap_or_default(),
            )?;
            if kind.is_file() {
                check(size, limits.max_file_bytes, "file bytes")?;
                files.push((path, read_record(entry, size).map_err(Error::malformed)?));
            }
        }
        if long_name.is_some() || pax.is_some() {
            return Err(Error::malformed("tar extension without a following member"));
        }
        Self::new(files)
    }
}

fn effective_path(
    entry: &tar::Entry<'_, impl Read>,
    long_name: Option<&[u8]>,
    pax: &[u8],
) -> Result<String, Error> {
    // Match tar and typst-pack: GNU long name, then local PAX path, then header.
    let mut name = long_name.map(|bytes| bytes.strip_suffix(&[0]).unwrap_or(bytes));
    for extension in tar::PaxExtensions::new(pax) {
        let extension = extension.map_err(Error::malformed)?;
        match extension.key_bytes() {
            b"path" if name.is_none() => name = Some(extension.value_bytes()),
            b"size"
                if extension.value().ok().and_then(|s| s.parse().ok()) != Some(entry.size()) =>
            {
                return Err(Error::malformed("PAX size disagrees with tar header"));
            }
            _ => {}
        }
    }
    member_path(
        name.unwrap_or(&entry.path_bytes()),
        entry.header().entry_type().is_dir(),
    )
}
