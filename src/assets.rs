use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine as _;
use ed25519_dalek::{Signature, VerifyingKey};
use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use ureq::Agent;

use crate::catalog::{Catalog, Model};
use crate::keyhole_control::Paths;

const GITHUB_API: &str = "https://api.github.com/repos/iTroy0/Keyhole/releases?per_page=10";
const ENGINE_EXECUTABLE: &str = "keyhole-engine";
const WARMUP_FIXTURE: &str = "nemo-warm-1200.bin";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelAssetInfo {
    pub id: String,
    pub size_bytes: u64,
    pub shards_present: usize,
    pub shards_total: usize,
    pub extras_present: usize,
    pub extras_total: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AssetsInfo {
    pub active_model: String,
    pub models_path: String,
    pub models: Vec<ModelAssetInfo>,
    pub engine_version: Option<String>,
    pub engine_present: bool,
    pub warmup_present: bool,
    pub engine_path: String,
    pub warmup_path: String,
}

pub fn asset_info(paths: &Paths, catalog: &Catalog, active_model: &str) -> AssetsInfo {
    let models = catalog
        .models()
        .iter()
        .map(|model| {
            let directory = model.directory(&paths.models);
            let shards_present = model
                .shards
                .iter()
                .filter(|shard| directory.join(&shard.name).is_file())
                .count();
            let extras = [&model.head, &model.vision]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>();
            let extras_present = extras
                .iter()
                .filter(|extra| extra.local_path(&paths.models).is_file())
                .count();
            ModelAssetInfo {
                id: model.id.clone(),
                size_bytes: model.total_size(),
                shards_present,
                shards_total: model.shards.len(),
                extras_present,
                extras_total: extras.len(),
            }
        })
        .collect();
    AssetsInfo {
        active_model: active_model.to_string(),
        models_path: paths.models.display().to_string(),
        models,
        engine_version: installed_engine_version(paths, &paths.engine),
        engine_present: paths.engine.is_file(),
        warmup_present: paths.warm.is_file(),
        engine_path: paths.engine.display().to_string(),
        warmup_path: paths.warm.display().to_string(),
    }
}

#[derive(Debug, Deserialize)]
struct GithubRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    assets: Vec<GithubAsset>,
}

#[derive(Debug, Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
    size: u64,
    #[serde(default)]
    digest: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Platform {
    Linux,
    Windows,
}

impl Platform {
    fn current() -> Result<Self> {
        if cfg!(target_os = "linux") {
            Ok(Self::Linux)
        } else if cfg!(target_os = "windows") {
            Ok(Self::Windows)
        } else {
            bail!("engine downloads are currently supported only on Linux and Windows")
        }
    }

    fn archive_name(self, version: &str) -> String {
        match self {
            Self::Linux => format!("Keyhole-{version}-linux-x64.tar.gz"),
            Self::Windows => format!("Keyhole-{version}-windows-x64.zip"),
        }
    }

    fn executable(self) -> String {
        match self {
            Self::Linux => ENGINE_EXECUTABLE.to_owned(),
            Self::Windows => format!("{ENGINE_EXECUTABLE}.exe"),
        }
    }
}

pub fn engine_download_destination(paths: &Paths) -> Result<PathBuf> {
    Ok(paths
        .data
        .join("bin")
        .join(Platform::current()?.executable()))
}

pub fn warmup_download_destination(paths: &Paths) -> PathBuf {
    paths.data.join("fixtures").join(WARMUP_FIXTURE)
}

#[derive(Debug)]
struct FetchAsset {
    url: String,
    destination: PathBuf,
    size: u64,
    sha256: String,
    label: String,
}

#[derive(Debug, Deserialize, Serialize)]
struct EngineMetadata {
    version: String,
    executable: String,
    archive_sha256: String,
    release_url: String,
}

pub fn pull_model(paths: &Paths, catalog: &Catalog, id: &str) -> Result<()> {
    let model = catalog
        .find_model(id)
        .ok_or_else(|| anyhow!("unknown model '{id}'"))?;
    let assets = model_assets(paths, model)?;
    println!(
        "Pulling {} into {}",
        model.id,
        model.directory(&paths.models).display()
    );
    for asset in assets {
        download_file_with_progress(&asset)?;
    }
    println!("{} is ready", model.id);
    Ok(())
}

pub fn engine_list(paths: &Paths) -> Result<()> {
    let platform = Platform::current()?;
    let releases = github_releases()?;
    let installed = read_installed_metadata(paths)?;
    println!(
        "Keyhole engine releases for {}:",
        if matches!(platform, Platform::Linux) {
            "Linux"
        } else {
            "Windows"
        }
    );
    for release in &releases {
        let version = release_version(release)?;
        let asset = find_release_asset(release, platform, &version).ok();
        let current = installed
            .as_ref()
            .map(|metadata| metadata.version == version)
            .unwrap_or(false);
        match asset {
            Some(asset) => println!(
                "{} {} ({} MiB)",
                if current { "installed" } else { "available " },
                version,
                asset.size / 1024 / 1024
            ),
            None => println!(
                "{} {} (no archive for this platform)",
                if current { "installed" } else { "available " },
                version
            ),
        }
    }
    match installed {
        Some(metadata) => println!(
            "Installed engine metadata: {} (release {})",
            paths.data.join("engine.toml").display(),
            metadata.release_url
        ),
        None => println!("No installed engine metadata in {}", paths.data.display()),
    }
    Ok(())
}

