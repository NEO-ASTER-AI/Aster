//! Bounded HTTP fetch used by the remote public skill catalog. Kept in this
//! crate so the server binary does not need its own HTTP client dependency.
use crate::oauth::validate_endpoint_url;
use anyhow::{Context, Result, ensure};
use reqwest::{Client, StatusCode, Url, header::ACCEPT};
use std::time::Duration;

/// Validate a user-supplied public catalog URL (`http://` or `https://`).
pub fn validate_http_url(url: &str) -> Result<()> {
    validate_endpoint_url(url.trim(), "catalog URL")?;
    Ok(())
}

fn check_target(url: &Url) -> Result<()> {
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none(),
        "catalog URL must stay on http(s)"
    );
    Ok(())
}

/// Fetch a JSON document with a hard byte cap, timeout, and a redirect limit
/// that only follows http/https targets.
pub async fn fetch_json(
    url: &str,
    timeout: Duration,
    max_bytes: usize,
    max_redirects: usize,
) -> Result<Vec<u8>> {
    validate_http_url(url)?;
    let mut current = Url::parse(url.trim()).context("invalid catalog URL")?;
    let client = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(6))
        .timeout(timeout)
        .build()?;
    let mut redirects = 0usize;
    loop {
        let response = client
            .get(current.clone())
            .header(ACCEPT, "application/json")
            .send()
            .await?;
        if matches!(
            response.status(),
            StatusCode::MOVED_PERMANENTLY
                | StatusCode::FOUND
                | StatusCode::SEE_OTHER
                | StatusCode::TEMPORARY_REDIRECT
                | StatusCode::PERMANENT_REDIRECT
        ) {
            ensure!(redirects < max_redirects, "too many catalog redirects");
            let location = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|value| value.to_str().ok())
                .context("catalog redirect without Location")?;
            let next = current.join(location).context("invalid catalog redirect")?;
            check_target(&next)?;
            redirects += 1;
            current = next;
            continue;
        }
        ensure!(
            response.status().is_success(),
            "catalog request failed ({})",
            response.status()
        );
        if let Some(length) = response.content_length() {
            ensure!(
                length <= max_bytes as u64,
                "catalog response exceeds size limit"
            );
        }
        let mut response = response;
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(
                body.len() + chunk.len() <= max_bytes,
                "catalog response exceeds size limit"
            );
            body.extend_from_slice(&chunk);
        }
        return Ok(body);
    }
}
