//! Configuration file parsing (deps.json).

use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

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