pub fn engine_download(paths: &Paths, requested: Option<&str>) -> Result<()> {
    let platform = Platform::current()?;
    let releases = github_releases()?;
    let requested_version = requested.map(|version| version.strip_prefix('v').unwrap_or(version));
    let release = match requested {
        Some(version) => releases
            .iter()
            .find(|release| release_version(release).ok().as_deref() == requested_version)
            .ok_or_else(|| {
                anyhow!("release '{version}' was not found in the latest Keyhole releases")
            })?,
        None => releases
            .first()
            .ok_or_else(|| anyhow!("no Keyhole releases found"))?,
    };
    install_release(paths, platform, release)
}

pub fn engine_update(paths: &Paths) -> Result<()> {
    let current = read_installed_metadata(paths)?.ok_or_else(|| {
        anyhow!("no installed engine metadata found; run 'keyhole-control engine download' first")
    })?;
    let platform = Platform::current()?;
    let releases = github_releases()?;
    let latest = releases
        .first()
        .ok_or_else(|| anyhow!("no Keyhole releases found"))?;
    let version = release_version(latest)?;
    if current.version == version {
        println!("Keyhole engine {version} is already the latest release");
        return Ok(());
    }
    install_release(paths, platform, latest)
}

fn model_assets(paths: &Paths, model: &Model) -> Result<Vec<FetchAsset>> {
    let mut assets: Vec<FetchAsset> = Vec::new();
    let directory = model.directory(&paths.models);
    for shard in &model.shards {
        push_asset(
            &mut assets,
            FetchAsset {
                url: model.download_url(shard),
                destination: directory.join(&shard.name),
                size: shard.size,
                sha256: shard.sha256.clone(),
                label: format!("{} / {}", model.id, shard.name),
            },
        )?;
    }
    for extra in [&model.head, &model.vision].into_iter().flatten() {
        let shard = &extra.shard;
        push_asset(
            &mut assets,
            FetchAsset {
                url: format!(
                    "https://huggingface.co/{}/resolve/{}/{}",
                    extra.repo,
                    extra.revision,
                    shard.repository_path()
                ),
                destination: extra.local_path(&paths.models),
                size: shard.size,
                sha256: shard.sha256.clone(),
                label: format!("{} / {}", model.id, shard.name),
            },
        )?;
    }
    Ok(assets)
}

fn push_asset(assets: &mut Vec<FetchAsset>, asset: FetchAsset) -> Result<()> {
    if let Some(existing) = assets
        .iter()
        .find(|existing| existing.destination == asset.destination)
    {
        if existing.sha256 != asset.sha256 || existing.url != asset.url {
            bail!("multiple assets map to {}", asset.destination.display());
        }
        return Ok(());
    }
    assets.push(asset);
    Ok(())
}

fn read_installed_metadata(paths: &Paths) -> Result<Option<EngineMetadata>> {
    let path = paths.data.join("engine.toml");
    if !path.exists() {
        return Ok(None);
    }
    let text =
        fs::read_to_string(&path).with_context(|| format!("failed to read {}", path.display()))?;
    let metadata: EngineMetadata =
        toml::from_str(&text).with_context(|| format!("failed to parse {}", path.display()))?;
    Ok(Some(metadata))
}

pub fn installed_engine_version(paths: &Paths, executable: &Path) -> Option<String> {
    let metadata = read_installed_metadata(paths).ok().flatten()?;
    let installed_executable = paths.data.join("bin").join(&metadata.executable);
    if executable != installed_executable {
        return None;
    }
    Some(metadata.version)
}

fn github_releases() -> Result<Vec<GithubRelease>> {
    let response = http_get(GITHUB_API)?;
    let mut text = String::new();
    response
        .into_body()
        .into_reader()
        .take(4 * 1024 * 1024)
        .read_to_string(&mut text)
        .context("failed to read GitHub release response")?;
    let releases: Vec<GithubRelease> =
        serde_json::from_str(&text).context("failed to parse GitHub release response")?;
    Ok(releases
        .into_iter()
        .filter(|release| !release.draft && !release.prerelease)
        .collect())
}

fn release_version(release: &GithubRelease) -> Result<String> {
    let version = release
        .tag_name
        .strip_prefix('v')
        .unwrap_or(&release.tag_name);
    if version.is_empty() || version.contains('/') || version.contains("..") {
        bail!("release has invalid tag '{}'", release.tag_name);
    }
    Ok(version.to_owned())
}

fn find_release_asset<'a>(
    release: &'a GithubRelease,
    platform: Platform,
    version: &str,
) -> Result<&'a GithubAsset> {
    let name = platform.archive_name(version);
    release
        .assets
        .iter()
        .find(|asset| asset.name == name)
        .ok_or_else(|| anyhow!("release {} does not contain {name}", release.tag_name))
}

