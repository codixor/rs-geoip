//! Opt-in verification against a prior data release. Both input files must stay
//! immutable for the duration of the test.
#![cfg(all(feature = "city", not(target_arch = "wasm32")))]
#![allow(unsafe_code)]
use rs_geoip::ip_city_pack::{MmapPagedPackedIpCityLookup, PagedPackedIpCityDb};
use std::{env, fs, net::IpAddr, path::Path};

fn check_family(
    ranges: impl Iterator<Item = (u128, u128, u32)>,
    address: impl Fn(u128) -> IpAddr,
    max: u128,
    old: &MmapPagedPackedIpCityLookup,
    new: &MmapPagedPackedIpCityLookup,
) -> (u64, u64) {
    let mut cursor = Some(0u128);
    let (mut hits, mut misses) = (0, 0);
    let mut check_gap = |lo, hi| {
        for n in [lo, hi] {
            let ip = address(n);
            assert!(
                old.find_ip(ip).is_none() && new.find_ip(ip).is_none(),
                "gap at {ip}"
            );
            misses += 1;
            if lo == hi {
                break;
            }
        }
    };
    for (lo, hi, city) in ranges {
        let next = cursor.unwrap();
        if next < lo {
            check_gap(next, lo - 1);
        }
        let mut last = None;
        for n in [lo, lo + (hi - lo) / 2, hi] {
            if last == Some(n) {
                continue;
            }
            last = Some(n);
            let ip = address(n);
            let a = old.find_ip(ip).unwrap();
            let b = new.find_ip(ip).unwrap();
            for hit in [&a, &b] {
                assert_eq!(
                    (hit.range_start, hit.range_end, hit.city_id),
                    (address(lo), address(hi), city),
                    "{ip}"
                );
            }
            assert_eq!(a.city(), b.city(), "{ip}");
            hits += 1;
        }
        cursor = hi.checked_add(1);
    }
    if let Some(next) = cursor.filter(|&n| n <= max) {
        check_gap(next, max);
    }
    (hits, misses)
}

#[test]
#[ignore = "requires immutable release and candidate packs via RS_GEOIP_BASELINE and RS_GEOIP_CANDIDATE"]
fn all_paged_ranges_cities_and_zones_match() {
    let baseline = env::var_os("RS_GEOIP_BASELINE").unwrap();
    let candidate = env::var_os("RS_GEOIP_CANDIDATE").unwrap();
    let decode =
        |p: &Path| PagedPackedIpCityDb::decode_bytes_with_ipv6(&fs::read(p).unwrap()).unwrap();
    let (a, az, a6) = decode(baseline.as_ref());
    let (b, bz, b6) = decode(candidate.as_ref());
    assert_eq!(a.ranges.as_slice(), b.ranges.as_slice());
    assert_eq!(a6.as_slice(), b6.as_slice());
    assert_eq!(a.block_size, b.block_size);
    assert_eq!(a.city_count, b.city_count);
    assert_eq!(a.city_blocks, b.city_blocks);
    assert_eq!(a.city_block_payloads, b.city_block_payloads);
    drop((b, b6));

    // SAFETY: the opt-in test requires both inputs to remain immutable.
    let old = unsafe { MmapPagedPackedIpCityLookup::from_mmap_file(baseline) }.unwrap();
    // SAFETY: same requirement as the baseline file.
    let new = unsafe { MmapPagedPackedIpCityLookup::from_mmap_file(candidate) }.unwrap();
    let mut zoned = 0;
    for id in 0..a.city_count {
        let expected = az.get(id);
        assert_eq!(expected, bz.get(id));
        assert_eq!(expected, old.time_zones().get(id));
        assert_eq!(expected, new.time_zones().get(id));
        zoned += u32::from(expected.is_some());
    }
    let v4 = check_family(
        a.ranges
            .iter()
            .map(|r| (r.ip_range_start.into(), r.ip_range_end.into(), r.city_id)),
        |n| IpAddr::V4(u32::try_from(n).unwrap().into()),
        u32::MAX.into(),
        &old,
        &new,
    );
    let v6 = check_family(
        a6.iter()
            .map(|r| (r.start().to_bits(), r.end().to_bits(), r.city_id())),
        |n| IpAddr::V6(n.into()),
        u128::MAX,
        &old,
        &new,
    );
    println!(
        "IPv4 {} ranges: {} hits, {} misses; IPv6 {} ranges: {} hits, {} misses; {zoned}/{} cities with matching time zones",
        a.range_count,
        v4.0,
        v4.1,
        a6.len(),
        v6.0,
        v6.1,
        a.city_count
    );
}
