//! Lockfile handling for reproducible builds.

use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::resolver::Resolution;

/// Lockfile format for pinning dependencies.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Lockfile {
    /// Lockfile format version.
    pub version: u32,

    /// Resolved artifacts with checksums.
    pub artifacts: Vec<LockedArtifact>,
}

/// A locked artifact with full metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LockedArtifact {
    /// Maven coordinate (group:artifact:version).
    pub coordinate: String,

    /// Group ID.
    pub group_id: String,

    /// Artifact ID.
    pub artifact_id: String,

    /// Version.
    pub version: String,

    /// SHA256 checksum.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,

    /// SHA1 checksum (fallback).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha1: Option<String>,

    /// Repository URL where artifact was found.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,

    /// Direct dependencies (coordinates).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dependencies: Vec<String>,
}

impl Lockfile {
    /// Current lockfile format version.
    pub const VERSION: u32 = 1;

    /// Create a new empty lockfile.
    pub const fn new() -> Self {
        Self {
            version: Self::VERSION,
            artifacts: Vec::new(),
        }
    }

    /// Load lockfile from a JSON file.
    pub fn load(path: &Path) -> Result<Self> {
        let content = std::fs::read_to_string(path)
            .with_context(|| format!("Failed to read lockfile: {}", path.display()))?;

        serde_json::from_str(&content)
            .with_context(|| format!("Failed to parse lockfile: {}", path.display()))
    }

    /// Save lockfile to a JSON file.
    pub fn save(&self, path: &Path) -> Result<()> {
        // Ensure parent directory exists
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let json = serde_json::to_string_pretty(self)?;
        std::fs::write(path, json)
            .with_context(|| format!("Failed to write lockfile: {}", path.display()))
    }

    /// Create lockfile from a resolution.
    pub fn from_resolution(resolution: &Resolution) -> Self {
        let artifacts = resolution
            .artifacts
            .iter()
            .map(|a| LockedArtifact {
                coordinate: format!("{}:{}:{}", a.group_id, a.artifact_id, a.version),
                group_id: a.group_id.clone(),
                artifact_id: a.artifact_id.clone(),
                version: a.version.clone(),
                sha256: a.sha256.clone(),
                sha1: a.sha1.clone(),
                repository: a.repository.clone(),
                dependencies: vec![], // TODO: Track dep graph
            })
            .collect();

        Self {
            version: Self::VERSION,
            artifacts,
        }
    }

    /// Convert lockfile back to a resolution.
    pub fn into_resolution(self) -> Resolution {
        let artifacts = self
            .artifacts
            .into_iter()
            .map(|a| crate::resolver::ResolvedArtifact {
                group_id: a.group_id,
                artifact_id: a.artifact_id,
                version: a.version,
                sha256: a.sha256,
                sha1: a.sha1,
                repository: a.repository,
            })
            .collect();

        Resolution { artifacts }
    }
}

impl Default for Lockfile {
    fn default() -> Self {
        Self::new()
    }
}