fn install_release(paths: &Paths, platform: Platform, release: &GithubRelease) -> Result<()> {
    let version = release_version(release)?;
    let asset = find_release_asset(release, platform, &version)?;
    let sha256 = asset
        .digest
        .as_deref()
        .and_then(|digest| digest.strip_prefix("sha256:"))
        .ok_or_else(|| anyhow!("GitHub release asset {} has no SHA-256 digest", asset.name))?
        .to_ascii_lowercase();
    let archive = paths.data.join(".downloads").join(&asset.name);
    let download = FetchAsset {
        url: asset.browser_download_url.clone(),
        destination: archive.clone(),
        size: asset.size,
        sha256: sha256.clone(),
        label: format!("Keyhole {} / {}", version, asset.name),
    };
    download_file(&download)?;
    let signature = fetch_signature(release, &asset.name)?;
    verify_release_signature(&version, &asset.name, &sha256, &signature)?;

    let staging = tempfile::tempdir_in(&paths.data).with_context(|| {
        format!(
            "failed to create staging directory in {}",
            paths.data.display()
        )
    })?;
    extract_engine_archive(&archive, platform, &version, staging.path())?;
    let executable = platform.executable();
    let engine_path = staging.path().join("bin").join(&executable);
    if !engine_path.is_file() {
        bail!("release archive did not contain bin/{executable}");
    }
    let warmup = staging.path().join("fixtures").join(WARMUP_FIXTURE);
    if !warmup.is_file() {
        bail!("release archive did not contain engine/fixtures/{WARMUP_FIXTURE}");
    }
    set_executable(&engine_path)?;

    let metadata = EngineMetadata {
        version: version.clone(),
        executable: executable.clone(),
        archive_sha256: sha256,
        release_url: release.html_url.clone(),
    };
    let metadata_text =
        toml::to_string(&metadata).context("failed to serialize engine metadata")?;
    fs::write(staging.path().join("engine.toml"), metadata_text)
        .context("failed to write staged engine metadata")?;
    commit_staging(staging.path(), &paths.data)?;
    fs::remove_file(&archive).ok();
    println!(
        "Installed Keyhole engine {version} in {}",
        paths.data.join("bin").display()
    );
    println!("Release: {}", release.html_url);
    Ok(())
}

fn fetch_signature(release: &GithubRelease, archive_name: &str) -> Result<String> {
    let signature_name = format!("{archive_name}.sig");
    let asset = release
        .assets
        .iter()
        .find(|asset| asset.name == signature_name)
        .ok_or_else(|| {
            anyhow!(
                "release {} does not contain {signature_name}",
                release.tag_name
            )
        })?;
    let response = http_get(&asset.browser_download_url)?;
    let mut bytes = Vec::new();
    response
        .into_body()
        .into_reader()
        .take(4097)
        .read_to_end(&mut bytes)
        .context("failed to read release signature")?;
    if bytes.len() > 4096 {
        bail!("release signature is unexpectedly large");
    }
    if let Some(expected) = asset
        .digest
        .as_deref()
        .and_then(|digest| digest.strip_prefix("sha256:"))
    {
        let actual = hex_digest(&Sha256::digest(&bytes));
        if actual != expected {
            bail!("SHA-256 mismatch for release signature {signature_name}");
        }
    }
    String::from_utf8(bytes)
        .map(|text| text.trim().to_owned())
        .context("release signature is not UTF-8")
}

fn verify_release_signature(version: &str, file: &str, sha256: &str, encoded: &str) -> Result<()> {
    let signature_bytes = decode_base64(encoded)?;
    let signature = Signature::from_slice(&signature_bytes)
        .map_err(|_| anyhow!("release signature has an invalid length"))?;
    let message = format!("Keyhole release\nversion {version}\nfile {file}\nsha256 {sha256}\n");
    for key in PUBLIC_KEYS {
        let verifying_key = decode_verifying_key(key)?;
        if verifying_key
            .verify_strict(message.as_bytes(), &signature)
            .is_ok()
        {
            return Ok(());
        }
    }
    bail!("release signature did not verify against the vendored Keyhole public keys")
}

fn decode_verifying_key(encoded: &str) -> Result<VerifyingKey> {
    let der = decode_base64(encoded)?;
    const SPKI_PREFIX: &[u8] = &[
        0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
    ];
    let raw: &[u8] = if der.len() == 32 {
        der.as_slice()
    } else if der.len() == 44 && der.starts_with(SPKI_PREFIX) {
        &der[SPKI_PREFIX.len()..]
    } else {
        bail!("embedded Keyhole key is not an Ed25519 SPKI key")
    };
    let raw: [u8; 32] = raw
        .try_into()
        .map_err(|_| anyhow!("embedded Keyhole key has an invalid length"))?;
    VerifyingKey::from_bytes(&raw).map_err(|_| anyhow!("embedded Keyhole key is invalid"))
}

