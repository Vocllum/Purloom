use std::collections::{BTreeMap, HashSet};
use std::io::{Read, Write};

use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::Compression;

use crate::error::{InterchangeError, Result};

const LOCAL_FILE_HEADER_SIG: u32 = 0x0403_4B50;
const CENTRAL_DIR_HEADER_SIG: u32 = 0x0201_4B50;
const EOCD_SIG: u32 = 0x0605_4B50;

const METHOD_STORED: u16 = 0;
const METHOD_DEFLATE: u16 = 8;

const FLAG_ENCRYPTED: u16 = 0x0001;
const FLAG_DATA_DESCRIPTOR: u16 = 0x0008;
const FLAG_UTF8: u16 = 0x0800;

const UNIX_SYMLINK_MODE: u32 = 0o120_000;
const UNIX_MODE_MASK: u32 = 0o170_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZipLimits {
    pub max_entries: usize,
    pub max_xml_entry_bytes: u64,
    pub max_asset_entry_bytes: u64,
    pub max_total_uncompressed_bytes: u64,
    pub max_compression_ratio: u64,
    pub ratio_check_floor_bytes: u64,
}

impl Default for ZipLimits {
    fn default() -> Self {
        Self {
            max_entries: 16_384,
            max_xml_entry_bytes: 64 * 1024 * 1024,
            max_asset_entry_bytes: 256 * 1024 * 1024,
            max_total_uncompressed_bytes: 512 * 1024 * 1024,
            max_compression_ratio: 200,
            ratio_check_floor_bytes: 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZipMethod {
    Stored,
    Deflate,
}

pub fn validate_zip_entry_name(raw_bytes: &[u8]) -> Result<String> {
    let name = std::str::from_utf8(raw_bytes).map_err(|_| {
        InterchangeError::ZipSecurity("ZIP entry name is not valid UTF-8".to_owned())
    })?;
    if name.is_empty() {
        return Err(InterchangeError::ZipSecurity(
            "ZIP entry name must not be empty".to_owned(),
        ));
    }
    if name.bytes().any(|b| b == 0 || b < 0x20) {
        return Err(InterchangeError::ZipSecurity(format!(
            "ZIP entry '{name}' contains NUL or control characters"
        )));
    }
    if name.contains('\\') {
        return Err(InterchangeError::ZipSecurity(format!(
            "ZIP entry '{name}' contains backslash"
        )));
    }
    if name.starts_with('/') {
        return Err(InterchangeError::ZipSecurity(format!(
            "ZIP entry '{name}' is rooted"
        )));
    }
    let bytes = name.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(InterchangeError::ZipSecurity(format!(
            "ZIP entry '{name}' contains Windows drive prefix"
        )));
    }
    let check_part = name.strip_suffix('/').unwrap_or(name);
    for segment in check_part.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(InterchangeError::ZipSecurity(format!(
                "ZIP entry '{name}' contains forbidden path segment '{segment}'"
            )));
        }
    }
    Ok(name.to_owned())
}

#[derive(Debug, Clone)]
struct CentralEntry {
    name: String,
    method: u16,
    flags: u16,
    crc32: u32,
    compressed_size: u64,
    uncompressed_size: u64,
    external_attrs: u32,
    local_header_offset: usize,
}

