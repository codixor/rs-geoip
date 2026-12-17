#![allow(clippy::missing_errors_doc)]

mod compact;
#[cfg(all(feature = "city-install", not(target_arch = "wasm32")))]
mod install;
#[cfg(all(feature = "city-install", not(target_arch = "wasm32")))]
pub use install::install_paged_download;
mod ipv6;
mod zones;
pub use ipv6::Ipv6CityRange;
use ipv6::Ipv6Layout;
pub use zones::CityTimeZones;

use lru::LruCache;
use lz4_flex::{
    block::compress_prepend_size as compress_block_prepend_size, compress_prepend_size,
    decompress_size_prepended,
};
use parking_lot::Mutex;
use rkyv::rancor::Error as RkyvError;
use rkyv::util::AlignedVec;
use rkyv::{
    Archive, Deserialize as RkyvDeserialize, Serialize as RkyvSerialize, from_bytes, to_bytes,
};
#[cfg(not(target_arch = "wasm32"))]
use rkyv::{access, access_unchecked};
#[cfg(not(target_arch = "wasm32"))]
use rs_mmap::ReadOnlyMmap;
#[cfg(not(target_arch = "wasm32"))]
use std::fs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::num::NonZeroUsize;
#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;
use std::sync::{Arc, OnceLock};
use thiserror::Error;

pub const PACKED_IP_CITY_DB_VERSION: u32 = 1;
pub const PAGED_PACKED_IP_CITY_DB_VERSION: u32 = 1;
const PAGED_PACKED_FILE_MAGIC: [u8; 8] = *b"SGEOPG01";
const PAGED_PACKED_FILE_HEADER_VERSION_V1: u32 = 1;
const PAGED_PACKED_FILE_HEADER_VERSION_V2: u32 = 2;

#[repr(C)]
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    zerocopy::KnownLayout,
    zerocopy::Immutable,
    zerocopy::FromBytes,
    bytemuck::Pod,
    bytemuck::Zeroable,
)]
struct PagedPackedFileHeader {
    magic: [u8; 8],
    payload_len: u32,
    version: u32,
}

#[repr(C)]
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    zerocopy::KnownLayout,
    zerocopy::Immutable,
    zerocopy::FromBytes,
    bytemuck::Pod,
    bytemuck::Zeroable,
)]
struct PagedPackedFileHeaderV2 {
    prefix: PagedPackedFileHeader,
    block_count: u32,
    block_index_len: u32,
}

#[repr(C)]
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    zerocopy::KnownLayout,
    zerocopy::Immutable,
    zerocopy::FromBytes,
    bytemuck::Pod,
    bytemuck::Zeroable,
)]
struct PagedCityBlockMetaPod {
    city_count: u32,
    compressed_offset: u32,
    compressed_len: u32,
}

#[derive(Debug, Clone, Archive, RkyvSerialize, RkyvDeserialize)]
pub struct PackedIpCityDb {
    pub version: u32,
    pub city_count: u32,
    pub range_count: u32,
    pub cities: Vec<PackedCityRecord>,
    pub ranges: Vec<PackedRangeRecord>,
}

#[derive(Debug, Clone, Archive, RkyvSerialize, RkyvDeserialize, PartialEq)]
pub struct PackedCityRecord {
    pub city_name: String,
    pub country_code: String,
    pub latitude: f64,
    pub longitude: f64,
}

#[derive(Debug, Clone, Copy, Archive, RkyvSerialize, RkyvDeserialize, PartialEq, Eq)]
pub struct PackedRangeRecord {
    pub ip_range_start: u32,
    pub ip_range_end: u32,
    pub city_id: u32,
}

#[derive(Debug, Clone, Archive, RkyvSerialize, RkyvDeserialize)]
pub struct PagedPackedIpCityDb {
    pub version: u32,
    pub block_size: u32,
    pub city_count: u32,
    pub range_count: u32,
    pub block_count: u32,
    pub ranges: Vec<PackedRangeRecord>,
    pub city_blocks: Vec<PagedCityBlockMeta>,
    pub city_block_payloads: Vec<u8>,
}

#[derive(Debug, Clone, Copy, Archive, RkyvSerialize, RkyvDeserialize, PartialEq, Eq)]
pub struct PagedCityBlockMeta {
    pub city_count: u32,
    pub compressed_offset: u32,
    pub compressed_len: u32,
}

#[derive(Debug)]
pub struct PackedIpCityLookup {
    ipv6: Vec<Ipv6CityRange>,
    zones: CityTimeZones,
    db: PackedIpCityDb,
}

#[derive(Debug)]
pub struct PagedPackedIpCityLookup {
    ipv6: Vec<Ipv6CityRange>,
    zones: CityTimeZones,
    db: PagedPackedIpCityDb,
    block_cache: PagedBlockCache,
}

#[derive(Debug)]
#[cfg(not(target_arch = "wasm32"))]
enum MappedRanges {
    Legacy(Ipv6Layout),
    Compact(compact::mapped::Index),
}

#[derive(Debug)]
#[cfg(not(target_arch = "wasm32"))]
pub struct MmapPagedPackedIpCityLookup {
    ranges: MappedRanges,
    zones: CityTimeZones,
    mmap: ReadOnlyMmap,
    payload_offset: usize,
    pod_block_index: Option<Arc<[PagedCityBlockMeta]>>,
    block_cache: PagedBlockCache,
}

#[derive(Debug)]
enum PagedBlockCache {
    None,
    Full(Vec<OnceLock<Arc<[PackedCityRecord]>>>),
    Lru(Mutex<LruCache<u32, Arc<[PackedCityRecord]>>>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct IpCityMatch<'a> {
    pub city_id: u32,
    pub range_start: Ipv4Addr,
    pub range_end: Ipv4Addr,
    pub city: &'a PackedCityRecord,
}

/// A flat-pack match with inclusive endpoints in the queried address family.
#[derive(Debug, Clone, PartialEq)]
pub struct CityRangeMatch<'a> {
    pub city_id: u32,
    pub range_start: IpAddr,
    pub range_end: IpAddr,
    pub city: &'a PackedCityRecord,
}

#[derive(Debug, Clone)]
pub struct PagedIpCityMatch<A = Ipv4Addr> {
    pub city_id: u32,
    pub range_start: A,
    pub range_end: A,
    block: Arc<[PackedCityRecord]>,
    slot_in_block: usize,
}

impl<A> PagedIpCityMatch<A> {
    fn load(
        city_id: u32,
        range_start: A,
        range_end: A,
        block_size: u32,
        load_block: impl FnOnce(u32) -> Result<Arc<[PackedCityRecord]>, PackedIpCityError>,
    ) -> Option<Self> {
        let block = load_block(city_id / block_size).ok()?;
        let slot_in_block = (city_id % block_size) as usize;
        (slot_in_block < block.len()).then_some(Self {
            city_id,
            range_start,
            range_end,
            block,
            slot_in_block,
        })
    }

    #[must_use]
    pub fn city(&self) -> &PackedCityRecord {
        &self.block[self.slot_in_block]
    }
}

