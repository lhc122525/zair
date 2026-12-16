//! The official ACP agent registry (<https://agentclientprotocol.com>), the same
//! data that powers the registry pages in Zed and JetBrains IDEs.

use std::collections::HashMap;
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

use i18n::t;
use serde::Deserialize;
use sha2::Digest as _;

use crate::acp::CustomAcpAgent;

const REGISTRY_URL: &str = "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json";
const REGISTRY_CACHE_FILE: &str = "registry.json";
const ICONS_DIR: &str = "icons";
const AGENTS_DIR: &str = "agents";
/// Refreshing on every modal open hammers the CDN; the data moves a few times a week.
const CACHE_FRESH_FOR: Duration = Duration::from_secs(60 * 60);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// Guards against a broken CDN entry looping forever or filling the disk.
const MAX_DOWNLOAD_BYTES: u64 = 1024 * 1024 * 1024;

fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(DOWNLOAD_TIMEOUT)
        .build()
        .unwrap_or_default()
}

pub fn registry_dir() -> PathBuf {
    paths::data_dir().join("registry")
}

fn cache_file() -> PathBuf {
    registry_dir().join(REGISTRY_CACHE_FILE)
}

fn icons_dir() -> PathBuf {
    registry_dir().join(ICONS_DIR)
}

fn agent_install_dir(id: &str) -> PathBuf {
    registry_dir().join(AGENTS_DIR).join(id)
}

