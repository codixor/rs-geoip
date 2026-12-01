# Dataset licences

The Git repository and crates.io package contain source only. City packs distributed as GitHub release assets have separate data licences. MIT and Apache-2.0 cover the crate's code. Data you fetch or build has separate terms.

## Country

The recommended country table uses the two numeric CSVs from `sapics/ip-location-db`'s `user-country` dataset. On 26 November 2026, the publisher listed the compiled dataset under the Open Data Commons Public Domain Dedication and License 1.0 and described its focus as the end user's country. The publisher identifies regional registry statistics, routing archives and operator geofeeds among its inputs. [Publisher's dataset description](https://github.com/sapics/ip-location-db#original-databases-update-daily) · [PDDL 1.0](https://opendatacommons.org/licenses/pddl/1-0/)

The builder also accepts other sources with the same CSV layout. Set a label identifying the dataset you used. Each source's licence applies to data built from it.

## Published city packs

The 0.5.0 compact city pack preserves the December 1 enriched snapshot. The boundary-derived compilation is available under ODbL 1.0. Its source data retain their respective licences. The release supplies the attribution notice, machine-readable time-zone changes and overlap decisions. [0.5.0 data notice](https://github.com/codixor/rs-geoip/releases/download/v0.5.0/DATA-NOTICE.txt)

The 0.4.0 city release uses [IP to City Lite by DB-IP](https://db-ip.com/db/download/ip-to-city-lite),
in the [sapics CSV layout](https://github.com/sapics/ip-location-db#city), and the
[GeoNames cities500 geographical database](https://download.geonames.org/export/dump/).
The derived packs are distributed under [Creative Commons Attribution 4.0 International](https://creativecommons.org/licenses/by/4.0/).
Credit DB-IP and GeoNames when sharing or using the data. DB-IP asks web applications to
link to [IP Geolocation by DB-IP](https://db-ip.com) on pages that display or use its results.
The release data notice identifies the source snapshots, checksums, transformations and coverage.

The pack retains the approximate DB-IP coordinates. For a missing time zone, the converter
matches GeoNames by country and normalized city name (including its ASCII spelling). It
uses a zone only when candidates within 10 km agree. Other zones remain absent. City fixes
are approximate. Records without coordinates are skipped.

From a source checkout, use Python 3 and the compiled Rust builder with a binary-safe pipe:

```sh
python3 scripts/dbip-city-json.py --geonames cities500.zip dbip-city-ipv4.csv.gz dbip-city-ipv6.csv.gz |
  build_ip_city_pack --input-json - --output-lz4 ip-city-packed.lz4
build_ip_city_pack_paged --input-lz4 ip-city-packed.lz4 --output-bin ip-city-packed-paged.bin
```

## Other city inputs

The city tools can build local packs from GeoLite2-derived city CSVs. Anyone who builds, embeds or distributes such a pack is responsible for complying with the applicable GeoLite2 terms and the licences of any other inputs they use. [MaxMind GeoLite2 licence](https://www.maxmind.com/en/geolite2/eula) · [Upstream city sources](https://github.com/sapics/ip-location-db#city)