#[derive(Debug, Error)]
pub enum PackedIpCityError {
    #[error("failed to read packed IP city file")]
    Io(#[from] std::io::Error),
    #[cfg(not(target_arch = "wasm32"))]
    #[error("failed to memory-map packed IP city file")]
    Mmap(#[from] rs_mmap::MmapError),
    #[error("failed to decompress packed IP city payload")]
    Decompress(#[from] lz4_flex::block::DecompressError),
    #[error("failed to decode packed IP city payload")]
    Decode(RkyvError),
    #[error("failed to encode packed IP city payload")]
    Encode(RkyvError),
    #[error("failed to decode paged city block payload")]
    DecodeBlock(RkyvError),
    #[error("unsupported packed IP city version: expected {expected}, got {actual}")]
    UnsupportedVersion { expected: u32, actual: u32 },
    #[error("unsupported paged packed IP city version: expected {expected}, got {actual}")]
    UnsupportedPagedVersion { expected: u32, actual: u32 },
    #[error("city count header mismatch: expected {expected}, got {actual}")]
    CityCountMismatch { expected: usize, actual: usize },
    #[error("range count header mismatch: expected {expected}, got {actual}")]
    RangeCountMismatch { expected: usize, actual: usize },
    #[error("block count header mismatch: expected {expected}, got {actual}")]
    BlockCountMismatch { expected: usize, actual: usize },
    #[error("range {range_index} references missing city_id {city_id}")]
    InvalidCityId { range_index: usize, city_id: u32 },
    #[error("range {range_index} has inverted bounds")]
    InvertedRange { range_index: usize },
    #[error("range {range_index} is not sorted after previous range")]
    UnsortedRange { range_index: usize },
    #[error("paged packed block_size must be non-zero")]
    InvalidBlockSize,
    #[error("paged packed block {block_index} exceeds payload bounds")]
    InvalidBlockOffset { block_index: usize },
    #[error(
        "paged packed block {block_index} decoded city count mismatch: expected {expected}, got {actual}"
    )]
    BlockCityCountMismatch {
        block_index: usize,
        expected: usize,
        actual: usize,
    },
    #[error("paged packed city blocks cover {actual} cities, expected {expected}")]
    CityCoverageMismatch { expected: usize, actual: usize },
    #[error("paged packed file header payload length mismatch: expected {expected}, got {actual}")]
    PagedHeaderLengthMismatch { expected: usize, actual: usize },
    #[error("paged packed file block index length mismatch: expected {expected}, got {actual}")]
    PagedHeaderBlockIndexLengthMismatch { expected: usize, actual: usize },
    #[error("paged packed file block count mismatch: expected {expected}, got {actual}")]
    PagedHeaderBlockCountMismatch { expected: usize, actual: usize },
}

impl PagedPackedFileHeader {
    const LEN: usize = std::mem::size_of::<Self>();
}

impl PagedPackedFileHeaderV2 {
    const LEN: usize = std::mem::size_of::<Self>();

    fn new(
        payload_len: usize,
        block_count: usize,
        block_index_len: usize,
    ) -> Result<Self, PackedIpCityError> {
        Ok(Self {
            prefix: PagedPackedFileHeader {
                magic: PAGED_PACKED_FILE_MAGIC,
                payload_len: u32::try_from(payload_len)
                    .map_err(|_| PackedIpCityError::InvalidBlockSize)?,
                version: PAGED_PACKED_FILE_HEADER_VERSION_V2,
            },
            block_count: u32::try_from(block_count)
                .map_err(|_| PackedIpCityError::InvalidBlockSize)?,
            block_index_len: u32::try_from(block_index_len)
                .map_err(|_| PackedIpCityError::InvalidBlockSize)?,
        })
    }
}

impl From<PagedCityBlockMeta> for PagedCityBlockMetaPod {
    fn from(value: PagedCityBlockMeta) -> Self {
        Self {
            city_count: value.city_count,
            compressed_offset: value.compressed_offset,
            compressed_len: value.compressed_len,
        }
    }
}

impl PagedCityBlockMetaPod {
    #[cfg(not(target_arch = "wasm32"))]
    fn to_owned(self) -> PagedCityBlockMeta {
        PagedCityBlockMeta {
            city_count: self.city_count,
            compressed_offset: self.compressed_offset,
            compressed_len: self.compressed_len,
        }
    }
}

impl PackedIpCityDb {
    pub fn validate(&self) -> Result<(), PackedIpCityError> {
        if self.version != PACKED_IP_CITY_DB_VERSION {
            return Err(PackedIpCityError::UnsupportedVersion {
                expected: PACKED_IP_CITY_DB_VERSION,
                actual: self.version,
            });
        }

        if self.city_count as usize != self.cities.len() {
            return Err(PackedIpCityError::CityCountMismatch {
                expected: self.city_count as usize,
                actual: self.cities.len(),
            });
        }

        if self.range_count as usize != self.ranges.len() {
            return Err(PackedIpCityError::RangeCountMismatch {
                expected: self.range_count as usize,
                actual: self.ranges.len(),
            });
        }

        let mut previous_end = None;
        for (range_index, range) in self.ranges.iter().enumerate() {
            if range.city_id as usize >= self.cities.len() {
                return Err(PackedIpCityError::InvalidCityId {
                    range_index,
                    city_id: range.city_id,
                });
            }

            if range.ip_range_start > range.ip_range_end {
                return Err(PackedIpCityError::InvertedRange { range_index });
            }

            if let Some(end) = previous_end
                && range.ip_range_start <= end
            {
                return Err(PackedIpCityError::UnsortedRange { range_index });
            }

            previous_end = Some(range.ip_range_end);
        }

        Ok(())
    }

    pub fn encode_lz4(&self) -> Result<Vec<u8>, PackedIpCityError> {
        let encoded = to_bytes::<RkyvError>(self).map_err(PackedIpCityError::Encode)?;
        Ok(compress_prepend_size(&encoded))
    }

    /// Write a city pack with its optional IANA name table.
    pub fn encode_lz4_with_zones(
        &self,
        zones: &CityTimeZones,
    ) -> Result<Vec<u8>, PackedIpCityError> {
        zones.wrap(self.encode_lz4()?, self.city_count)
    }

    /// Encode IPv4 and IPv6 ranges sharing one city and time-zone dictionary.
    /// Empty IPv6 input preserves the older format byte for byte.
    pub fn encode_lz4_with_ipv6(
        &self,
        zones: &CityTimeZones,
        ipv6: &[Ipv6CityRange],
    ) -> Result<Vec<u8>, PackedIpCityError> {
        self.validate()?;
        ipv6::wrap(self.encode_lz4_with_zones(zones)?, ipv6, self.city_count)
    }

    /// Open legacy and dual-stack packs. Preserve all three parts when converting a pack.
    pub fn decode_lz4_with_ipv6(
        bytes: &[u8],
    ) -> Result<(Self, CityTimeZones, Vec<Ipv6CityRange>), PackedIpCityError> {
        let layout = Ipv6Layout::parse(bytes)?;
        let (db, zones) = Self::decode_lz4_with_zones(&bytes[layout.payload_offset..])?;
        let ranges = layout.ranges(bytes);
        Ipv6CityRange::validate(ranges, db.city_count)?;
        Ok((db, zones, ranges.to_vec()))
    }