#[derive(Clone, Debug, Deserialize)]
pub struct RegistryIndex {
    #[serde(default)]
    pub agents: Vec<RegistryEntry>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct RegistryEntry {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    #[serde(default)]
    pub repository: Option<String>,
    #[serde(default)]
    pub website: Option<String>,
    #[serde(default)]
    pub license_url: Option<String>,
    #[serde(default)]
    pub icon: Option<String>,
    pub distribution: RegistryDistribution,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct RegistryDistribution {
    #[serde(default)]
    pub binary: Option<HashMap<String, RegistryBinaryTarget>>,
    #[serde(default)]
    pub npx: Option<RegistryPackage>,
    #[serde(default)]
    pub uvx: Option<RegistryPackage>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct RegistryPackage {
    pub package: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct RegistryBinaryTarget {
    pub archive: String,
    pub cmd: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
}

/// How an entry runs on this machine, resolved once from the entry's
/// `distribution`. Like Zed, a binary for the current platform wins over `npx`.
#[derive(Clone, Debug, PartialEq)]
pub enum RegistryLaunch {
    Npx {
        package: String,
        args: Vec<String>,
        env: Vec<(String, String)>,
    },
    Uvx {
        package: String,
        args: Vec<String>,
        env: Vec<(String, String)>,
    },
    Binary {
        target: RegistryBinaryTarget,
    },
    /// No distribution matches this platform.
    Unsupported,
}

impl RegistryLaunch {
    /// The program the launch resolves to before installing: `npx`, `uvx`, or
    /// nothing (binary launches download their own executable).
    pub fn program(&self) -> Option<&str> {
        match self {
            Self::Npx { .. } => Some("npx"),
            Self::Uvx { .. } => Some("uvx"),
            Self::Binary { .. } | Self::Unsupported => None,
        }
    }

    fn sorted_env(env: &HashMap<String, String>) -> Vec<(String, String)> {
        let mut env: Vec<(String, String)> =
            env.iter().map(|(key, value)| (key.clone(), value.clone())).collect();
        env.sort();
        env
    }
}

fn platform_keys() -> &'static [&'static str] {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => &["windows-x86_64"],
        ("windows", "aarch64") => &["windows-aarch64"],
        ("macos", "aarch64") => &["darwin-aarch64"],
        ("macos", "x86_64") => &["darwin-x86_64"],
        ("linux", "aarch64") if cfg!(target_env = "musl") => {
            &["linux-aarch64-musl", "linux-aarch64"]
        }
        ("linux", "aarch64") => &["linux-aarch64", "linux-aarch64-musl"],
        ("linux", "x86_64") if cfg!(target_env = "musl") => &["linux-x86_64-musl", "linux-x86_64"],
        ("linux", "x86_64") => &["linux-x86_64", "linux-x86_64-musl"],
        _ => &[],
    }
}

pub fn launch_on_current_platform(entry: &RegistryEntry) -> RegistryLaunch {
    let keys = platform_keys();
    if let Some(binary) = &entry.distribution.binary {
        for key in keys {
            if let Some(target) = binary.get(*key) {
                return RegistryLaunch::Binary {
                    target: target.clone(),
                };
            }
        }
    }
    match (&entry.distribution.npx, &entry.distribution.uvx) {
        (Some(package), _) => RegistryLaunch::Npx {
            package: package.package.clone(),
            args: package.args.clone(),
            env: RegistryLaunch::sorted_env(&package.env),
        },
        (None, Some(package)) => RegistryLaunch::Uvx {
            package: package.package.clone(),
            args: package.args.clone(),
            env: RegistryLaunch::sorted_env(&package.env),
        },
        (None, None) => RegistryLaunch::Unsupported,
    }
}

/// Whether the runner a launch needs is already usable; binary launches don't
/// need one because Zair downloads the executable itself.
pub fn launch_runner_installed(launch: &RegistryLaunch) -> bool {
    match launch.program() {
        Some(program) => crate::executable::find_on_paths(program, Vec::new()).is_some(),
        None => true,
    }
}

/// The registry entry an agent was installed from, so the modal can offer
/// updates and removal per entry instead of matching by command line.
pub fn from_registry_launch(entry: &RegistryEntry, launch: &RegistryLaunch) -> CustomAcpAgent {
    let mut agent = CustomAcpAgent {
        id: uuid::Uuid::new_v4().to_string(),
        name: entry.name.clone(),
        command: String::new(),
        args: Vec::new(),
        env: Vec::new(),
        registry_id: Some(entry.id.clone()),
    };
    match launch {
        RegistryLaunch::Npx { package, args, env } => {
            // `-y` skips npx's install prompt; the package spec carries the pinned version.
            agent.command = "npx".to_owned();
            agent.args = [vec!["-y".to_owned(), package.clone()], args.clone()].concat();
            agent.env = env.clone();
        }
        RegistryLaunch::Uvx { package, args, env } => {
            agent.command = "uvx".to_owned();
            agent.args = [vec![package.clone()], args.clone()].concat();
            agent.env = env.clone();
        }
        RegistryLaunch::Binary { target } => {
            agent.command = String::new();
            agent.args = target.args.clone();
            agent.env = RegistryLaunch::sorted_env(&target.env);
        }
        RegistryLaunch::Unsupported => {}
    }
    agent
}

/// Adds the registry entry to the user's agents, downloading and unpacking
/// binary distributions. The returned agent still needs to be saved.
pub async fn install_registry_agent(
    entry: &RegistryEntry,
    launch: &RegistryLaunch,
) -> Result<CustomAcpAgent, String> {
    let mut agent = from_registry_launch(entry, launch);
    if let RegistryLaunch::Binary { target } = launch {
        let executable = install_binary(&entry.id, target).await?;
        agent.command = executable.to_string_lossy().into_owned();
    }
    Ok(agent)
}

/// Deletes the downloaded files of an agent installed from a registry binary.
pub fn remove_installed_binary(agent: &CustomAcpAgent) {
    let Some(id) = &agent.registry_id else {
        return;
    };
    let dir = agent_install_dir(id);
    if !dir.starts_with(registry_dir()) {
        return;
    }
    if let Err(error) = std::fs::remove_dir_all(&dir) {
        if error.kind() != std::io::ErrorKind::NotFound {
            log::warn!("couldn't remove {}: {error}", dir.display());
        }
    }
}

/// Cached entries from a previous fetch, so the registry opens with content
/// even while offline.
pub fn load_cached_registry() -> Option<Vec<RegistryEntry>> {
    let bytes = std::fs::read(cache_file()).ok()?;
    match serde_json::from_slice::<RegistryIndex>(&bytes) {
        Ok(index) => Some(index.agents),
        Err(error) => {
            log::warn!("couldn't parse the cached ACP registry: {error}");
            None
        }
    }
}

pub fn registry_cache_fresh() -> bool {
    std::fs::metadata(cache_file())
        .and_then(|metadata| metadata.modified())
        .ok()
        .is_some_and(|modified| modified.elapsed().unwrap_or_default() < CACHE_FRESH_FOR)
}

/// Fetches the registry over the network and refreshes the disk cache.
pub async fn fetch_registry() -> Result<Vec<RegistryEntry>, String> {
    let client = http_client();
    let response = client
        .get(REGISTRY_URL)
        .send()
        .await
        .map_err(|error| t!("Couldn't reach the agent registry: {error}", error = error).to_string())?;
    if !response.status().is_success() {
        return Err(
            t!("the agent registry returned {status}", status = response.status()).to_string()
        );
    }
    let bytes = response
        .bytes()
        .await
        .map_err(|error| t!("the agent registry response was cut short: {error}", error = error).to_string())?;
    let index: RegistryIndex = serde_json::from_slice(&bytes)
        .map_err(|error| t!("the agent registry response couldn't be parsed: {error}", error = error).to_string())?;
    if let Err(error) = crate::accounts::write_file_atomic(&cache_file(), &bytes, true) {
        log::warn!("couldn't cache the ACP registry: {error}");
    }
    Ok(index.agents)
}

/// Downloads the entry's icon once and returns its cached path afterwards.
pub async fn ensure_icon(id: &str, icon_url: &str) -> Result<PathBuf, String> {
    let icons = icons_dir();
    let path = icons.join(format!("{id}.svg"));
    if path.is_file() {
        return Ok(path);
    }
    if let Some(parent) = path.parent()
        && let Err(error) = tokio::fs::create_dir_all(parent).await
    {
        return Err(error.to_string());
    }
    let client = http_client();
    let response = client
        .get(icon_url)
        .send()
        .await
        .map_err(|error| error.to_string())?;
    if !response.status().is_success() {
        return Err(t!("the icon returned {status}", status = response.status()).to_string());
    }
    let bytes = response
        .bytes()
        .await
        .map_err(|error| error.to_string())?;
    if bytes.len() > 1024 * 1024 {
        return Err(t!("the icon is too large").to_string());
    }
    crate::accounts::write_file_atomic(&path, &bytes, true)?;
    Ok(path)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ArchiveFormat {
    Zip,
    TarGz,
    TarBz2,
    Raw,
}

fn archive_format(archive_url: &str) -> ArchiveFormat {
    let path = archive_url
        .split(['?', '#'])
        .next()
        .unwrap_or(archive_url)
        .to_ascii_lowercase();
    if path.ends_with(".zip") {
        ArchiveFormat::Zip
    } else if path.ends_with(".tar.gz") || path.ends_with(".tgz") {
        ArchiveFormat::TarGz
    } else if path.ends_with(".tar.bz2") || path.ends_with(".tbz2") {
        ArchiveFormat::TarBz2
    } else {
        ArchiveFormat::Raw
    }
}

/// Joins an archive member onto `dir`, refusing anything that would write
/// outside it (zip-slip).
fn safe_target(dir: &Path, relative: &str) -> Option<PathBuf> {
    let mut path = dir.to_path_buf();
    for component in Path::new(relative).components() {
        match component {
            Component::Normal(part) => path.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::Prefix(_) | Component::RootDir => return None,
        }
    }
    Some(path)
}

async fn download_to_file(
    client: &reqwest::Client,
    url: &str,
    destination: &Path,
) -> Result<String, String> {
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|error| t!("the download failed: {error}", error = error).to_string())?;
    if !response.status().is_success() {
        return Err(t!("the download returned {status}", status = response.status()).to_string());
    }
    let mut file = tokio::fs::File::create(destination)
        .await
        .map_err(|error| error.to_string())?;
    let mut digest = sha2::Sha256::new();
    let mut written: u64 = 0;
    let mut stream = response.bytes_stream();
    use futures::StreamExt as _;
    use tokio::io::AsyncWriteExt as _;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| {
            t!("the download failed: {error}", error = error).to_string()
        })?;
        written = written.checked_add(chunk.len() as u64).ok_or_else(|| {
            t!("the download is too large").to_string()
        })?;
        if written > MAX_DOWNLOAD_BYTES {
            return Err(t!("the download is too large").to_string());
        }
        digest.update(&chunk);
        file.write_all(&chunk)
            .await
            .map_err(|error| error.to_string())?;
    }
    file.flush()
        .await
        .map_err(|error| error.to_string())?;
    Ok(hex::encode(digest.finalize()))
}

