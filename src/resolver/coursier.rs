//! Coursier-based resolver backend.
//!
//! Uses the Coursier CLI (`cs` or `coursier`) for dependency resolution.
//! Supports custom Coursier binaries via config or environment variables.

use std::io::Write as IoWrite;
use std::path::PathBuf;
use std::process::Stdio;

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use tokio::process::Command;
use tracing::{debug, info, warn};

use super::{Resolution, ResolvedArtifact, Resolver};
use crate::config::{Config, CoursierConfig};

/// Default cache directory for jvmdeer within user's home.
const CACHE_DIR: &str = ".cache/jvmdeer";

/// Coursier resolver that shells out to the `cs` CLI.
pub struct CoursierResolver {
    /// Path to coursier binary (cs or coursier).
    binary: PathBuf,
}

impl CoursierResolver {
    /// Create a new Coursier resolver with default configuration.
    ///
    /// Attempts to find `cs` or `coursier` in PATH.
    pub fn new() -> Self {
        Self::with_config(&CoursierConfig::default())
    }

    /// Create a Coursier resolver with custom configuration.
    ///
    /// Configuration is merged with environment variables, where env vars
    /// take precedence (`COURSIER_PATH`, `COURSIER_URL`, `COURSIER_SHA256`).
    pub fn with_config(config: &CoursierConfig) -> Self {
        let config = config.clone().with_env_overrides();
        let binary = Self::resolve_binary(&config);
        Self { binary }
    }

    /// Resolve the Coursier binary path from config, env, or auto-discovery.
    fn resolve_binary(config: &CoursierConfig) -> PathBuf {
        // Priority 1: Explicit path from config/env
        if let Some(binary) = &config.binary {
            let path = PathBuf::from(binary);
            if path.exists() {
                debug!("Using Coursier from explicit path: {}", path.display());
                return path;
            }
            warn!(
                "Configured Coursier path does not exist: {}",
                path.display()
            );
        }

        // Priority 2: Look in PATH
        if let Some(path) = find_in_path("cs") {
            debug!("Found Coursier at: {}", path.display());
            return path;
        }
        if let Some(path) = find_in_path("coursier") {
            debug!("Found Coursier at: {}", path.display());
            return path;
        }

        // Priority 3: Check cache directory
        if let Some(cached) = Self::cached_binary_path()
            && cached.exists() {
                debug!("Using cached Coursier: {}", cached.display());
                return cached;
            }

        // Default to cs, will attempt download or fail at resolve time
        debug!("No Coursier found, will attempt download or fail at resolve time");
        PathBuf::from("cs")
    }

    /// Get the path where Coursier would be cached.
    fn cached_binary_path() -> Option<PathBuf> {
        dirs::home_dir().map(|home| home.join(CACHE_DIR).join("cs"))
    }

    /// Ensure Coursier is available, downloading if necessary.
    async fn ensure_coursier(&self, config: &CoursierConfig) -> Result<PathBuf> {
        // If the binary exists and is executable, use it
        if self.binary.exists() {
            return Ok(self.binary.clone());
        }

        // If we have a download URL configured, try to download
        let config = config.clone().with_env_overrides();
        if let Some(url) = &config.url {
            info!("Downloading Coursier from {}", url);
            return Self::download_coursier(url, config.sha256.as_deref()).await;
        }

        // Try to download from official releases as fallback
        info!("Coursier not found, attempting to download from official releases");
        let (url, sha256) = Self::default_download_url();
        Self::download_coursier(url, sha256).await
    }

    /// Get the default download URL for the current platform.
    const fn default_download_url() -> (&'static str, Option<&'static str>) {
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            (
                "https://github.com/coursier/coursier/releases/latest/download/cs-aarch64-apple-darwin.gz",
                None, // SHA256 changes with each release
            )
        }
        #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
        {
            (
                "https://github.com/coursier/coursier/releases/latest/download/cs-x86_64-apple-darwin.gz",
                None,
            )
        }
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        {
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
        {
            // Fallback to JAR version (requires Java)
            (
                "https://github.com/coursier/coursier/releases/latest/download/coursier.jar",
                None,
            )
        }
    }

    /// Download Coursier from URL and optionally verify SHA256.
    async fn download_coursier(url: &str, expected_sha256: Option<&str>) -> Result<PathBuf> {
        let cache_path =
            Self::cached_binary_path().context("Could not determine cache directory")?;

        // Create cache directory
        if let Some(parent) = cache_path.parent() {
            std::fs::create_dir_all(parent).context("Failed to create cache directory")?;
        }

        // Download the file
        let response = reqwest_download(url).await?;

        // Decompress if gzipped
        let is_gzipped = std::path::Path::new(url)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("gz"));
        let content = if is_gzipped {
            decompress_gzip(&response)?
        } else {
            response
        };

        // Verify SHA256 if provided
        if let Some(expected) = expected_sha256 {
            let actual = sha256_hex(&content);
            if actual != expected {
                bail!(
                    "SHA256 mismatch for Coursier download:\n  expected: {expected}\n  actual: {actual}"
                );
            }
            debug!("SHA256 verified: {}", actual);
        }