    /// Read geographic records from IPv4-only packs. Use the dual-stack decoder for arbitrary packs.
    pub fn decode_lz4(bytes: &[u8]) -> Result<Self, PackedIpCityError> {
        Ok(Self::decode_lz4_with_zones(bytes)?.0)
    }

    pub fn decode_lz4_with_zones(bytes: &[u8]) -> Result<(Self, CityTimeZones), PackedIpCityError> {
        ipv6::require_legacy_payload(bytes)?;
        let (bytes, zones) = CityTimeZones::split(bytes)?;
        let decompressed = decompress_size_prepended(bytes)?;
        let aligned = aligned_bytes(&decompressed);
        let db = from_bytes::<Self, RkyvError>(&aligned).map_err(PackedIpCityError::Decode)?;
        db.validate()?;
        zones.validate(db.city_count)?;
        Ok((db, zones))
    }
}

// Encode at most sixteen independent blocks ahead. Commit each window in
// input order so offsets and the first reported error never depend on scheduling.
fn encode_blocks<T: Sync, B: Send>(
    items: &[T],
    block_size: usize,
    encode: impl Fn(&[T]) -> Result<B, PackedIpCityError> + Sync,
    mut append: impl FnMut(B) -> Result<(), PackedIpCityError>,
) -> Result<(), PackedIpCityError> {
    #[cfg(feature = "parallel")]
    if items.len() > block_size {
        use rayon::prelude::*;
        for window in items.chunks(block_size.saturating_mul(16)) {
            let blocks: Vec<_> = window.par_chunks(block_size).map(&encode).collect();
            for block in blocks {
                append(block?)?;
            }
        }
        return Ok(());
    }
    for block in items.chunks(block_size) {
        append(encode(block)?)?;
    }
    Ok(())
}

impl PagedPackedIpCityDb {
    pub fn from_flat(flat: &PackedIpCityDb, block_size: usize) -> Result<Self, PackedIpCityError> {
        if block_size == 0 {
            return Err(PackedIpCityError::InvalidBlockSize);
        }

        flat.validate()?;

        let mut city_blocks = Vec::new();
        let mut city_block_payloads = Vec::new();

        encode_blocks(
            &flat.cities,
            block_size,
            |chunk| {
                let chunk = chunk.to_vec();
                let encoded = to_bytes::<RkyvError>(&chunk).map_err(PackedIpCityError::Encode)?;
                let compressed = compress_block_prepend_size(&encoded);
                Ok((chunk.len(), compressed))
            },
            |(count, compressed)| {
                let compressed_offset = u32::try_from(city_block_payloads.len())
                    .map_err(|_| PackedIpCityError::InvalidBlockSize)?;
                let compressed_len = u32::try_from(compressed.len())
                    .map_err(|_| PackedIpCityError::InvalidBlockSize)?;
                let city_count =
                    u32::try_from(count).map_err(|_| PackedIpCityError::InvalidBlockSize)?;

                city_blocks.push(PagedCityBlockMeta {
                    city_count,
                    compressed_offset,
                    compressed_len,
                });
                city_block_payloads.extend_from_slice(&compressed);
                Ok(())
            },
        )?;

        let block_size =
            u32::try_from(block_size).map_err(|_| PackedIpCityError::InvalidBlockSize)?;

        let db = Self {
            version: PAGED_PACKED_IP_CITY_DB_VERSION,
            block_size,
            city_count: flat.city_count,
            range_count: flat.range_count,
            block_count: u32::try_from(city_blocks.len())
                .map_err(|_| PackedIpCityError::InvalidBlockSize)?,
            ranges: flat.ranges.clone(),
            city_blocks,
            city_block_payloads,
        };
        db.validate()?;
        Ok(db)
    }

    pub fn validate(&self) -> Result<(), PackedIpCityError> {
        if self.version != PAGED_PACKED_IP_CITY_DB_VERSION {
            return Err(PackedIpCityError::UnsupportedPagedVersion {
                expected: PAGED_PACKED_IP_CITY_DB_VERSION,
                actual: self.version,
            });
        }

        if self.block_size == 0 {
            return Err(PackedIpCityError::InvalidBlockSize);
        }

        if self.city_count as usize == 0 && !self.city_blocks.is_empty() {
            return Err(PackedIpCityError::CityCoverageMismatch {
                expected: 0,
                actual: self.city_blocks.iter().map(|b| b.city_count as usize).sum(),
            });
        }

        if self.range_count as usize != self.ranges.len() {
            return Err(PackedIpCityError::RangeCountMismatch {
                expected: self.range_count as usize,
                actual: self.ranges.len(),
            });
        }

        if self.block_count as usize != self.city_blocks.len() {
            return Err(PackedIpCityError::BlockCountMismatch {
                expected: self.block_count as usize,
                actual: self.city_blocks.len(),
            });
        }

        let mut previous_end = None;
        for (range_index, range) in self.ranges.iter().enumerate() {
            if range.city_id as usize >= self.city_count as usize {
                return Err(PackedIpCityError::InvalidCityId {
                    range_index,
                    city_id: range.city_id,
                });
            }
            if range.ip_range_start > range.ip_range_end {
                return Err(PackedIpCityError::InvertedRange { range_index });
            }
            if let Some(end) = previous_end
                && range.ip_range_start <= end
            {
                return Err(PackedIpCityError::UnsortedRange { range_index });
            }
            previous_end = Some(range.ip_range_end);
        }

        let mut covered_cities = 0usize;
        for (block_index, block) in self.city_blocks.iter().enumerate() {
            let start = block.compressed_offset as usize;
            let end = start + block.compressed_len as usize;
            if self.city_block_payloads.get(start..end).is_none() {
                return Err(PackedIpCityError::InvalidBlockOffset { block_index });
            }
            covered_cities += block.city_count as usize;
        }

        if covered_cities != self.city_count as usize {
            return Err(PackedIpCityError::CityCoverageMismatch {
                expected: self.city_count as usize,
                actual: covered_cities,
            });
        }

        Ok(())
    }

    pub fn encode_bytes(&self) -> Result<Vec<u8>, PackedIpCityError> {
        self.validate()?;
        let payload = to_bytes::<RkyvError>(self)
            .map_err(PackedIpCityError::Encode)?
            .to_vec();
        let pod_block_index: Vec<PagedCityBlockMetaPod> = self
            .city_blocks
            .iter()
            .copied()
            .map(PagedCityBlockMetaPod::from)
            .collect();
        let block_index_len = std::mem::size_of_val(pod_block_index.as_slice());
        let header =
            PagedPackedFileHeaderV2::new(payload.len(), pod_block_index.len(), block_index_len)?;
        let mut bytes =
            Vec::with_capacity(PagedPackedFileHeaderV2::LEN + block_index_len + payload.len());
        bytes.extend_from_slice(bytemuck::bytes_of(&header));
        bytes.extend_from_slice(bytemuck::cast_slice(&pod_block_index));
        bytes.extend_from_slice(&payload);
        Ok(bytes)
    }

    /// Write a city pack with its optional IANA name table.
    pub fn encode_bytes_with_zones(
        &self,
        zones: &CityTimeZones,
    ) -> Result<Vec<u8>, PackedIpCityError> {
        zones.wrap(self.encode_bytes()?, self.city_count)
    }

