use indexmap::IndexMap;
use rs_geoip::ip_city_pack::{
    CityTimeZones, Ipv6CityRange, PACKED_IP_CITY_DB_VERSION, PackedCityRecord, PackedIpCityDb,
    PackedRangeRecord,
};
use serde::Deserialize;
use std::error::Error;
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::net::IpAddr;
use std::path::PathBuf;

type DynError = Box<dyn Error + Send + Sync + 'static>;

#[derive(Debug, Deserialize)]
struct JsonRecord {
    #[serde(alias = "time_zone")]
    timezone: Option<String>,
    ip_range_start: String,
    ip_range_end: String,
    city_name: String,
    country_code: String,
    latitude: f64,
    longitude: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct PackedCityKey {
    timezone: Option<String>,
    city_name: String,
    country_code: String,
    latitude_bits: u64,
    longitude_bits: u64,
}

#[derive(Debug, Default)]
struct PackStats {
    input_rows: u64,
    city_count: u64,
    range_count: u64,
    merged_adjacent_ranges: u64,
    empty_city_rows: u64,
}

fn main() -> Result<(), DynError> {
    let args = Args::parse(std::env::args().skip(1))?;
    let inputs = args
        .input_json
        .iter()
        .map(|path| -> io::Result<Box<dyn BufRead>> {
            if path.as_os_str() == "-" {
                Ok(Box::new(BufReader::new(io::stdin())))
            } else {
                Ok(Box::new(BufReader::new(File::open(path)?)))
            }
        })
        .collect::<io::Result<Vec<_>>>()?;
    let packed = build_packed_db(inputs)?;

    let compressed = packed
        .db
        .encode_lz4_with_ipv6(&packed.zones, &packed.ipv6)?;

    let mut writer = BufWriter::new(File::create(&args.output_lz4)?);
    writer.write_all(&compressed)?;
    writer.flush()?;

    eprintln!(
        "packed {} input rows into {} cities and {} ranges (IPv4={}, IPv6={}, merged_adjacent={}, empty_city_rows={})",
        packed.stats.input_rows,
        packed.stats.city_count,
        packed.stats.range_count,
        packed.db.ranges.len(),
        packed.ipv6.len(),
        packed.stats.merged_adjacent_ranges,
        packed.stats.empty_city_rows
    );
    eprintln!(
        "compressed bytes={} output={}",
        compressed.len(),
        args.output_lz4.display()
    );

    Ok(())
}

struct Args {
    input_json: Vec<PathBuf>,
    output_lz4: PathBuf,
}

impl Args {
    fn parse<I>(mut args: I) -> Result<Self, DynError>
    where
        I: Iterator<Item = String>,
    {
        let mut input_json = Vec::new();
        let mut output_lz4 = None;

        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--input-json" => input_json.push(PathBuf::from(
                    args.next().ok_or("missing path after --input-json")?,
                )),
                "--output-lz4" => output_lz4 = args.next().map(PathBuf::from),
                "--help" | "-h" => {
                    print_usage();
                    std::process::exit(0);
                }
                other => {
                    return Err(invalid_input(format!("unexpected argument: {other}")).into());
                }
            }
        }

        if input_json.is_empty() {
            return Err("missing required --input-json <path> argument".into());
        }
        Ok(Self {
            input_json,
            output_lz4: output_lz4.ok_or_else(|| {
                invalid_input("missing required --output-lz4 <path> argument".to_string())
            })?,
        })
    }
}

fn print_usage() {
    eprintln!(
        "Usage:\n  cargo run --features city,build --bin build_ip_city_pack -- \\\n    --input-json <merged ip-city json or -> [--input-json <second feed>] \\\n    --output-lz4 <packed output.lz4>"
    );
}

struct BuildOutput {
    ipv6: Vec<Ipv6CityRange>,
    db: PackedIpCityDb,
    stats: PackStats,
    zones: CityTimeZones,
}