fn decode_base64(encoded: &str) -> Result<Vec<u8>> {
    let compact: String = encoded
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    base64::engine::general_purpose::STANDARD
        .decode(compact.as_bytes())
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(compact.as_bytes()))
        .context("invalid base64 release data")
}

fn extract_engine_archive(
    archive: &Path,
    platform: Platform,
    version: &str,
    staging: &Path,
) -> Result<()> {
    let top_level = format!("Keyhole-{version}");
    let executable = platform.executable();
    match platform {
        Platform::Linux => {
            let file = File::open(archive)
                .with_context(|| format!("failed to open {}", archive.display()))?;
            let mut tar = tar::Archive::new(GzDecoder::new(file));
            for entry in tar.entries().context("failed to read tar archive")? {
                let mut entry = entry.context("failed to read tar entry")?;
                if !entry.header().entry_type().is_file() {
                    continue;
                }
                let name = entry
                    .path()
                    .context("invalid tar entry path")?
                    .to_string_lossy()
                    .into_owned();
                let Some(relative) = selected_engine_path(&name, &top_level, &executable) else {
                    continue;
                };
                let destination = staging.join(relative);
                if let Some(parent) = destination.parent() {
                    fs::create_dir_all(parent).context("failed to create extraction directory")?;
                }
                entry
                    .unpack(&destination)
                    .with_context(|| format!("failed to extract {}", destination.display()))?;
            }
        }
        Platform::Windows => {
            let file = File::open(archive)
                .with_context(|| format!("failed to open {}", archive.display()))?;
            let mut zip = zip::ZipArchive::new(file).context("failed to read zip archive")?;
            for index in 0..zip.len() {
                let mut entry = zip.by_index(index).context("failed to read zip entry")?;
                if entry.is_dir() {
                    continue;
                }
                let name = entry
                    .name()
                    .map_err(|error| anyhow!("invalid zip entry name: {error}"))?
                    .into_owned();
                let Some(relative) = selected_engine_path(&name, &top_level, &executable) else {
                    continue;
                };
                let destination = staging.join(relative);
                if let Some(parent) = destination.parent() {
                    fs::create_dir_all(parent).context("failed to create extraction directory")?;
                }
                let mut output = File::create(&destination)
                    .with_context(|| format!("failed to create {}", destination.display()))?;
                io::copy(&mut entry, &mut output)
                    .with_context(|| format!("failed to extract {}", destination.display()))?;
            }
        }
    }
    Ok(())
}

fn selected_engine_path(name: &str, top_level: &str, executable: &str) -> Option<PathBuf> {
    let name = name.strip_prefix("./").unwrap_or(name);
    let mut parts = name.split('/');
    if parts.next() != Some(top_level) {
        return None;
    }
    let relative = parts.collect::<Vec<_>>().join("/");
    let path = PathBuf::from(&relative);
    if !safe_relative(&path) {
        return None;
    }
    if relative == format!("bin/{executable}") {
        return Some(path);
    }
    let fixture = relative.strip_prefix("engine/fixtures/")?;
    if fixture.is_empty() {
        return None;
    }
    let fixture_path = PathBuf::from("fixtures").join(fixture);
    if safe_relative(&fixture_path) {
        Some(fixture_path)
    } else {
        None
    }
}

fn safe_relative(path: &Path) -> bool {
    !path.is_absolute()
        && path
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}

fn set_executable(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(path)?.permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(path, permissions)?;
    }
    Ok(())
}