fn verify_sha256(actual: &str, expected: Option<&str>) -> Result<(), String> {
    let Some(expected) = expected.map(str::trim).filter(|expected| !expected.is_empty()) else {
        return Ok(());
    };
    if actual.eq_ignore_ascii_case(expected.trim_start_matches("sha256:")) {
        Ok(())
    } else {
        Err(t!("the download's checksum didn't match").to_string())
    }
}

async fn install_binary(id: &str, target: &RegistryBinaryTarget) -> Result<PathBuf, String> {
    let dir = agent_install_dir(id);
    if !dir.starts_with(registry_dir()) {
        return Err(t!("the agent id can't be used as an install folder").to_string());
    }
    let Some(destination) = safe_target(&dir, &target.cmd) else {
        return Err(t!("the agent's command escapes its install folder").to_string());
    };
    let client = http_client();
    let started = Instant::now();
    match archive_format(&target.archive) {
        ArchiveFormat::Raw => {
            if let Some(parent) = destination.parent()
                && let Err(error) = tokio::fs::create_dir_all(parent).await
            {
                return Err(error.to_string());
            }
            let digest = download_to_file(&client, &target.archive, &destination).await?;
            verify_sha256(&digest, target.sha256.as_deref())?;
        }
        format => {
            if let Err(error) = std::fs::remove_dir_all(&dir)
                && error.kind() != std::io::ErrorKind::NotFound
            {
                return Err(error.to_string());
            }
            if let Err(error) = std::fs::create_dir_all(&dir) {
                return Err(error.to_string());
            }
            let staging = dir.join("download.zair-tmp");
            let digest = download_to_file(&client, &target.archive, &staging).await?;
            let checksum_result = verify_sha256(&digest, target.sha256.as_deref());
            let extract_result = checksum_result.and_then(|()| extract(&staging, &dir, format));
            if let Err(error) = std::fs::remove_file(&staging)
                && error.kind() != std::io::ErrorKind::NotFound
            {
                log::warn!("couldn't remove {}: {error}", staging.display());
            }
            extract_result?;
        }
    }
    if !destination.is_file() {
        return Err(t!(
            "{path} wasn't in the archive",
            path = destination.display()
        )
        .to_string());
    }
    #[cfg(unix)]
    if let Err(error) = std::fs::set_permissions(
        &destination,
        std::fs::Permissions::from_mode(0o755),
    ) {
        log::warn!("couldn't make {} executable: {error}", destination.display());
    }
    tracing::debug!(target: "agent_harness::registry", id, "installed in {:?}", started.elapsed());
    Ok(destination)
}

