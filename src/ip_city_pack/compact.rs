//! IP62 stores each address family in independently searchable 1024-range pages.
//! All integers are little endian except directory addresses (network order).
use super::{
    CityTimeZones, Ipv6CityRange, PackedIpCityError, PackedRangeRecord, PagedPackedIpCityDb,
};
use flate2::{Compression, Decompress, FlushDecompress, Status, write::ZlibEncoder};
use std::{
    io::{self, Write},
    ops::Range,
};

pub(super) const MAGIC: &[u8; 8] = b"\0\0\0\0IP62";
const PAGE: usize = 1024;
const HEADER: usize = 24;

fn invalid() -> PackedIpCityError {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid compact city range index",
    )
    .into()
}

#[repr(C)]
#[derive(Debug, Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct Entry {
    first: [u8; 16],
    offset: [u8; 4],
}

impl Entry {
    fn offset(self) -> usize {
        u32::from_le_bytes(self.offset) as usize
    }
}

#[derive(Debug, Copy, Clone)]
pub(super) struct Record {
    pub(super) first: u128,
    pub(super) last: u128,
    pub(super) city: u32,
}

impl Record {
    fn ipv4(self) -> PackedRangeRecord {
        PackedRangeRecord {
            ip_range_start: u32::try_from(self.first).expect("validated IPv4"),
            ip_range_end: u32::try_from(self.last).expect("validated IPv4"),
            city_id: self.city,
        }
    }
    fn ipv6(self) -> Ipv6CityRange {
        Ipv6CityRange::new(self.first.into(), self.last.into(), self.city)
    }
}

impl From<&PackedRangeRecord> for Record {
    fn from(r: &PackedRangeRecord) -> Self {
        Self {
            first: r.ip_range_start.into(),
            last: r.ip_range_end.into(),
            city: r.city_id,
        }
    }
}

impl From<&Ipv6CityRange> for Record {
    fn from(r: &Ipv6CityRange) -> Self {
        Self {
            first: r.start().to_bits(),
            last: r.end().to_bits(),
            city: r.city_id(),
        }
    }
}

// Encode a positive width as a power of two or an odd multiple of one.
// The otherwise unused 255 represents the full 2^128 address space.
fn put_span(out: &mut Vec<u8>, inclusive_difference: u128) {
    let width = inclusive_difference.wrapping_add(1);
    if width == 0 {
        out.push(255);
        return;
    }
    let zeros = u8::try_from(width.trailing_zeros()).expect("nonzero u128");
    let odd = width >> zeros;
    if odd == 1 {
        out.push(zeros);
        return;
    }
    out.push(128 + zeros);
    let mut n = odd >> 1;
    while n >= 128 {
        out.push(128 | (n.to_le_bytes()[0] & 127));
        n >>= 7;
    }
    out.push(n.to_le_bytes()[0]);
}

fn byte(src: &mut &[u8]) -> Result<u8, PackedIpCityError> {
    let (&value, rest) = src.split_first().ok_or_else(invalid)?;
    *src = rest;
    Ok(value)
}

fn span(src: &mut &[u8]) -> Result<u128, PackedIpCityError> {
    let code = byte(src)?;
    if code < 128 {
        return Ok((1u128 << code) - 1);
    }
    if code == 255 {
        return Ok(u128::MAX);
    }
    let zeros = code - 128;
    let mut half = 0;
    let max = u128::MAX >> (zeros + 1);
    for shift in (0..128).step_by(7) {
        let b = byte(src)?;
        let digit = u128::from(b & 127);
        if digit > max >> shift {
            return Err(invalid());
        }
        half |= digit << shift;
        if b < 128 {
            if digit == 0 {
                return Err(invalid());
            }
            return Ok((((half << 1) | 1) << zeros) - 1);
        }
    }
    Err(invalid())
}

struct Encoded {
    entries: Vec<Entry>,
    data: Vec<u8>,
    count: u32,
}