    /// Encode nonempty dual-stack indexes in independently compressed pages (IP62).
    /// Empty IPv6 input preserves the older format byte for byte.
    pub fn encode_bytes_with_ipv6(
        &self,
        zones: &CityTimeZones,
        ipv6: &[Ipv6CityRange],
    ) -> Result<Vec<u8>, PackedIpCityError> {
        if ipv6.is_empty() {
            return self.encode_bytes_with_zones(zones);
        }
        compact::encode(self, zones, ipv6)
    }

    /// Open legacy and dual-stack packs. Preserve all three parts when converting a pack.
    pub fn decode_bytes_with_ipv6(
        bytes: &[u8],
    ) -> Result<(Self, CityTimeZones, Vec<Ipv6CityRange>), PackedIpCityError> {
        if bytes.starts_with(compact::MAGIC) {
            let index = compact::Layout::parse(bytes)?;
            let (mut db, zones) = Self::decode_bytes_with_zones(&bytes[index.payload_offset..])?;
            let ranges = index.expand(bytes, &mut db)?;
            return Ok((db, zones, ranges));
        }
        let layout = Ipv6Layout::parse(bytes)?;
        let (db, zones) = Self::decode_bytes_with_zones(&bytes[layout.payload_offset..])?;
        let ranges = layout.ranges(bytes);
        Ipv6CityRange::validate(ranges, db.city_count)?;
        Ok((db, zones, ranges.to_vec()))
    }

    /// Read geographic records from IPv4-only packs. Use the dual-stack decoder for arbitrary packs.
    pub fn decode_bytes(bytes: &[u8]) -> Result<Self, PackedIpCityError> {
        Ok(Self::decode_bytes_with_zones(bytes)?.0)
    }

    pub fn decode_bytes_with_zones(
        bytes: &[u8],
    ) -> Result<(Self, CityTimeZones), PackedIpCityError> {
        ipv6::require_legacy_payload(bytes)?;
        let (bytes, zones) = CityTimeZones::split(bytes)?;
        let aligned = aligned_bytes(paged_payload_bytes(bytes)?);
        let db = from_bytes::<Self, RkyvError>(&aligned).map_err(PackedIpCityError::Decode)?;
        db.validate()?;
        zones.validate(db.city_count)?;
        Ok((db, zones))
    }
}

fn aligned_bytes(bytes: &[u8]) -> AlignedVec {
    let mut aligned = AlignedVec::with_capacity(bytes.len());
    aligned.extend_from_slice(bytes);
    aligned
}

fn parse_paged_header_prefix(bytes: &[u8]) -> Option<(usize, u32)> {
    if bytes.len() < PagedPackedFileHeader::LEN {
        return None;
    }

    let magic = <[u8; 8]>::try_from(&bytes[..8]).ok()?;
    if magic != PAGED_PACKED_FILE_MAGIC {
        return None;
    }

    let payload_len = u32::from_ne_bytes(bytes[8..12].try_into().ok()?);
    let version = u32::from_ne_bytes(bytes[12..16].try_into().ok()?);
    Some((payload_len as usize, version))
}

#[derive(Debug, Clone, Copy)]
struct PagedPackedFileLayout {
    payload_offset: usize,
    #[cfg(not(target_arch = "wasm32"))]
    pod_block_index_offset: Option<usize>,
    #[cfg(not(target_arch = "wasm32"))]
    pod_block_index_len: usize,
    #[cfg(not(target_arch = "wasm32"))]
    pod_block_count: Option<usize>,
}

fn paged_layout_from_bytes(bytes: &[u8]) -> Result<PagedPackedFileLayout, PackedIpCityError> {
    let Some((expected, version)) = parse_paged_header_prefix(bytes) else {
        return Ok(PagedPackedFileLayout {
            payload_offset: 0,
            #[cfg(not(target_arch = "wasm32"))]
            pod_block_index_offset: None,
            #[cfg(not(target_arch = "wasm32"))]
            pod_block_index_len: 0,
            #[cfg(not(target_arch = "wasm32"))]
            pod_block_count: None,
        });
    };

    if version == PAGED_PACKED_FILE_HEADER_VERSION_V1 {
        let payload_offset = PagedPackedFileHeader::LEN;
        let actual = bytes
            .len()
            .checked_sub(payload_offset)
            .ok_or(PackedIpCityError::InvalidBlockSize)?;
        if actual != expected {
            return Err(PackedIpCityError::PagedHeaderLengthMismatch { expected, actual });
        }
        return Ok(PagedPackedFileLayout {
            payload_offset,
            #[cfg(not(target_arch = "wasm32"))]
            pod_block_index_offset: None,
            #[cfg(not(target_arch = "wasm32"))]
            pod_block_index_len: 0,
            #[cfg(not(target_arch = "wasm32"))]
            pod_block_count: None,
        });
    }

    if version != PAGED_PACKED_FILE_HEADER_VERSION_V2 {
        return Err(PackedIpCityError::UnsupportedPagedVersion {
            expected: PAGED_PACKED_FILE_HEADER_VERSION_V2,
            actual: version,
        });
    }

    if bytes.len() < PagedPackedFileHeaderV2::LEN {
        return Err(PackedIpCityError::InvalidBlockSize);
    }

    let block_count =
        u32::from_ne_bytes(bytes[16..20].try_into().expect("slice length checked")) as usize;
    let block_index_len =
        u32::from_ne_bytes(bytes[20..24].try_into().expect("slice length checked")) as usize;
    let expected_block_index_len = block_count
        .checked_mul(std::mem::size_of::<PagedCityBlockMetaPod>())
        .ok_or(PackedIpCityError::InvalidBlockSize)?;
    if block_index_len != expected_block_index_len {
        return Err(PackedIpCityError::PagedHeaderBlockIndexLengthMismatch {
            expected: expected_block_index_len,
            actual: block_index_len,
        });
    }

    let payload_offset = PagedPackedFileHeaderV2::LEN
        .checked_add(block_index_len)
        .ok_or(PackedIpCityError::InvalidBlockSize)?;
    let actual = bytes
        .len()
        .checked_sub(payload_offset)
        .ok_or(PackedIpCityError::InvalidBlockSize)?;
    if actual != expected {
        return Err(PackedIpCityError::PagedHeaderLengthMismatch { expected, actual });
    }

    Ok(PagedPackedFileLayout {
        payload_offset,
        #[cfg(not(target_arch = "wasm32"))]
        pod_block_index_offset: Some(PagedPackedFileHeaderV2::LEN),
        #[cfg(not(target_arch = "wasm32"))]
        pod_block_index_len: block_index_len,
        #[cfg(not(target_arch = "wasm32"))]
        pod_block_count: Some(block_count),
    })
}

fn paged_payload_bytes(bytes: &[u8]) -> Result<&[u8], PackedIpCityError> {
    let layout = paged_layout_from_bytes(bytes)?;
    Ok(&bytes[layout.payload_offset..])
}

#[cfg(not(target_arch = "wasm32"))]
fn load_pod_block_index_from_mmap(
    mmap: &ReadOnlyMmap,
    layout: PagedPackedFileLayout,
) -> Result<Option<Arc<[PagedCityBlockMeta]>>, PackedIpCityError> {
    let Some(offset) = layout.pod_block_index_offset else {
        return Ok(None);
    };
    let end = offset + layout.pod_block_index_len;
    let block_index_slice = mmap.slice(offset..end)?;
    let metas = block_index_slice.view_slice::<PagedCityBlockMetaPod>()?;
    let owned: Vec<PagedCityBlockMeta> = metas
        .iter()
        .copied()
        .map(PagedCityBlockMetaPod::to_owned)
        .collect();
    Ok(Some(Arc::<[PagedCityBlockMeta]>::from(owned)))
}

#[cfg(not(target_arch = "wasm32"))]
fn archived_u32<T>(value: T) -> u32
where
    T: Into<u32>,
{
    value.into()
}

#[cfg(not(target_arch = "wasm32"))]
fn archived_usize<T>(value: T) -> Result<usize, PackedIpCityError>
where
    T: Into<u32>,
{
    usize::try_from(value.into()).map_err(|_| PackedIpCityError::InvalidBlockSize)
}

fn default_paged_block_cache_capacity(db: &PagedPackedIpCityDb) -> usize {
    // The paged reader lazily fills `OnceLock` slots rather than preloading
    // blocks, so using a direct slot per block avoids LRU lock churn without a
    // meaningful cold-open penalty on the current dataset.
    db.block_count as usize
}

#[cfg(not(target_arch = "wasm32"))]
fn default_paged_block_cache_capacity_from_count(block_count: usize) -> usize {
    block_count
}

fn build_paged_block_cache(block_count: usize, block_cache_capacity: usize) -> PagedBlockCache {
    if block_cache_capacity == 0 {
        PagedBlockCache::None
    } else if block_cache_capacity >= block_count {
        PagedBlockCache::Full(
            std::iter::repeat_with(OnceLock::new)
                .take(block_count)
                .collect(),
        )
    } else {
        let cache = NonZeroUsize::new(block_cache_capacity)
            .map(LruCache::new)
            .map(Mutex::new)
            .expect("non-zero block cache capacity");
        PagedBlockCache::Lru(cache)
    }
}

fn ipv4_range(ranges: &[PackedRangeRecord], ip: u32) -> Option<PackedRangeRecord> {
    let range = *ranges.get(ranges.partition_point(|r| r.ip_range_end < ip))?;
    (range.ip_range_start <= ip).then_some(range)
}

fn ip_range(
    ip: IpAddr,
    ipv6: impl FnOnce(Ipv6Addr) -> Option<Ipv6CityRange>,
    ipv4: impl FnOnce(u32) -> Option<PackedRangeRecord>,
) -> Option<(u32, IpAddr, IpAddr)> {
    match ip.to_canonical() {
        IpAddr::V4(addr) => {
            let r = ipv4(u32::from(addr))?;
            Some((
                r.city_id,
                Ipv4Addr::from(r.ip_range_start).into(),
                Ipv4Addr::from(r.ip_range_end).into(),
            ))
        }
        IpAddr::V6(addr) => {
            let r = ipv6(addr)?;
            Some((r.city_id(), r.start().into(), r.end().into()))
        }
    }
}

impl PackedIpCityLookup {
    /// Zone metadata for this lookup. Legacy packs return no zone for every city.
    #[must_use]
    pub fn time_zones(&self) -> &CityTimeZones {
        &self.zones
    }

