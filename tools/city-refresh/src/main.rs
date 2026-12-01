//! Enrich the current source snapshot and verify its compact, distributable pack.
use flate2::read::GzDecoder;
use jiff::tz::TimeZone;
use rs_geoip::ip_city_pack::{CityTimeZones, PackedIpCityDb, PagedPackedIpCityDb};
use serde_json::json;
use std::{
    collections::BTreeSet,
    env,
    error::Error,
    fs::{self, File},
    io::{self, BufRead, BufReader, BufWriter, Write},
    path::Path,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const BIN: &str = "ip-city-packed-paged.bin";

fn run(mode: &str, work: &Path) -> Result<()> {
    let (flat, original, v6) =
        PackedIpCityDb::decode_lz4_with_ipv6(&fs::read(work.join("source.lz4"))?)?;
    if flat.ranges.is_empty() || v6.is_empty() {
        return Err("missing address family".into());
    }
    if mode == "export" {
        let mut out = BufWriter::new(File::create(work.join("cities.jsonl"))?);
        for (id, c) in (0..flat.city_count).zip(&flat.cities) {
            writeln!(
                out,
                "{}",
                json!([
                    id,
                    c.latitude,
                    c.longitude,
                    c.country_code,
                    c.city_name,
                    original.get(id)
                ])
            )?;
        }
        out.flush()?;
        return Ok(());
    }
    if mode != "pack" {
        return Err("expected export or pack".into());
    }
    let out = work.join("out");
    let mut slots: Vec<_> = (0..flat.city_count)
        .map(|id| original.get(id).map(str::to_owned))
        .collect();
    for line in BufReader::new(GzDecoder::new(File::open(out.join("zone-changes.tsv.gz"))?)).lines()
    {
        let line = line?;
        let (id, name) = line.split_once('\t').ok_or("invalid zone change")?;
        let slot = slots
            .get_mut(id.parse::<usize>()?)
            .ok_or("invalid city ID")?;
        if slot.is_some() {
            return Err("zone already assigned".into());
        }
        *slot = Some(name.to_owned());
    }
    let names: BTreeSet<_> = slots
        .iter()
        .map(|s| s.as_deref().ok_or("unassigned zone"))
        .collect::<std::result::Result<_, _>>()?;
    for name in &names {
        let tz = TimeZone::get(name)?;
        if tz.iana_name().is_none() || tz.is_unknown() {
            return Err("unrecognized zone".into());
        }
    }
    let zones = CityTimeZones::from_city_names(slots.iter().map(Option::as_deref))?;
    let paged = PagedPackedIpCityDb::from_flat(&flat, 256)?;
    let bytes = paged.encode_bytes_with_ipv6(&zones, &v6)?;
    let (decoded, check_zones, check_v6) = PagedPackedIpCityDb::decode_bytes_with_ipv6(&bytes)?;
    if decoded.ranges != flat.ranges
        || check_v6 != v6
        || decoded.city_blocks != paged.city_blocks
        || decoded.city_block_payloads != paged.city_block_payloads
        || decoded.city_count != flat.city_count
        || decoded.block_size != paged.block_size
        || (0..flat.city_count).any(|id| check_zones.get(id) != slots[id as usize].as_deref())
    {
        return Err("compact database differs from source".into());
    }
    fs::write(out.join(BIN), &bytes)?;
    let archive = out.join(format!("{BIN}.zst"));
    zstd::stream::copy_encode(bytes.as_slice(), File::create(&archive)?, 12)?;
    let mut decoded_archive = BufReader::new(zstd::Decoder::new(File::open(archive)?)?);
    let mut offset = 0;
    loop {
        let chunk = decoded_archive.fill_buf()?;
        if chunk.is_empty() {
            break;
        }
        if !bytes[offset..].starts_with(chunk) {
            return Err("archive round trip differs".into());
        }
        let n = chunk.len();
        offset += n;
        decoded_archive.consume(n);
    }
    if offset != bytes.len() {
        return Err("archive truncated".into());
    }
    let counts = json!({"ipv4_ranges":flat.ranges.len(),"ipv6_ranges":v6.len(),"cities":flat.city_count,"time_zones":names.len()});
    fs::write(work.join("counts.json"), counts.to_string())?;
    println!("{counts}");
    Ok(())
}

fn main() -> Result<()> {
    let args = env::args().collect::<Vec<_>>();
    if args.len() != 3 {
        return Err(io::Error::other("usage: rs-geoip-city-refresh <export|pack> WORK").into());
    }
    run(&args[1], Path::new(&args[2]))
}