impl Encoded {
    fn new<T: Sync>(ranges: &[T]) -> Result<Self, PackedIpCityError>
    where
        for<'a> Record: From<&'a T>,
    {
        let mut entries = Vec::new();
        let mut data = Vec::new();
        super::encode_blocks(
            ranges,
            PAGE,
            |page| {
                let first = Record::from(&page[0]).first.to_be_bytes();
                let mut mask = vec![0u8; page.len().div_ceil(8)];
                let mut spans = Vec::new();
                let mut ids = vec![0u8; page.len() * 4];
                let mut previous = None;
                for (i, r) in page.iter().map(Record::from).enumerate() {
                    if let Some(last) = previous {
                        let gap = r.first - last - 1;
                        if gap != 0 {
                            mask[i / 8] |= 1 << (i % 8);
                            put_span(&mut spans, gap - 1);
                        }
                    }
                    put_span(&mut spans, r.last - r.first);
                    for (lane, b) in r.city.to_le_bytes().into_iter().enumerate() {
                        ids[lane * page.len() + i] = b;
                    }
                    previous = Some(r.last);
                }
                let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
                if mask.iter().all(|&b| b == 0) {
                    encoder.write_all(&[0])?;
                } else {
                    encoder.write_all(&[1])?;
                    encoder.write_all(&mask)?;
                }
                encoder.write_all(&spans)?;
                encoder.write_all(&ids)?;
                Ok((first, encoder.finish()?))
            },
            |(first, compressed)| {
                entries.push(Entry {
                    first,
                    offset: u32::try_from(data.len())
                        .map_err(|_| invalid())?
                        .to_le_bytes(),
                });
                data.extend_from_slice(&compressed);
                Ok(())
            },
        )?;
        Ok(Self {
            entries,
            data,
            count: u32::try_from(ranges.len()).map_err(|_| invalid())?,
        })
    }
}

pub(super) fn encode(
    db: &PagedPackedIpCityDb,
    zones: &CityTimeZones,
    v6: &[Ipv6CityRange],
) -> Result<Vec<u8>, PackedIpCityError> {
    db.validate()?;
    Ipv6CityRange::validate(v6, db.city_count)?;
    let sections = [Encoded::new(&db.ranges)?, Encoded::new(v6)?];
    let mut out = MAGIC.to_vec();
    for s in &sections {
        out.extend(s.count.to_le_bytes());
        out.extend(
            u32::try_from(s.data.len())
                .map_err(|_| invalid())?
                .to_le_bytes(),
        );
    }
    for s in sections {
        out.extend_from_slice(bytemuck::cast_slice(&s.entries));
        out.extend(s.data);
    }
    out.resize(
        out.len().checked_next_multiple_of(16).ok_or_else(invalid)?,
        0,
    );
    let cities = PagedPackedIpCityDb {
        ranges: Vec::new(),
        range_count: 0,
        version: db.version,
        city_count: db.city_count,
        block_size: db.block_size,
        block_count: db.block_count,
        city_blocks: db.city_blocks.clone(),
        city_block_payloads: db.city_block_payloads.clone(),
    };
    out.extend(cities.encode_bytes_with_zones(zones)?);
    Ok(out)
}

#[derive(Debug)]
pub(super) struct Section {
    entries: Range<usize>,
    data: Range<usize>,
    count: usize,
    max: u128,
}

