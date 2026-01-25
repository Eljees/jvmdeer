//! Coursier-based resolver backend.
//!
//! Uses the Coursier CLI (`cs` or `coursier`) for dependency resolution.

use std::process::Stdio;

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use tokio::process::Command;
use tracing::{debug, warn};

use super::{Resolution, ResolvedArtifact, Resolver};
use crate::config::Config;

/// Coursier resolver that shells out to the `cs` CLI.
pub struct CoursierResolver {
    /// Path to coursier binary (cs or coursier).
    binary: String,
}

impl CoursierResolver {
    /// Create a new Coursier resolver.
    ///
    /// Attempts to find `cs` or `coursier` in PATH.
    pub fn new() -> Self {
        // Try to find coursier binary
        let binary = if which_exists("cs") {
            "cs".to_string()
        } else if which_exists("coursier") {
            "coursier".to_string()
        } else {
            // Default to cs, will fail at resolve time
            "cs".to_string()
        };

        Self { binary }
    }

    /// Create with a specific binary path.
    #[allow(dead_code)]
    pub fn with_binary(binary: impl Into<String>) -> Self {
        Self {
            binary: binary.into(),
        }
    }

    /// Resolve dependencies using coursier resolve command.
    async fn resolve_coordinates(&self, config: &Config) -> Result<Vec<String>> {
        let mut cmd = Command::new(&self.binary);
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

            // Try to get SHA256 using coursier fetch
            let sha256 = self
                .fetch_checksum(coord, &config.repositories, "sha256")
                .await
                .ok();

            let sha1 = if sha256.is_none() {
                self.fetch_checksum(coord, &config.repositories, "sha1")
                    .await
                    .ok()
            } else {
                None
            };

            artifacts.push(ResolvedArtifact {
                group_id,
                artifact_id,
                version,
                sha256,
                sha1,
                repository: None,
            });
        }

        Ok(artifacts)
    }

    /// Fetch a specific checksum for an artifact.
    async fn fetch_checksum(
        &self,
        coord: &str,
        repos: &[String],
        checksum_type: &str,
    ) -> Result<String> {
        let mut cmd = Command::new(&self.binary);
        cmd.arg("fetch");
        cmd.arg("--checksums").arg(checksum_type);

        for repo in repos {
            cmd.arg("-r").arg(repo);
        }

        cmd.arg(coord);

        let output = cmd
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .await?;

        if !output.status.success() {
            bail!("Failed to fetch checksum for {coord}");
        }

        // Parse checksum from output
        // Coursier outputs the file path, we need to read the checksum file
        // For now, we'll skip this and let Buck2 handle verification
        bail!("Checksum fetching not yet implemented")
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

/// Check if a binary exists in PATH.
fn which_exists(name: &str) -> bool {
    std::process::Command::new("which")
        .arg(name)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}
