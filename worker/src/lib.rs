use serde::{Deserialize, Serialize};
use wasm_bindgen::prelude::*;
use worker::{Env, Fetch, Headers, Method, Request, RequestInit, Response};

const UPSTREAM: &str = "https://api.github.com/repos/sapics/ip-location-db/releases/tags/latest";
const REPO: &str = "https://api.github.com/repos/codixor/rs-geoip";
const STATE: &str = "/contents/city-refresh-state.json?ref=geoip-data-state";
const WORKFLOW: &str = "/actions/workflows/city-data.yml";
// Source digests in the published city-packs-2026-12-01-r2 manifest.
// Use this snapshot only until the first refresh writes its durable receipt.
const BASELINE_V4: &str = "d7420a58a685067028aea93614d99c5d1f3fc3b18538d556142f3e1898f8e325";
const BASELINE_V6: &str = "b37caaac7e2f52f4e8dd97ce1d69fb827826f5c9c548d9bd2b31476e5507b898";

#[derive(Deserialize)]
struct Release {
    assets: Vec<Asset>,
}
#[derive(Deserialize)]
struct Asset {
    name: String,
    digest: Option<String>,
    state: String,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
struct Inputs {
    ipv4: String,
    ipv6: String,
}

impl Release {
    fn hash(&self, name: &str) -> Result<String, String> {
        let mut found = self.assets.iter().filter(|a| a.name == name);
        let asset = found.next().ok_or_else(|| format!("missing {name}"))?;
        let digest = asset
            .digest
            .as_deref()
            .and_then(|d| d.strip_prefix("sha256:"))
            .unwrap_or("");
        if found.next().is_some()
            || asset.state != "uploaded"
            || digest.len() != 64
            || !digest
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(format!("invalid release metadata for {name}"));
        }
        Ok(digest.to_owned())
    }
}

#[derive(Deserialize)]
struct Receipt {
    inputs: Inputs,
    status: String,
}
#[derive(Deserialize)]
struct Runs {
    workflow_runs: Vec<Run>,
}
#[derive(Deserialize)]
struct Run {
    display_title: String,
    status: String,
}

async fn request(
    url: &str,
    token: Option<&str>,
    raw: bool,
    payload: Option<String>,
) -> worker::Result<Response> {
    let headers = Headers::new();
    headers.set("User-Agent", "codixor-rs-geoip-refresh")?;
    headers.set(
        "Accept",
        if raw {
            "application/vnd.github.raw+json"
        } else {
            "application/vnd.github+json"
        },
    )?;
    if let Some(token) = token {
        headers.set("Authorization", &format!("Bearer {token}"))?;
    }
    let mut init = RequestInit::new();
    if let Some(body) = payload {
        headers.set("Content-Type", "application/json")?;
        init.with_method(Method::Post).with_body(Some(body.into()));
    }
    init.with_headers(headers);
    Fetch::Request(Request::new_with_init(url, &init)?)
        .send()
        .await
}

fn success(resp: &Response) -> worker::Result<()> {
    if (200..300).contains(&resp.status_code()) {
        return Ok(());
    }
    Err(format!("GitHub returned HTTP {}", resp.status_code()).into())
}

#[wasm_bindgen]
pub async fn check_updates(env: Env) -> Result<String, JsValue> {
    check(&env)
        .await
        .map(|s| s.to_owned())
        .map_err(|err| JsValue::from_str(&err.to_string()))
}

async fn check(env: &Env) -> worker::Result<&'static str> {
    let mut upstream = request(UPSTREAM, None, false, None).await?;
    success(&upstream)?;
    let assets: Release = upstream.json().await?;
    let inputs = Inputs {
        ipv4: assets.hash("dbip-city-ipv4.csv.gz")?,
        ipv6: assets.hash("dbip-city-ipv6.csv.gz")?,
    };

    let token = env.secret("GITHUB_DISPATCH_TOKEN")?.to_string();
    let mut state = request(&format!("{REPO}{STATE}"), Some(&token), true, None).await?;
    if state.status_code() == 404 {
        if inputs.ipv4 == BASELINE_V4 && inputs.ipv6 == BASELINE_V6 {
            return Ok("Current source pair matches the published baseline");
        }
    } else {
        success(&state)?;
        let receipt: Receipt = state.json().await?;
        if !matches!(
            receipt.status.as_str(),
            "published" | "oversize" | "identical"
        ) {
            return Err("unexpected city refresh receipt".into());
        }
        if receipt.inputs == inputs {
            return Ok("Current source pair already processed");
        }
    }
    let name = format!("city-ip62-{}-{}", inputs.ipv4, inputs.ipv6);
    let mut runs = request(
        &format!("{REPO}{WORKFLOW}/runs?branch=main&event=workflow_dispatch&per_page=20"),
        Some(&token),
        false,
        None,
    )
    .await?;
    success(&runs)?;
    if runs
        .json::<Runs>()
        .await?
        .workflow_runs
        .iter()
        .any(|r| r.display_title == name && r.status != "completed")
    {
        return Ok("Matching build already in progress");
    }
    let body = serde_json::json!({"ref":"main","inputs":inputs}).to_string();
    let dispatch = request(
        &format!("{REPO}{WORKFLOW}/dispatches"),
        Some(&token),
        false,
        Some(body),
    )
    .await?;
    success(&dispatch)?;
    Ok("Dispatched changed city sources")
}