    pub fn from_db(db: PackedIpCityDb) -> Result<Self, PackedIpCityError> {
        db.validate()?;
        Ok(Self {
            db,
            zones: CityTimeZones::default(),
            ipv6: Vec::new(),
        })
    }

    pub fn from_lz4_bytes(bytes: &[u8]) -> Result<Self, PackedIpCityError> {
        let (db, zones, ipv6) = PackedIpCityDb::decode_lz4_with_ipv6(bytes)?;
        Ok(Self { ipv6, zones, db })
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn from_lz4_file(path: impl AsRef<Path>) -> Result<Self, PackedIpCityError> {
        Self::from_lz4_bytes(&fs::read(path)?)
    }

    #[must_use]
    pub fn db(&self) -> &PackedIpCityDb {
        &self.db
    }

    #[must_use]
    pub fn find_ipv4(&self, ip: Ipv4Addr) -> Option<IpCityMatch<'_>> {
        self.find_ipv4_u32(u32::from(ip))
    }

    #[must_use]
    pub fn find_ipv4_u32(&self, ip: u32) -> Option<IpCityMatch<'_>> {
        let r = ipv4_range(&self.db.ranges, ip)?;
        Some(IpCityMatch {
            city_id: r.city_id,
            range_start: Ipv4Addr::from(r.ip_range_start),
            range_end: Ipv4Addr::from(r.ip_range_end),
            city: self.db.cities.get(r.city_id as usize)?,
        })
    }

    /// Search inclusive ranges. IPv4-mapped IPv6 uses the IPv4 table and returns IPv4 bounds.
    #[must_use]
    pub fn find_ip(&self, ip: IpAddr) -> Option<CityRangeMatch<'_>> {
        let (city_id, range_start, range_end) = ip_range(
            ip,
            |addr| Ipv6CityRange::find(&self.ipv6, addr).copied(),
            |ip| ipv4_range(&self.db.ranges, ip),
        )?;
        Some(CityRangeMatch {
            city_id,
            range_start,
            range_end,
            city: self.db.cities.get(city_id as usize)?,
        })
    }
}

impl PagedPackedIpCityLookup {
    /// Zone metadata for this lookup. Legacy packs return no zone for every city.
    #[must_use]
    pub fn time_zones(&self) -> &CityTimeZones {
        &self.zones
    }

    pub fn from_db(db: PagedPackedIpCityDb) -> Result<Self, PackedIpCityError> {
        let block_cache_capacity = default_paged_block_cache_capacity(&db);
        Self::from_db_with_cache_capacity(db, block_cache_capacity)
    }

