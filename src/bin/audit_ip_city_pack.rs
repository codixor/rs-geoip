//! Validate a complete city-evidence-v1 stream and write sparse review JSONL.
#![forbid(unsafe_code)]
use flate2::read::GzDecoder;
use rs_geoip::{
    ip_city_pack::{PagedPackedIpCityDb, PagedPackedIpCityLookup},
    review::{ZoneOrigin, assess, fingerprint, known_location_mismatch},
};
use serde_json::json;
use std::{
    collections::BTreeMap,
    fs,
    io::{self, BufRead, BufReader, Write},
    net::{IpAddr, Ipv4Addr},
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn representatives(bytes: &[u8]) -> Result<Vec<Option<IpAddr>>> {
    let (db, _, v6) = PagedPackedIpCityDb::decode_bytes_with_ipv6(bytes)?;
    let mut ips = vec![None; db.city_count as usize];
    for r in db.ranges {
        ips.get_mut(r.city_id as usize)
            .ok_or("invalid city")?
            .get_or_insert(IpAddr::V4(Ipv4Addr::from(r.ip_range_start)));
    }
    for r in v6 {
        ips.get_mut(r.city_id() as usize)
            .ok_or("invalid city")?
            .get_or_insert(IpAddr::V6(r.start()));
    }
    Ok(ips)
}

fn origins(bytes: &[u8]) -> Result<BTreeMap<usize, String>> {
    let mut rows = BTreeMap::new();
    for line in BufReader::new(GzDecoder::new(bytes)).lines() {
        let line = line?;
        let (id, zone) = line.split_once('\t').ok_or("invalid zone row")?;
        if zone.is_empty() || rows.insert(id.parse()?, zone.to_owned()).is_some() {
            return Err("duplicate or empty zone".into());
        }
    }
    Ok(rows)
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let bytes = fs::read(
        args.next()
            .ok_or("expected city.bin [zone-changes.tsv.gz]")?,
    )?;
    let log = args.next().map(fs::read).transpose()?;
    let log_hash = log.as_deref().map(fingerprint);
    let mut changes = log.as_deref().map(origins).transpose()?;
    if args.next().is_some() {
        return Err("unexpected argument".into());
    }
    let hash = fingerprint(&bytes);
    if hash == rs_geoip::review::DECEMBER_CITY_SHA256
        && log_hash.as_deref().is_some_and(|h| {
            h != "ef248dde86f208cb872d131a7902074410c7b26223f19370b46344f26b0fc80c"
        })
    {
        return Err("expected the complete December zone-change log".into());
    }
    let refreshed = changes.as_ref().map(BTreeMap::len);
    let ips = representatives(&bytes)?;
    let db = PagedPackedIpCityLookup::from_bytes(&bytes)?;
    let mut lines = io::stdin().lock().lines();
    let header = lines.next().ok_or("missing header")??;
    let fields: Vec<_> = header.split('\t').collect();
    let ["city-evidence-v1", city, boundary, count] = fields[..] else {
        return Err("invalid evidence header".into());
    };
    if city != hash
        || boundary.len() != 64
        || !boundary.bytes().all(|b| b.is_ascii_hexdigit())
        || count.parse::<usize>()? != ips.len()
    {
        return Err("wrong evidence snapshot or count".into());
    }
    let mut out = io::BufWriter::new(io::stdout().lock());
    writeln!(
        out,
        "{}",
        json!({"schema":1,"accuracy":"approximate_ip","zone_changes_sha256":log_hash,"refreshed":refreshed,"city_sha256":hash,"boundary_sha256":boundary,"cities":ips.len()})
    )?;
    let mut totals = BTreeMap::new();
    let mut flagged = 0usize;
    for (id, ip) in ips.into_iter().enumerate() {
        let line = lines.next().ok_or("missing city row")??;
        let fields: Vec<_> = line.split('\t').collect();
        let [key, status, ids, distant] = fields[..] else {
            return Err("invalid evidence row".into());
        };
        let hit = db
            .find_ip(ip.ok_or("unreferenced city")?)
            .ok_or("missing range")?;
        if key.parse::<usize>()? != id || hit.city_id as usize != id {
            return Err("out-of-order evidence".into());
        }
        let c = hit.city();
        let zone = db.time_zones().get(hit.city_id);
        let origin = match &mut changes {
            None => ZoneOrigin::Unknown,
            Some(log) => match log.remove(&id) {
                Some(z) if zone == Some(z.as_str()) => ZoneOrigin::CoordinateRefresh,
                Some(_) => return Err("zone log disagrees with pack".into()),
                None => ZoneOrigin::PreExisting,
            },
        };
        let review = assess(
            &c.country_code,
            zone,
            origin,
            status,
            ids,
            distant.parse()?,
            known_location_mismatch(&hash, id),
        )?;
        *totals.entry(status.to_owned()).or_insert(0usize) += 1;
        if !review.concerns.is_empty() {
            flagged += 1;
            writeln!(
                out,
                "{}",
                json!({"id":id,"city":c.city_name,"country":c.country_code,"latitude":c.latitude,"longitude":c.longitude,"zone":zone,"review":review})
            )?;
        }
    }
    if lines.next().is_some() || changes.is_some_and(|log| !log.is_empty()) {
        return Err("trailing evidence or zone rows".into());
    }
    writeln!(
        out,
        "{}",
        json!({"complete":true,"counts":totals,"flagged":flagged})
    )?;
    out.flush()?;
    Ok(())
}
