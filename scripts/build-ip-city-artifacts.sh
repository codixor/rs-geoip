#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
INPUT_JSON="${1:-$ROOT/ip-city-merged.json}"
OUTPUT_LZ4="${2:-$ROOT/ip-city-packed.lz4}"
OUTPUT_BIN="${3:-$ROOT/ip-city-packed-paged.bin}"
BLOCK_SIZE="${BLOCK_SIZE:-256}"
CARGO="${CARGO:-cargo}"

"$CARGO" run --manifest-path "$ROOT/Cargo.toml" --features city,build \
  --bin build_ip_city_pack -- \
  --input-json "$INPUT_JSON" \
  --output-lz4 "$OUTPUT_LZ4"

"$CARGO" run --manifest-path "$ROOT/Cargo.toml" --features city,build \
  --bin build_ip_city_pack_paged -- \
  --input-lz4 "$OUTPUT_LZ4" \
  --output-bin "$OUTPUT_BIN" \
  --block-size "$BLOCK_SIZE"

# Optional independent geography review. Install only a complete report.
if [[ -n "${CITY_EVIDENCE_BIN:-}${BOUNDARY_PACK:-}${ZONE_CHANGES:-}" ]]; then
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
fi
