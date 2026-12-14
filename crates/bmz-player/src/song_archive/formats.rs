mod lzh;
mod sevenz;
mod tar_gz;
mod zip;

use super::{ArchiveControl, ArchiveEntry, CheckedFile, Selection, safety};
use anyhow::{Result, ensure};
use bmz_song_resource::ArchiveFormat;
use std::io::{Read, Seek, SeekFrom, Write};

pub(super) enum Backend {
    Zip(::zip::ZipArchive<CheckedFile>),
    Rar(rars::Archive),
    SevenZ(Box<sevenz_rust2::ArchiveReader<CheckedFile>>),
    TarGz(tar_gz::TarGz),
    Lzh(lzh::Lzh),
}

impl Backend {
    pub(super) fn open(
        mut file: CheckedFile,
        control: &ArchiveControl,
        chart_listing_only: bool,
    ) -> Result<(Self, Vec<ArchiveEntry>)> {
        let mut magic = [0; 8];
        let len = file.read(&mut magic)?;
        file.seek(SeekFrom::Start(0))?;
        // An unknown signature is not `unsupported`: a truncated or damaged archive looks
        // the same, and its existing registrations must survive until it is repaired.
        let format = ArchiveFormat::from_signature(&magic[..len]).ok_or_else(|| {
            anyhow::anyhow!("unsupported song archive signature (SFX is unsupported)")
        })?;
        match format {
            ArchiveFormat::Zip => {
                let (archive, entries) = zip::open(file, control, chart_listing_only)?;
                Ok((Self::Zip(archive), entries))
            }
            ArchiveFormat::Rar => {
                let archive =
                    rars::ArchiveReader::read_reader_with_options(file, rar_options(control))
                        .map_err(|error| match error.kind() {
                            rars::ErrorKind::UnsupportedFormat
                            | rars::ErrorKind::UnsupportedFeature
                            | rars::ErrorKind::PasswordRequired => {
                                super::unsupported(error.to_string())
                            }
                            _ => error.into(),
                        })?;
                if archive.sfx_offset() != 0 {
                    return Err(super::unsupported("self-extracting archives are unsupported"));
                }
                let volume = match &archive {
                    rars::Archive::Rar13(archive) => archive.main.is_volume(),
                    rars::Archive::Rar15To40(archive) => archive.main.is_volume(),
                    rars::Archive::Rar50Plus(archive) => archive.main.is_volume(),
                    _ => return Err(super::unsupported("unsupported RAR archive version")),
                };
                if volume {
                    return Err(super::unsupported("split song archives are unsupported"));
                }
                let mut raw = Vec::new();
                for member in archive.members() {
                    let meta = &member.meta;
                    if meta.is_encrypted {
                        return Err(super::unsupported("encrypted song archives are unsupported"));
                    }
                    if meta.is_split_before || meta.is_split_after {
                        return Err(super::unsupported("split song archives are unsupported"));
                    }
                    ensure!(!meta.is_redirection, "archive links are unsupported");
                    if matches!(meta.attr_source(), rars::AttrSource::Unix) {
                        safety::regular_mode(meta.file_attr as u32, meta.is_directory)?;
                    } else {
                        ensure!(
                            meta.file_attr & 0x400 == 0,
                            "archive reparse points are unsupported"
                        );
                    }
                    raw.push((
                        meta.name.clone(),
                        member.name_is_unicode(),
                        meta.is_directory,
                        meta.unpacked_size,
                    ));
                }
                let names = safety::LegacyNames::detect(
                    raw.iter().map(|(name, unicode, ..)| (&name[..], *unicode)),
                );
                let entries = raw
                    .iter()
                    .map(|(name, unicode, directory, size)| {
                        Ok(ArchiveEntry {
                            name: safety::normalize_name(
                                &names.decode(name, *unicode)?,
                                *directory,
                            )?,
                            size: *size,
                            is_directory: *directory,
                        })
                    })
                    .collect::<Result<_>>()?;
                Ok((Self::Rar(archive), entries))
            }
            ArchiveFormat::SevenZ => {
                let (archive, entries) = sevenz::open(file, control)?;
                Ok((Self::SevenZ(Box::new(archive)), entries))
            }
            ArchiveFormat::TarGz => {
                let (archive, entries) = tar_gz::TarGz::open(file, control)?;
                Ok((Self::TarGz(archive), entries))
            }
            ArchiveFormat::Lzh => {
                let (archive, entries) = lzh::Lzh::open(file, control)?;
                Ok((Self::Lzh(archive), entries))
            }
        }
    }

    /// Whether a member's data depends on decoding the members before it.
    pub(super) fn solid(&self) -> bool {
        match self {
            Self::Zip(_) => false,
            Self::Lzh(_) => false,
            Self::TarGz(_) => true,
            // The same conservative test rars applies before refusing to skip a member.
            Self::Rar(rars::Archive::Rar13(archive)) => archive.main.is_solid(),
            Self::Rar(rars::Archive::Rar15To40(archive)) => {
                archive.main.is_solid() || archive.files().any(|file| file.is_solid())
            }
            Self::Rar(rars::Archive::Rar50Plus(archive)) => {
                archive.main.is_solid()
                    || archive.files().any(|file| file.compression_info & 0x40 != 0)
            }
            Self::Rar(_) => true,
            Self::SevenZ(archive) => {
                let mut seen = std::collections::HashSet::new();
                archive
                    .archive()
                    .stream_map
                    .file_block_index
                    .iter()
                    .flatten()
                    .any(|block| !seen.insert(*block))
            }
        }
    }