pub fn read_zip_entries(archive: &[u8], limits: &ZipLimits) -> Result<BTreeMap<String, Vec<u8>>> {
    let eocd_pos = find_eocd(archive)?;
    let disk_num = read_u16_le(archive, eocd_pos + 4)?;
    let cd_disk = read_u16_le(archive, eocd_pos + 6)?;
    if disk_num != 0 || cd_disk != 0 {
        return Err(InterchangeError::ZipFormat(
            "multi-disk ZIP archives are unsupported".to_owned(),
        ));
    }
    let entry_count = usize::from(read_u16_le(archive, eocd_pos + 10)?);
    if entry_count > limits.max_entries {
        return Err(InterchangeError::ZipBomb(format!(
            "ZIP entry count {entry_count} exceeds limit {}",
            limits.max_entries
        )));
    }
    let cd_size = read_u32_le(archive, eocd_pos + 12)? as usize;
    let cd_offset = read_u32_le(archive, eocd_pos + 16)? as usize;
    let cd_end = cd_offset.checked_add(cd_size).ok_or_else(|| {
        InterchangeError::ZipFormat("central directory offset overflow".to_owned())
    })?;
    if cd_end > eocd_pos {
        return Err(InterchangeError::ZipFormat(
            "central directory extends past EOCD".to_owned(),
        ));
    }

    let mut cd_entries = Vec::with_capacity(entry_count);
    let mut seen_names = HashSet::with_capacity(entry_count);
    let mut cursor = cd_offset;
    for _ in 0..entry_count {
        if cursor + 46 > cd_end {
            return Err(InterchangeError::ZipFormat(
                "truncated central directory header".to_owned(),
            ));
        }
        let sig = read_u32_le(archive, cursor)?;
        if sig != CENTRAL_DIR_HEADER_SIG {
            return Err(InterchangeError::ZipFormat(
                "invalid central directory header signature".to_owned(),
            ));
        }
        let flags = read_u16_le(archive, cursor + 8)?;
        let method = read_u16_le(archive, cursor + 10)?;
        let crc32 = read_u32_le(archive, cursor + 16)?;
        let compressed_size = u64::from(read_u32_le(archive, cursor + 20)?);
        let uncompressed_size = u64::from(read_u32_le(archive, cursor + 24)?);
        let name_len = usize::from(read_u16_le(archive, cursor + 28)?);
        let extra_len = usize::from(read_u16_le(archive, cursor + 30)?);
        let comment_len = usize::from(read_u16_le(archive, cursor + 32)?);
        let external_attrs = read_u32_le(archive, cursor + 38)?;
        let local_header_offset = read_u32_le(archive, cursor + 42)? as usize;

        let name_start = cursor + 46;
        let next_cursor = name_start + name_len + extra_len + comment_len;
        if next_cursor > cd_end {
            return Err(InterchangeError::ZipFormat(
                "central directory entry extends past central directory".to_owned(),
            ));
        }

        let name = validate_zip_entry_name(&archive[name_start..name_start + name_len])?;
        if !seen_names.insert(name.clone()) {
            return Err(InterchangeError::ZipSecurity(format!(
                "duplicate ZIP entry '{name}'"
            )));
        }

        // Security checks before any decompression
        if (flags & FLAG_ENCRYPTED) != 0 {
            return Err(InterchangeError::ZipSecurity(format!(
                "encrypted ZIP entry '{name}' is prohibited"
            )));
        }
        let unix_mode = (external_attrs >> 16) & UNIX_MODE_MASK;
        if unix_mode == UNIX_SYMLINK_MODE {
            return Err(InterchangeError::ZipSecurity(format!(
                "symlink ZIP entry '{name}' is prohibited"
            )));
        }
        if method != METHOD_STORED && method != METHOD_DEFLATE {
            return Err(InterchangeError::ZipSecurity(format!(
                "unsupported ZIP compression method {method} on '{name}'"
            )));
        }

        // Also pre-check declared header bounds against bomb limits before reading
        let entry_cap = if name.ends_with(".xml") {
            limits.max_xml_entry_bytes
        } else {
            limits.max_asset_entry_bytes
        };
        if uncompressed_size > entry_cap {
            return Err(InterchangeError::ZipBomb(format!(
                "entry '{name}' declared size {uncompressed_size} exceeds limit {entry_cap}"
            )));
        }

        cd_entries.push(CentralEntry {
            name,
            method,
            flags,
            crc32,
            compressed_size,
            uncompressed_size,
            external_attrs,
            local_header_offset,
        });
        cursor = next_cursor;
    }

    let mut result = BTreeMap::new();
    let mut aggregate_bytes: u64 = 0;

    for entry in cd_entries {
        if entry.name.ends_with('/') {
            continue;
        }
        let lfh = entry.local_header_offset;
        if lfh + 30 > archive.len() {
            return Err(InterchangeError::ZipFormat(format!(
                "truncated local file header for '{}'",
                entry.name
            )));
        }
        if read_u32_le(archive, lfh)? != LOCAL_FILE_HEADER_SIG {
            return Err(InterchangeError::ZipFormat(format!(
                "invalid local file header signature for '{}'",
                entry.name
            )));
        }
        let lfh_name_len = usize::from(read_u16_le(archive, lfh + 26)?);
        let lfh_extra_len = usize::from(read_u16_le(archive, lfh + 28)?);
        let payload_start = lfh + 30 + lfh_name_len + lfh_extra_len;
        let compressed_usize = usize::try_from(entry.compressed_size).map_err(|_| {
            InterchangeError::ZipBomb("compressed entry exceeds addressable memory".to_owned())
        })?;
        let payload_end = payload_start.checked_add(compressed_usize).ok_or_else(|| {
            InterchangeError::ZipFormat("local payload offset overflow".to_owned())
        })?;
        if payload_end > cd_offset {
            return Err(InterchangeError::ZipFormat(format!(
                "compressed payload for '{}' extends past central directory",
                entry.name
            )));
        }

        let compressed_slice = &archive[payload_start..payload_end];
        let per_entry_cap = if entry.name.ends_with(".xml") {
            limits.max_xml_entry_bytes
        } else {
            limits.max_asset_entry_bytes
        };

        let decompressed = decompress_streaming(
            &entry,
            compressed_slice,
            per_entry_cap,
            limits,
            &mut aggregate_bytes,
        )?;

        let actual_crc = crc32fast::hash(&decompressed);
        if actual_crc != entry.crc32 {
            return Err(InterchangeError::ZipFormat(format!(
                "CRC-32 mismatch on '{}': expected {:#010x}, got {:#010x}",
                entry.name, entry.crc32, actual_crc
            )));
        }
        if (entry.flags & FLAG_DATA_DESCRIPTOR) == 0
            && decompressed.len() as u64 != entry.uncompressed_size
        {
            return Err(InterchangeError::ZipFormat(format!(
                "uncompressed size mismatch on '{}': header {}, actual {}",
                entry.name,
                entry.uncompressed_size,
                decompressed.len()
            )));
        }
        result.insert(entry.name, decompressed);
    }

    Ok(result)
}