fn commit_staging(staging: &Path, data: &Path) -> Result<()> {
    let backup = tempfile::tempdir_in(data).context("failed to create backup directory")?;
    let mut installed: Vec<(String, bool)> = Vec::new();
    let result = (|| -> Result<()> {
        for name in ["bin", "fixtures", "engine.toml"] {
            let source = staging.join(name);
            if !source.exists() {
                bail!("staged engine is missing {name}");
            }
            let target = data.join(name);
            let had_old = path_exists(&target);
            if had_old {
                fs::rename(&target, backup.path().join(name))
                    .with_context(|| format!("failed to back up {}", target.display()))?;
            }
            installed.push((name.to_owned(), had_old));
            fs::rename(&source, &target)
                .with_context(|| format!("failed to install {}", target.display()))?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        for (name, had_old) in installed.iter().rev() {
            let target = data.join(name);
            if path_exists(&target) {
                let _ = remove_path(&target);
            }
            if *had_old {
                let _ = fs::rename(backup.path().join(name), target);
            }
        }
        return Err(error);
    }
    Ok(())
}

fn path_exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn remove_path(path: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_dir() {
        fs::remove_dir_all(path)?;
    } else {
        fs::remove_file(path)?;
    }
    Ok(())
}

fn download_file(asset: &FetchAsset) -> Result<()> {
    download_file_inner(asset, false)
}

fn download_file_with_progress(asset: &FetchAsset) -> Result<()> {
    download_file_inner(asset, true)
}

fn download_file_inner(asset: &FetchAsset, show_progress: bool) -> Result<()> {
    if asset.size == 0 {
        bail!("{} has no known size", asset.label);
    }
    let destination = &asset.destination;
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    if destination.is_file() {
        let size = fs::metadata(destination)?.len();
        if size == asset.size {
            let actual = file_sha256(destination)
                .with_context(|| format!("failed to hash {}", destination.display()))?;
            if actual == asset.sha256 {
                println!("{} already present", asset.label);
                return Ok(());
            }
            println!(
                "{} is present but has a different SHA-256; downloading again",
                asset.label
            );
        }
    }

    let part = suffixed(destination, ".part");
    let part_size = fs::metadata(&part)
        .map(|metadata| metadata.len())
        .unwrap_or(0);
    if part_size > asset.size {
        fs::remove_file(&part).ok();
    }
    let resume = if path_exists(&part) && fs::metadata(&part)?.len() == asset.size {
        let actual = file_sha256(&part)?;
        if actual == asset.sha256 {
            replace_file(&part, destination)?;
            println!("{} already present", asset.label);
            return Ok(());
        }
        fs::remove_file(&part).ok();
        0
    } else {
        fs::metadata(&part)
            .map(|metadata| metadata.len())
            .unwrap_or(0)
    };

    let agent = http_agent();
    let mut request = agent
        .get(&asset.url)
        .header("User-Agent", "keyhole-control")
        .header("Accept", "application/octet-stream");
    if resume > 0 {
        request = request.header("Range", &format!("bytes={resume}-"));
    }
    let response = request
        .call()
        .with_context(|| format!("failed to download {}", asset.url))?;
    let append = resume > 0 && response.status().as_u16() == 206;
    if append {
        println!("Resuming {} from {} bytes", asset.label, resume);
    } else if resume > 0 {
        println!(
            "Server did not honor the resume range for {}; restarting from 0 bytes",
            asset.label
        );
    }
    if append {
        let content_range = response
            .headers()
            .get("Content-Range")
            .ok_or_else(|| {
                anyhow!(
                    "resumed response for {} did not include Content-Range",
                    asset.label
                )
            })?
            .to_str()
            .map_err(|error| anyhow!("invalid Content-Range header: {error}"))?;
        if !content_range.starts_with(&format!("bytes {resume}-")) {
            bail!(
                "server returned an unexpected Content-Range for {}",
                asset.label
            );
        }
    }
    let initial = if append { resume } else { 0 };
    let remaining = asset.size - initial;
    let mut options = OpenOptions::new();
    options.write(true).create(true);
    if append {
        options.append(true);
    } else {
        options.truncate(true);
    }
    let mut file = options
        .open(&part)
        .with_context(|| format!("failed to open {}", part.display()))?;
    let mut reader = response
        .into_body()
        .into_reader()
        .take(remaining.saturating_add(1));
    let copied = if show_progress {
        let mut progress = io::stdout();
        copy_with_progress(
            &mut reader,
            &mut file,
            initial,
            asset.size,
            &asset.label,
            &mut progress,
        )?
    } else {
        io::copy(&mut reader, &mut file)
            .with_context(|| format!("failed while downloading {}", asset.label))?
    };
    file.sync_all().context("failed to flush downloaded file")?;
    if copied > remaining {
        bail!(
            "download for {} returned more bytes than expected",
            asset.label
        );
    }
    let actual_size = fs::metadata(&part)?.len();
    if actual_size != asset.size {
        bail!(
            "download for {} is incomplete ({actual_size}/{} bytes); rerun to resume",
            asset.label,
            asset.size
        );
    }
    let actual_hash = file_sha256(&part)?;
    if actual_hash != asset.sha256 {
        fs::remove_file(&part).ok();
        bail!(
            "SHA-256 mismatch for {}; the partial download was removed",
            asset.label
        );
    }
    replace_file(&part, destination)?;
    println!("Downloaded {} ({} bytes)", asset.label, asset.size);
    Ok(())
}

const PROGRESS_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);

struct ProgressLine<'a> {
    output: &'a mut dyn Write,
    width: usize,
}

impl ProgressLine<'_> {
    fn write(&mut self, text: &str) -> Result<()> {
        let width = text.chars().count();
        let padding = self.width.saturating_sub(width);
        write!(&mut *self.output, "\r{text}{}", " ".repeat(padding))
            .context("failed to write download progress")?;
        self.output
            .flush()
            .context("failed to flush download progress")?;
        self.width = self.width.max(width);
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        writeln!(&mut *self.output).context("failed to finish download progress")?;
        self.output
            .flush()
            .context("failed to flush download progress")
    }
}

