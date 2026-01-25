//! Coursier-based resolver backend.
//!
//! Uses Coursier CLI for dependency resolution with JSON output for
//! structured dependency graph information.

use std::io::Write as IoWrite;
use std::path::PathBuf;
use std::process::Stdio;

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use serde::Deserialize;
use tokio::process::Command;
use tracing::{debug, info, warn};

use super::{Resolution, ResolvedArtifact, Resolver};
use crate::config::{Config, CoursierConfig};

const CACHE_DIR: &str = ".cache/jvmdeer";

/// Coursier JSON output from `cs fetch --json-output-file`.
#[derive(Debug, Deserialize)]
struct CoursierOutput {
    dependencies: Vec<CoursierArtifact>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CoursierArtifact {
    coord: String,
    #[serde(default)]
    direct_dependencies: Vec<String>,
}

/// Checksum with metadata about where it was found.
struct Checksum {
    value: String,
    is_sha256: bool,
    repository: String,
}

/// Coursier resolver that shells out to the `cs` CLI.
pub struct CoursierResolver {
    binary: PathBuf,
}

impl CoursierResolver {
    pub fn new() -> Self {
        Self::with_config(&CoursierConfig::default())
    }

    pub fn with_config(config: &CoursierConfig) -> Self {
        let config = config.clone().with_env_overrides();
        Self {
            binary: Self::find_binary(&config),
        }
    }

    fn find_binary(config: &CoursierConfig) -> PathBuf {
        // 1. Explicit config path
        if let Some(path) = &config.binary {
            let p = PathBuf::from(path);
            if p.exists() {
                debug!("Using Coursier from config: {}", p.display());
                return p;
            }
            warn!("Configured Coursier path does not exist: {}", p.display());
        }

        // 2. Search PATH
        for name in ["cs", "coursier"] {
            if let Some(p) = find_in_path(name) {
                debug!("Found Coursier in PATH: {}", p.display());
                return p;
            }
        }

        // 3. Check cache
        if let Some(p) = Self::cached_path()
            && p.exists()
        {
            debug!("Using cached Coursier: {}", p.display());
            return p;
        }

        // Will attempt download later
        PathBuf::from("cs")
    }

    fn cached_path() -> Option<PathBuf> {
        dirs::home_dir().map(|h| h.join(CACHE_DIR).join("cs"))
    }

    async fn ensure_binary(&self, config: &CoursierConfig) -> Result<PathBuf> {
        if self.binary.exists() {
            return Ok(self.binary.clone());
        }

        let config = config.clone().with_env_overrides();
        let (url, sha256) = match &config.url {
            Some(u) => (u.as_str(), config.sha256.as_deref()),
            None => Self::default_download_url(),
        };

        info!("Downloading Coursier from {url}");
        Self::download(url, sha256).await
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    const fn default_download_url() -> (&'static str, Option<&'static str>) {
        (
            "https://github.com/coursier/coursier/releases/latest/download/cs-aarch64-apple-darwin.gz",
            None,
        )
    }

    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    const fn default_download_url() -> (&'static str, Option<&'static str>) {
        (
            "https://github.com/coursier/coursier/releases/latest/download/cs-x86_64-apple-darwin.gz",
            None,
        )
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    const fn default_download_url() -> (&'static str, Option<&'static str>) {
        (
            "https://github.com/coursier/coursier/releases/latest/download/cs-x86_64-pc-linux.gz",
            None,
        )
    }

    #[cfg(not(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "x86_64")
    )))]
    const fn default_download_url() -> (&'static str, Option<&'static str>) {
        (
            "https://github.com/coursier/coursier/releases/latest/download/coursier.jar",
            None,
        )
    }

    async fn download(url: &str, expected_sha256: Option<&str>) -> Result<PathBuf> {
        let cache_path = Self::cached_path().context("Could not determine cache directory")?;

        if let Some(parent) = cache_path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        // Download
        let data = download_bytes(url).await?;

        // Decompress if needed
        let content = if std::path::Path::new(url)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("gz"))
        {
            decompress_gzip(&data)?
        } else {
            data
        };

        // Verify checksum if provided
        if let Some(expected) = expected_sha256 {
            let actual = sha256_hex(&content);
            if actual != expected {
                bail!("SHA256 mismatch:\n  expected: {expected}\n  actual: {actual}");
            }
        }

        // Write to cache
        let mut file = std::fs::File::create(&cache_path)?;
        file.write_all(&content)?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&cache_path, std::fs::Permissions::from_mode(0o755))?;
        }

        info!("Downloaded Coursier to {}", cache_path.display());
        Ok(cache_path)
    }

    /// Resolve dependencies using Coursier's JSON output.
    async fn fetch_dependencies(&self, config: &Config) -> Result<Vec<CoursierArtifact>> {
        let binary = self.ensure_binary(&config.coursier).await?;
        let json_path = std::env::temp_dir().join(format!("jvmdeer-{}.json", std::process::id()));

        let mut cmd = Command::new(&binary);
        cmd.arg("fetch").arg("--json-output-file").arg(&json_path);

        for repo in &config.repositories {
            cmd.arg("-r").arg(repo);
        }
        for exclusion in &config.exclusions {
            cmd.arg("-E").arg(exclusion);
        }
        for dep in &config.dependencies {
            cmd.arg(dep);
        }

        debug!("Running: {:?}", cmd);

        let output = cmd
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .await
            .context("Failed to run Coursier")?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            bail!("Coursier failed: {stderr}");
        }

        let json = std::fs::read_to_string(&json_path)
            .with_context(|| format!("Failed to read {}", json_path.display()))?;
        let _ = std::fs::remove_file(&json_path);

        let result: CoursierOutput = serde_json::from_str(&json)?;
        Ok(result.dependencies)
    }
}