    /// Visits the selected entries. Unselected members are skipped where the format allows,
    /// and reading stops once every selected entry has been written.
    pub(super) fn extract(
        &mut self,
        entries: &[ArchiveEntry],
        control: &ArchiveControl,
        selected: Selection<'_>,
        open: &mut dyn FnMut(&ArchiveEntry) -> Result<Box<dyn Write>>,
    ) -> Result<()> {
        let mut remaining = entries.iter().filter(|entry| selected.includes(entry)).count();
        let solid = self.solid();
        match self {
            Self::TarGz(archive) => {
                archive.extract(entries, control, selected, open)?;
                remaining = 0;
            }
            Self::Lzh(archive) => {
                archive.extract(entries, control, selected, open)?;
                remaining = 0;
            }
            Self::Zip(archive) => {
                for (index, entry) in entries.iter().enumerate() {
                    if remaining == 0 {
                        break;
                    }
                    control.check()?;
                    if selected.includes(entry) {
                        remaining -= 1;
                        let mut source = archive.by_index(index)?;
                        let mut writer = open(entry)?;
                        std::io::copy(&mut source, &mut writer)?;
                        writer.flush()?;
                    }
                }
            }
            Self::Rar(archive) => {
                let mut index = 0;
                archive.extract_with_control(rar_options(control), |_| {
                    let result = (|| -> Result<_> {
                        control.check()?;
                        if remaining == 0 {
                            return Ok(rars::ExtractionDecision::Stop);
                        }
                        let entry = entries
                            .get(index)
                            .ok_or_else(|| anyhow::anyhow!("RAR entry index changed"))?;
                        index += 1;
                        if entry.is_directory {
                            return Ok(rars::ExtractionDecision::Skip);
                        }
                        if selected.includes(entry) {
                            remaining -= 1;
                        } else if !solid {
                            return Ok(rars::ExtractionDecision::Skip);
                        }
                        // Unselected solid members are still decoded to keep the history.
                        Ok(rars::ExtractionDecision::Extract(open(entry)?))
                    })();
                    result.map_err(|error| rars::Error::from(std::io::Error::other(error)))
                })?;
            }
            Self::SevenZ(archive) => {
                // The library visits solid streams before streamless entries, not index order.
                let names: std::collections::HashMap<_, _> =
                    entries.iter().map(|entry| (entry.name.as_str(), entry)).collect();
                // A block can be abandoned once none of its remaining entries is selected.
                let mut block_of = std::collections::HashMap::new();
                let mut pending = std::collections::HashMap::<usize, usize>::new();
                let info = archive.archive();
                for (file_index, raw) in info.files.iter().enumerate() {
                    let name = safety::normalize_name(&raw.name, raw.is_directory)?;
                    let block = info.stream_map.file_block_index[file_index];
                    if let (Some(block), Some(entry)) = (block, names.get(name.as_str()))
                        && selected.includes(entry)
                    {
                        *pending.entry(block).or_default() += 1;
                    }
                    block_of.insert(name, block);
                }
                let mut visited = std::collections::HashSet::new();
                archive.for_each_entries(|raw, source| {
                    let result = (|| -> Result<bool> {
                        control.check()?;
                        if remaining == 0 {
                            return Ok(false);
                        }
                        let name = safety::normalize_name(&raw.name, raw.is_directory)?;
                        let entry = names
                            .get(name.as_str())
                            .ok_or_else(|| anyhow::anyhow!("7z entry index changed"))?;
                        let block = block_of.get(&name).copied().flatten();
                        ensure!(visited.insert(name), "7z entry visited twice");
                        if entry.is_directory {
                            return Ok(true);
                        }
                        if selected.includes(entry) {
                            remaining -= 1;
                            if let Some(count) = block.and_then(|block| pending.get_mut(&block)) {
                                *count -= 1;
                            }
                        } else {
                            match block {
                                // Streamless entries have nothing to decode.
                                None => return Ok(true),
                                // Returning false leaves the rest of this block undecoded;
                                // the next block or the streamless entries follow.
                                Some(block) if pending.get(&block).copied().unwrap_or(0) == 0 => {
                                    return Ok(false);
                                }
                                // A later entry of this solid block is selected.
                                Some(_) => {}
                            }
                        }
                        let mut writer = open(entry)?;
                        std::io::copy(source, &mut writer)?;
                        writer.flush()?;
                        Ok(true)
                    })();
                    result.map_err(|error| sevenz_rust2::Error::from(std::io::Error::other(error)))
                })?;
            }
        }
        ensure!(remaining == 0, "archive extraction omitted selected entries");
        Ok(())
    }
}

fn rar_options(control: &ArchiveControl) -> rars::ArchiveReadOptions<'_> {
    let limits = &control.limits;
    rars::ArchiveReadOptions::new()
        .with_max_header_count(limits.entries as u64 + 1024)
        .with_max_header_bytes(limits.header_bytes)
        .with_max_reader_workspace_bytes(limits.reader_workspace_bytes)
        .with_max_member_output_bytes(limits.file_bytes)
        .with_max_total_output_bytes(limits.extracted_bytes)
        .with_rar50_dictionary_size_limit(limits.dictionary_bytes)
        .with_rar50_buffered_decode_limit(limits.reader_workspace_bytes)
}
