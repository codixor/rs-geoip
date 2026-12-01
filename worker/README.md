# Daily city database refresh

When deployed, Cloudflare runs the Rust Worker at **12:15 UTC (16:15 in Dubai)** every day.
It reads the upstream GitHub release metadata for the DB-IP City Lite IPv4 and
IPv6 CSVs and compares their SHA-256 digests with the last completed check
on the repository's `geoip-data-state` branch. An unchanged pair uses no
GitHub runner. A changed pair dispatches `city-data.yml` on `main`, unless a
matching job is already running. A failed build can retry on the next check.

The dispatch-only workflow verifies both downloads, streams the CSVs into the
Rust builder, refreshes GeoNames, and fills missing time zones using the pinned
2026f boundary data. GeoNames alone does not trigger a rebuild. All source rows
must have coordinates, both address families must be populated and every city
must have a recognized time zone. The builder compares the entire decoded IP62
index, city blocks and zone assignments and verifies the Zstandard round trip.

The release gate uses decimal bytes. An archive **strictly below 30,000,000
bytes** can publish. An oversized candidate or a byte-identical installed
database leaves the existing release in place. The workflow records either
decision to avoid paying for another build of the same input. It serializes
publication, rechecks the live IP inputs, uploads to a draft first, verifies the
published archive digest, and then writes the state file. Data tags start with
`city-ip62-`, keep the crates.io release unchanged, and do not take over GitHub's
Latest release. The state file's `tag` identifies the current accepted data
release even when the newest source pair exceeded the cap.

The distributed database is `ip-city-packed-paged.bin.zst`. The manifest
includes both its download size/hash and the installed `.bin` size/hash. The
application installs the file after download using the `city-install` feature.
The Worker does not modify databases on users' devices.

## Local checks

From this directory, with Rust 1.100, wasm-pack 0.15, Node and npm installed:

```sh
wasm-pack build --target web --release --no-opt -- --locked
node --test check.test.mjs
npx --yes wrangler@4.170.0 deploy --dry-run --outdir ../target/city-worker-bundle
python -m unittest discover -s ../scripts/city-refresh -p "test_*.py"
```

For the small end-to-end check, use the Python environment with the pinned
requirements and set `CITY_REFRESH_BINARIES` to the directory containing
`build_ip_city_pack`, `rs-geoip-city-refresh` and the `city-install`-enabled
`lookup_ip_city_pack_paged`. The same unittest command then builds a two-range
fixture, fills a missing time zone, installs its archive, and checks both IP families.

To rebuild from source locally, set `IPV4` and `IPV6` to the respective
64-character upstream SHA-256 values, and choose an empty work directory.
Use Python 3.12 in a virtual environment with the pinned requirements and
the two release build commands in the workflow. Run `refresh.py fetch WORK`,
then `build.py WORK CARGO_TARGET_DIR/release` from `scripts/city-refresh`
with the work and binary paths made absolute. `WORK/out` contains the verified
raw and compressed database. The publish step is separate.

## Activation

First make the IP62 reader available to consumers and land the data workflow and
its build tools on `main`. Deploy from this directory to the intended Cloudflare
account and bind the Worker secret `GITHUB_DISPATCH_TOKEN` from the release
secret store. Scope it to `codixor/rs-geoip` with Actions read/write for dispatch
and Contents read for the receipt. The repository workflow uses its own job
token for data releases and state writes. The Worker needs no public HTTP route,
storage binding or GitHub release-write permission. Before the first receipt exists, the Worker compares the feeds to the
[published December 1 source manifest](https://github.com/codixor/rs-geoip/releases/download/city-packs-2026-12-01-r2/city-pack-manifest.json).
Matching inputs on first deployment consume zero CI runs.