fn copy_with_progress(
    reader: &mut impl Read,
    writer: &mut impl Write,
    initial: u64,
    total: u64,
    label: &str,
    progress: &mut impl Write,
) -> Result<u64> {
    let mut buffer = [0_u8; 1024 * 1024];
    let started = std::time::Instant::now();
    let mut next_update = started + PROGRESS_INTERVAL;
    let mut copied = 0_u64;
    let mut downloaded = initial;
    let mut last_reported = initial;
    let mut progress_line = ProgressLine {
        output: progress,
        width: 0,
    };
    print_download_progress(
        &mut progress_line,
        label,
        downloaded,
        total,
        copied,
        started.elapsed().as_secs_f64(),
    )?;

    let result = (|| -> Result<u64> {
        loop {
            let count = reader
                .read(&mut buffer)
                .with_context(|| format!("failed while downloading {label}"))?;
            if count == 0 {
                break;
            }
            writer
                .write_all(&buffer[..count])
                .with_context(|| format!("failed while downloading {label}"))?;
            copied += count as u64;
            downloaded += count as u64;

            let now = std::time::Instant::now();
            if now >= next_update {
                print_download_progress(
                    &mut progress_line,
                    label,
                    downloaded,
                    total,
                    copied,
                    now.duration_since(started).as_secs_f64(),
                )?;
                last_reported = downloaded;
                next_update = now + PROGRESS_INTERVAL;
            }
        }
        if downloaded != last_reported {
            print_download_progress(
                &mut progress_line,
                label,
                downloaded,
                total,
                copied,
                started.elapsed().as_secs_f64(),
            )?;
        }
        Ok(copied)
    })();
    let finish_result = progress_line.finish();
    match result {
        Ok(copied) => {
            finish_result?;
            Ok(copied)
        }
        Err(error) => {
            let _ = finish_result;
            Err(error)
        }
    }
}

fn download_percent(downloaded: u64, total: u64) -> u64 {
    if total == 0 {
        return 100;
    }
    let percent = (downloaded as u128 * 100) / total as u128;
    percent.min(100) as u64
}

fn progress_bar(percent: u64, width: usize) -> String {
    let filled = ((percent.min(100) as usize * width) / 100).min(width);
    format!("[{}{}]", "=".repeat(filled), "-".repeat(width - filled))
}

fn format_transfer_rate(bytes: u64, seconds: f64) -> String {
    if bytes == 0 || seconds <= 0.0 {
        return "0 B/s".to_string();
    }
    let mut rate = bytes as f64 / seconds;
    let units = ["B/s", "KiB/s", "MiB/s", "GiB/s", "TiB/s"];
    let mut unit = 0;
    while rate >= 1024.0 && unit + 1 < units.len() {
        rate /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{rate:.0} B/s")
    } else {
        format!("{rate:.1} {}", units[unit])
    }
}

fn print_download_progress(
    progress: &mut ProgressLine<'_>,
    label: &str,
    downloaded: u64,
    total: u64,
    copied: u64,
    elapsed_seconds: f64,
) -> Result<()> {
    let percent = download_percent(downloaded, total);
    let rate = format_transfer_rate(copied, elapsed_seconds);
    progress.write(&format!(
        "{label} {} {percent:3}% {downloaded}/{} bytes, {rate}",
        progress_bar(percent, 20),
        total
    ))
}

fn suffixed(path: &Path, suffix: &str) -> PathBuf {
    let mut value = path.as_os_str().to_os_string();
    value.push(suffix);
    PathBuf::from(value)
}

fn replace_file(source: &Path, destination: &Path) -> Result<()> {
    if path_exists(destination) {
        let backup = suffixed(destination, ".old");
        if path_exists(&backup) {
            remove_path(&backup).ok();
        }
        fs::rename(destination, &backup)
            .with_context(|| format!("failed to back up {}", destination.display()))?;
        if let Err(error) = fs::rename(source, destination) {
            let _ = fs::rename(backup, destination);
            return Err(error)
                .with_context(|| format!("failed to replace {}", destination.display()));
        }
        remove_path(&backup).ok();
    } else {
        fs::rename(source, destination)
            .with_context(|| format!("failed to move {} into place", destination.display()))?;
    }
    Ok(())
}

