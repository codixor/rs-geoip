# Changelog

## Unreleased

- Build and query IPv4 and IPv6 city ranges in flat, paged, and mapped packs.
  Both families share city coordinates and optional time zones. Older IPv4-only
  packs remain readable.

## 0.3.0

- City packs preserve optional source time zones in flat, paged and mmap lookups.
- `GeoIpResolver::lookup_ip_with_zone` returns the location and its optional zone. Older city packs remain readable.

## 0.2.0

- The standalone package is named `rs-geoip`. Rust code imports it as `rs_geoip`.
- The default `country` feature adds dependency-free IPv4 and IPv6 lookups,
  including IPv4-mapped IPv6 addresses. The `build` feature adds
  `rs-geo-country-build` to create and check local databases.
- **Breaking change.** Enable `city` for the existing packed readers and geolocation API.
  Local city pack embedding also requires `builtin`. Absent packs return
  `GeoIpError::BuiltinPackUnavailable`.
- City imports take an explicit `--ip-city-csv` source. The crate ships source code only.
