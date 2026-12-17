# rs-geoip

Look up the country of an IPv4 or IPv6 address offline. The default reader uses only the Rust standard library. It loads and validates the table once, then searches immutable arrays without allocating or locking. Missing ranges return `None`. An IPv4-mapped IPv6 address uses the IPv4 table. Version 0.6.2 requires Rust 1.100 or newer.
[crates.io](https://crates.io/crates/rs-geoip/0.6.2) · [API reference](https://docs.rs/rs-geoip/0.6.2/rs_geoip/)

## Build a country database

The crate ships without a database. Install the CLI to create `country.bin` and check it before loading it in your application.

```sh
cargo install rs-geoip --version 0.6.2 --locked --features build --bin rs-geo-country-build
```

Download the numeric IPv4 and IPv6 CSVs and build the database locally. The default source prioritizes the end user's country. Its maintainers publish daily updates. [Dataset and licence](https://github.com/sapics/ip-location-db#country)

```sh
base=https://github.com/sapics/ip-location-db/releases/download/latest
curl -fL "$base/user-country-ipv4-num.csv" -o ipv4.csv
curl -fL "$base/user-country-ipv6-num.csv" -o ipv6.csv
rs-geo-country-build --ipv4 ipv4.csv --ipv6 ipv6.csv \
  --label "user-country PDDL-1.0" --out country.bin
rs-geo-country-build check country.bin
```

For repeated updates, run the following script from an `rs-geoip` checkout with the builder on your `PATH`. It downloads both inputs, prints their SHA-256 digests and the output digest, and checks the new database before installing it. The updater expects records in both feeds. For an intentionally IPv4-only table, pass an empty IPv6 CSV to the builder directly. [Update script](https://github.com/codixor/rs-geoip/blob/main/scripts/update-country-db.sh)

```sh
bash scripts/update-country-db.sh \
  "$base/user-country-ipv4-num.csv" "$base/user-country-ipv6-num.csv" country.bin
```

## Look up an address

```toml
[dependencies]
rs-geoip = "0.6.2"
```

```rust
use rs_geoip::country::CountryDb;
use std::net::IpAddr;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let db = CountryDb::from_file("country.bin")?;
    let ip: IpAddr = "1.1.1.1".parse()?;
    if let Some(country) = db.lookup(ip) {
        println!("{}", country.as_str());
    }
    Ok(())
}
```

`CountryDb::from_bytes` also accepts a database loaded by your application. `db.info()` reports its label, build time and range counts. Load a replacement to pick up new data. Country estimates can be inaccurate, particularly on VPNs and mobile networks.

Paged readers verify the fast directory against the archived blocks and
require full blocks except for the final remainder. The installer applies
these checks before replacing an existing pack. Use the `GeoIpResolver`
methods to distinguish a missing address from a block decode failure.
The lower-level `find_ip` helpers retain their Option-only API.

## Optional parallel processing

Enable `parallel` to use Rayon. `CountryDb::lookup_batch(&ips)` preserves
order, misses and IPv4-mapped IPv6 handling. With `city`, use
`GeoIpResolver::lookup_ip_batch(&ips)` or `lookup_ip_with_zone_batch(&ips)`
for a result per address, including any per-address errors. Batches below
2,048 country or 256 city addresses run serially. The default country reader
remains dependency-free.

With `build,parallel`, large country tables use parallel sorting. City packs
encode LZ4 blocks and compact IPv4 and IPv6 index pages in windows of up to
16 blocks, then assign offsets in order. Single-address APIs and pack formats
are unchanged. Use `RAYON_NUM_THREADS` to cap workers. Benchmark local
workloads before enabling parallel lookups on a shared paged cache.

Run `cargo bench --features city,parallel --bench parallel` for the generated
dual-stack workload. Encoding compares one worker with the current pool.

## C2 country database validation

On 26 November 2026, the published 0.2.0 builder rebuilt `country.bin` from the two `user-country` numeric CSVs used in C2. The CLI's `check` command reopened the file and reported **253 country codes**. The file measured **13,352,522 bytes**. [Original C2 build and input SHA-256 digests](https://github.com/codixor/rs-geoip/pull/3)

| Address family | Source rows | Ranges in `country.bin` | Sampled lookups matching the CSV |
| --- | ---: | ---: | ---: |
| IPv4 | 303,665 | 303,665 | 500 / 500 |
| IPv6 | 295,681 | 295,681 | 500 / 500 |

These inputs already had adjacent same-country ranges merged. The check used the published reader and sampled range starts, ends and interior addresses. Future daily datasets can have different counts. The binary header includes the build time, so a rebuild can have a different checksum even with identical CSVs.

## City lookup and migration

If you used the former `rs-geo-ip` workspace crate, change the dependency to `rs-geoip`, the Rust import to `rs_geoip`, and enable `city`.

```toml
[dependencies]
rs-geoip = { version = "0.6.2", default-features = false, features = ["city"] }
```

`GeoIpResolver::from_flat_packed_file` opens a compressed flat pack. `GeoIpResolver::from_paged_packed_file` opens a paged pack and decodes city blocks on demand. Both readers support IPv4 and IPv6. IPv4-mapped IPv6 clients use the IPv4 table and return IPv4 range bounds, just as in the country reader. The [December city snapshot](https://github.com/codixor/rs-geoip/releases/tag/v0.6.2) provides the compact paged download, checksums and data notice. The [December 1 data release](https://github.com/codixor/rs-geoip/releases/tag/city-packs-2026-12-01-r2) also provides the same snapshot in the flat format. The optional `builtin` feature can embed `ip-city-packed.lz4` and `ip-city-packed-paged.bin` when present in the crate's source directory at build time. A missing pack yields `GeoIpError::BuiltinPackUnavailable` when its resolver is requested.

Use `resolver.lookup_ip_with_zone(ip)?` to read the same approximate `GeoFix`
and a source-supplied `Option<String>` time-zone ID such as `Asia/Dubai`.
The importer accepts a named `timezone` or `time_zone` column and an optional
tenth column in the supported headerless city CSV. A pack without zone metadata still returns the matched city.
A missing range returns
no city match. Resolve zone names against your application's IANA database.

### Build a city pack for both address families

From a source checkout, import the IPv4 and IPv6 city CSVs separately with
`build_ip_city_json`. Give both resulting files to the flat pack builder. One
mixed-family JSON input or a single-family input works too. Pass `--input-json -` to stream JSON lines on standard input. Each family's ranges
must be sorted and non-overlapping across inputs. For example:

```sh
cargo run --features city,build --bin build_ip_city_pack -- \
  --input-json city-v4.json --input-json city-v6.json --output-lz4 city.lz4
cargo run --features city,build --bin build_ip_city_pack_paged -- \
  --input-lz4 city.lz4 --output-bin city.paged.bin
cargo run --features city,build --bin lookup_ip_city_pack_paged -- \
  --input-bin city.paged.bin --ip 2001:db8::1
```

Replace the documentation address with one covered by your data. Both
`lookup_ip` and `lookup_ip_with_zone` search the supplied address family.
IPv4 and IPv6 ranges share city IDs and time zones. The dual-stack paged builder
writes the IP62 format. It stores exact inclusive endpoints in pages of up to
1,024 ranges per address family. The mmap reader validates the pages at open,
then searches a mapped directory and caches up to 32 decoded range pages.
The owned reader expands both indexes in memory. Both readers accept older
paged packs (including IPv4-only files). IP62 files require the updated reader.
The flat format is unchanged. To convert a flat pack in code, pair
`decode_lz4_with_ipv6` with `encode_bytes_with_ipv6`.

Using the [December 2026 city-pack refresh](https://github.com/codixor/rs-geoip/releases/tag/city-packs-2026-12-01-r2)
as input, the builder produces a 32,171,364-byte IP62 file from the same
3,596,612 IPv4 and 3,920,416 IPv6 ranges as the 202,000,996-byte IP61 file.
To verify a rebuild, set `RS_GEOIP_BASELINE` and `RS_GEOIP_CANDIDATE` to the
two immutable paged files and run
`cargo test --release --features city --test paged_pack_parity -- --ignored --nocapture`.

The city data workflow accepts updated upstream IPv4 and IPv6 digests and builds a pack when the inputs change.

### Install a downloaded city pack

Finish downloading the release archive into the application's database directory
and verify its release checksum. Pass that app-owned download to the installer:

```sh
cargo install rs-geoip --version 0.6.2 --locked --features city-install,build --bin lookup_ip_city_pack_paged
lookup_ip_city_pack_paged --install-zst ip-city-packed-paged.bin.zst
```

The installer streams into a temporary file beside the archive, checks the
indexes and every city block, and atomically installs `ip-city-packed-paged.bin`.
It then deletes the consumed `.zst`. A failed decode or replacement preserves
the previous database and the download. Subsequent offline lookups use
`--input-bin ip-city-packed-paged.bin --ip <address>`. Rust applications can call
`rs_geoip::ip_city_pack::install_paged_download(path)` in their download-completion
handler. The compact December pack occupies 32,171,364 bytes after installation.

| Feature | Enables |
| --- | --- |
| `country` (default) | IPv4 and IPv6 country reader |
| `city` | Flat and paged city lookups, plus the native file APIs |
| `city-install` | Install completed native `.bin.zst` downloads and remove the archive after validation |
| `builtin` | City lookup with optional local packs embedded at compile time |
| `build` | Country builder with `country`, local city tools with `city` |
| `native-tools` | City tools with HTTP input support and the city benchmark |

The crate contains source code only. The code is available under MIT or Apache-2.0. Country and city datasets have their own terms. [Data licences](https://github.com/codixor/rs-geoip/blob/main/LICENSE-DATA.md)

## Optional country and clock review

The `city-review` feature adds offline review tools. Ordinary city lookup, the country-only dependency tree and IP62 bytes remain unchanged. A country match alone cannot validate a city, time zone or individual IP location.

Build the companion rs-boundaries checkout with `cargo build --features geoip --example city_evidence`. Select its reviewed full world pack. From this repository run

```sh
export CITY_EVIDENCE_BIN=/path/to/rs-boundaries/target/debug/examples/city_evidence
export BOUNDARY_PACK=/path/to/boundaries.bin
export ZONE_CHANGES=/path/to/zone-changes.tsv.gz
bash scripts/audit-city.sh ip-city-packed-paged.bin
```

These variables also opt the local artifact builder and the dual-stack refresh into review. The refresh uses its own zone log and screens flagged localities against its GeoNames cities500 input. This extra report lists same-country name candidates, the nearest distance and administrative code where available. Ten kilometres is a review threshold. Homonyms, different spellings and missing settlements need human judgement. Both reports stay outside the distributed pack. The hosted publisher remains unchanged until a reviewed boundary tool and pack are provisioned.

The evidence producer emits an ordered row for each city using either address family. Use a trusted producer and verified boundary file. The audit checks the city hash, row order, count, zone changes and consistency of each status. It writes a sparse `.review.jsonl` with input hashes, reasons and a completion record. Consumers must check successful exit, completion and matching hashes. Supply only the complete zone log from the same build. Omit it for unknown provenance. The December log is hash-pinned. Pre-existing means present before enrichment and conveys no independent accuracy guarantee. A coordinate-derived clock cannot corroborate that coordinate.

The [December replay](https://github.com/codixor/rs-boundaries/actions/runs/47377393677) found 562,479 agreements, 46 policy cases, 38 other conflicts and four empty points. The 103 flagged records include 15 agreements with station or ocean clock concerns. Reasons overlap. Thirteen known locality concerns are bound to this snapshot, including offshore Poland and the apparent London/Madison swap. Neither a conflicting polygon nor a plausible alternative city establishes where an address range belongs. No production correction is approved.

### Reviewed corrections

Load an operator-reviewed JSON `review::CorrectionBook` and call `ReviewedLookup::open` with the paged bytes, the book and a trusted point-to-IANA-zone resolver. The current book is intentionally empty.

```json
{"version":1,"pack_sha256":"55cb01e34f6ec7bc2903fe87e7f881d494373fc4a99604650d1805f20b2ef290","rules":[]}
```

Each rule requires exact inclusive IP endpoints, the original city, country, coordinates and clock, replacement city/country/coordinates, region evidence and a documented source supporting that interval. The original compact pack omits region. Review the source feed before approval. The caller authenticates the book and verifies the evidence. The resolver receives the new point and country and must return None on uncertainty. The overlay refuses stale, duplicate, partial or unresolved rules as a unit. Lookup returns the original alongside any corrected record and reasons. No writes are made to the pack. Ask users to confirm the locality, clock and authority when they matter.

### Measurements

On the linked Rust 1.100 Linux x64 run, Criterion sampled 2,048 IPv4 range midpoints with 10 samples per benchmark. Hot paged lookup averaged about 92 ns per address. The optional owned review result with an empty book took about 280 ns. It copies city, country and zone strings. The mmap path took about 31 µs per address on this workload. Paged open plus one lookup took 294 ms. These are host-specific estimates. The MMDB comparator used DB-IP City Lite December 2026 and the flat comparator used the earlier December r2 pack. Their datasets and formats differ. The compact dual-stack pack stays 32,171,364 bytes and its Zstandard download stays 25,329,544 bytes.

The regression fixture adapts IP Geolocation by [DB-IP](https://db-ip.com/) and [GeoNames](https://www.geonames.org/) under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/), with [December zone enrichment](https://github.com/codixor/rs-geoip/releases/tag/v0.6.2). Old and reviewed boundary identifiers include © OpenStreetMap contributors under [ODbL](https://opendatacommons.org/licenses/odbl/1-0/). Retain the [boundary data credits](https://github.com/codixor/rs-boundaries/blob/9b3eeae13ec1e61d80918b0fc2c051a1f517373c/DATA-NOTICE.md) when redistributing.