    pub fn from_db_with_cache_capacity(
        db: PagedPackedIpCityDb,
        block_cache_capacity: usize,
    ) -> Result<Self, PackedIpCityError> {
        db.validate()?;
        let block_cache = build_paged_block_cache(db.block_count as usize, block_cache_capacity);
        Ok(Self {
            db,
            block_cache,
            zones: CityTimeZones::default(),
            ipv6: Vec::new(),
        })
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, PackedIpCityError> {
        let (db, zones, ipv6) = PagedPackedIpCityDb::decode_bytes_with_ipv6(bytes)?;
        let capacity = default_paged_block_cache_capacity(&db);
        Ok(Self {
            block_cache: build_paged_block_cache(db.block_count as usize, capacity),
            db,
            ipv6,
            zones,
        })
    }

    pub fn from_bytes_with_cache_capacity(
        bytes: &[u8],
        block_cache_capacity: usize,
    ) -> Result<Self, PackedIpCityError> {
        let (db, zones, ipv6) = PagedPackedIpCityDb::decode_bytes_with_ipv6(bytes)?;
        Ok(Self {
            block_cache: build_paged_block_cache(db.block_count as usize, block_cache_capacity),
            db,
            ipv6,
            zones,
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self, PackedIpCityError> {
        Self::from_bytes(&fs::read(path)?)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn from_file_with_cache_capacity(
        path: impl AsRef<Path>,
        block_cache_capacity: usize,
    ) -> Result<Self, PackedIpCityError> {
        Self::from_bytes_with_cache_capacity(&fs::read(path)?, block_cache_capacity)
    }

    pub fn db(&self) -> &PagedPackedIpCityDb {
        &self.db
    }

    pub fn find_ipv4(&self, ip: Ipv4Addr) -> Option<PagedIpCityMatch> {
        self.find_ipv4_u32(u32::from(ip))
    }

    pub fn find_ipv4_u32(&self, ip: u32) -> Option<PagedIpCityMatch> {
        let r = ipv4_range(&self.db.ranges, ip)?;
        self.city_match(
            r.city_id,
            Ipv4Addr::from(r.ip_range_start),
            Ipv4Addr::from(r.ip_range_end),
        )
    }

    /// Search inclusive ranges. IPv4-mapped IPv6 uses the IPv4 table and returns IPv4 bounds.
    #[must_use]
    pub fn find_ip(&self, ip: IpAddr) -> Option<PagedIpCityMatch<IpAddr>> {
        let (city_id, start, end) = ip_range(
            ip,
            |addr| Ipv6CityRange::find(&self.ipv6, addr).copied(),
            |ip| ipv4_range(&self.db.ranges, ip),
        )?;
        self.city_match(city_id, start, end)
    }

    fn city_match<A>(
        &self,
        city_id: u32,
        range_start: A,
        range_end: A,
    ) -> Option<PagedIpCityMatch<A>> {
        PagedIpCityMatch::load(city_id, range_start, range_end, self.db.block_size, |id| {
            self.decode_city_block(id)
        })
    }

    fn decode_city_block_uncached(
        &self,
        block_id: u32,
    ) -> Result<Arc<[PackedCityRecord]>, PackedIpCityError> {
        let block_index = block_id as usize;
        let block = self
            .db
            .city_blocks
            .get(block_index)
            .ok_or(PackedIpCityError::InvalidBlockOffset { block_index })?;
        let start = block.compressed_offset as usize;
        let end = start + block.compressed_len as usize;
        let compressed = self
            .db
            .city_block_payloads
            .get(start..end)
            .ok_or(PackedIpCityError::InvalidBlockOffset { block_index })?;
        let decoded = decompress_size_prepended(compressed)?;
        let aligned = aligned_bytes(&decoded);
        let cities = from_bytes::<Vec<PackedCityRecord>, RkyvError>(&aligned)
            .map_err(PackedIpCityError::DecodeBlock)?;
        if cities.len() != block.city_count as usize {
            return Err(PackedIpCityError::BlockCityCountMismatch {
                block_index,
                expected: block.city_count as usize,
                actual: cities.len(),
            });
        }

        Ok(Arc::<[PackedCityRecord]>::from(cities))
    }

    fn decode_city_block(
        &self,
        block_id: u32,
    ) -> Result<Arc<[PackedCityRecord]>, PackedIpCityError> {
        match &self.block_cache {
            PagedBlockCache::None => self.decode_city_block_uncached(block_id),
            PagedBlockCache::Full(cache) => {
                let block_index = block_id as usize;
                let slot = cache
                    .get(block_index)
                    .ok_or(PackedIpCityError::InvalidBlockOffset { block_index })?;
                if let Some(block) = slot.get() {
                    return Ok(block.clone());
                }

                let decoded = self.decode_city_block_uncached(block_id)?;
                let _ = slot.set(decoded.clone());
                Ok(slot.get().cloned().unwrap_or(decoded))
            }
            PagedBlockCache::Lru(cache) => {
                if let Some(block) = cache.lock().get(&block_id).cloned() {
                    return Ok(block);
                }

                let decoded = self.decode_city_block_uncached(block_id)?;
                cache.lock().put(block_id, decoded.clone());
                Ok(decoded)
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn validate_archived_paged_db(db: &ArchivedPagedPackedIpCityDb) -> Result<(), PackedIpCityError> {
    let version = archived_u32(db.version);
    if version != PAGED_PACKED_IP_CITY_DB_VERSION {
        return Err(PackedIpCityError::UnsupportedPagedVersion {
            expected: PAGED_PACKED_IP_CITY_DB_VERSION,
            actual: version,
        });
    }

    if archived_u32(db.block_size) == 0 {
        return Err(PackedIpCityError::InvalidBlockSize);
    }

    let city_count = archived_usize(db.city_count)?;
    let range_count = archived_usize(db.range_count)?;
    let block_count = archived_usize(db.block_count)?;

    if city_count == 0 && !db.city_blocks.is_empty() {
        return Err(PackedIpCityError::CityCoverageMismatch {
            expected: 0,
            actual: db
                .city_blocks
                .iter()
                .map(|b| archived_u32(b.city_count) as usize)
                .sum(),
        });
    }

    if range_count != db.ranges.len() {
        return Err(PackedIpCityError::RangeCountMismatch {
            expected: range_count,
            actual: db.ranges.len(),
        });
    }

    if block_count != db.city_blocks.len() {
        return Err(PackedIpCityError::BlockCountMismatch {
            expected: block_count,
            actual: db.city_blocks.len(),
        });
    }

    let mut previous_end = None;
    for (range_index, range) in db.ranges.iter().enumerate() {
        let city_id = archived_u32(range.city_id);
        let range_start = archived_u32(range.ip_range_start);
        let range_end = archived_u32(range.ip_range_end);

        if city_id as usize >= city_count {
            return Err(PackedIpCityError::InvalidCityId {
                range_index,
                city_id,
            });
        }
        if range_start > range_end {
            return Err(PackedIpCityError::InvertedRange { range_index });
        }
        if let Some(end) = previous_end
            && range_start <= end
        {
            return Err(PackedIpCityError::UnsortedRange { range_index });
        }
        previous_end = Some(range_end);
    }

    let mut covered_cities = 0usize;
    for (block_index, block) in db.city_blocks.iter().enumerate() {
        let start = archived_usize(block.compressed_offset)?;
        let end = start + archived_usize(block.compressed_len)?;
        if db.city_block_payloads.get(start..end).is_none() {
            return Err(PackedIpCityError::InvalidBlockOffset { block_index });
        }
        covered_cities += archived_u32(block.city_count) as usize;
    }

    if covered_cities != city_count {
        return Err(PackedIpCityError::CityCoverageMismatch {
            expected: city_count,
            actual: covered_cities,
        });
    }

    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(unsafe_code)]
impl MmapPagedPackedIpCityLookup {
    /// Zone metadata for this lookup. Legacy packs return no zone for every city.
    #[must_use]
    pub fn time_zones(&self) -> &CityTimeZones {
        &self.zones
    }

    /// Opens a paged packed artifact using the `rs-mmap` backend.
    ///
    /// # Safety
    ///
    /// The caller must ensure that the mapped file is not modified or truncated
    /// while the lookup exists.
    #[allow(unsafe_code)]
    pub unsafe fn from_mmap_file(path: impl AsRef<Path>) -> Result<Self, PackedIpCityError> {
        // SAFETY: The caller guarantees the file stays immutable until this lookup is dropped.
        unsafe { Self::open_mapped(path.as_ref(), None) }
    }

    /// Opens a paged packed artifact using the `rs-mmap` backend with
    /// an explicit block-cache capacity.
    ///
    /// # Safety
    ///
    /// The caller must ensure that the mapped file is not modified or truncated
    /// while the lookup exists.
    #[allow(unsafe_code)]
    pub unsafe fn from_mmap_file_with_cache_capacity(
        path: impl AsRef<Path>,
        block_cache_capacity: usize,
    ) -> Result<Self, PackedIpCityError> {
        // SAFETY: The caller guarantees the file stays immutable until this lookup is dropped.
        unsafe { Self::open_mapped(path.as_ref(), Some(block_cache_capacity)) }
    }

    unsafe fn open_mapped(
        path: &Path,
        cache_capacity: Option<usize>,
    ) -> Result<Self, PackedIpCityError> {
        #[cfg(any(unix, windows))]
        // SAFETY: Both constructors require the backing file to remain immutable
        // through every handle for the lifetime of the returned lookup.
        let mmap = ReadOnlyMmap::from_mmap(unsafe {
            rs_mmap::MmapOptions::new().path(path).map_stable()?
        });
        #[cfg(not(any(unix, windows)))]
        let mmap = ReadOnlyMmap::open(path)?;
        let bytes = mmap.as_slice();
        let compact = bytes
            .starts_with(compact::MAGIC)
            .then(|| compact::Layout::parse(bytes))
            .transpose()?;
        let legacy = if compact.is_none() {
            Ipv6Layout::parse(bytes)?
        } else {
            Ipv6Layout::default()
        };
        let prefix = compact
            .as_ref()
            .map_or(legacy.payload_offset, |c| c.payload_offset);
        ipv6::require_legacy_payload(&bytes[prefix..])?;
        let (payload, zones) = CityTimeZones::split(&bytes[prefix..])?;
        let prefix = mmap.len() - payload.len();
        let mut layout = paged_layout_from_bytes(payload)?;
        layout.payload_offset += prefix;
        layout.pod_block_index_offset = layout.pod_block_index_offset.map(|off| off + prefix);
        let db = access::<ArchivedPagedPackedIpCityDb, RkyvError>(
            &mmap.as_slice()[layout.payload_offset..],
        )
        .map_err(PackedIpCityError::Decode)?;
        validate_archived_paged_db(db)?;
        zones.validate(archived_u32(db.city_count))?;
        let cities = archived_u32(db.city_count);
        let ranges = if let Some(index) = compact {
            compact::Layout::check_empty_inner_ranges(archived_u32(db.range_count))?;
            MappedRanges::Compact(compact::mapped::Index::open(index, bytes, cities)?)
        } else {
            Ipv6CityRange::validate(legacy.ranges(bytes), cities)?;
            MappedRanges::Legacy(legacy)
        };
        let block_count = archived_usize(db.block_count)?;
        if let Some(pod_block_count) = layout.pod_block_count
            && pod_block_count != block_count
        {
            return Err(PackedIpCityError::PagedHeaderBlockCountMismatch {
                expected: block_count,
                actual: pod_block_count,
            });
        }
        let pod_block_index = load_pod_block_index_from_mmap(&mmap, layout)?;
        let capacity = cache_capacity
            .unwrap_or_else(|| default_paged_block_cache_capacity_from_count(block_count));
        let block_cache = build_paged_block_cache(block_count, capacity);
        Ok(Self {
            mmap,
            ranges,
            zones,
            payload_offset: layout.payload_offset,
            pod_block_index,
            block_cache,
        })
    }

    #[must_use]
    pub fn block_count(&self) -> usize {
        archived_u32(self.archived_db().block_count) as usize
    }

    #[must_use]
    pub fn find_ipv4(&self, ip: Ipv4Addr) -> Option<PagedIpCityMatch> {
        self.find_ipv4_u32(u32::from(ip))
    }

    #[must_use]
    pub fn find_ipv4_u32(&self, ip: u32) -> Option<PagedIpCityMatch> {
        let r = self.ipv4_range(ip)?;
        self.city_match(
            r.city_id,
            Ipv4Addr::from(r.ip_range_start),
            Ipv4Addr::from(r.ip_range_end),
        )
    }

    /// Search inclusive ranges. IPv4-mapped IPv6 uses the IPv4 table and returns IPv4 bounds.
    #[must_use]
    pub fn find_ip(&self, ip: IpAddr) -> Option<PagedIpCityMatch<IpAddr>> {
        let bytes = self.mmap.as_slice();
        let (city_id, start, end) = ip_range(
            ip,
            |addr| match &self.ranges {
                MappedRanges::Legacy(layout) => {
                    Ipv6CityRange::find(layout.ranges(bytes), addr).copied()
                }
                MappedRanges::Compact(index) => index.find_v6(bytes, addr),
            },
            |addr| self.ipv4_range(addr),
        )?;
        self.city_match(city_id, start, end)
    }

    fn city_match<A>(
        &self,
        city_id: u32,
        range_start: A,
        range_end: A,
    ) -> Option<PagedIpCityMatch<A>> {
        PagedIpCityMatch::load(
            city_id,
            range_start,
            range_end,
            archived_u32(self.archived_db().block_size),
            |id| self.decode_city_block(id),
        )
    }
    fn ipv4_range(&self, ip: u32) -> Option<PackedRangeRecord> {
        let db = self.archived_db();
        if let MappedRanges::Compact(index) = &self.ranges {
            return index.find_v4(self.mmap.as_slice(), ip);
        }
        let index = db.ranges.partition_point(|r| r.ip_range_end < ip);
        let r = db.ranges.get(index)?;
        let start = archived_u32(r.ip_range_start);
        (start <= ip).then(|| PackedRangeRecord {
            city_id: archived_u32(r.city_id),
            ip_range_start: start,
            ip_range_end: archived_u32(r.ip_range_end),
        })
    }

    fn archived_db(&self) -> &ArchivedPagedPackedIpCityDb {
        // SAFETY: The mmap bytes were validated with `rkyv::access` during
        // construction and the underlying file must remain immutable while this
        // lookup exists.
        unsafe {
            access_unchecked::<ArchivedPagedPackedIpCityDb>(
                &self.mmap.as_slice()[self.payload_offset..],
            )
        }
    }

    fn pod_block_meta(
        &self,
        block_index: usize,
    ) -> Result<Option<PagedCityBlockMeta>, PackedIpCityError> {
        let Some(index) = &self.pod_block_index else {
            return Ok(None);
        };
        let meta = index
            .get(block_index)
            .copied()
            .ok_or(PackedIpCityError::InvalidBlockOffset { block_index })?;
        Ok(Some(meta))
    }

    fn decode_city_block_uncached(
        &self,
        block_id: u32,
    ) -> Result<Arc<[PackedCityRecord]>, PackedIpCityError> {
        let db = self.archived_db();
        let block_index = block_id as usize;
        let pod_meta = self.pod_block_meta(block_index)?;
        let (start, end, city_count) = if let Some(block) = pod_meta {
            let start = block.compressed_offset as usize;
            let end = start + block.compressed_len as usize;
            (start, end, block.city_count as usize)
        } else {
            let block = db
                .city_blocks
                .get(block_index)
                .ok_or(PackedIpCityError::InvalidBlockOffset { block_index })?;
            let start = archived_usize(block.compressed_offset)?;
            let end = start + archived_usize(block.compressed_len)?;
            (start, end, archived_u32(block.city_count) as usize)
        };
        let compressed = db
            .city_block_payloads
            .get(start..end)
            .ok_or(PackedIpCityError::InvalidBlockOffset { block_index })?;
        let decoded = decompress_size_prepended(compressed)?;
        let aligned = aligned_bytes(&decoded);
        let cities = from_bytes::<Vec<PackedCityRecord>, RkyvError>(&aligned)
            .map_err(PackedIpCityError::DecodeBlock)?;
        if cities.len() != city_count {
            return Err(PackedIpCityError::BlockCityCountMismatch {
                block_index,
                expected: city_count,
                actual: cities.len(),
            });
        }

        Ok(Arc::<[PackedCityRecord]>::from(cities))
    }

    fn decode_city_block(
        &self,
        block_id: u32,
    ) -> Result<Arc<[PackedCityRecord]>, PackedIpCityError> {
        match &self.block_cache {
            PagedBlockCache::None => self.decode_city_block_uncached(block_id),
            PagedBlockCache::Full(cache) => {
                let block_index = block_id as usize;
                let slot = cache
                    .get(block_index)
                    .ok_or(PackedIpCityError::InvalidBlockOffset { block_index })?;
                if let Some(block) = slot.get() {
                    return Ok(block.clone());
                }

                let decoded = self.decode_city_block_uncached(block_id)?;
                let _ = slot.set(decoded.clone());
                Ok(slot.get().cloned().unwrap_or(decoded))
            }
            PagedBlockCache::Lru(cache) => {
                if let Some(block) = cache.lock().get(&block_id).cloned() {
                    return Ok(block);
                }

                let decoded = self.decode_city_block_uncached(block_id)?;
                cache.lock().put(block_id, decoded.clone());
                Ok(decoded)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_db() -> PackedIpCityDb {
        PackedIpCityDb {
            version: PACKED_IP_CITY_DB_VERSION,
            city_count: 2,
            range_count: 2,
            cities: vec![
                PackedCityRecord {
                    city_name: "Paris".to_string(),
                    country_code: "FR".to_string(),
                    latitude: 48.8566,
                    longitude: 2.3522,
                },
                PackedCityRecord {
                    city_name: "Lyon".to_string(),
                    country_code: "FR".to_string(),
                    latitude: 45.7640,
                    longitude: 4.8357,
                },
            ],
            ranges: vec![
                PackedRangeRecord {
                    ip_range_start: u32::from(Ipv4Addr::new(1, 0, 0, 0)),
                    ip_range_end: u32::from(Ipv4Addr::new(1, 0, 0, 255)),
                    city_id: 0,
                },
                PackedRangeRecord {
                    ip_range_start: u32::from(Ipv4Addr::new(1, 0, 1, 0)),
                    ip_range_end: u32::from(Ipv4Addr::new(1, 0, 1, 255)),
                    city_id: 1,
                },
            ],
        }
    }

    #[test]
    fn lookup_finds_matching_range() {
        let lookup = PackedIpCityLookup::from_db(sample_db()).unwrap();
        let found = lookup.find_ipv4(Ipv4Addr::new(1, 0, 1, 23)).unwrap();

        assert_eq!(found.city_id, 1);
        assert_eq!(found.city.city_name, "Lyon");
        assert_eq!(found.range_start, Ipv4Addr::new(1, 0, 1, 0));
        assert_eq!(found.range_end, Ipv4Addr::new(1, 0, 1, 255));
    }

    #[test]
    fn lookup_returns_none_for_gap() {
        let mut db = sample_db();
        db.ranges[1].ip_range_start = u32::from(Ipv4Addr::new(1, 0, 2, 0));
        db.ranges[1].ip_range_end = u32::from(Ipv4Addr::new(1, 0, 2, 255));
        let lookup = PackedIpCityLookup::from_db(db).unwrap();
        assert!(lookup.find_ipv4(Ipv4Addr::new(1, 0, 1, 23)).is_none());
    }

    #[test]
    fn lz4_round_trip_preserves_lookup() {
        let bytes = sample_db().encode_lz4().unwrap();
        let lookup = PackedIpCityLookup::from_lz4_bytes(&bytes).unwrap();
        assert_eq!(
            lookup
                .find_ipv4(Ipv4Addr::new(1, 0, 0, 42))
                .unwrap()
                .city
                .city_name,
            "Paris"
        );
    }

    #[test]
    fn validate_rejects_invalid_city_id() {
        let mut db = sample_db();
        db.ranges[0].city_id = 9;
        let error = PackedIpCityLookup::from_db(db).unwrap_err();
        assert!(matches!(error, PackedIpCityError::InvalidCityId { .. }));
    }

    #[test]
    fn validate_rejects_unsorted_ranges() {
        let mut db = sample_db();
        db.ranges.swap(0, 1);
        let error = PackedIpCityLookup::from_db(db).unwrap_err();
        assert!(matches!(error, PackedIpCityError::UnsortedRange { .. }));
    }

    #[test]
    fn paged_lookup_finds_matching_range() {
        let flat = sample_db();
        let paged = PagedPackedIpCityDb::from_flat(&flat, 1).unwrap();
        let lookup = PagedPackedIpCityLookup::from_db(paged).unwrap();
        let found = lookup.find_ipv4(Ipv4Addr::new(1, 0, 1, 23)).unwrap();

        assert_eq!(found.city_id, 1);
        assert_eq!(found.city().city_name, "Lyon");
    }

    #[test]
    fn paged_round_trip_preserves_lookup() {
        let flat = sample_db();
        let paged = PagedPackedIpCityDb::from_flat(&flat, 1).unwrap();
        let bytes = paged.encode_bytes().unwrap();
        let lookup = PagedPackedIpCityLookup::from_bytes(&bytes).unwrap();

        assert_eq!(
            lookup
                .find_ipv4(Ipv4Addr::new(1, 0, 0, 42))
                .unwrap()
                .city()
                .city_name,
            "Paris"
        );
    }

    #[test]
    fn paged_decode_still_accepts_legacy_headerless_payloads() {
        let flat = sample_db();
        let paged = PagedPackedIpCityDb::from_flat(&flat, 1).unwrap();
        let legacy_bytes = to_bytes::<RkyvError>(&paged).unwrap().to_vec();
        let lookup = PagedPackedIpCityLookup::from_bytes(&legacy_bytes).unwrap();

        assert_eq!(
            lookup
                .find_ipv4(Ipv4Addr::new(1, 0, 1, 42))
                .unwrap()
                .city()
                .city_name,
            "Lyon"
        );
    }

    #[test]
    fn paged_validate_rejects_bad_block_offset() {
        let flat = sample_db();
        let mut paged = PagedPackedIpCityDb::from_flat(&flat, 1).unwrap();
        paged.city_blocks[0].compressed_offset = u32::MAX;
        let error = PagedPackedIpCityLookup::from_db(paged).unwrap_err();
        assert!(matches!(
            error,
            PackedIpCityError::InvalidBlockOffset { .. }
        ));
    }
}
