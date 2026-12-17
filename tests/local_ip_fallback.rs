#![allow(unsafe_code)]

use rs_geoip::ip_city_pack::{
    CityTimeZones, Ipv6CityRange, PACKED_IP_CITY_DB_VERSION, PackedCityRecord, PackedIpCityDb,
    PackedRangeRecord, PagedPackedIpCityDb,
};
use rs_geoip::{
    AccuracyKind, GeoIpError, GeoIpFormat, GeoIpResolver, GeoSource, lookup_ip_in_flat_packed_file,
    lookup_ip_in_paged_packed_file,
};
use rs_mmap::ReadOnlyMmap;
use std::fs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

fn sample_db() -> PackedIpCityDb {
    PackedIpCityDb {
        version: PACKED_IP_CITY_DB_VERSION,
        city_count: 2,
        range_count: 2,
        cities: vec![
            PackedCityRecord {
                city_name: "Paris".to_owned(),
                country_code: "FR".to_owned(),
                latitude: 48.8566,
                longitude: 2.3522,
            },
            PackedCityRecord {
                city_name: "Lyon".to_owned(),
                country_code: "FR".to_owned(),
                latitude: 45.764,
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

fn unique_path(suffix: &str) -> PathBuf {
    static NEXT_FILE: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let number = NEXT_FILE.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    std::env::temp_dir().join(format!("rs-geoip-{pid}-{nanos}-{number}-{suffix}"))
}

fn write_flat_fixture() -> PathBuf {
    let path = unique_path("flat.lz4");
    let bytes = sample_db().encode_lz4().expect("encode flat fixture");
    fs::write(&path, bytes).expect("write flat fixture");
    path
}

fn write_paged_fixture() -> PathBuf {
    let path = unique_path("paged.bin");
    let paged = PagedPackedIpCityDb::from_flat(&sample_db(), 1).expect("build paged fixture");
    let bytes = paged.encode_bytes().expect("encode paged fixture");
    fs::write(&path, bytes).expect("write paged fixture");
    path
}

fn write_invalid_fixture() -> PathBuf {
    let path = unique_path("invalid.bin");
    fs::write(&path, b"not-a-valid-packed-db").expect("write invalid fixture");
    path
}

fn write_invalid_coordinate_flat_fixture() -> PathBuf {
    let path = unique_path("flat-invalid-coords.lz4");
    let mut db = sample_db();
    db.cities[0].latitude = f64::NAN;
    let bytes = db
        .encode_lz4()
        .expect("encode invalid coordinate flat fixture");
    fs::write(&path, bytes).expect("write invalid coordinate flat fixture");
    path
}

fn write_u32_fixture(values: &[u32]) -> PathBuf {
    let path = unique_path("typed-view.bin");
    let mut bytes = Vec::with_capacity(std::mem::size_of_val(values));
    for value in values {
        bytes.extend_from_slice(&value.to_ne_bytes());
    }
    fs::write(&path, bytes).expect("write typed view fixture");
    path
}

#[test]
fn flat_resolver_returns_approximate_fix() {
    let path = write_flat_fixture();
    let resolver = GeoIpResolver::from_flat_packed_file(&path).expect("open flat resolver");
    let fix = resolver
        .lookup_ipv4(Ipv4Addr::new(1, 0, 1, 23))
        .expect("lookup succeeds")
        .expect("ip present");

    assert_eq!(resolver.format(), GeoIpFormat::FlatPackedLz4);
    assert_eq!(fix.source, GeoSource::PackedLz4);
    assert_eq!(fix.accuracy_kind, AccuracyKind::ApproximateIp);
    assert_eq!(fix.city_name.as_deref(), Some("Lyon"));
    assert_eq!(fix.country_code.as_deref(), Some("FR"));
    assert_eq!(fix.point.as_tuple(), (45.764, 4.8357));

    let _ = fs::remove_file(path);
}

#[test]
fn paged_resolver_returns_approximate_fix() {
    let path = write_paged_fixture();
    let resolver = GeoIpResolver::from_paged_packed_file(&path).expect("open paged resolver");
    let fix = resolver
        .lookup_ipv4(Ipv4Addr::new(1, 0, 0, 42))
        .expect("lookup succeeds")
        .expect("ip present");

    assert_eq!(resolver.format(), GeoIpFormat::PagedPacked);
    assert_eq!(fix.source, GeoSource::PackedPaged);
    assert_eq!(fix.city_name.as_deref(), Some("Paris"));

    let _ = fs::remove_file(path);
}

#[test]
fn ipv6_returns_none_for_legacy_ipv4_only_pack() {
    let path = write_flat_fixture();
    let resolver = GeoIpResolver::from_flat_packed_file(&path).expect("open flat resolver");
    let fix = resolver
        .lookup_ip(IpAddr::V6(Ipv6Addr::LOCALHOST))
        .expect("lookup succeeds");

    assert!(fix.is_none());

    let _ = fs::remove_file(path);
}

#[test]
fn convenience_helpers_match_resolver_behavior() {
    let flat = write_flat_fixture();
    let paged = write_paged_fixture();
    let ip = IpAddr::V4(Ipv4Addr::new(1, 0, 1, 7));

    let flat_fix = lookup_ip_in_flat_packed_file(&flat, ip)
        .expect("flat lookup succeeds")
        .expect("flat hit");
    let paged_fix = lookup_ip_in_paged_packed_file(&paged, ip)
        .expect("paged lookup succeeds")
        .expect("paged hit");

    assert_eq!(flat_fix.point, paged_fix.point);
    assert_eq!(flat_fix.city_name, paged_fix.city_name);
    assert_eq!(paged_fix.country_code.as_deref(), Some("FR"));

    let _ = fs::remove_file(flat);
    let _ = fs::remove_file(paged);
}

#[test]
fn missing_database_file_returns_typed_error() {
    let error = GeoIpResolver::from_flat_packed_file(unique_path("missing.lz4")).unwrap_err();
    assert!(matches!(error, GeoIpError::PackedIp(_)));
}

#[test]
fn invalid_database_format_returns_typed_error() {
    let path = write_invalid_fixture();
    let error = GeoIpResolver::from_paged_packed_file(&path).unwrap_err();

    assert!(matches!(error, GeoIpError::PackedIp(_)));

    let _ = fs::remove_file(path);
}

#[test]
fn invalid_coordinates_are_rejected() {
    let path = write_invalid_coordinate_flat_fixture();
    let resolver = GeoIpResolver::from_flat_packed_file(&path).expect("open flat resolver");
    let error = resolver
        .lookup_ipv4(Ipv4Addr::new(1, 0, 0, 23))
        .expect_err("invalid coordinates should fail");

    assert!(matches!(error, GeoIpError::InvalidCoordinates));

    let _ = fs::remove_file(path);
}

#[test]
fn mmap_paged_resolver_returns_approximate_fix() {
    let path = write_paged_fixture();
    // SAFETY: The fixture file is written once for the test and not modified
    // or truncated while the mapped resolver exists.
    let resolver = unsafe { GeoIpResolver::from_paged_packed_mmap_file(&path) }
        .expect("open mmap paged resolver");
    let fix = resolver
        .lookup_ipv4(Ipv4Addr::new(1, 0, 1, 42))
        .expect("lookup succeeds")
        .expect("ip present");

    assert_eq!(resolver.format(), GeoIpFormat::PagedPacked);
    assert_eq!(fix.source, GeoSource::PackedPagedMmap);
    assert_eq!(fix.city_name.as_deref(), Some("Lyon"));

    drop(resolver);
    fs::remove_file(path).expect("remove mapped fixture");
}

#[test]
fn dx_mmap_zerocopy_views_work_from_geo_ip() {
    let path = write_u32_fixture(&[11, 22, 33, 44]);
    let mapped = ReadOnlyMmap::open(&path).expect("open typed-view fixture");

    let values = mapped
        .view_slice::<u32>()
        .expect("u32 typed view should succeed");
    assert_eq!(values, &[11, 22, 33, 44]);

    let first_slice = mapped
        .slice(0..std::mem::size_of::<u32>())
        .expect("first u32 slice should be in bounds");
    let first = first_slice
        .view::<u32>()
        .expect("single typed view should succeed");
    assert_eq!(*first, 11);

    let _ = fs::remove_file(path);
}

#[test]
fn builtin_availability_matches_local_inputs() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let flat = cfg!(feature = "builtin") && root.join("ip-city-packed.lz4").is_file();
    let paged = cfg!(feature = "builtin") && root.join("ip-city-packed-paged.bin").is_file();
    assert_eq!(rs_geoip::builtin_flat_packed_bytes().is_some(), flat);
    assert_eq!(rs_geoip::builtin_paged_packed_bytes().is_some(), paged);
    if flat {
        GeoIpResolver::from_builtin_flat_packed().expect("open embedded flat city pack");
    } else {
        assert!(matches!(
            GeoIpResolver::from_builtin_flat_packed(),
            Err(GeoIpError::BuiltinPackUnavailable("flat"))
        ));
    }
    if paged {
        GeoIpResolver::from_builtin_paged_packed().expect("open embedded paged city pack");
    } else {
        assert!(matches!(
            GeoIpResolver::from_builtin_paged_packed(),
            Err(GeoIpError::BuiltinPackUnavailable("paged"))
        ));
    }
}

#[test]
fn resolves_both_pack_formats_from_fixture_bytes() {
    let ip = IpAddr::V4(Ipv4Addr::new(1, 0, 0, 42));
    let flat = sample_db();
    let paged = PagedPackedIpCityDb::from_flat(&flat, 1).unwrap();
    let flat_fix = rs_geoip::lookup_ip_in_flat_packed_bytes(&flat.encode_lz4().unwrap(), ip)
        .unwrap()
        .unwrap();
    let paged_fix = rs_geoip::lookup_ip_in_paged_packed_bytes(&paged.encode_bytes().unwrap(), ip)
        .unwrap()
        .unwrap();
    assert_eq!(flat_fix.city_name.as_deref(), Some("Paris"));
    assert_eq!(flat_fix.point, paged_fix.point);
    assert_eq!(flat_fix.city_name, paged_fix.city_name);
}

#[test]
fn zone_aware_lookup_matches_all_readers_and_legacy_packs() {
    let flat = sample_db();
    let paged = PagedPackedIpCityDb::from_flat(&flat, 1).unwrap();
    let zones = CityTimeZones::from_city_names([Some("Europe/Paris"), None]).unwrap();
    let ip = IpAddr::from([1, 0, 0, 42]);
    for zoned in [false, true] {
        let (flat_bytes, paged_bytes) = if zoned {
            (
                flat.encode_lz4_with_zones(&zones).unwrap(),
                paged.encode_bytes_with_zones(&zones).unwrap(),
            )
        } else {
            (flat.encode_lz4().unwrap(), paged.encode_bytes().unwrap())
        };
        let path = unique_path("zone-paged.bin");
        fs::write(&path, &paged_bytes).unwrap();
        // SAFETY: this test owns the immutable file and drops its readers before removal.
        let mapped = unsafe { GeoIpResolver::from_paged_packed_mmap_file(&path) }.unwrap();
        for resolver in [
            GeoIpResolver::from_flat_packed_bytes(&flat_bytes).unwrap(),
            GeoIpResolver::from_paged_packed_bytes(&paged_bytes).unwrap(),
            mapped,
        ] {
            let result = resolver.lookup_ip_with_zone(ip).unwrap().unwrap();
            let mapped_ip = "::ffff:1.0.0.42".parse().unwrap();
            assert_eq!(
                resolver.lookup_ip_with_zone(mapped_ip).unwrap().as_ref(),
                Some(&result)
            );
            assert_eq!(
                resolver.lookup_ip(mapped_ip).unwrap().as_ref(),
                Some(&result.fix)
            );
            for miss in ["::ffff:192.0.2.9", "::1.0.0.42", "64:ff9b::100:2a"] {
                assert!(resolver.lookup_ip(miss.parse().unwrap()).unwrap().is_none());
            }
            assert_eq!(result.time_zone.as_deref(), zoned.then_some("Europe/Paris"));
            assert_eq!(Some(result.fix), resolver.lookup_ip(ip).unwrap());
            assert_eq!(
                resolver
                    .lookup_ip_with_zone([1, 0, 1, 7].into())
                    .unwrap()
                    .unwrap()
                    .time_zone,
                None
            );
            assert!(
                resolver
                    .lookup_ip_with_zone(Ipv6Addr::LOCALHOST.into())
                    .unwrap()
                    .is_none()
            );
        }
        fs::remove_file(path).unwrap();
    }
}

#[test]
fn ipv6_ranges_share_city_ids_and_zones_across_all_readers() {
    let mut db = sample_db();
    let zones = CityTimeZones::from_city_names([Some("Europe/Paris"), None]).unwrap();
    let start = "2001:db8:abcd:1234::fffe".parse::<Ipv6Addr>().unwrap();
    let middle = Ipv6Addr::from_bits(start.to_bits() + 1);
    let end = Ipv6Addr::from_bits(start.to_bits() + 2);
    let max = Ipv6Addr::from_bits(u128::MAX);
    let v6 = [
        Ipv6CityRange::new(Ipv6Addr::UNSPECIFIED, Ipv6Addr::UNSPECIFIED, 1),
        Ipv6CityRange::new(start, end, 0),
        Ipv6CityRange::new(max, max, 1),
    ];
    for only_v6 in [false, true] {
        if only_v6 {
            db.ranges.clear();
            db.range_count = 0;
        }
        let flat = db.encode_lz4_with_ipv6(&zones, &v6).unwrap();
        let (unpacked, names, ranges) = PackedIpCityDb::decode_lz4_with_ipv6(&flat).unwrap();
        assert_eq!(ranges, v6);
        let paged = PagedPackedIpCityDb::from_flat(&unpacked, 1)
            .unwrap()
            .encode_bytes_with_ipv6(&names, &ranges)
            .unwrap();
        assert!(PackedIpCityDb::decode_lz4_with_zones(&flat).is_err());
        assert!(PagedPackedIpCityDb::decode_bytes_with_zones(&paged).is_err());
        let path = unique_path("ipv6-paged.bin");
        fs::write(&path, &paged).unwrap();
        // SAFETY: This test owns the file and leaves its contents unchanged until readers drop.
        let mapped = unsafe { GeoIpResolver::from_paged_packed_mmap_file(&path) }.unwrap();
        for resolver in [
            GeoIpResolver::from_flat_packed_bytes(&flat).unwrap(),
            GeoIpResolver::from_paged_packed_bytes(&paged).unwrap(),
            mapped,
        ] {
            #[cfg(feature = "parallel")]
            for n in [0, 1, 255, 256, 513] {
                let v4 = Ipv4Addr::new(1, 0, 0, 9);
                let cases: [IpAddr; 6] = [
                    start.into(),
                    v4.into(),
                    v4.to_ipv6_mapped().into(),
                    Ipv6Addr::LOCALHOST.into(),
                    end.into(),
                    max.into(),
                ];
                let ips: Vec<_> = cases.into_iter().cycle().take(n).collect();
                let fixes = resolver.lookup_ip_batch(&ips);
                let zones = resolver.lookup_ip_with_zone_batch(&ips);
                assert_eq!(fixes.len(), n);
                assert_eq!(zones.len(), n);
                for ((&ip, fix), zoned) in ips.iter().zip(fixes).zip(zones) {
                    assert_eq!(fix.unwrap(), resolver.lookup_ip(ip).unwrap());
                    assert_eq!(zoned.unwrap(), resolver.lookup_ip_with_zone(ip).unwrap());
                }
            }
            for addr in [start, middle, end] {
                let result = resolver.lookup_ip_with_zone(addr.into()).unwrap().unwrap();
                assert_eq!(result.fix.city_name.as_deref(), Some("Paris"));
                assert_eq!(result.time_zone.as_deref(), Some("Europe/Paris"));
                assert_eq!(Some(result.fix), resolver.lookup_ip(addr.into()).unwrap());
            }
            for addr in [Ipv6Addr::UNSPECIFIED, max] {
                let result = resolver.lookup_ip_with_zone(addr.into()).unwrap().unwrap();
                assert_eq!(result.fix.city_name.as_deref(), Some("Lyon"));
                assert_eq!(result.time_zone, None);
            }
            for gap in [start.to_bits() - 1, end.to_bits() + 1, 1, u128::MAX - 1] {
                assert!(
                    resolver
                        .lookup_ip(Ipv6Addr::from_bits(gap).into())
                        .unwrap()
                        .is_none()
                );
            }
            let v4 = resolver.lookup_ip([1, 0, 0, 42].into()).unwrap();
            assert_eq!(v4.is_some(), !only_v6);
            assert_eq!(
                resolver
                    .lookup_ip("::ffff:1.0.0.42".parse().unwrap())
                    .unwrap(),
                v4
            );
        }
        fs::remove_file(path).unwrap();
    }
}

#[test]
fn corrupt_legacy_ipv6_city_id_is_rejected_when_opening_any_reader() {
    let db = sample_db();
    let zones = CityTimeZones::default();
    let ranges = [Ipv6CityRange::new(
        Ipv6Addr::LOCALHOST,
        Ipv6Addr::LOCALHOST,
        0,
    )];
    let mut flat = db.encode_lz4_with_ipv6(&zones, &ranges).unwrap();
    // IP61 used the same aligned range prefix in both flat and paged packs.
    let mut paged = flat[..64].to_vec();
    paged.extend(
        PagedPackedIpCityDb::from_flat(&db, 1)
            .unwrap()
            .encode_bytes()
            .unwrap(),
    );
    assert!(GeoIpResolver::from_paged_packed_bytes(&paged).is_ok());
    for bytes in [&mut flat, &mut paged] {
        // The v1 IPv6 envelope has a 16-byte header and two 16-byte endpoints before the city ID.
        bytes[48..52].copy_from_slice(&db.city_count.to_le_bytes());
    }
    assert!(GeoIpResolver::from_flat_packed_bytes(&flat).is_err());
    assert!(GeoIpResolver::from_paged_packed_bytes(&paged).is_err());
    let path = unique_path("invalid-ipv6-city.bin");
    fs::write(&path, paged).unwrap();
    // SAFETY: The test owns the file and never changes its contents while mapped.
    assert!(unsafe { GeoIpResolver::from_paged_packed_mmap_file(&path) }.is_err());
    fs::remove_file(path).unwrap();
}

#[cfg(feature = "build")]
#[test]
fn command_line_builders_and_lookups_preserve_both_city_feeds() {
    use std::process::Command;

    let dir = unique_path("dual-stack-cli");
    fs::create_dir(&dir).unwrap();
    let run = |bin: &str, args: &[&str]| {
        let result = Command::new(bin)
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        result.stdout
    };
    fs::write(dir.join("cities.tsv"), "Dubai\t25.2\t55.3\tAE\n").unwrap();
    for (csv, json, start, end) in [
        ("v4.csv", "v4.json", "192.0.2.1", "192.0.2.3"),
        ("v6.csv", "v6.json", "2001:db8::1", "2001:db8::3"),
    ] {
        fs::write(
            dir.join(csv),
            format!("{start},{end},AE,,,Dubai,,25.2,55.3,Asia/Dubai\n"),
        )
        .unwrap();
        run(
            env!("CARGO_BIN_EXE_build_ip_city_json"),
            &[
                "--ip-city-csv",
                csv,
                "--cities-tsv",
                "cities.tsv",
                "--output-json",
                json,
            ],
        );
    }
    run(
        env!("CARGO_BIN_EXE_build_ip_city_pack"),
        &[
            "--input-json",
            "v4.json",
            "--input-json",
            "v6.json",
            "--output-lz4",
            "flat.lz4",
        ],
    );
    run(
        env!("CARGO_BIN_EXE_build_ip_city_pack_paged"),
        &["--input-lz4", "flat.lz4", "--output-bin", "paged.bin"],
    );
    for (bin, flag, file) in [
        (
            env!("CARGO_BIN_EXE_lookup_ip_city_pack"),
            "--input-lz4",
            "flat.lz4",
        ),
        (
            env!("CARGO_BIN_EXE_lookup_ip_city_pack_paged"),
            "--input-bin",
            "paged.bin",
        ),
    ] {
        for (ip, start, end) in [
            ("192.0.2.2", "192.0.2.1", "192.0.2.3"),
            ("2001:db8::2", "2001:db8::1", "2001:db8::3"),
        ] {
            let output = run(bin, &[flag, file, "--ip", ip]);
            let found: serde_json::Value = serde_json::from_slice(&output).unwrap();
            assert_eq!(found["city_id"], 0);
            assert_eq!(found["city_name"], "Dubai");
            assert_eq!(found["country_code"], "AE");
            assert_eq!(found["time_zone"], "Asia/Dubai");
            assert_eq!(found["range_start"], start);
            assert_eq!(found["range_end"], end);
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(feature = "city-install")]
#[test]
fn completed_download_replaces_database_and_removes_only_its_archive() {
    use rs_geoip::ip_city_pack::install_paged_download;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("city.bin");
    let archive = dir.path().join("city.bin.zst");
    let bytes = PagedPackedIpCityDb::from_flat(&sample_db(), 1)
        .unwrap()
        .encode_bytes()
        .unwrap();
    fs::write(&path, b"old database").unwrap();
    fs::write(&archive, zstd::encode_all(bytes.as_slice(), 1).unwrap()).unwrap();
    assert_eq!(install_paged_download(&archive).unwrap(), path);
    assert_eq!(fs::read(&path).unwrap(), bytes);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[cfg(feature = "city-install")]
#[test]
fn unsuccessful_install_keeps_download_and_old_database() {
    use rs_geoip::ip_city_pack::install_paged_download;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("city.bin");
    let archive = dir.path().join("city.bin.zst");
    let mut paged = PagedPackedIpCityDb::from_flat(&sample_db(), 1).unwrap();
    let valid = paged.encode_bytes().unwrap();
    let mut truncated = zstd::encode_all(valid.as_slice(), 1).unwrap();
    truncated.pop();
    // Valid outer pack structure, corrupt lazy city block.
    paged.city_block_payloads.fill(0);
    let corrupt_block = paged.encode_bytes().unwrap();
    fs::write(&path, &valid).unwrap();
    for bad in [
        truncated,
        b"not zstd".to_vec(),
        zstd::encode_all(b"not a database".as_slice(), 1).unwrap(),
        zstd::encode_all(corrupt_block.as_slice(), 1).unwrap(),
    ] {
        fs::write(&archive, &bad).unwrap();
        assert!(install_paged_download(&archive).is_err());
        assert_eq!(fs::read(&path).unwrap(), valid);
        assert_eq!(fs::read(&archive).unwrap(), bad);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }
}

#[cfg(feature = "city-install")]
#[test]
fn blocked_replacement_keeps_the_download_for_retry() {
    use rs_geoip::ip_city_pack::install_paged_download;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("city.bin");
    let archive = dir.path().join("city.bin.zst");
    let bytes = PagedPackedIpCityDb::from_flat(&sample_db(), 1)
        .unwrap()
        .encode_bytes()
        .unwrap();
    let compressed = zstd::encode_all(bytes.as_slice(), 1).unwrap();
    fs::write(&archive, &compressed).unwrap();
    fs::create_dir(&path).unwrap();
    assert!(install_paged_download(&archive).is_err());
    assert_eq!(fs::read(&archive).unwrap(), compressed);
    assert!(path.is_dir());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    fs::remove_dir(&path).unwrap();
    assert_eq!(install_paged_download(&archive).unwrap(), path);
    assert_eq!(fs::read(&path).unwrap(), bytes);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[cfg(all(feature = "city-install", feature = "build"))]
#[test]
fn cli_installs_download_then_runs_offline_with_only_the_bin() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("city.bin.zst");
    let paged = PagedPackedIpCityDb::from_flat(&sample_db(), 1)
        .unwrap()
        .encode_bytes()
        .unwrap();
    fs::write(&archive, zstd::encode_all(paged.as_slice(), 1).unwrap()).unwrap();
    let cli = |args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_lookup_ip_city_pack_paged"))
            .args(args)
            .current_dir(dir.path())
            .output()
            .unwrap()
    };
    let install = cli(&["--install-zst", "city.bin.zst"]);
    assert!(install.status.success(), "{:?}", install.stderr);
    let query = cli(&["--input-bin", "city.bin", "--ip", "1.0.0.42"]);
    assert!(query.status.success(), "{:?}", query.stderr);
    let found: serde_json::Value = serde_json::from_slice(&query.stdout).unwrap();
    assert_eq!(found["city_name"], "Paris");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[cfg(feature = "parallel")]
#[test]
fn paged_encoding_is_identical_across_worker_counts_and_window_boundaries() {
    let mut db = sample_db();
    db.cities = db.cities.iter().cycle().take(35).cloned().collect();
    db.city_count = 35;
    db.ranges = (0..17_417)
        .map(|i| PackedRangeRecord {
            ip_range_start: i * 3,
            ip_range_end: i * 3 + 1,
            city_id: i % 35,
        })
        .collect();
    db.range_count = 17_417;
    let v6: Vec<_> = db
        .ranges
        .iter()
        .map(|r| {
            let start = u128::from(r.ip_range_start) << 64;
            Ipv6CityRange::new(start.into(), (start + 5).into(), r.city_id)
        })
        .collect();
    let zones = CityTimeZones::from_city_names((0..35).map(|_| Some("Europe/Paris"))).unwrap();
    let encode = |threads| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
            .install(|| {
                PagedPackedIpCityDb::from_flat(&db, 2)
                    .unwrap()
                    .encode_bytes_with_ipv6(&zones, &v6)
                    .unwrap()
            })
    };
    let bytes = encode(2);
    assert_eq!(bytes, encode(1));
    let (decoded, names, ranges) = PagedPackedIpCityDb::decode_bytes_with_ipv6(&bytes).unwrap();
    assert_eq!(decoded.ranges, db.ranges);
    assert_eq!(ranges, v6);
    assert_eq!(names.get(34), Some("Europe/Paris"));
}

fn reject_inconsistent_pack(bytes: &[u8]) {
    assert!(GeoIpResolver::from_paged_packed_bytes(bytes).is_err());
    let path = unique_path("inconsistent.bin");
    fs::write(&path, bytes).unwrap();
    // SAFETY: This test owns the immutable fixture until the reader drops.
    assert!(unsafe { GeoIpResolver::from_paged_packed_mmap_file(&path) }.is_err());
    #[cfg(feature = "city-install")]
    {
        let download = path.with_extension("bin.zst");
        let compressed = zstd::encode_all(bytes, 1).unwrap();
        fs::write(&download, &compressed).unwrap();
        fs::write(&path, b"previous").unwrap();
        assert!(rs_geoip::ip_city_pack::install_paged_download(&download).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"previous");
        assert_eq!(fs::read(&download).unwrap(), compressed);
        fs::remove_file(download).unwrap();
    }
    fs::remove_file(path).unwrap();
}

#[test]
fn both_readers_and_installer_require_the_same_block_directory() {
    let paged = PagedPackedIpCityDb::from_flat(&sample_db(), 1).unwrap();
    let zones = CityTimeZones::from_city_names([Some("Europe/Paris"), None]).unwrap();
    let addr = Ipv6Addr::LOCALHOST;
    let wrapped = paged
        .encode_bytes_with_ipv6(&zones, &[Ipv6CityRange::new(addr, addr, 0)])
        .unwrap();
    for bytes in [paged.encode_bytes().unwrap(), wrapped] {
        assert!(GeoIpResolver::from_paged_packed_bytes(&bytes).is_ok());
        // The V2 header precedes two 12-byte entries, even under IP62/TZP1.
        let offset = bytes.windows(8).position(|w| w == b"SGEOPG01").unwrap() + 24;
        for field in [0, 4, 8] {
            let mut bad = bytes.clone();
            bad[offset + field] ^= 1;
            reject_inconsistent_pack(&bad);
        }
        let mut stale = bytes;
        stale[offset..offset + 24].rotate_left(12);
        reject_inconsistent_pack(&stale);
    }
}

#[test]
fn city_geometry_requires_full_blocks_before_the_remainder() {
    let mut flat = sample_db();
    flat.cities.push(flat.cities[0].clone());
    flat.city_count = 3;
    let mut paged = PagedPackedIpCityDb::from_flat(&flat, 2).unwrap();
    assert_eq!(paged.city_blocks[1].city_count, 1);
    paged.city_blocks.swap(0, 1);
    assert!(paged.validate().is_err());
    // A legacy archive has no extra directory. Both readers must still check geometry.
    reject_inconsistent_pack(&rkyv::to_bytes::<rkyv::rancor::Error>(&paged).unwrap());
    let mut exact = PagedPackedIpCityDb::from_flat(&sample_db(), 1).unwrap();
    exact.block_size = 2;
    assert!(exact.validate().is_err());
    flat.cities.clear();
    flat.ranges.clear();
    flat.range_count = 0;
    flat.city_count = 0;
    let empty = PagedPackedIpCityDb::from_flat(&flat, 2).unwrap();
    assert_eq!(empty.block_count, 0);
    assert!(empty.encode_bytes().is_ok());
}

#[test]
fn paged_resolver_preserves_decode_errors_alongside_hits_and_gaps() {
    let mut paged = PagedPackedIpCityDb::from_flat(&sample_db(), 1).unwrap();
    paged.city_blocks[1].compressed_len -= 1;
    let bytes = paged.encode_bytes().unwrap();
    let path = unique_path("bad-block.bin");
    fs::write(&path, &bytes).unwrap();
    let ips: [IpAddr; 3] = [
        [1, 0, 0, 2].into(),
        [1, 0, 2, 2].into(),
        [1, 0, 1, 2].into(),
    ];
    for resolver in [
        GeoIpResolver::from_paged_packed_bytes(&bytes).unwrap(),
        // SAFETY: The fixture remains unchanged until both resolvers drop.
        unsafe { GeoIpResolver::from_paged_packed_mmap_file(&path) }.unwrap(),
    ] {
        assert!(resolver.lookup_ip(ips[0]).unwrap().is_some());
        assert!(resolver.lookup_ip(ips[1]).unwrap().is_none());
        assert!(matches!(
            resolver.lookup_ip(ips[2]),
            Err(GeoIpError::PackedIp(_))
        ));
        #[cfg(feature = "parallel")]
        {
            let jobs = ips.repeat(128);
            let fixes = resolver.lookup_ip_batch(&jobs);
            let zoned = resolver.lookup_ip_with_zone_batch(&jobs);
            for i in 0..jobs.len() {
                assert_eq!(fixes[i].is_err(), i % 3 == 2);
                assert_eq!(zoned[i].is_err(), i % 3 == 2);
                assert_eq!(matches!(fixes[i], Ok(None)), i % 3 == 1);
                assert_eq!(matches!(zoned[i], Ok(None)), i % 3 == 1);
            }
        }
    }
    fs::remove_file(path).unwrap();
}