impl Default for CoursierResolver {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Resolver for CoursierResolver {
    async fn resolve(&self, config: &Config) -> Result<Resolution> {
        let deps = self.fetch_dependencies(config).await?;
        debug!("Resolved {} artifacts", deps.len());

        let mut artifacts = Vec::with_capacity(deps.len());

        for dep in deps {
            let (group_id, artifact_id, version) = match parse_coordinate(&dep.coord) {
                Ok(c) => c,
                Err(e) => {
                    warn!("{e}");
                    continue;
                }
            };

            let checksum =
                fetch_checksum(&group_id, &artifact_id, &version, &config.repositories).await;

            artifacts.push(ResolvedArtifact {
                group_id,
                artifact_id,
                version,
                sha256: checksum
                    .as_ref()
                    .filter(|c| c.is_sha256)
                    .map(|c| c.value.clone()),
                sha1: checksum
                    .as_ref()
                    .filter(|c| !c.is_sha256)
                    .map(|c| c.value.clone()),
                repository: checksum.map(|c| c.repository),
                dependencies: dep.direct_dependencies,
            });
        }

        Ok(Resolution { artifacts })
    }

    fn name(&self) -> &'static str {
        "coursier"
    }
}

// ============================================================================
// Coordinate and URL helpers
// ============================================================================

fn parse_coordinate(coord: &str) -> Result<(String, String, String)> {
    let parts: Vec<&str> = coord.split(':').collect();
    if parts.len() >= 3 {
        Ok((
            parts[0].to_string(),
            parts[1].to_string(),
            parts[2].to_string(),
        ))
    } else {
        bail!("Invalid coordinate: {coord}")
    }
}

/// Generate Maven repository path for an artifact.
pub fn maven_path(group: &str, artifact: &str, version: &str, ext: &str) -> String {
    format!(
        "/{}/{}/{}/{}-{}.{}",
        group.replace('.', "/"),
        artifact,
        version,
        artifact,
        version,
        ext
    )
}

/// Generate full Maven URL for an artifact.
pub fn maven_url(repo: &str, group: &str, artifact: &str, version: &str, ext: &str) -> String {
    format!(
        "{}{}",
        repo.trim_end_matches('/'),
        maven_path(group, artifact, version, ext)
    )
}