fn extract(staging: &Path, dir: &Path, format: ArchiveFormat) -> Result<(), String> {
    match format {
        ArchiveFormat::Zip => extract_zip(staging, dir),
        ArchiveFormat::TarGz => extract_tar(staging, dir, |file| {
            Box::new(flate2::read::GzDecoder::new(file))
        }),
        ArchiveFormat::TarBz2 => extract_tar(staging, dir, |file| {
            Box::new(bzip2_rs::DecoderReader::new(file))
        }),
        ArchiveFormat::Raw => Ok(()),
    }
}

fn extract_zip(staging: &Path, dir: &Path) -> Result<(), String> {
    let file = std::fs::File::open(staging).map_err(|error| error.to_string())?;
    let mut archive = zip::ZipArchive::new(file).map_err(|error| error.to_string())?;
    for index in 0..archive.len() {
        let mut member = archive.by_index(index).map_err(|error| error.to_string())?;
        let Some(path) = safe_target(dir, member.name()) else {
            continue;
        };
        if member.is_dir() {
            std::fs::create_dir_all(&path).map_err(|error| error.to_string())?;
            continue;
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let mut contents = Vec::with_capacity(member.size() as usize);
        member
            .read_to_end(&mut contents)
            .map_err(|error| error.to_string())?;
        std::fs::write(&path, &contents).map_err(|error| error.to_string())?;
        #[cfg(unix)]
        if let Some(mode) = member.unix_mode() {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).ok();
        }
    }
    Ok(())
}