fn build_packed_db(
    readers: impl IntoIterator<Item = impl BufRead>,
) -> Result<BuildOutput, DynError> {
    let mut city_ids: IndexMap<PackedCityKey, u32> = IndexMap::new();
    let mut cities: Vec<PackedCityRecord> = Vec::new();
    let mut ranges: Vec<PackedRangeRecord> = Vec::new();
    let mut ipv6 = Vec::<Ipv6CityRange>::new();
    let mut stats = PackStats::default();

    for reader in readers {
        for_each_json_record(reader, |record| {
            stats.input_rows += 1;
            if record.city_name.is_empty() {
                stats.empty_city_rows += 1;
            }

            let city_id = intern_city(&mut city_ids, &mut cities, &record)?;
            let start: IpAddr = record.ip_range_start.trim().parse()?;
            let end: IpAddr = record.ip_range_end.trim().parse()?;
            if start.is_ipv4() == end.is_ipv4() && start > end {
                return Err("inverted city range".into());
            }
            match (start, end) {
                (IpAddr::V4(start), IpAddr::V4(end)) => {
                    let start = u32::from(start);
                    let end = u32::from(end);
                    if let Some(last) = ranges.last_mut() {
                        if start <= last.ip_range_end {
                            return Err("overlapping or unsorted IPv4 city range".into());
                        }
                        if last.city_id == city_id
                            && last.ip_range_end.checked_add(1) == Some(start)
                        {
                            last.ip_range_end = end;
                            stats.merged_adjacent_ranges += 1;
                            return Ok(());
                        }
                    }
                    ranges.push(PackedRangeRecord {
                        ip_range_start: start,
                        ip_range_end: end,
                        city_id,
                    });
                }
                (IpAddr::V6(start), IpAddr::V6(end)) => {
                    if let Some(last) = ipv6.last_mut() {
                        if start <= last.end() {
                            return Err("overlapping or unsorted IPv6 city range".into());
                        }
                        if last.city_id() == city_id
                            && last.end().to_bits().checked_add(1) == Some(start.to_bits())
                        {
                            *last = Ipv6CityRange::new(last.start(), end, city_id);
                            stats.merged_adjacent_ranges += 1;
                            return Ok(());
                        }
                    }
                    ipv6.push(Ipv6CityRange::new(start, end, city_id));
                }
                _ => return Err("city range endpoints must use the same address family".into()),
            }
            Ok(())
        })?;
    }

    stats.city_count = cities.len() as u64;
    stats.range_count = ranges.len() as u64 + ipv6.len() as u64;

    let zones = CityTimeZones::from_city_names(city_ids.keys().map(|key| key.timezone.as_deref()))?;
    Ok(BuildOutput {
        ipv6,
        zones,
        db: PackedIpCityDb {
            version: PACKED_IP_CITY_DB_VERSION,
            city_count: u32::try_from(cities.len())
                .map_err(|_| invalid_input("too many cities".to_string()))?,
            range_count: u32::try_from(ranges.len())
                .map_err(|_| invalid_input("too many ranges".to_string()))?,
            cities,
            ranges,
        },
        stats,
    })
}

fn for_each_json_record(
    reader: impl BufRead,
    mut f: impl FnMut(JsonRecord) -> Result<(), DynError>,
) -> Result<(), DynError> {
    for line in reader.lines() {
        let line = line?;
        let line = line.trim();
        if line.is_empty() || line == "[" || line == "]" {
            continue;
        }

        let json = line.strip_suffix(',').unwrap_or(line);
        f(serde_json::from_str(json)?)?;
    }

    Ok(())
}

fn intern_city(
    city_ids: &mut IndexMap<PackedCityKey, u32>,
    cities: &mut Vec<PackedCityRecord>,
    record: &JsonRecord,
) -> Result<u32, DynError> {
    let key = PackedCityKey {
        timezone: record
            .timezone
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        city_name: record.city_name.clone(),
        country_code: record.country_code.clone(),
        latitude_bits: record.latitude.to_bits(),
        longitude_bits: record.longitude.to_bits(),
    };

    if let Some(city_id) = city_ids.get(&key) {
        return Ok(*city_id);
    }

    let city_id =
        u32::try_from(cities.len()).map_err(|_| invalid_input("too many cities".to_string()))?;
    cities.push(PackedCityRecord {
        city_name: record.city_name.clone(),
        country_code: record.country_code.clone(),
        latitude: record.latitude,
        longitude: record.longitude,
    });
    city_ids.insert(key, city_id);
    Ok(city_id)
}

