# Changelog

## 0.6.3

- Reject inconsistent paged directories and block layouts before installation or lookup. Existing valid city packs remain compatible.
- Report lazy decode failures through the resolver and its ordered batches. Coordinate cold reads by cache entry and retry failed loads.
- Require rs-mmap 0.4.2 and refresh the optional native tooling lockfiles. The December city snapshot is unchanged.

## 0.6.2

- Enable `parallel` for ordered country, city and time-zone batches and bounded Rayon pack building. The default country reader remains dependency-free.
- Explicitly unlock the downloaded archive on installer exit so an immediate retry can proceed even when another process inherited a file descriptor.
- Refresh Serde and serde_json. Keep the compact pack format and the existing December city snapshot.

## 0.6.1

- Resolve IPv4-mapped IPv6 city queries through the IPv4 ranges in flat, paged and memory-mapped readers. Existing packs need no rebuild.

## 0.6.0

- Add optional `city-review` for comparing IPv4 and IPv6 city records with independent country boundaries. Audit reports preserve provider labels, clock provenance and input hashes.
- Screen flagged localities against GeoNames during an opted-in refresh. Apply reviewed corrections only to exact intervals in the matching snapshot, retaining the original record and resolving the replacement clock.
- Include regression tests for all 99 historical country comparisons. No provider overrides ship enabled.
- Keep the existing compact city format, country-only defaults and December city snapshot. Existing installations can reuse their files.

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