fn extract_tar(
    staging: &Path,
    dir: &Path,
    decode: impl FnOnce(std::fs::File) -> Box<dyn std::io::Read>,
) -> Result<(), String> {
    let file = std::fs::File::open(staging).map_err(|error| error.to_string())?;
    let mut archive = tar::Archive::new(decode(file));
    archive.set_preserve_permissions(false);
    for entry in archive.entries().map_err(|error| error.to_string())? {
        let mut entry = entry.map_err(|error| error.to_string())?;
        let Ok(path_in_archive) = entry.path() else {
            continue;
        };
        let Some(path) = safe_target(dir, &path_in_archive.to_string_lossy()) else {
            continue;
        };
        let entry_type = entry.header().entry_type();
        if entry_type.is_dir() {
            std::fs::create_dir_all(&path).map_err(|error| error.to_string())?;
            continue;
        }
        if !entry_type.is_file() {
            continue;
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let mut contents = Vec::new();
        entry
            .read_to_end(&mut contents)
            .map_err(|error| error.to_string())?;
        std::fs::write(&path, &contents).map_err(|error| error.to_string())?;
        #[cfg(unix)]
        {
            let mode = entry.header().mode().unwrap_or(0);
            if mode != 0 {
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).ok();
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(distribution: &str) -> RegistryEntry {
        serde_json::from_str::<RegistryEntry>(&format!(
            r#"{{
                "id": "test-agent",
                "name": "Test Agent",
                "version": "1.2.3",
                "description": "A test agent",
                "distribution": {distribution}
            }}"#
        ))
        .unwrap()
    }

    #[test]
    fn registry_entries_parse_with_optional_fields_missing() {
        let agent = entry(r#"{ "npx": { "package": "@acp/test@1.2.3", "args": ["--acp"] } }"#);
        assert_eq!(agent.id, "test-agent");
        assert!(agent.repository.is_none());
        assert!(agent.icon.is_none());
    }

    #[test]
    fn binaries_win_over_npx_only_for_the_current_platform() {
        let agent = entry(
            r#"{
                "npx": { "package": "@acp/test@1.2.3" },
                "binary": {
                    "darwin-aarch64": { "archive": "https://x.test/a.tar.gz", "cmd": "test" },
                    "windows-x86_64": { "archive": "https://x.test/a.zip", "cmd": "test.exe" }
                }
            }"#,
        );
        let launch = launch_on_current_platform(&agent);
        if cfg!(target_os = "macos") && cfg!(target_arch = "aarch64") {
            assert!(matches!(launch, RegistryLaunch::Binary { .. }));
        } else if cfg!(target_os = "windows") && cfg!(target_arch = "x86_64") {
            assert!(matches!(launch, RegistryLaunch::Binary { .. }));
        } else {
            assert!(matches!(launch, RegistryLaunch::Npx { .. }));
        }
    }

    #[test]
    fn uvx_is_the_last_resort_and_missing_distributions_are_unsupported() {
        let uvx = entry(r#"{ "uvx": { "package": "fast-agent-acp" } }"#);
        assert!(matches!(
            launch_on_current_platform(&uvx),
            RegistryLaunch::Uvx { .. }
        ));
        let none = entry(r#"{ }"#);
        assert_eq!(
            launch_on_current_platform(&none),
            RegistryLaunch::Unsupported
        );
    }

    #[test]
    fn npx_launches_pin_the_package_behind_yes() {
        let agent = entry(r#"{ "npx": { "package": "@acp/test@1.2.3", "args": ["--acp"] } }"#);
        let launch = launch_on_current_platform(&agent);
        let installed = from_registry_launch(&agent, &launch);
        assert_eq!(installed.registry_id.as_deref(), Some("test-agent"));
        assert_eq!(installed.name, "Test Agent");
        assert_eq!(installed.command, "npx");
        assert_eq!(installed.args, ["-y", "@acp/test@1.2.3", "--acp"]);
    }

    #[test]
    fn uvx_launches_run_the_package_directly() {
        let agent = entry(r#"{ "uvx": { "package": "fast-agent-acp", "env": { "B": "2", "A": "1" } } }"#);
        let launch = launch_on_current_platform(&agent);
        let installed = from_registry_launch(&agent, &launch);
        assert_eq!(installed.command, "uvx");
        assert_eq!(installed.args, ["fast-agent-acp"]);
        assert_eq!(installed.env, [("A".to_owned(), "1".to_owned()), ("B".to_owned(), "2".to_owned())]);
    }

    #[test]
    fn archive_formats_come_from_the_url() {
        assert_eq!(archive_format("https://x.test/a.zip?token=1"), ArchiveFormat::Zip);
        assert_eq!(archive_format("https://x.test/a.tar.gz"), ArchiveFormat::TarGz);
        assert_eq!(archive_format("https://x.test/a.tgz"), ArchiveFormat::TarGz);
        assert_eq!(archive_format("https://x.test/a.tar.bz2"), ArchiveFormat::TarBz2);
        assert_eq!(archive_format("https://x.test/a.tbz2"), ArchiveFormat::TarBz2);
        assert_eq!(
            archive_format("https://x.test/agent-cli.exe"),
            ArchiveFormat::Raw
        );
    }

    #[test]
    fn safe_targets_stay_in_the_folder() {
        let dir = Path::new("/agents/test");
        assert_eq!(
            safe_target(dir, "bin/agent.exe").as_deref(),
            Some(Path::new("/agents/test/bin/agent.exe"))
        );
        assert_eq!(
            safe_target(dir, "./agent").as_deref(),
            Some(Path::new("/agents/test/agent"))
        );
        assert_eq!(safe_target(dir, "../escape"), None);
        assert_eq!(safe_target(dir, "bin/../../escape"), None);
        if cfg!(windows) {
            assert_eq!(safe_target(dir, "C:\\evil"), None);
        }
        assert_eq!(safe_target(dir, "/absolute"), None);
    }
}