/// Generate Maven URL with classifier.
#[allow(dead_code)]
pub fn maven_url_with_classifier(
    repo: &str,
    group: &str,
    artifact: &str,
    version: &str,
    classifier: &str,
    ext: &str,
) -> String {
    format!(
        "{}/{}/{}/{}/{}-{}-{}.{}",
        repo.trim_end_matches('/'),
        group.replace('.', "/"),
        artifact,
        version,
        artifact,
        version,
        classifier,
        ext
    )
}

// ============================================================================
// Checksum fetching
// ============================================================================

/// Fetch checksum from any configured repository (tries SHA256 first, then SHA1).
async fn fetch_checksum(
    group: &str,
    artifact: &str,
    version: &str,
    repos: &[String],
) -> Option<Checksum> {
    let path = maven_path(group, artifact, version, "jar");

    // Try SHA256 from each repo
    for repo in repos {
        let url = format!("{}{}.sha256", repo.trim_end_matches('/'), path);
        if let Some(hash) = fetch_hash(&url, 64).await {
            debug!("Found SHA256 for {group}:{artifact}:{version} from {repo}");
            return Some(Checksum {
                value: hash,
                is_sha256: true,
                repository: repo.clone(),
            });
        }
    }

    // Fallback to SHA1
    for repo in repos {
        let url = format!("{}{}.sha1", repo.trim_end_matches('/'), path);
        if let Some(hash) = fetch_hash(&url, 40).await {
            debug!("Found SHA1 for {group}:{artifact}:{version} from {repo}");
            return Some(Checksum {
                value: hash,
                is_sha256: false,
                repository: repo.clone(),
            });
        }
    }

    warn!("No checksum found for {group}:{artifact}:{version}");
    None
}

/// Fetch and validate a hash from URL.
async fn fetch_hash(url: &str, expected_len: usize) -> Option<String> {
    let text = fetch_text(url).await.ok()?;
    let hash = text.split_whitespace().next()?.trim();

    if hash.len() == expected_len && hash.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(hash.to_string())
    } else {
        None
    }
}

// ============================================================================
// HTTP and utilities
// ============================================================================

fn find_in_path(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths).find_map(|dir| {
            let p = dir.join(name);
            p.is_file().then_some(p)
        })
    })
}

async fn download_bytes(url: &str) -> Result<Vec<u8>> {
    let output = Command::new("curl")
        .args(["-fsSL", url])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await?;

    if !output.status.success() {
        bail!(
            "Download failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(output.stdout)
}

async fn fetch_text(url: &str) -> Result<String> {
    let output = Command::new("curl")
        .args(["-fsSL", "--max-time", "10", url])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await?;

    if !output.status.success() {
        bail!("Failed to fetch {url}");
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

fn decompress_gzip(data: &[u8]) -> Result<Vec<u8>> {
    use std::io::Read;
    let mut decoder = flate2::read::GzDecoder::new(data);
    let mut out = Vec::new();
    decoder.read_to_end(&mut out)?;
    Ok(out)
}

fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(data))
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_maven_path() {
        assert_eq!(
            maven_path("org.jetbrains.kotlin", "kotlin-stdlib", "2.3.0", "jar"),
            "/org/jetbrains/kotlin/kotlin-stdlib/2.3.0/kotlin-stdlib-2.3.0.jar"
        );
    }

    #[test]
    fn test_maven_url() {
        assert_eq!(
            maven_url(
                "https://repo1.maven.org/maven2",
                "com.google.guava",
                "guava",
                "33.0.0-jre",
                "jar"
            ),
            "https://repo1.maven.org/maven2/com/google/guava/guava/33.0.0-jre/guava-33.0.0-jre.jar"
        );
    }

    #[test]
    fn test_parse_coordinate() {
        let (g, a, v) = parse_coordinate("com.google.guava:guava:33.0.0-jre").unwrap();
        assert_eq!(g, "com.google.guava");
        assert_eq!(a, "guava");
        assert_eq!(v, "33.0.0-jre");
    }

    #[test]
    fn test_parse_coordinate_invalid() {
        assert!(parse_coordinate("invalid").is_err());
        assert!(parse_coordinate("group:artifact").is_err());
    }
}