impl Section {
    fn parse(
        src: &[u8],
        header: &[u8],
        offset: &mut usize,
        max: u128,
    ) -> Result<Self, PackedIpCityError> {
        let count = u32::from_le_bytes(header[..4].try_into().unwrap()) as usize;
        let len = u32::from_le_bytes(header[4..].try_into().unwrap()) as usize;
        let dir_len = count
            .div_ceil(PAGE)
            .checked_mul(size_of::<Entry>())
            .ok_or_else(invalid)?;
        let data_start = offset.checked_add(dir_len).ok_or_else(invalid)?;
        let end = data_start.checked_add(len).ok_or_else(invalid)?;
        if end > src.len() || (len == 0) != (count == 0) {
            return Err(invalid());
        }
        let section = Self {
            entries: *offset..data_start,
            data: data_start..end,
            count,
            max,
        };
        let entries = section.directory(src);
        if entries.first().is_some_and(|e| e.offset() != 0)
            || entries
                .last()
                .is_some_and(|e| e.offset() >= len || u128::from_be_bytes(e.first) > max)
            || entries
                .windows(2)
                .any(|pair| pair[0].first >= pair[1].first || pair[0].offset() >= pair[1].offset())
        {
            return Err(invalid());
        }
        *offset = end;
        Ok(section)
    }

    fn directory<'a>(&self, src: &'a [u8]) -> &'a [Entry] {
        bytemuck::cast_slice(&src[self.entries.clone()])
    }

    fn page(
        &self,
        src: &[u8],
        index: usize,
        cities: u32,
    ) -> Result<Vec<Record>, PackedIpCityError> {
        let directory = self.directory(src);
        let entry = directory[index];
        let next = directory.get(index + 1);
        let compressed =
            &src[self.data.clone()][entry.offset()..next.map_or(self.data.len(), |e| e.offset())];
        let n = (self.count - index * PAGE).min(PAGE);
        // Each width needs at most 20 bytes, plus one optional gap, four city-ID
        // bytes and a gap bitmap. Bound decompression before trusting any lengths.
        let limit = 1 + n.div_ceil(8) + 44 * n;
        let mut raw = Vec::with_capacity(limit + 1);
        let mut decoder = Decompress::new(true);
        if decoder
            .decompress_vec(compressed, &mut raw, FlushDecompress::Finish)
            .map_err(|_| invalid())?
            != Status::StreamEnd
            || decoder.total_in() != compressed.len() as u64
            || raw.len() > limit
        {
            return Err(invalid());
        }
        let ids_offset = raw.len().checked_sub(n * 4).ok_or_else(invalid)?;
        let (mut spans, ids) = raw.split_at(ids_offset);
        let mask = match byte(&mut spans)? {
            0 => &[][..],
            1 => {
                let (mask, rest) = spans.split_at_checked(n.div_ceil(8)).ok_or_else(invalid)?;
                if mask[0] & 1 != 0 {
                    return Err(invalid());
                }
                spans = rest;
                mask
            }
            _ => return Err(invalid()),
        };
        let mut first = u128::from_be_bytes(entry.first);
        let mut records = Vec::with_capacity(n);
        for i in 0..n {
            if mask.get(i / 8).is_some_and(|b| b & (1 << (i % 8)) != 0) {
                first = first
                    .checked_add(span(&mut spans)?)
                    .and_then(|v| v.checked_add(1))
                    .ok_or_else(invalid)?;
            }
            let last = first.checked_add(span(&mut spans)?).ok_or_else(invalid)?;
            let city = u32::from_le_bytes([ids[i], ids[n + i], ids[2 * n + i], ids[3 * n + i]]);
            if city >= cities || last > self.max {
                return Err(invalid());
            }
            records.push(Record { first, last, city });
            if i + 1 < n {
                first = last.checked_add(1).ok_or_else(invalid)?;
            }
        }
        if !spans.is_empty()
            || next.is_some_and(|e| records[n - 1].last >= u128::from_be_bytes(e.first))
        {
            return Err(invalid());
        }
        Ok(records)
    }

    pub(super) fn visit(
        &self,
        src: &[u8],
        cities: u32,
        mut record: impl FnMut(Record),
    ) -> Result<(), PackedIpCityError> {
        for index in 0..self.count.div_ceil(PAGE) {
            self.page(src, index, cities)?
                .into_iter()
                .for_each(&mut record);
        }
        Ok(())
    }
}

