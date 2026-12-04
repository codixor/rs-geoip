#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUTPUT_BIN="${1:?expected a paged city pack}"
CARGO="${CARGO:-cargo}"
: "${CITY_EVIDENCE_BIN:?set the rs-boundaries city_evidence executable}"
: "${BOUNDARY_PACK:?set the reviewed world pack}"
report="$OUTPUT_BIN.review.jsonl"
tmp=$(mktemp "$report.XXXXXX")
trap 'rm -f -- "$tmp"' EXIT
args=("$OUTPUT_BIN")
if [[ -n "${ZONE_CHANGES:-}" ]]; then args+=("$ZONE_CHANGES"); fi
"$CITY_EVIDENCE_BIN" "$BOUNDARY_PACK" "$OUTPUT_BIN" |
  "$CARGO" run --locked --manifest-path "$ROOT/Cargo.toml" --features city-review \
    --bin audit_ip_city_pack -- "${args[@]}" > "$tmp"
mv -- "$tmp" "$report"
