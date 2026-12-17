//! Offline IP geolocation using local databases.

#[cfg(feature = "country")]
pub mod country;

#[cfg(feature = "city")]
mod builtin;
#[cfg(feature = "city")]
mod error;
#[cfg(feature = "city")]
pub mod ip_city_pack;
#[cfg(feature = "city")]
mod local;
#[cfg(feature = "city-review")]
pub mod review;

#[cfg(feature = "city")]
pub use builtin::{builtin_flat_packed_bytes, builtin_paged_packed_bytes};
#[cfg(feature = "city")]
pub use error::GeoIpError;
#[cfg(feature = "city")]
pub use local::{
    AccuracyKind, GeoFix, GeoFixWithZone, GeoIpFormat, GeoIpResolver, GeoSource,
    lookup_ip_in_builtin_flat_packed, lookup_ip_in_builtin_paged_packed,
    lookup_ip_in_flat_packed_bytes, lookup_ip_in_paged_packed_bytes,
};
#[cfg(all(feature = "city", not(target_arch = "wasm32")))]
pub use local::{
    lookup_ip_in_flat_packed_file, lookup_ip_in_paged_packed_file,
    lookup_ip_in_paged_packed_mmap_file,
};

#[cfg(feature = "city")]
/// Uniform latitude/longitude point returned by `rs-geoip`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GeoPoint {
    pub latitude: f64,
    pub longitude: f64,
}

#[cfg(feature = "city")]
impl GeoPoint {
    /// Returns this point as a tuple.
    #[must_use]
    pub fn as_tuple(self) -> (f64, f64) {
        (self.latitude, self.longitude)
    }
}

#[cfg(all(feature = "parallel", any(feature = "country", feature = "city")))]
fn lookup_batch<T: Send>(
    ips: &[std::net::IpAddr],
    min_chunk: usize,
    lookup: impl Fn(std::net::IpAddr) -> T + Sync + Send,
) -> Vec<T> {
    use rayon::prelude::*;
    if ips.len() < 2 * min_chunk {
        ips.iter().copied().map(lookup).collect()
    } else {
        ips.par_iter()
            .with_min_len(min_chunk)
            .copied()
            .map(lookup)
            .collect()
    }
}