        // Write to cache
        let mut file = std::fs::File::create(&cache_path)
            .context("Failed to create Coursier cache file")?;
        file.write_all(&content)?;

        // Make executable on Unix
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = file.metadata()?.permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&cache_path, perms)?;
        }

        info!("Downloaded Coursier to {}", cache_path.display());
        Ok(cache_path)
    }

    /// Create with a specific binary path.
    #[allow(dead_code)]
    pub fn with_binary(binary: impl Into<PathBuf>) -> Self {
        Self {
            binary: binary.into(),
        }
    }

    /// Resolve dependencies using coursier resolve command.
    async fn resolve_coordinates(&self, config: &Config) -> Result<Vec<String>> {
        let binary = self.ensure_coursier(&config.coursier).await?;
        let mut cmd = Command::new(&binary);
        cmd.arg("resolve");

        // Add repositories
        for repo in &config.repositories {
            cmd.arg("-r").arg(repo);
        }

        // Add exclusions
        for exclusion in &config.exclusions {
            cmd.arg("-E").arg(exclusion);
        }

        // Add dependencies
        for dep in &config.dependencies {
            cmd.arg(dep);
        }

        debug!("Running: {:?}", cmd);

        let output = cmd
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .await
            .context("Failed to execute coursier. Is it installed? (brew install coursier/formulas/coursier)")?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            bail!("Coursier resolve failed: {stderr}");
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        let coordinates: Vec<String> = stdout
            .lines()
            .filter(|line| !line.is_empty())
            .map(String::from)
            .collect();

        Ok(coordinates)
    }

    /// Fetch checksums for artifacts.
    async fn fetch_checksums(
        &self,
        coordinates: &[String],
        config: &Config,
    ) -> Result<Vec<ResolvedArtifact>> {
        let mut artifacts = Vec::new();

        for coord in coordinates {
            let parts: Vec<&str> = coord.split(':').collect();
            if parts.len() < 3 {
                warn!("Invalid coordinate: {}", coord);
                continue;
            }

            let group_id = parts[0].to_string();
            let artifact_id = parts[1].to_string();
            let version = parts[2].to_string();

            // Try to get SHA256 from Maven repository
            let sha256 = self
                .fetch_checksum_from_repo(&group_id, &artifact_id, &version, &config.repositories)
                .await
                .ok();

            let sha1 = if sha256.is_none() {
                self.fetch_sha1_from_repo(&group_id, &artifact_id, &version, &config.repositories)
                    .await
                    .ok()
            } else {
                None
            };

            // Determine which repository the artifact came from
            let repository = self
                .find_artifact_repository(
                    &group_id,
                    &artifact_id,
                    &version,
                    &config.repositories,
                )
                .await;

            artifacts.push(ResolvedArtifact {
                group_id,
                artifact_id,
                version,
                sha256,
                sha1,
                repository,
            });
        }

        Ok(artifacts)
    }

    /// Fetch SHA256 checksum from Maven repository .sha256 file.
    async fn fetch_checksum_from_repo(
        &self,
        group_id: &str,
        artifact_id: &str,
        version: &str,
        repos: &[String],
    ) -> Result<String> {
        let jar_path = maven_path(group_id, artifact_id, version, "jar");

        for repo in repos {
            let url = format!(
                "{}{}.sha256",
                repo.trim_end_matches('/'),
                jar_path
            );

            match fetch_text(&url).await {
                Ok(content) => {
                    // SHA256 file usually contains just the hash, sometimes with filename
                    let checksum = content
                        .split_whitespace()
                        .next()
                        .unwrap_or(&content)
                        .trim()
                        .to_string();

                    // Validate it looks like a SHA256
                    if checksum.len() == 64 && checksum.chars().all(|c| c.is_ascii_hexdigit()) {
                        debug!("Found SHA256 for {}:{}:{}: {}", group_id, artifact_id, version, checksum);
                        return Ok(checksum);
                    }
                }
                Err(e) => {
                    debug!("SHA256 not found at {}: {}", url, e);
                }
            }
        }

        bail!(
            "SHA256 not found for {group_id}:{artifact_id}:{version}"
        )
    }

    /// Fetch SHA1 checksum from Maven repository .sha1 file.
    async fn fetch_sha1_from_repo(
        &self,
        group_id: &str,
        artifact_id: &str,
        version: &str,
        repos: &[String],
    ) -> Result<String> {
        let jar_path = maven_path(group_id, artifact_id, version, "jar");

        for repo in repos {
            let url = format!(
                "{}{}.sha1",
                repo.trim_end_matches('/'),
                jar_path
            );

            match fetch_text(&url).await {
                Ok(content) => {
                    // SHA1 file usually contains just the hash, sometimes with filename
                    let checksum = content
                        .split_whitespace()
                        .next()
                        .unwrap_or(&content)
                        .trim()
                        .to_string();

                    // Validate it looks like a SHA1
                    if checksum.len() == 40 && checksum.chars().all(|c| c.is_ascii_hexdigit()) {
                        debug!("Found SHA1 for {}:{}:{}: {}", group_id, artifact_id, version, checksum);
                        return Ok(checksum);
                    }
                }
                Err(e) => {
                    debug!("SHA1 not found at {}: {}", url, e);
                }
            }
        }

        bail!(
            "SHA1 not found for {group_id}:{artifact_id}:{version}"
        )
    }

    /// Find which repository contains the artifact.
    async fn find_artifact_repository(
        &self,
        group_id: &str,
        artifact_id: &str,
        version: &str,
        repos: &[String],
    ) -> Option<String> {
        let jar_path = maven_path(group_id, artifact_id, version, "jar");

        for repo in repos {
            let url = format!("{}{}", repo.trim_end_matches('/'), jar_path);

            // Just check if the artifact exists (HEAD request would be better)
            if check_url_exists(&url).await {
                return Some(repo.clone());
            }
        }

        None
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
        // First, resolve all coordinates
        let coordinates = self.resolve_coordinates(config).await?;

        debug!("Resolved {} coordinates", coordinates.len());

        // Then fetch checksums
        let artifacts = self.fetch_checksums(&coordinates, config).await?;

        Ok(Resolution { artifacts })
    }

    fn name(&self) -> &'static str {
        "coursier"
    }
}

