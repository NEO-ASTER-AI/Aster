//! Fetch one signed release into an administrator-selected staging directory.
use anyhow::{Context, Result, bail, ensure};
use reqwest::{Certificate, Client, Url, redirect};
use ring::{digest, signature};
use semver::Version;
use serde::Deserialize;
use std::{
    env, fs,
    io::Write,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Release {
    product: String,
    target: String,
    version: String,
    expires: u64,
    filename: String,
    size: u64,
    sha256: String,
}

fn verified(raw: &[u8], sig: &[u8], key: &[u8], target: &str, now: u64) -> Result<Release> {
    signature::UnparsedPublicKey::new(&signature::ED25519, key)
        .verify(raw, sig)
        .map_err(|_| anyhow::anyhow!("invalid release signature"))?;
    let info: Release = serde_json::from_slice(raw)?;
    ensure!(
        info.product == "Aster" && info.target == target,
        "unexpected product or target"
    );
    ensure!(
        info.expires > now && info.expires - now <= 31 * 86400,
        "expired or invalid update lifetime"
    );
    ensure!(
        (1..=2_147_483_648).contains(&info.size),
        "invalid package size"
    );
    ensure!(
        info.sha256.len() == 64 && info.sha256.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid digest"
    );
    let f = &info.filename;
    ensure!(
        f.len() <= 180
            && f.starts_with("Aster-")
            && f.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
            && !f.ends_with('.'),
        "invalid package name"
    );
    let v = Version::parse(&info.version)?;
    ensure!(
        v.pre.is_empty() && v.build.is_empty() && f.starts_with(&format!("Aster-{target}-{v}.")),
        "expected stable release"
    );
    Ok(info)
}

async fn metadata(client: &Client, url: Url, limit: usize) -> Result<Vec<u8>> {
    let mut resp = client
        .get(url)
        .timeout(Duration::from_secs(30))
        .send()
        .await?;
    ensure!(
        resp.status() == reqwest::StatusCode::OK,
        "metadata status {}",
        resp.status()
    );
    let mut buf = Vec::new();
    while let Some(chunk) = resp.chunk().await? {
        ensure!(
            chunk.len() <= limit - buf.len(),
            "oversize release metadata"
        );
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

async fn download(client: &Client, feed: &Url, info: &Release, dir: &Path) -> Result<()> {
    let dest = dir.join(&info.filename);
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    let mut resp = client.get(feed.join(&info.filename)?).send().await?;
    ensure!(
        resp.status() == reqwest::StatusCode::OK,
        "artifact status {}",
        resp.status()
    );
    if let Some(n) = resp.content_length() {
        ensure!(n == info.size, "incorrect content length");
    }
    let mut sha = digest::Context::new(&digest::SHA256);
    let mut count = 0;
    let mut progress = 0;
    while let Some(chunk) = resp.chunk().await? {
        count += chunk.len() as u64;
        ensure!(count <= info.size, "oversize package");
        sha.update(&chunk);
        tmp.write_all(&chunk)?;
        let percent = count * 100 / info.size;
        if percent > progress {
            eprintln!("{percent}% ({count}/{})", info.size);
            progress = percent;
        }
    }
    ensure!(
        count == info.size && hex::encode(sha.finish()).eq_ignore_ascii_case(&info.sha256),
        "package verification failed"
    );
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(&dest)?;
    println!("verified {}", dest.display());
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    let (component, base, keyfile, dir) = match args.as_slice() {
        [cmd, component, base, key] if cmd == "check" => (component, base, key, None),
        [cmd, component, base, key, dir] if cmd == "fetch" => {
            (component, base, key, Some(Path::new(dir)))
        }
        _ => bail!(
            "aster-update check|fetch services|desktop HTTPS_BASE/ PUBLIC_KEY_HEX_FILE [EXISTING_DIRECTORY]"
        ),
    };
    ensure!(
        matches!(component.as_str(), "services" | "desktop"),
        "invalid component"
    );
    let target = format!("{component}-{}-{}", env::consts::OS, env::consts::ARCH);
    let base = Url::parse(base)?;
    ensure!(
        base.scheme() == "https"
            && base.host_str().is_some()
            && base.path().ends_with('/')
            && base.username().is_empty()
            && base.password().is_none()
            && base.query().is_none()
            && base.fragment().is_none(),
        "expected an HTTPS directory"
    );
    let key: [u8; 32] = hex::decode(fs::read_to_string(keyfile)?.trim())?
        .try_into()
        .ok()
        .context("expected a 32-byte Ed25519 public key")?;
    let feed = base.join(&format!("{target}/"))?;
    let mut builder = Client::builder()
        .https_only(true)
        .redirect(redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(30))
        .timeout(Duration::from_secs(900));
    if let Some(file) = env::var_os("ASTER_UPDATE_CA") {
        builder = builder.add_root_certificate(Certificate::from_pem(&fs::read(file)?)?);
    }
    let client = builder.build()?;
    let raw = metadata(&client, feed.join("release.json")?, 16384).await?;
    let sig = metadata(&client, feed.join("release.json.sig")?, 64).await?;
    let info = verified(
        &raw,
        &sig,
        &key,
        &target,
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
    )?;
    let latest = Version::parse(&info.version)?;
    let current = Version::parse(env!("CARGO_PKG_VERSION"))?;
    ensure!(latest >= current, "refusing older version");
    if latest == current {
        println!("current {current}");
        return Ok(());
    }
    println!("available {latest} ({} bytes)", info.size);
    if let Some(dir) = dir {
        download(&client, &feed, &info, dir).await?;
    }
    Ok(())
}
