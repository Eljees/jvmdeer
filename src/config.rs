//! Configuration file parsing (deps.json).

use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// Coursier configuration for custom binary/download.
///
/// Similar to `rules_jvm_external`'s `COURSIER_URL` and `COURSIER_SHA256` env vars.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CoursierConfig {
    /// Explicit path to Coursier binary (optional).
    /// Takes precedence over auto-discovery and download.
    /// Can also be set via `COURSIER_PATH` env var.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binary: Option<String>,

    /// Download URL for Coursier JAR/binary (optional).
    /// If set and no binary is found, jvmdeer will download from this URL.
    /// Can also be set via `COURSIER_URL` env var.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,

    /// SHA256 checksum for verifying downloaded Coursier binary (optional).
    /// Recommended when using a custom URL.
    /// Can also be set via `COURSIER_SHA256` env var.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

impl CoursierConfig {
    /// Create config with values from environment variables merged in.
    /// Environment variables take precedence over config file values.
    pub fn with_env_overrides(self) -> Self {
        Self {
            binary: std::env::var("COURSIER_PATH").ok().or(self.binary),
            url: std::env::var("COURSIER_URL").ok().or(self.url),
            sha256: std::env::var("COURSIER_SHA256").ok().or(self.sha256),
        }
    }
}

/// jvmdeer configuration from deps.json.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// Maven repositories to search.
    #[serde(default = "default_repositories")]
    pub repositories: Vec<String>,

    /// Direct dependencies (Maven coordinates).
    #[serde(default)]
    pub dependencies: Vec<String>,

    /// Global exclusions.
    #[serde(default)]
    pub exclusions: Vec<String>,

    /// Whether to fetch sources JARs.
    #[serde(default)]
    pub fetch_sources: bool,

    /// Whether to fetch javadoc JARs.
    #[serde(default)]
    pub fetch_javadoc: bool,

    /// Resolver backend to use.
    #[serde(default)]
    pub resolver: ResolverBackend,

    /// Coursier-specific configuration (optional).
    /// Allows specifying custom binary path, download URL, and SHA256.
    #[serde(default, skip_serializing_if = "is_default_coursier_config")]
    pub coursier: CoursierConfig,
}

/// Helper to skip serializing default `CoursierConfig`.
const fn is_default_coursier_config(config: &CoursierConfig) -> bool {
    config.binary.is_none() && config.url.is_none() && config.sha256.is_none()
}

fn default_repositories() -> Vec<String> {
    vec![
        "https://repo1.maven.org/maven2/".to_string(),
        "https://maven.google.com/".to_string(),
    ]
}

/// Available resolver backends.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResolverBackend {
    /// Coursier CLI (requires `cs` in PATH).
    #[default]
    Coursier,
    /// Native antler resolver (planned).
    Antler,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            repositories: default_repositories(),
            dependencies: vec!["org.jetbrains.kotlin:kotlin-stdlib:2.3.0".to_string()],
            exclusions: vec![],
            fetch_sources: false,
            fetch_javadoc: false,
            resolver: ResolverBackend::default(),
            coursier: CoursierConfig::default(),
        }
    }
}

impl Config {
    /// Load configuration from a JSON file.
    pub fn load(path: &Path) -> Result<Self> {
        let content = std::fs::read_to_string(path)
            .with_context(|| format!("Failed to read config file: {}", path.display()))?;

        serde_json::from_str(&content)
            .with_context(|| format!("Failed to parse config file: {}", path.display()))
    }

    /// Save configuration to a JSON file.
    #[allow(dead_code)]
    pub fn save(&self, path: &Path) -> Result<()> {
        let json = serde_json::to_string_pretty(self)?;
        std::fs::write(path, json)
            .with_context(|| format!("Failed to write config file: {}", path.display()))
    }
}
