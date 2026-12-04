#![cfg(feature = "city-review")]
#![forbid(unsafe_code)]
#[path = "support/cases.rs"]
mod cases;
use rs_geoip::{ip_city_pack::*, review::*};
use std::{
    io::Write,
    net::Ipv6Addr,
    process::{Command, Stdio},
};

const SNAPSHOT: &str = "55cb01e34f6ec7bc2903fe87e7f881d494373fc4a99604650d1805f20b2ef290";

#[test]
fn all_reviewed_cities_keep_independent_evidence() {
    let mut counts = [0; 8];
    for row in cases::CASES.lines() {
        let fields: Vec<_> = row.split('|').collect();
        let [id, _, _, cc, _, ids, status, zone, derived, distant] = fields[..] else {
            panic!("bad fixture")
        };
        let id = id.parse().unwrap();
        let known = known_location_mismatch(SNAPSHOT, id);
        assert!(!known_location_mismatch("another snapshot", id));
        let origin = if derived == "true" {
            ZoneOrigin::CoordinateRefresh
        } else {
            ZoneOrigin::PreExisting
        };
        let a = assess(
            cc,
            Some(zone),
            origin,
            status,
            ids,
            distant.parse().unwrap(),
            known,
        )
        .unwrap();
        assert_eq!(a.zone_origin, origin);
        assert_eq!(a.boundary_ids.join(","), ids);
        assert_eq!(a.concerns.contains(&Concern::KnownLocationMismatch), known);
        assert_eq!(a.concerns.contains(&Concern::StationClock), cc == "AQ");
        assert_eq!(
            a.concerns.contains(&Concern::OceanClock),
            zone.starts_with("Etc/GMT")
        );
        assert_eq!(
            a.concerns.contains(&Concern::PolicyReview),
            status == "policy_review"
        );
        assert_eq!(
            a.concerns.contains(&Concern::CountryMismatch),
            status == "conflict"
        );
        assert_eq!(
            a.concerns.contains(&Concern::NoLandMatch),
            status == "no_land_match"
        );
        counts[0] += 1;
        counts[1] += usize::from(known);
        counts[2] += usize::from(derived == "true");
        counts[3] += usize::from(cc == "AQ");
        counts[4 + match status {
            "agreement" => 0,
            "policy_review" => 1,
            "conflict" => 2,
            "no_land_match" => 3,
            _ => panic!("state"),
        }] += 1;
    }
    assert_eq!(counts, [99, 13, 42, 9, 11, 46, 38, 4]);
}

fn pack() -> Vec<u8> {
    let db = PackedIpCityDb {
        version: PACKED_IP_CITY_DB_VERSION,
        city_count: 1,
        range_count: 1,
        cities: vec![PackedCityRecord {
            city_name: "Original".into(),
            country_code: "GB".into(),
            latitude: 51.,
            longitude: 0.,
        }],
        ranges: vec![PackedRangeRecord {
            ip_range_start: 1,
            ip_range_end: 4,
            city_id: 0,
        }],
    };
    let zones = CityTimeZones::from_city_names([Some("Europe/London")]).unwrap();
    let v6 = Ipv6CityRange::new(Ipv6Addr::from(1u128), Ipv6Addr::from(4u128), 0);
    PagedPackedIpCityDb::from_flat(&db, 1)
        .unwrap()
        .encode_bytes_with_ipv6(&zones, &[v6])
        .unwrap()
}

#[test]
fn reviewed_intervals_are_exact_and_rezone_both_families() {
    let bytes = pack();
    let rule = Correction {
        start: "0.0.0.1".parse().unwrap(),
        end: "0.0.0.4".parse().unwrap(),
        original: Location {
            city: "Original".into(),
            country: "GB".into(),
            latitude: 51.,
            longitude: 0.,
            zone: Some("Europe/London".into()),
        },
        city: "Dubai".into(),
        country: "AE".into(),
        latitude: 25.,
        longitude: 55.,
        region_evidence: "verified synthetic region".into(),
        evidence: "synthetic verified record".into(),
    };
    let mut book = CorrectionBook {
        version: 1,
        pack_sha256: fingerprint(&bytes),
        rules: vec![rule.clone()],
    };
    let resolve = |y: f64, x: f64, cc: &str| {
        ((y - 25.).abs() < 1e-8 && (x - 55.).abs() < 1e-8 && cc == "AE")
            .then(|| "Asia/Dubai".into())
    };
    let v6 = "::2".parse().unwrap();
    let view = ReviewedLookup::open(&bytes, &book, resolve).unwrap();
    assert!(view.lookup(v6).unwrap().corrected.is_none());
    assert!(view.lookup("0.0.0.5".parse().unwrap()).is_none());
    book.rules.push(Correction {
        start: "::1".parse().unwrap(),
        end: "::4".parse().unwrap(),
        ..rule.clone()
    });
    let book: CorrectionBook = serde_json::from_slice(&serde_json::to_vec(&book).unwrap()).unwrap();
    let view = ReviewedLookup::open(&bytes, &book, resolve).unwrap();
    for ip in [v6, "0.0.0.4".parse().unwrap()] {
        let found = view.lookup(ip).unwrap();
        assert_eq!(found.original, rule.original);
        assert_eq!(found.corrected.unwrap().zone.as_deref(), Some("Asia/Dubai"));
        assert_eq!(found.evidence.as_deref(), Some(rule.evidence.as_str()));
    }
    assert!(ReviewedLookup::open(&bytes, &book, |_, _, _| None).is_err());
    for i in 0..7 {
        let mut bad = book.clone();
        match i {
            0 => bad.version = 2,
            1 => bad.pack_sha256.clear(),
            2 => bad.rules.push(rule.clone()),
            3 => bad.rules[0].end = "0.0.0.3".parse().unwrap(),
            4 => bad.rules[0].original.zone = None,
            5 => bad.rules[0].region_evidence.clear(),
            _ => bad.rules[0].latitude = f64::NAN,
        }
        assert!(ReviewedLookup::open(&bytes, &bad, resolve).is_err());
    }
}

#[test]
fn evidence_requires_complete_ordered_consistent_rows() {
    let bytes = pack();
    let path = std::env::temp_dir().join(format!("rs-geoip-review-{}.bin", std::process::id()));
    let mut f = std::fs::File::create_new(&path).unwrap();
    f.write_all(&bytes).unwrap();
    drop(f);
    let header = format!("city-evidence-v1\t{}\t{SNAPSHOT}\t1\n", fingerprint(&bytes));
    for (rows, ok) in [
        ("0\tconflict\tFR\ttrue\n", true),
        ("", false),
        ("1\tagreement\tGB\tfalse\n", false),
        ("0\tagreement\tFR\tfalse\n", false),
        ("0\tagreement\tGB\tfalse\nextra\n", false),
    ] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_audit_ip_city_pack"))
            .arg(&path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(format!("{header}{rows}").as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.success(), ok);
        assert_eq!(
            String::from_utf8(out.stdout)
                .unwrap()
                .contains("\"complete\":true"),
            ok
        );
    }
    std::fs::remove_file(path).unwrap();
}
