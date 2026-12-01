use rs_geoip::ip_city_pack::PagedPackedIpCityLookup;
use serde::Serialize;
use std::error::Error;
use std::net::IpAddr;
use std::path::PathBuf;
use std::str::FromStr;

type DynError = Box<dyn Error + Send + Sync + 'static>;

#[derive(Debug)]
enum Command {
    Lookup(PathBuf, IpAddr),
    #[cfg(feature = "city-install")]
    Install(PathBuf, Option<IpAddr>),
}

#[derive(Debug, Serialize)]
struct LookupOutput<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    time_zone: Option<&'a str>,
    city_id: u32,
    range_start: String,
    range_end: String,
    city_name: &'a str,
    country_code: &'a str,
    latitude: f64,
    longitude: f64,
}

fn main() -> Result<(), DynError> {
    let (path, ip) = match Command::parse(std::env::args().skip(1))? {
        Command::Lookup(path, ip) => (path, ip),
        #[cfg(feature = "city-install")]
        Command::Install(download, ip) => {
            let path = rs_geoip::ip_city_pack::install_paged_download(download)?;
            eprintln!("installed {}", path.display());
            let Some(ip) = ip else {
                return Ok(());
            };
            (path, ip)
        }
    };
    let lookup = PagedPackedIpCityLookup::from_file(path)?;
    let Some(found) = lookup.find_ip(ip) else {
        eprintln!("no match for {ip}");
        std::process::exit(2);
    };

    let city = found.city();
    let output = LookupOutput {
        time_zone: lookup.time_zones().get(found.city_id),
        city_id: found.city_id,
        range_start: found.range_start.to_string(),
        range_end: found.range_end.to_string(),
        city_name: &city.city_name,
        country_code: &city.country_code,
        latitude: city.latitude,
        longitude: city.longitude,
    };

    println!("{}", serde_json::to_string_pretty(&output)?);
    Ok(())
}

impl Command {
    fn parse<I>(mut args: I) -> Result<Self, DynError>
    where
        I: Iterator<Item = String>,
    {
        let mut input_bin = None;
        let mut download = None;
        let mut ip = None;

        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--input-bin" => {
                    input_bin = Some(PathBuf::from(
                        args.next().ok_or("missing --input-bin path")?,
                    ));
                }
                "--install-zst" => {
                    download = Some(PathBuf::from(
                        args.next().ok_or("missing --install-zst path")?,
                    ));
                }
                "--ip" => {
                    ip = Some(IpAddr::from_str(
                        &args.next().ok_or("missing --ip address")?,
                    )?);
                }
                "--help" | "-h" => {
                    print_usage();
                    std::process::exit(0);
                }
                other => return Err(format!("unexpected argument: {other}").into()),
            }
        }

        match (input_bin, download) {
            (Some(path), None) => Ok(Self::Lookup(path, ip.ok_or("missing --ip address")?)),
            #[cfg(feature = "city-install")]
            (None, Some(path)) => Ok(Self::Install(path, ip)),
            #[cfg(not(feature = "city-install"))]
            (None, Some(_)) => Err("--install-zst requires the city-install feature".into()),
            _ => Err("supply exactly one of --input-bin or --install-zst".into()),
        }
    }
}

fn print_usage() {
    eprintln!("Usage: lookup_ip_city_pack_paged --input-bin <pack.bin> --ip <address>");
    #[cfg(feature = "city-install")]
    eprintln!("       lookup_ip_city_pack_paged --install-zst <download.bin.zst> [--ip <address>]");
}
