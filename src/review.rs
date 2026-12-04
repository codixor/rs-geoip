//! Optional, non-destructive review of approximate city coordinates.
//! Rules apply to one verified pack and one exact address interval. A new
//! snapshot requires fresh review, even if its numeric city IDs happen to match.
use crate::ip_city_pack::PagedPackedIpCityLookup;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, net::IpAddr};

/// Original or reviewed geographic evidence. Zone provenance is kept separately.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Location {
    pub city: String,
    pub country: String,
    pub latitude: f64,
    pub longitude: f64,
    pub zone: Option<String>,
}

/// One reviewed change. A zone cannot be copied from an old coordinate.
/// The resolver must independently determine it for the proposed point.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Correction {
    pub start: IpAddr,
    pub end: IpAddr,
    pub original: Location,
    pub city: String,
    pub country: String,
    pub latitude: f64,
    pub longitude: f64,
    /// Verified administrative region or a documented reason it is inapplicable.
    /// The compact input pack has no region field, so this must be reviewed externally.
    pub region_evidence: String,
    /// Source and rationale supporting the country and locality for this interval.
    pub evidence: String,
}

/// Versioned JSON sidecar. The SHA-256 covers the complete paged file.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CorrectionBook {
    pub version: u32,
    pub pack_sha256: String,
    pub rules: Vec<Correction>,
}

/// A reviewed result never discards the provider's evidence.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ReviewedLocation {
    pub original: Location,
    pub corrected: Option<Location>,
    pub region_evidence: Option<String>,
    pub evidence: Option<String>,
}

/// Errors are deliberately independent of input values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ReviewError {
    #[error("unsupported correction schema or stale pack")]
    Snapshot,
    #[error("invalid, duplicate or stale correction")]
    Rule,
    #[error("corrected point needs an independently resolved time zone")]
    Zone,
}

/// Opt-in overlay. Normal lookup and pack bytes stay unchanged.
pub struct ReviewedLookup {
    lookup: PagedPackedIpCityLookup,
    corrections: BTreeMap<IpAddr, (Location, String, String)>,
}

/// Compute the revision used by evidence streams and correction books.
#[must_use]
pub fn fingerprint(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut s, b| {
            use std::fmt::Write;
            write!(s, "{b:02x}").unwrap();
            s
        })
}

impl Location {
    fn at(lookup: &PagedPackedIpCityLookup, ip: IpAddr) -> Option<(IpAddr, IpAddr, Self)> {
        let hit = lookup.find_ip(ip)?;
        let city = hit.city();
        Some((
            hit.range_start,
            hit.range_end,
            Self {
                city: city.city_name.clone(),
                country: city.country_code.clone(),
                latitude: city.latitude,
                longitude: city.longitude,
                zone: lookup.time_zones().get(hit.city_id).map(str::to_owned),
            },
        ))
    }
}

impl ReviewedLookup {
    /// Validate the whole book before making any changes visible. Supply a
    /// trusted resolver for the corrected point (including station policy).
    /// Return None for unknown, ambiguous or unverified clocks.
    ///
    /// # Errors
    /// Rejects invalid packs, stale rules and unresolved replacement zones.
    pub fn open(
        bytes: &[u8],
        book: &CorrectionBook,
        mut zone_at: impl FnMut(f64, f64, &str) -> Option<String>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        if book.version != 1 || book.pack_sha256 != fingerprint(bytes) {
            return Err(ReviewError::Snapshot.into());
        }
        let lookup = PagedPackedIpCityLookup::from_bytes(bytes)?;
        let mut corrections = BTreeMap::new();
        for r in &book.rules {
            let (start, end, original) = Location::at(&lookup, r.start).ok_or(ReviewError::Rule)?;
            if start != r.start
                || end != r.end
                || original != r.original
                || corrections.contains_key(&start)
                || r.region_evidence.trim().is_empty()
                || r.evidence.trim().is_empty()
                || r.city.trim().is_empty()
                || r.country.len() != 2
                || !r.country.bytes().all(|b| b.is_ascii_uppercase())
                || !(-90.0..=90.0).contains(&r.latitude)
                || !(-180.0..=180.0).contains(&r.longitude)
            {
                return Err(ReviewError::Rule.into());
            }
            let zone = zone_at(r.latitude, r.longitude, &r.country)
                .filter(|s| !s.trim().is_empty() && s.trim() == s)
                .ok_or(ReviewError::Zone)?;
            let corrected = Location {
                city: r.city.clone(),
                country: r.country.clone(),
                latitude: r.latitude,
                longitude: r.longitude,
                zone: Some(zone),
            };
            corrections.insert(
                start,
                (corrected, r.evidence.clone(), r.region_evidence.clone()),
            );
        }
        Ok(Self {
            lookup,
            corrections,
        })
    }

