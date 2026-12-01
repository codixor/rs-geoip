use super::PackedIpCityError;
use std::{io, net::Ipv6Addr, ops::Range};

// Zero length prefix makes old flat LZ4 readers reject the new envelope safely.
const MAGIC: &[u8; 8] = b"\0\0\0\0IP61";
const HEADER: usize = 16;

/// Inclusive IPv6 city range. Address bytes use network order so byte comparison
/// follows numeric IPv6 ordering on every target. Records have byte alignment.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Ipv6CityRange {
    start: [u8; 16],
    end: [u8; 16],
    city_id: [u8; 4],
}

impl Ipv6CityRange {
    #[must_use]
    pub fn new(start: Ipv6Addr, end: Ipv6Addr, city_id: u32) -> Self {
        Self {
            start: start.octets(),
            end: end.octets(),
            city_id: city_id.to_le_bytes(),
        }
    }

    #[must_use]
    pub fn start(&self) -> Ipv6Addr {
        self.start.into()
    }
    #[must_use]
    pub fn end(&self) -> Ipv6Addr {
        self.end.into()
    }
    #[must_use]
    pub fn city_id(&self) -> u32 {
        u32::from_le_bytes(self.city_id)
    }

    pub(super) fn find(ranges: &[Self], ip: Ipv6Addr) -> Option<&Self> {
        let addr = ip.octets();
        let range = ranges.get(ranges.partition_point(|r| r.end < addr))?;
        (range.start <= addr).then_some(range)
    }

    pub(super) fn validate(ranges: &[Self], cities: u32) -> Result<(), PackedIpCityError> {
        let mut last_end = None;
        for (range_index, range) in ranges.iter().enumerate() {
            if range.start > range.end {
                return Err(PackedIpCityError::InvertedRange { range_index });
            }
            if last_end.is_some_and(|end| range.start <= end) {
                return Err(PackedIpCityError::UnsortedRange { range_index });
            }
            let city_id = range.city_id();
            if city_id >= cities {
                return Err(PackedIpCityError::InvalidCityId {
                    range_index,
                    city_id,
                });
            }
            last_end = Some(range.end);
        }
        Ok(())
    }
}

fn invalid() -> PackedIpCityError {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid IPv6 city index header or length",
    )
    .into()
}

// A raw rkyv archive is rooted at the end of its bytes. Reject this header
// explicitly in IPv4-only decoders to avoid accepting and discarding the prefix.
pub(super) fn require_legacy_payload(bytes: &[u8]) -> Result<(), PackedIpCityError> {
    if bytes.starts_with(&MAGIC[..7]) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "IPv6 city index requires a dual-stack decoder",
        )
        .into());
    }
    Ok(())
}

// The legacy (possibly zone-aware) payload follows the table, aligned as before.
#[derive(Debug, Default)]
pub(super) struct Ipv6Layout {
    index: Range<usize>,
    pub(super) payload_offset: usize,
}

impl Ipv6Layout {
    fn for_count(count: usize) -> Result<Self, PackedIpCityError> {
        let size = count
            .checked_mul(size_of::<Ipv6CityRange>())
            .ok_or_else(invalid)?;
        let end = HEADER.checked_add(size).ok_or_else(invalid)?;
        let payload_offset = end.checked_next_multiple_of(16).ok_or_else(invalid)?;
        Ok(Self {
            index: HEADER..end,
            payload_offset,
        })
    }

    pub(super) fn parse(bytes: &[u8]) -> Result<Self, PackedIpCityError> {
        if !bytes.starts_with(&MAGIC[..7]) {
            return Ok(Self::default());
        }
        if !bytes.starts_with(MAGIC) || bytes.get(12..HEADER) != Some(&[0; 4]) {
            return Err(invalid());
        }
        let count = u32::from_le_bytes(bytes[8..12].try_into().expect("header checked"));
        let layout = Self::for_count(count as usize)?;
        if count == 0 || layout.payload_offset >= bytes.len() {
            return Err(invalid());
        }
        Ok(layout)
    }

    pub(super) fn ranges<'a>(&self, bytes: &'a [u8]) -> &'a [Ipv6CityRange] {
        bytemuck::cast_slice(&bytes[self.index.clone()])
    }
}

pub(super) fn wrap(
    payload: Vec<u8>,
    ranges: &[Ipv6CityRange],
    city_count: u32,
) -> Result<Vec<u8>, PackedIpCityError> {
    if ranges.is_empty() {
        return Ok(payload);
    }
    Ipv6CityRange::validate(ranges, city_count)?;
    let count = u32::try_from(ranges.len()).map_err(|_| invalid())?;
    let layout = Ipv6Layout::for_count(ranges.len())?;
    let mut bytes = Vec::with_capacity(
        layout
            .payload_offset
            .checked_add(payload.len())
            .ok_or_else(invalid)?,
    );
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&count.to_le_bytes());
    bytes.extend_from_slice(&[0; 4]);
    bytes.extend_from_slice(bytemuck::cast_slice(ranges));
    bytes.resize(layout.payload_offset, 0);
    bytes.extend_from_slice(&payload);
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_ipv6_sections_fail_validation() {
        let lo = Ipv6Addr::from_bits(1);
        let hi = Ipv6Addr::from_bits(2);
        let r = Ipv6CityRange::new(lo, hi, 0);
        assert!(Ipv6CityRange::validate(&[Ipv6CityRange::new(hi, lo, 0)], 1).is_err());
        assert!(Ipv6CityRange::validate(&[r, Ipv6CityRange::new(hi, hi, 0)], 1).is_err());
        assert!(Ipv6CityRange::validate(&[r], 0).is_err());
        let pack = wrap(vec![42], &[r], 1).unwrap();
        for length in [7, 8, HEADER - 1, HEADER, pack.len() - 1] {
            assert!(Ipv6Layout::parse(&pack[..length]).is_err());
        }
        for (index, value) in [(7, b'2'), (8, 0), (8, 255), (12, 1)] {
            let mut invalid = pack.clone();
            invalid[index] = value;
            assert!(Ipv6Layout::parse(&invalid).is_err());
        }
        assert_eq!(wrap(vec![42], &[], 1).unwrap(), [42]);
    }
}