#[derive(Debug)]
pub(super) struct Layout {
    pub(super) v4: Section,
    pub(super) v6: Section,
    pub(super) payload_offset: usize,
}

impl Layout {
    pub(super) fn parse(src: &[u8]) -> Result<Self, PackedIpCityError> {
        let header = src
            .get(..HEADER)
            .filter(|h| h.starts_with(MAGIC))
            .ok_or_else(invalid)?;
        let mut offset = HEADER;
        let v4 = Section::parse(src, &header[8..16], &mut offset, u32::MAX.into())?;
        let v6 = Section::parse(src, &header[16..24], &mut offset, u128::MAX)?;
        let payload_offset = offset.checked_next_multiple_of(16).ok_or_else(invalid)?;
        if payload_offset >= src.len() || src[offset..payload_offset].iter().any(|&b| b != 0) {
            return Err(invalid());
        }
        Ok(Self {
            v4,
            v6,
            payload_offset,
        })
    }

    pub(super) fn check_empty_inner_ranges(count: u32) -> Result<(), PackedIpCityError> {
        if count != 0 {
            return Err(invalid());
        }
        Ok(())
    }

    pub(super) fn expand(
        &self,
        src: &[u8],
        db: &mut PagedPackedIpCityDb,
    ) -> Result<Vec<Ipv6CityRange>, PackedIpCityError> {
        Self::check_empty_inner_ranges(db.range_count)?;
        self.v4
            .visit(src, db.city_count, |r| db.ranges.push(r.ipv4()))?;
        db.range_count = u32::try_from(self.v4.count).expect("u32 header field");
        let mut result = Vec::new();
        self.v6
            .visit(src, db.city_count, |r| result.push(r.ipv6()))?;
        Ok(result)
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) mod mapped {
    use super::{Ipv6CityRange, Layout, PackedIpCityError, PackedRangeRecord, Record};
    use lru::LruCache;
    use parking_lot::Mutex;
    use std::net::Ipv6Addr;
    use std::{num::NonZeroUsize, sync::Arc};

    use once_cell::sync::OnceCell;
    type PageCache = LruCache<(bool, usize), Arc<OnceCell<Vec<Record>>>>;

    #[derive(Debug)]
    pub(in super::super) struct Index {
        layout: Layout,
        cities: u32,
        pages: Mutex<PageCache>,
    }

    impl Index {
        pub(in super::super) fn open(
            layout: Layout,
            bytes: &[u8],
            cities: u32,
        ) -> Result<Self, PackedIpCityError> {
            for section in [&layout.v4, &layout.v6] {
                section.visit(bytes, cities, |_| {})?;
            }
            Ok(Self {
                layout,
                cities,
                pages: Mutex::new(LruCache::new(NonZeroUsize::new(32).unwrap())),
            })
        }

        pub(in super::super) fn find_v4(
            &self,
            bytes: &[u8],
            ip: u32,
        ) -> Result<Option<PackedRangeRecord>, PackedIpCityError> {
            Ok(self.find(bytes, false, ip.into())?.map(Record::ipv4))
        }

        pub(in super::super) fn find_v6(
            &self,
            bytes: &[u8],
            ip: Ipv6Addr,
        ) -> Result<Option<Ipv6CityRange>, PackedIpCityError> {
            Ok(self.find(bytes, true, ip.to_bits())?.map(Record::ipv6))
        }

        fn find(
            &self,
            bytes: &[u8],
            v6: bool,
            ip: u128,
        ) -> Result<Option<Record>, PackedIpCityError> {
            let section = if v6 { &self.layout.v6 } else { &self.layout.v4 };
            let key = ip.to_be_bytes();
            let Some(index) = section
                .directory(bytes)
                .partition_point(|e| e.first <= key)
                .checked_sub(1)
            else {
                return Ok(None);
            };
            // Do not hold the LRU mutex while waiting for a cold page.
            let cell = self
                .pages
                .lock()
                .get_or_insert((v6, index), || Arc::new(OnceCell::new()))
                .clone();
            let page = cell.get_or_try_init(|| section.page(bytes, index, self.cities))?;
            Ok(page
                .get(page.partition_point(|r| r.last < ip))
                .copied()
                .filter(|r| r.first <= ip))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv6Addr;

    #[test]
    fn widths_cover_full_space_and_varint_boundaries() {
        for zeros in 0..128 {
            for odd in [1, 3, 253, 255, 257, 32769, u128::MAX >> zeros | 1] {
                if odd > u128::MAX >> zeros {
                    continue;
                }
                let value = (odd << zeros) - 1;
                let mut data = Vec::new();
                put_span(&mut data, value);
                let mut input = &data[..];
                assert_eq!(span(&mut input).unwrap(), value);
                assert_eq!(input.len(), 0);
            }
        }
        assert_eq!(span(&mut &[255][..]).unwrap(), u128::MAX);
        for bytes in [&[128, 0][..], &[254, 2], &[128, 128], &[128; 21]] {
            let mut slice = bytes;
            assert!(span(&mut slice).is_err());
        }
    }

    fn section(ranges: &[Ipv6CityRange]) -> (Vec<u8>, Section) {
        let enc = Encoded::new(ranges).unwrap();
        let mut header = enc.count.to_le_bytes().to_vec();
        header.extend(u32::try_from(enc.data.len()).unwrap().to_le_bytes());
        let mut bytes = bytemuck::cast_slice(&enc.entries).to_vec();
        bytes.extend(enc.data);
        let section = Section::parse(&bytes, &header, &mut 0, u128::MAX).unwrap();
        (bytes, section)
    }

    #[test]
    fn pages_preserve_gaps_across_checkpoints_and_full_widths() {
        let ranges: Vec<_> = (0..PAGE as u128 + 7)
            .map(|i| {
                let start = (i << 74) + i;
                Ipv6CityRange::new(
                    start.into(),
                    (start + (i % 41)).into(),
                    u32::try_from(i % 17).unwrap(),
                )
            })
            .collect();
        let (bytes, section) = section(&ranges);
        let mut actual = Vec::new();
        section
            .visit(&bytes, 17, |r| actual.push(r.ipv6()))
            .unwrap();
        assert_eq!(actual, ranges);
        assert!(section.visit(&bytes, 16, |_| {}).is_err());
        let mut overlap = bytes.clone();
        // Move the second checkpoint into the first page.
        overlap[20..36].copy_from_slice(&1u128.to_be_bytes());
        assert!(section.visit(&overlap, 17, |_| {}).is_err());
        let mut corrupt = bytes.clone();
        corrupt[section.data.start] ^= 1;
        assert!(section.visit(&corrupt, 17, |_| {}).is_err());
        let full = [Ipv6CityRange::new(
            Ipv6Addr::UNSPECIFIED,
            u128::MAX.into(),
            0,
        )];
        let (bytes, section) = self::section(&full);
        assert_eq!(section.page(&bytes, 0, 1).unwrap()[0].ipv6(), full[0]);
    }

    #[test]
    fn rejects_bad_header_lengths_and_offsets() {
        let mut bytes = [0u8; 68];
        bytes[..8].copy_from_slice(MAGIC);
        bytes[16..20].copy_from_slice(&1u32.to_le_bytes());
        bytes[20..24].copy_from_slice(&8u32.to_le_bytes());
        assert!(Layout::parse(&bytes).is_ok());
        for n in [0, 8, 23, 45, 64] {
            assert!(Layout::parse(&bytes[..n]).is_err());
        }
        for index in [12, 40, 52] {
            let mut bad = bytes;
            bad[index] = 1;
            assert!(Layout::parse(&bad).is_err());
        }
    }
}