fn file_sha256(path: &Path) -> Result<String> {
    let mut file =
        File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let mut hash = Sha256::new();
    let mut buffer = [0_u8; 1024 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    Ok(hex_digest(&hash.finalize()))
}

fn hex_digest(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn http_agent() -> Agent {
    Agent::new_with_config(
        ureq::config::Config::builder()
            .user_agent("keyhole-control")
            .build(),
    )
}

fn http_get(url: &str) -> Result<ureq::http::Response<ureq::Body>> {
    let agent = http_agent();
    let mut request = agent.get(url).header("User-Agent", "keyhole-control");
    if url.starts_with("https://api.github.com/") {
        request = request.header("Accept", "application/vnd.github+json");
    }
    request
        .call()
        .with_context(|| format!("failed to fetch {url}"))
}

// These are the SPKI public keys published by Keyhole in app/host/update-key.mjs.
const PUBLIC_KEYS: &[&str] = &[
    "MCowBQYDK2VwAyEAKC1HfnX6P8S3zJ2Qt3LyKlpbhk55VtJtUuOV3zws3r0=",
    "MCowBQYDK2VwAyEAVFtIByP1zOTyid8/NTiowAWvTBA6CgZ5CxCVu1yshxo=",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_only_engine_and_fixture_paths() {
        let top_level = "Keyhole-0.1.35";
        assert_eq!(
            selected_engine_path(
                "Keyhole-0.1.35/bin/keyhole-engine",
                top_level,
                "keyhole-engine"
            ),
            Some(PathBuf::from("bin/keyhole-engine"))
        );
        assert_eq!(
            selected_engine_path(
                "Keyhole-0.1.35/engine/fixtures/nemo-warm-1200.bin",
                top_level,
                "keyhole-engine"
            ),
            Some(PathBuf::from("fixtures/nemo-warm-1200.bin"))
        );
        assert_eq!(
            selected_engine_path(
                "./Keyhole-0.1.35/engine/fixtures/other.bin",
                top_level,
                "keyhole-engine"
            ),
            Some(PathBuf::from("fixtures/other.bin"))
        );
        assert!(
            selected_engine_path("Keyhole-0.1.35/bin/other", top_level, "keyhole-engine").is_none()
        );
        assert!(selected_engine_path(
            "Other-0.1.35/bin/keyhole-engine",
            top_level,
            "keyhole-engine"
        )
        .is_none());
        assert!(selected_engine_path(
            "Keyhole-0.1.35/engine/fixtures/../bin/keyhole-engine",
            top_level,
            "keyhole-engine"
        )
        .is_none());
        assert!(selected_engine_path(
            "Keyhole-0.1.35//bin/keyhole-engine",
            top_level,
            "keyhole-engine"
        )
        .is_none());
    }

    #[test]
    fn verifies_keyhole_release_signature() {
        // Test vector from the v0.1.35 Linux release and its .sig asset.
        let sha256 = "5a959ad9dc3a020f2961ab75daf30fa64c7104f36e4fcffff59778d7ad60d813";
        let signature = "YTjWjdvaFeRNr04ly6bZu3qTDcc2LPXY2+hElAD9PJMHYlRHrzAAJbmPhvpXPPIC5WUQ3AHk6qv5mdWFJZrTCg==";
        verify_release_signature(
            "0.1.35",
            "Keyhole-0.1.35-linux-x64.tar.gz",
            sha256,
            signature,
        )
        .unwrap();
        assert!(verify_release_signature(
            "0.1.36",
            "Keyhole-0.1.35-linux-x64.tar.gz",
            sha256,
            signature,
        )
        .is_err());
    }

    #[test]
    fn rejects_invalid_signature_data() {
        assert!(decode_verifying_key("not base64").is_err());
        assert!(verify_release_signature("0.1.35", "archive", "sha", "not base64").is_err());
    }

    #[test]
    fn installed_version_does_not_describe_an_override() {
        let directory = tempfile::tempdir().unwrap();
        let data = directory.path().to_path_buf();
        let paths = Paths {
            catalog: data.join("models.toml"),
            config: data.join("config.toml"),
            models: data.join("models"),
            engine: data.join("bin/keyhole-engine"),
            warm: data.join("fixtures/nemo-warm-1200.bin"),
            run: data.join("run"),
            data: data.clone(),
        };
        fs::write(
            data.join("engine.toml"),
            "version = \"0.1.35\"\nexecutable = \"keyhole-engine\"\narchive_sha256 = \"abc\"\nrelease_url = \"https://example.invalid/release\"\n",
        )
        .unwrap();

        assert_eq!(
            installed_engine_version(&paths, &paths.engine),
            Some("0.1.35".to_string())
        );
        assert_eq!(installed_engine_version(&paths, Path::new("/bin/sh")), None);
    }

    #[test]
    fn progress_copy_preserves_bytes_and_calculates_percent() {
        let input = vec![7_u8; 10];
        let mut reader = std::io::Cursor::new(input);
        let mut output = Vec::new();
        let mut progress = Vec::new();
        let copied =
            copy_with_progress(&mut reader, &mut output, 5, 25, "test", &mut progress).unwrap();

        assert_eq!(copied, 10);
        assert_eq!(output, vec![7_u8; 10]);
        assert_eq!(download_percent(5, 25), 20);
        assert_eq!(download_percent(15, 25), 60);
        assert_eq!(download_percent(u64::MAX, u64::MAX), 100);
        assert_eq!(download_percent(0, 0), 100);
        let progress = String::from_utf8(progress).unwrap();
        assert!(progress.contains("20% 5/25 bytes, 0 B/s"));
        assert!(progress.contains("60% 15/25 bytes"));
        assert!(progress.contains("/s"));
    }

    #[test]
    fn progress_copy_reports_completion_with_bar_and_rate() {
        let mut reader = std::io::Cursor::new(vec![7_u8; 10]);
        let mut output = Vec::new();
        let mut progress = Vec::new();
        copy_with_progress(&mut reader, &mut output, 0, 10, "test", &mut progress).unwrap();

        let progress = String::from_utf8(progress).unwrap();
        assert!(progress.contains("100% 10/10 bytes"));
        assert!(progress.contains("[====================]"));
        assert!(progress.contains("/s"));
        assert!(progress.starts_with('\r'));
        assert_eq!(progress.matches('\n').count(), 1);
        assert_eq!(progress_bar(50, 20), "[==========----------]");
        assert_eq!(format_transfer_rate(2 * 1024 * 1024, 2.0), "1.0 MiB/s");
        assert_eq!(format_transfer_rate(0, 2.0), "0 B/s");
    }

    #[test]
    fn progress_updates_after_interval_on_same_line() {
        struct SlowReader {
            sent: bool,
        }

        impl Read for SlowReader {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                if self.sent {
                    return Ok(0);
                }
                std::thread::sleep(PROGRESS_INTERVAL + std::time::Duration::from_millis(50));
                self.sent = true;
                buffer[..1024].fill(7);
                Ok(1024)
            }
        }

        let mut reader = SlowReader { sent: false };
        let mut output = Vec::new();
        let mut progress = Vec::new();
        copy_with_progress(&mut reader, &mut output, 0, 2048, "test", &mut progress).unwrap();

        let progress = String::from_utf8(progress).unwrap();
        assert!(progress.contains("1024/2048 bytes"));
        assert!(progress.matches('\r').count() >= 2);
        assert_eq!(progress.matches('\n').count(), 1);

        let mut rendered = Vec::new();
        {
            let mut line = ProgressLine {
                output: &mut rendered,
                width: 0,
            };
            line.write("first").unwrap();
            line.write("x").unwrap();
            line.finish().unwrap();
        }
        assert_eq!(String::from_utf8(rendered).unwrap(), "\rfirst\rx    \n");
    }

    #[test]
    fn resumed_download_uses_part_file_and_finishes() {
        use std::net::TcpListener;
        use std::sync::mpsc;
        use std::thread;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let body = vec![7_u8; 10];
        let body_hash = hex_digest(&Sha256::digest(&body));
        let directory = tempfile::tempdir().unwrap();
        let destination = directory.path().join("model");
        let part = suffixed(&destination, ".part");
        fs::write(&part, &body[..5]).unwrap();
        let asset = FetchAsset {
            url: format!("http://{address}/model"),
            destination: destination.clone(),
            size: body.len() as u64,
            sha256: body_hash,
            label: "local model".to_string(),
        };
        let response_body = body.clone();
        let (request_tx, request_rx) = mpsc::channel();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0_u8; 1024];
            let count = stream.read(&mut request).unwrap();
            request_tx
                .send(String::from_utf8_lossy(&request[..count]).to_string())
                .unwrap();
            let header = "HTTP/1.1 206 Partial Content\r\nContent-Length: 5\r\nContent-Range: bytes 5-9/10\r\nConnection: close\r\n\r\n";
            stream.write_all(header.as_bytes()).unwrap();
            stream.write_all(&response_body[5..]).unwrap();
        });

        download_file(&asset).unwrap();
        server.join().unwrap();
        let request = request_rx.recv().unwrap().to_ascii_lowercase();
        assert!(request.contains("range: bytes=5-"));
        assert_eq!(fs::read(destination).unwrap(), body);
        assert!(!part.exists());
    }

    #[test]
    fn asset_info_tracks_local_model_and_engine_files() {
        let directory = tempfile::tempdir().unwrap();
        let data = directory.path().to_path_buf();
        let paths = Paths {
            catalog: data.join("models.toml"),
            config: data.join("config.toml"),
            models: data.join("models"),
            engine: data.join("bin/keyhole-engine"),
            warm: data.join("fixtures/nemo-warm-1200.bin"),
            run: data.join("run"),
            data: data.clone(),
        };
        let catalog = Catalog::bundled().unwrap();
        let model = catalog.find_model("nemochonk-gsq-iq3s").unwrap();
        let model_directory = model.directory(&paths.models);
        fs::create_dir_all(&model_directory).unwrap();
        fs::write(model_directory.join(&model.shards[0].name), b"shard").unwrap();
        let head_path = model.head.as_ref().unwrap().local_path(&paths.models);
        fs::create_dir_all(head_path.parent().unwrap()).unwrap();
        fs::write(head_path, b"head").unwrap();
        fs::create_dir_all(paths.engine.parent().unwrap()).unwrap();
        fs::write(&paths.engine, b"engine").unwrap();
        fs::create_dir_all(paths.warm.parent().unwrap()).unwrap();
        fs::write(&paths.warm, b"warm").unwrap();
        fs::write(
            data.join("engine.toml"),
            "version = \"0.1.35\"\nexecutable = \"keyhole-engine\"\narchive_sha256 = \"abc\"\nrelease_url = \"https://example.invalid/release\"\n",
        )
        .unwrap();

        let info = asset_info(&paths, &catalog, &model.id);
        let model_info = info
            .models
            .iter()
            .find(|candidate| candidate.id == model.id)
            .unwrap();
        assert_eq!(model_info.shards_present, 1);
        assert_eq!(model_info.shards_total, 1);
        assert_eq!(model_info.extras_present, 1);
        assert_eq!(model_info.extras_total, 2);
        assert_eq!(info.active_model, model.id);
        assert_eq!(info.engine_version.as_deref(), Some("0.1.35"));
        assert!(info.engine_present);
        assert!(info.warmup_present);
    }
}