fn decompress_streaming(
    entry: &CentralEntry,
    compressed_slice: &[u8],
    per_entry_cap: u64,
    limits: &ZipLimits,
    aggregate_bytes: &mut u64,
) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    let mut entry_bytes: u64 = 0;
    let denom = entry.compressed_size.max(1);

    match entry.method {
        METHOD_STORED => {
            for chunk in compressed_slice.chunks(8192) {
                let len = chunk.len() as u64;
                entry_bytes += len;
                *aggregate_bytes += len;
                check_bomb_limits(
                    &entry.name,
                    entry_bytes,
                    *aggregate_bytes,
                    denom,
                    per_entry_cap,
                    limits,
                )?;
                out.extend_from_slice(chunk);
            }
        }
        METHOD_DEFLATE => {
            let mut decoder = DeflateDecoder::new(compressed_slice);
            loop {
                let read = decoder.read(&mut buf).map_err(|e| {
                    InterchangeError::ZipFormat(format!("deflate error on '{}': {e}", entry.name))
                })?;
                if read == 0 {
                    break;
                }
                let len = read as u64;
                entry_bytes += len;
                *aggregate_bytes += len;
                check_bomb_limits(
                    &entry.name,
                    entry_bytes,
                    *aggregate_bytes,
                    denom,
                    per_entry_cap,
                    limits,
                )?;
                out.extend_from_slice(&buf[..read]);
            }
        }
        other => {
            return Err(InterchangeError::ZipSecurity(format!(
                "unsupported ZIP method {other}"
            )));
        }
    }

    let _ = entry.external_attrs;
    Ok(out)
}