    /// Look up either address family. Unreviewed intervals retain only the original.
    #[must_use]
    pub fn lookup(&self, ip: IpAddr) -> Option<ReviewedLocation> {
        let (start, _, original) = Location::at(&self.lookup, ip)?;
        let correction = self.corrections.get(&start);
        Some(ReviewedLocation {
            original,
            corrected: correction.map(|v| v.0.clone()),
            region_evidence: correction.map(|v| v.2.clone()),
            evidence: correction.map(|v| v.1.clone()),
        })
    }
}

/// Provenance of a zone assignment. A coordinate-derived clock cannot
/// independently corroborate the same point.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ZoneOrigin {
    Unknown,
    PreExisting,
    CoordinateRefresh,
    Missing,
}

/// Independent reasons to review a record. These are not confidence percentages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Concern {
    CountryMismatch,
    PolicyReview,
    OutsideCoverage,
    NoLandMatch,
    MissingProvider,
    DistantCountry,
    OceanClock,
    StationClock,
    MissingZone,
    DerivedClock,
    KnownLocationMismatch,
}

/// Preserve all evidence. No review flag changes a coordinate, country or clock.
#[derive(Debug, Serialize)]
pub struct Assessment<'a> {
    pub status: &'a str,
    pub boundary_ids: Vec<&'a str>,
    pub zone_origin: ZoneOrigin,
    pub concerns: Vec<Concern>,
}

/// Interpret one row from the rs-boundaries country comparison protocol.
///
/// # Errors
/// Returns a static error for unknown states or inconsistent evidence.
pub fn assess<'a>(
    provider: &str,
    zone: Option<&str>,
    origin: ZoneOrigin,
    status: &'a str,
    ids: &'a str,
    distant: bool,
    known_mismatch: bool,
) -> Result<Assessment<'a>, ReviewError> {
    let boundary_ids: Vec<_> = if ids.is_empty() {
        Vec::new()
    } else {
        ids.split(',').collect()
    };
    if boundary_ids.iter().any(|s| s.is_empty() || s.trim() != *s)
        || (zone.is_some() && origin == ZoneOrigin::Missing)
    {
        return Err(ReviewError::Rule);
    }
    let mut concerns = Vec::new();
    let agrees = boundary_ids.contains(&provider);
    let empty = boundary_ids.is_empty();
    if (status == "no_provider") != provider.is_empty()
        || (status == "agreement") != agrees
        || (distant && !matches!(status, "conflict" | "no_land_match"))
    {
        return Err(ReviewError::Rule);
    }
    match status {
        "agreement" => (),
        "no_provider" => concerns.push(Concern::MissingProvider),
        "policy_review" if !empty => concerns.push(Concern::PolicyReview),
        "outside_coverage" => concerns.push(Concern::OutsideCoverage),
        "no_land_match" if empty => concerns.push(Concern::NoLandMatch),
        "conflict" if !empty => concerns.push(Concern::CountryMismatch),
        _ => return Err(ReviewError::Rule),
    }
    if distant {
        concerns.push(Concern::DistantCountry);
    }
    if known_mismatch {
        concerns.push(Concern::KnownLocationMismatch);
    }
    if provider == "AQ" {
        concerns.push(Concern::StationClock);
    }
    if zone.is_some_and(|s| s.starts_with("Etc/GMT")) {
        concerns.push(Concern::OceanClock);
    }
    if zone.is_none() {
        concerns.push(Concern::MissingZone);
    }
    if origin == ZoneOrigin::CoordinateRefresh && !concerns.is_empty() {
        concerns.push(Concern::DerivedClock);
    }
    Ok(Assessment {
        status,
        boundary_ids,
        zone_origin: if zone.is_none() {
            ZoneOrigin::Missing
        } else {
            origin
        },
        concerns,
    })
}

/// Hash of the reviewed December city snapshot.
pub const DECEMBER_CITY_SHA256: &str =
    "55cb01e34f6ec7bc2903fe87e7f881d494373fc4a99604650d1805f20b2ef290";

/// Suspect city/coordinate combinations from the December 2026 comparison.
/// IDs are meaningful only within this exact snapshot. Never auto-correct.
#[must_use]
pub fn known_location_mismatch(hash: &str, id: usize) -> bool {
    hash == DECEMBER_CITY_SHA256
        && matches!(
            id,
            99871
                | 99975
                | 105_282
                | 186_134
                | 217_269
                | 217_484
                | 310_541
                | 337_056
                | 389_678
                | 422_312
                | 430_955
                | 561_116
                | 561_809
        )
}
