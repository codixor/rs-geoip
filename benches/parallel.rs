use rs_geoip::{
    GeoIpResolver,
    ip_city_pack::{
        CityTimeZones, Ipv6CityRange, PACKED_IP_CITY_DB_VERSION, PackedCityRecord, PackedIpCityDb,
        PackedRangeRecord, PagedPackedIpCityDb,
    },
};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

// Report medians for warmed, equally sized batches. No machine-specific speed assertion.
fn measure<T>(label: &str, mut run: impl FnMut() -> T) {
    use std::{hint::black_box, time::Instant};
    black_box(run());
    let mut samples = [0; 11];
    for sample in &mut samples {
        let start = Instant::now();
        black_box(run());
        *sample = start.elapsed().as_micros();
    }
    samples.sort_unstable();
    println!("{label}: {} us/batch (median of 11)", samples[5]);
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    const COUNT: u32 = 32_768;
    let flat = PackedIpCityDb {
        version: PACKED_IP_CITY_DB_VERSION,
        city_count: 2048,
        range_count: COUNT,
        cities: (0..2048)
            .map(|i| PackedCityRecord {
                city_name: format!("City {i}"),
                country_code: "AE".into(),
                latitude: 25.2,
                longitude: 55.27,
            })
            .collect(),
        ranges: (0..COUNT)
            .map(|i| PackedRangeRecord {
                ip_range_start: i * 4,
                ip_range_end: i * 4 + 2,
                city_id: i % 2048,
            })
            .collect(),
    };
    let zones = CityTimeZones::from_city_names((0..2048).map(|_| Some("Asia/Dubai")))?;
    let v6: Vec<_> = (0..COUNT)
        .map(|i| {
            let first = (u128::from(i) + 1) << 64;
            Ipv6CityRange::new(first.into(), (first + 99).into(), i % 2048)
        })
        .collect();
    let encode = || PagedPackedIpCityDb::from_flat(&flat, 64)?.encode_bytes_with_ipv6(&zones, &v6);
    let packed = encode()?;
    let resolver = GeoIpResolver::from_paged_packed_bytes(&packed)?;
    let ips: Vec<IpAddr> = (0..COUNT)
        .map(|i| {
            if i % 2 == 0 {
                Ipv4Addr::from(i * 4).into()
            } else {
                Ipv6Addr::from((u128::from(i) + 1) << 64).into()
            }
        })
        .collect();
    let serial = || {
        ips.iter()
            .map(|&ip| resolver.lookup_ip_with_zone(ip))
            .collect::<Vec<_>>()
    };
    let batch = || resolver.lookup_ip_with_zone_batch(&ips);
    for (a, b) in serial().into_iter().zip(batch()) {
        assert_eq!(a?, b?);
    }
    let one = rayon::ThreadPoolBuilder::new().num_threads(1).build()?;
    assert_eq!(one.install(encode)?, packed);
    measure("65,536 ranges encode one worker", || {
        one.install(encode).expect("encode")
    });
    measure("65,536 ranges encode current pool", || {
        encode().expect("encode")
    });
    measure("32,768 paged city + zone serial", serial);
    measure("32,768 paged city + zone batch", batch);
    Ok(())
}