fn check_bomb_limits(
    name: &str,
    entry_bytes: u64,
    aggregate_bytes: u64,
    compressed_denom: u64,
    per_entry_cap: u64,
    limits: &ZipLimits,
) -> Result<()> {
    if entry_bytes > per_entry_cap {
        return Err(InterchangeError::ZipBomb(format!(
            "entry '{name}' exceeded decompressed cap {per_entry_cap} bytes"
        )));
    }
    if aggregate_bytes > limits.max_total_uncompressed_bytes {
        return Err(InterchangeError::ZipBomb(format!(
            "archive exceeded aggregate cap {} bytes",
            limits.max_total_uncompressed_bytes
        )));
    }
    if entry_bytes > limits.ratio_check_floor_bytes
        && entry_bytes / compressed_denom > limits.max_compression_ratio
    {
        return Err(InterchangeError::ZipBomb(format!(
            "entry '{name}' exceeded compression ratio {}:1",
            limits.max_compression_ratio
        )));
    }
    Ok(())
}

pub fn write_zip_entries<'a, I>(entries: I, method: ZipMethod) -> Result<Vec<u8>>
where
    I: IntoIterator<Item = (&'a str, &'a [u8])>,
{
    let mut archive = Vec::new();
    let mut cd_records = Vec::new();
    let mut seen = HashSet::new();
    let mut count: u16 = 0;

    for (raw_name, data) in entries {
        let name = validate_zip_entry_name(raw_name.as_bytes())?;
        if !seen.insert(name.clone()) {
            return Err(InterchangeError::ZipSecurity(format!(
                "duplicate ZIP entry '{name}' in export"
            )));
        }
        let crc = crc32fast::hash(data);
        let (method_code, payload) = match method {
            ZipMethod::Stored => (METHOD_STORED, data.to_vec()),
            ZipMethod::Deflate => {
                let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
                encoder.write_all(data)?;
                let compressed = encoder.finish()?;
                (METHOD_DEFLATE, compressed)
            }
        };

        let local_offset = u32::try_from(archive.len())
            .map_err(|_| InterchangeError::ZipBomb("ZIP archive exceeded 4 GiB".to_owned()))?;
        let uncomp_len = u32::try_from(data.len())
            .map_err(|_| InterchangeError::ZipBomb("ZIP entry exceeded 4 GiB".to_owned()))?;
        let comp_len = u32::try_from(payload.len())
            .map_err(|_| InterchangeError::ZipBomb("ZIP entry exceeded 4 GiB".to_owned()))?;
        let name_bytes = name.as_bytes();
        let name_len = u16::try_from(name_bytes.len())
            .map_err(|_| InterchangeError::ZipFormat("ZIP entry name too long".to_owned()))?;

        // Local File Header (30 bytes + name)
        archive.extend_from_slice(&LOCAL_FILE_HEADER_SIG.to_le_bytes());
        archive.extend_from_slice(&20u16.to_le_bytes()); // version needed: 2.0
        archive.extend_from_slice(&FLAG_UTF8.to_le_bytes());
        archive.extend_from_slice(&method_code.to_le_bytes());
        archive.extend_from_slice(&0u16.to_le_bytes()); // mod time
        archive.extend_from_slice(&0x5421u16.to_le_bytes()); // deterministic date
        archive.extend_from_slice(&crc.to_le_bytes());
        archive.extend_from_slice(&comp_len.to_le_bytes());
        archive.extend_from_slice(&uncomp_len.to_le_bytes());
        archive.extend_from_slice(&name_len.to_le_bytes());
        archive.extend_from_slice(&0u16.to_le_bytes()); // extra len
        archive.extend_from_slice(name_bytes);
        archive.extend_from_slice(&payload);

        // Central Directory Header (46 bytes + name)
        cd_records.extend_from_slice(&CENTRAL_DIR_HEADER_SIG.to_le_bytes());
        cd_records.extend_from_slice(&0x031Eu16.to_le_bytes()); // Unix, v3.0
        cd_records.extend_from_slice(&20u16.to_le_bytes());
        cd_records.extend_from_slice(&FLAG_UTF8.to_le_bytes());
        cd_records.extend_from_slice(&method_code.to_le_bytes());
        cd_records.extend_from_slice(&0u16.to_le_bytes());
        cd_records.extend_from_slice(&0x5421u16.to_le_bytes());
        cd_records.extend_from_slice(&crc.to_le_bytes());
        cd_records.extend_from_slice(&comp_len.to_le_bytes());
        cd_records.extend_from_slice(&uncomp_len.to_le_bytes());
        cd_records.extend_from_slice(&name_len.to_le_bytes());
        cd_records.extend_from_slice(&0u16.to_le_bytes()); // extra len
        cd_records.extend_from_slice(&0u16.to_le_bytes()); // comment len
        cd_records.extend_from_slice(&0u16.to_le_bytes()); // disk start
        cd_records.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        cd_records.extend_from_slice(&(0o100_644u32 << 16).to_le_bytes()); // regular file attrs
        cd_records.extend_from_slice(&local_offset.to_le_bytes());
        cd_records.extend_from_slice(name_bytes);

        count = count
            .checked_add(1)
            .ok_or_else(|| InterchangeError::ZipBomb("ZIP entry count overflow".to_owned()))?;
    }

    let cd_offset = u32::try_from(archive.len())
        .map_err(|_| InterchangeError::ZipBomb("ZIP archive exceeded 4 GiB".to_owned()))?;
    let cd_size = u32::try_from(cd_records.len())
        .map_err(|_| InterchangeError::ZipBomb("ZIP central dir exceeded 4 GiB".to_owned()))?;
    archive.extend_from_slice(&cd_records);

    // EOCD (22 bytes)
    archive.extend_from_slice(&EOCD_SIG.to_le_bytes());
    archive.extend_from_slice(&0u16.to_le_bytes());
    archive.extend_from_slice(&0u16.to_le_bytes());
    archive.extend_from_slice(&count.to_le_bytes());
    archive.extend_from_slice(&count.to_le_bytes());
    archive.extend_from_slice(&cd_size.to_le_bytes());
    archive.extend_from_slice(&cd_offset.to_le_bytes());
    archive.extend_from_slice(&0u16.to_le_bytes());

    Ok(archive)
}

fn find_eocd(data: &[u8]) -> Result<usize> {
    if data.len() < 22 {
        return Err(InterchangeError::ZipFormat(
            "archive smaller than minimum EOCD size".to_owned(),
        ));
    }
    let min_start = data.len().saturating_sub(22 + 65_535);
    for pos in (min_start..=data.len() - 22).rev() {
        if read_u32_le(data, pos)? == EOCD_SIG {
            let comment_len = usize::from(read_u16_le(data, pos + 20)?);
            if pos + 22 + comment_len == data.len() {
                return Ok(pos);
            }
        }
    }
    Err(InterchangeError::ZipFormat(
        "missing End of Central Directory record".to_owned(),
    ))
}

fn read_u16_le(data: &[u8], offset: usize) -> Result<u16> {
    let slice = data
        .get(offset..offset + 2)
        .ok_or_else(|| InterchangeError::ZipFormat("unexpected EOF reading u16".to_owned()))?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_le(data: &[u8], offset: usize) -> Result<u32> {
    let slice = data
        .get(offset..offset + 4)
        .ok_or_else(|| InterchangeError::ZipFormat("unexpected EOF reading u32".to_owned()))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}
