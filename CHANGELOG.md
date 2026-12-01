# Changelog

## 0.5.0

- Build compact IP62 city packs for IPv4 and IPv6 while retaining support for earlier paged formats.
- Install a completed Zstandard download with the native `city-install` feature. The installer validates the pack, atomically replaces the database and removes the archive on success.
- Distribute the December 1 city snapshot as a 25,329,544-byte download. The installed database is 32,171,364 bytes.

## 0.4.0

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
