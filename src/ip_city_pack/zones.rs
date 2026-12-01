use super::{PackedIpCityError, aligned_bytes};
use rkyv::{Archive, Deserialize, Serialize, from_bytes, rancor::Error, to_bytes};
use std::{collections::HashMap, io};

const MAGIC: &[u8; 8] = b"\0\0\0\0TZP1";
const HEADER: usize = 16;

fn invalid(reason: &'static str) -> PackedIpCityError {
    io::Error::new(io::ErrorKind::InvalidData, reason).into()
}

/// Source-supplied zone names interned once per city pack. Index zero means unknown.
#[derive(Debug, Default, Archive, Serialize, Deserialize)]
pub struct CityTimeZones {
    names: Vec<String>,
    ids: Vec<u16>,
}

impl CityTimeZones {
    /// Build the table in city-ID order. Empty or absent fields mean unknown.
    /// The application resolves the supplied names against its IANA database.
    pub fn from_city_names<'a>(
        values: impl IntoIterator<Item = Option<&'a str>>,
    ) -> Result<Self, PackedIpCityError> {
        let mut table = Self::default();
        let mut indexes = HashMap::new();
        for value in values {
            let id = match value.map(str::trim).filter(|s| !s.is_empty()) {
                None => 0,
                Some(name) => {
                    if let Some(&id) = indexes.get(name) {
                        id
                    } else {
                        let id = u16::try_from(table.names.len() + 1)
                            .map_err(|_| invalid("too many time zones"))?;
                        indexes.insert(name, id);
                        table.names.push(name.to_owned());
                        id
                    }
                }
            };
            table.ids.push(id);
        }
        if table.names.is_empty() {
            table.ids.clear();
        }
        Ok(table)
    }

    #[must_use]
    pub fn get(&self, city_id: u32) -> Option<&str> {
        let id = self.ids.get(city_id as usize)?.checked_sub(1)?;
        self.names.get(usize::from(id)).map(String::as_str)
    }

    pub(super) fn validate(&self, cities: u32) -> Result<(), PackedIpCityError> {
        if self.names.is_empty() && self.ids.is_empty() {
            return Ok(());
        }
        if self.ids.len() != cities as usize
            || self.names.len() > usize::from(u16::MAX)
            || self
                .ids
                .iter()
                .any(|id| usize::from(*id) > self.names.len())
            || self.names.iter().any(|name| name.trim().is_empty())
        {
            return Err(invalid("invalid city time-zone table"));
        }
        Ok(())
    }

    pub(super) fn wrap(&self, payload: Vec<u8>, cities: u32) -> Result<Vec<u8>, PackedIpCityError> {
        self.validate(cities)?;
        if self.names.is_empty() {
            return Ok(payload);
        }
        let table = to_bytes::<Error>(self).map_err(PackedIpCityError::Encode)?;
        let len = u32::try_from(table.len()).map_err(|_| invalid("time-zone table too large"))?;
        let offset = payload_offset(table.len())?;
        let total = offset
            .checked_add(payload.len())
            .ok_or_else(|| invalid("city pack too large"))?;
        let mut bytes = Vec::with_capacity(total);
        bytes.extend_from_slice(MAGIC);
        bytes.extend_from_slice(&len.to_le_bytes());
        bytes.extend_from_slice(&[0; 4]);
        bytes.extend_from_slice(&table);
        bytes.resize(offset, 0);
        bytes.extend_from_slice(&payload);
        Ok(bytes)
    }

    pub(super) fn split(bytes: &[u8]) -> Result<(&[u8], Self), PackedIpCityError> {
        if !bytes.starts_with(&MAGIC[..7]) {
            return Ok((bytes, Self::default()));
        }
        if !bytes.starts_with(MAGIC) || bytes.get(12..HEADER) != Some(&[0; 4]) {
            return Err(invalid("unsupported city time-zone header"));
        }
        let len = u32::from_le_bytes(bytes[8..12].try_into().expect("header checked")) as usize;
        let offset = payload_offset(len)?;
        let payload = bytes
            .get(offset..)
            .ok_or_else(|| invalid("truncated city time-zone table"))?;
        let table = from_bytes::<Self, Error>(&aligned_bytes(&bytes[HEADER..HEADER + len]))
            .map_err(PackedIpCityError::Decode)?;
        Ok((payload, table))
    }
}

// Keep the embedded archive aligned for direct mmap access.
fn payload_offset(len: usize) -> Result<usize, PackedIpCityError> {
    HEADER
        .checked_add(len)
        .and_then(|n| n.checked_next_multiple_of(16))
        .ok_or_else(|| invalid("city time-zone header length overflow"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_interned_and_indexes_validated() {
        let mut table =
            CityTimeZones::from_city_names([Some("Asia/Dubai"), None, Some("Asia/Dubai")]).unwrap();
        assert_eq!(table.names.len(), 1);
        assert_eq!(table.ids, [1, 0, 1]);
        assert!(table.validate(2).is_err());
        table.ids[1] = 2;
        assert!(table.validate(3).is_err());
    }

    #[test]
    fn rejects_unknown_versions_and_truncated_tables() {
        let table = CityTimeZones::from_city_names([Some("America/New_York")]).unwrap();
        let mut bytes = table.wrap(vec![42], 1).unwrap();
        assert!(CityTimeZones::split(&bytes[..HEADER]).is_err());
        bytes[7] = b'2';
        assert!(CityTimeZones::split(&bytes).is_err());
    }
}