fn invalid_input(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::net::Ipv4Addr;

    #[test]
    fn streams_json_array_lines() {
        let input = b"[\n{\"ip_range_start\":\"1.0.0.0\",\"ip_range_end\":\"1.0.0.255\",\"city_name\":\"Paris\",\"country_code\":\"FR\",\"latitude\":48.8566,\"longitude\":2.3522},\n{\"ip_range_start\":\"1.0.1.0\",\"ip_range_end\":\"1.0.1.255\",\"city_name\":\"Paris\",\"country_code\":\"FR\",\"latitude\":48.8566,\"longitude\":2.3522}\n]\n";
        let mut records = Vec::new();
        for_each_json_record(Cursor::new(&input[..]), |record| {
            records.push(record);
            Ok(())
        })
        .unwrap();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].city_name, "Paris");
    }

    #[test]
    fn packs_and_merges_adjacent_ranges() {
        let input = b"[\n{\"ip_range_start\":\"1.0.0.0\",\"ip_range_end\":\"1.0.0.255\",\"city_name\":\"Paris\",\"country_code\":\"FR\",\"latitude\":48.8566,\"longitude\":2.3522},\n{\"ip_range_start\":\"1.0.1.0\",\"ip_range_end\":\"1.0.1.255\",\"city_name\":\"Paris\",\"country_code\":\"FR\",\"latitude\":48.8566,\"longitude\":2.3522},\n{\"ip_range_start\":\"1.0.2.0\",\"ip_range_end\":\"1.0.2.255\",\"city_name\":\"Lyon\",\"country_code\":\"FR\",\"latitude\":45.7640,\"longitude\":4.8357}\n]\n";

        let packed = build_packed_db([Cursor::new(&input[..])]).unwrap();
        assert_eq!(packed.stats.input_rows, 3);
        assert_eq!(packed.stats.city_count, 2);
        assert_eq!(packed.stats.range_count, 2);
        assert_eq!(packed.stats.merged_adjacent_ranges, 1);
        assert_eq!(
            packed.db.ranges[0],
            PackedRangeRecord {
                ip_range_start: u32::from(Ipv4Addr::new(1, 0, 0, 0)),
                ip_range_end: u32::from(Ipv4Addr::new(1, 0, 1, 255)),
                city_id: 0,
            }
        );
    }

    #[test]
    fn compressed_payload_round_trips() {
        let input = b"[\n{\"ip_range_start\":\"1.0.0.0\",\"ip_range_end\":\"1.0.0.255\",\"city_name\":\"\",\"country_code\":\"CN\",\"latitude\":34.7732,\"longitude\":113.7220}\n]\n";

        let packed = build_packed_db([Cursor::new(&input[..])]).unwrap();
        let compressed = packed.db.encode_lz4().unwrap();
        let decoded = PackedIpCityDb::decode_lz4(&compressed).unwrap();

        assert_eq!(decoded.range_count, packed.db.range_count);
        assert_eq!(decoded.city_count, packed.db.city_count);
    }
    fn row(start: &str, end: &str) -> String {
        serde_json::json!({"ip_range_start": start, "ip_range_end": end, "city_name": "Dubai", "country_code":"AE", "latitude": 25.2, "longitude": 55.3, "timezone": "Asia/Dubai"}).to_string()
    }

    #[test]
    fn imports_interleaved_families_and_multiple_feeds() {
        let one = [row("::10", "::11"), row("192.0.2.8", "192.0.2.9")].join("\n");
        let two = [
            row("::12", "::12"),
            row("192.0.2.10", "192.0.2.10"),
            row("::14", "::14"),
        ]
        .join("\n");
        let packed = build_packed_db([one.as_bytes(), two.as_bytes()]).unwrap();
        assert_eq!(packed.db.cities.len(), 1);
        assert_eq!(packed.stats.range_count, 3);
        assert_eq!(packed.db.ranges.len(), 1);
        assert_eq!(packed.ipv6.len(), 2);
        assert_eq!(
            packed.ipv6[0].end(),
            "::12".parse::<std::net::Ipv6Addr>().unwrap()
        );
        assert_eq!(packed.stats.merged_adjacent_ranges, 2);
        assert_eq!(
            packed.zones.get(packed.ipv6[0].city_id()),
            Some("Asia/Dubai")
        );
    }

    #[test]
    fn rejects_mixed_endpoints_reversed_and_overlapping_ranges() {
        for (start, end) in [
            ("::13", "::12"),
            ("::20", "192.0.2.1"),
            ("192.0.2.1", "::20"),
            ("::12", "::20"),
            ("::1", "::2"),
        ] {
            let input = [row("::10", "::12"), row(start, end)].join("\n");
            assert!(build_packed_db([input.as_bytes()]).is_err());
        }
    }

    #[test]
    fn same_city_with_different_zones_keeps_distinct_ranges() {
        let input = r#"{"ip_range_start":"192.0.2.1","ip_range_end":"192.0.2.1","city_name":"Example","country_code":"US","latitude":40.0,"longitude":-82.0,"timezone":"America/New_York"}
{"ip_range_start":"192.0.2.2","ip_range_end":"192.0.2.2","city_name":"Example","country_code":"US","latitude":40.0,"longitude":-82.0,"timezone":"America/Chicago"}
{"ip_range_start":"192.0.2.3","ip_range_end":"192.0.2.3","city_name":"Example","country_code":"US","latitude":40.0,"longitude":-82.0,"timezone":"America/Chicago"}"#;
        let pack = build_packed_db([Cursor::new(input)]).unwrap();
        assert_eq!(pack.db.city_count, 2);
        assert_eq!(pack.db.range_count, 2);
        assert_eq!(
            pack.zones.get(pack.db.ranges[0].city_id),
            Some("America/New_York")
        );
        assert_eq!(
            pack.zones.get(pack.db.ranges[1].city_id),
            Some("America/Chicago")
        );
    }
}