/// Generate Maven repository path for an artifact.
pub fn maven_path(group_id: &str, artifact_id: &str, version: &str, extension: &str) -> String {
    let group_path = group_id.replace('.', "/");
    format!(
        "/{group_path}/{artifact_id}/{version}/{artifact_id}-{version}.{extension}"
    )
}

/// Generate full Maven URL for an artifact.
pub fn maven_url(
    repo_url: &str,
    group_id: &str,
    artifact_id: &str,
    version: &str,
    extension: &str,
) -> String {
    format!(
        "{}{}",
        repo_url.trim_end_matches('/'),
        maven_path(group_id, artifact_id, version, extension)
    )
}

/// Generate Maven URL with classifier (e.g., sources, javadoc).
#[allow(dead_code)]
pub fn maven_url_with_classifier(
    repo_url: &str,
    group_id: &str,
    artifact_id: &str,
    version: &str,
    classifier: &str,
    extension: &str,
) -> String {
    let group_path = group_id.replace('.', "/");
    format!(
        "{}/{}/{}/{}/{}-{}-{}.{}",
        repo_url.trim_end_matches('/'),
        group_path,
        artifact_id,
        version,
        artifact_id,
        version,
        classifier,
        extension
    )
}

/// Find a binary in PATH.
fn find_in_path(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths).find_map(|dir| {
            let full_path = dir.join(name);
            if full_path.is_file() {
                Some(full_path)
            } else {
                None
            }
        })
    })
}

/// Download content from URL using curl (tokio process).
async fn reqwest_download(url: &str) -> Result<Vec<u8>> {
    let output = Command::new("curl")
        .args(["-fsSL", url])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .context("Failed to execute curl")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("Download failed: {stderr}");
    }

    Ok(output.stdout)
}

/// Fetch text content from URL.
async fn fetch_text(url: &str) -> Result<String> {
    let output = Command::new("curl")
        .args(["-fsSL", "--max-time", "10", url])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .context("Failed to execute curl")?;

    if !output.status.success() {
        bail!("Failed to fetch {url}");
    }

    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

/// Check if a URL exists (returns 200 status).
async fn check_url_exists(url: &str) -> bool {
    let result = Command::new("curl")
        .args(["-fsSL", "--head", "--max-time", "5", url])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await;

    result.map(|s| s.success()).unwrap_or(false)
}

/// Decompress gzip content.
fn decompress_gzip(data: &[u8]) -> Result<Vec<u8>> {
    use std::io::Read;
    let mut decoder = flate2::read::GzDecoder::new(data);
    let mut decompressed = Vec::new();
    decoder
        .read_to_end(&mut decompressed)
        .context("Failed to decompress gzip data")?;
    Ok(decompressed)
}

/// Calculate SHA256 hash and return as hex string.
fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(data);
    let result = hasher.finalize();
    hex::encode(result)
}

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
                "org.jetbrains.kotlin",
                "kotlin-stdlib",
                "2.3.0",
                "jar"
            ),
            "https://repo1.maven.org/maven2/org/jetbrains/kotlin/kotlin-stdlib/2.3.0/kotlin-stdlib-2.3.0.jar"
        );
    }

    #[test]
    fn test_maven_url_with_classifier() {
        assert_eq!(
            maven_url_with_classifier(
                "https://repo1.maven.org/maven2/",
                "org.jetbrains.kotlin",
                "kotlin-stdlib",
                "2.3.0",
                "sources",
                "jar"
            ),
            "https://repo1.maven.org/maven2/org/jetbrains/kotlin/kotlin-stdlib/2.3.0/kotlin-stdlib-2.3.0-sources.jar"
        );
    }

    #[test]
    fn test_find_in_path() {
        // This should find common binaries
        assert!(find_in_path("ls").is_some() || find_in_path("dir").is_some());
    }
}
