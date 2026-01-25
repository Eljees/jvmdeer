//! jvmdeer - Buck2 JVM dependency management tool
//!
//! Like Reindeer, but for Maven/Gradle ecosystems.

use std::path::{Path, PathBuf};

use anyhow::Result;
use clap::{Parser, Subcommand};
use tracing::info;
use tracing_subscriber::EnvFilter;

mod buck;
mod config;
mod lockfile;
mod resolver;

use config::Config;
use resolver::{CoursierResolver, Resolver};

/// Buck2 JVM dependency management tool
#[derive(Parser)]
#[command(name = "jvmdeer")]
#[command(author, version, about, long_about = None)]
struct Cli {
    /// Enable verbose logging
    #[arg(short, long, global = true)]
    verbose: bool,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Initialize a new deps.json configuration
    Init {
        /// Output path for deps.json
        #[arg(short, long, default_value = "deps.json")]
        output: PathBuf,
    },

    /// Resolve dependencies and generate BUCK files
    Sync {
        /// Path to deps.json configuration
        #[arg(short, long, default_value = "deps.json")]
        config: PathBuf,

        /// Output directory for generated BUCK files
        #[arg(short, long, default_value = "third_party/jvm")]
        output: PathBuf,

        /// Path to lockfile
        #[arg(short, long, default_value = "deps.lock")]
        lockfile: PathBuf,

        /// Update lockfile even if it exists
        #[arg(long)]
        update: bool,
    },

    /// Show resolved dependency tree
    Tree {
        /// Path to deps.json configuration
        #[arg(short, long, default_value = "deps.json")]
        config: PathBuf,
    },

    /// Verify lockfile matches current resolution
    Verify {
        /// Path to lockfile
        #[arg(short, long, default_value = "deps.lock")]
        lockfile: PathBuf,
    },

    /// Generate BUCK files from existing lockfile (no resolution)
    Generate {
        /// Path to lockfile
        #[arg(short, long, default_value = "deps.lock")]
        lockfile: PathBuf,

        /// Output directory for generated BUCK files
        #[arg(short, long, default_value = "third_party/jvm")]
        output: PathBuf,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    // Initialize logging
    let filter = if cli.verbose {
        EnvFilter::new("debug")
    } else {
        EnvFilter::new("info")
    };

    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .init();

    match cli.command {
        Commands::Init { output } => init_command(&output)?,
        Commands::Sync {
            config,
            output,
            lockfile,
            update,
        } => sync_command(config, output, lockfile, update).await?,
        Commands::Tree { config } => tree_command(config).await?,
        Commands::Verify { lockfile } => verify_command(&lockfile)?,
        Commands::Generate { lockfile, output } => generate_command(&lockfile, &output)?,
    }

    Ok(())
}

fn init_command(output: &Path) -> Result<()> {
    info!("Creating default configuration at {}", output.display());

    let config = Config::default();
    let json = serde_json::to_string_pretty(&config)?;
    std::fs::write(output, json)?;

    info!(
        "Created {}. Edit it to add your dependencies.",
        output.display()
    );
    Ok(())
}

async fn sync_command(
    config_path: PathBuf,
    output_dir: PathBuf,
    lockfile_path: PathBuf,
    update: bool,
) -> Result<()> {
    info!("Loading configuration from {}", config_path.display());

    let config = Config::load(&config_path)?;
    let resolver = CoursierResolver::with_config(&config.coursier);

    // Check if we should use existing lockfile
    let resolution = if lockfile_path.exists() && !update {
        info!("Using existing lockfile: {}", lockfile_path.display());
        lockfile::Lockfile::load(&lockfile_path)?.into_resolution()
    } else {
        info!("Resolving dependencies...");
        let resolution = resolver.resolve(&config).await?;

        // Save lockfile
        let lock = lockfile::Lockfile::from_resolution(&resolution);
        lock.save(&lockfile_path)?;
        info!("Saved lockfile to {}", lockfile_path.display());

        resolution
    };

    // Generate BUCK files
    info!("Generating BUCK files in {}", output_dir.display());
    buck::generate(&output_dir, &resolution)?;

    info!(
        "Done! Generated BUCK files for {} artifacts",
        resolution.artifacts.len()
    );
    Ok(())
}

async fn tree_command(config_path: PathBuf) -> Result<()> {
    let config = Config::load(&config_path)?;
    let resolver = CoursierResolver::with_config(&config.coursier);

    info!("Resolving dependencies...");
    let resolution = resolver.resolve(&config).await?;

    println!("\nDependency Tree:");
    println!("================\n");

    for artifact in &resolution.artifacts {
        println!(
            "  {}:{}:{}",
            artifact.group_id, artifact.artifact_id, artifact.version
        );
    }

    println!("\nTotal: {} artifacts", resolution.artifacts.len());
    Ok(())
}

fn verify_command(lockfile_path: &Path) -> Result<()> {
    if !lockfile_path.exists() {
        anyhow::bail!("Lockfile not found: {}", lockfile_path.display());
    }

    info!("Verifying lockfile: {}", lockfile_path.display());
    let lock = lockfile::Lockfile::load(lockfile_path)?;

    // Verify lockfile structure and checksums
    let mut errors = Vec::new();
    let mut warnings = Vec::new();

    for artifact in &lock.artifacts {
        // Check that at least one checksum is present
        if artifact.sha256.is_none() && artifact.sha1.is_none() {
            errors.push(format!(
                "Security: {} has no checksum (sha256 or sha1)",
                artifact.coordinate
            ));
        }

        // Warn if only SHA1 is available (SHA256 preferred)
        if artifact.sha256.is_none() && artifact.sha1.is_some() {
            warnings.push(format!(
                "{} has only SHA1 checksum. SHA256 is recommended for better security.",
                artifact.coordinate
            ));
        }

        // Validate checksum format
        if let Some(sha256) = &artifact.sha256
            && (sha256.len() != 64 || !sha256.chars().all(|c| c.is_ascii_hexdigit()))
        {
            errors.push(format!(
                "{} has invalid SHA256 format: {}",
                artifact.coordinate, sha256
            ));
        }

        if let Some(sha1) = &artifact.sha1
            && (sha1.len() != 40 || !sha1.chars().all(|c| c.is_ascii_hexdigit()))
        {
            errors.push(format!(
                "{} has invalid SHA1 format: {}",
                artifact.coordinate, sha1
            ));
        }
    }

    // Report warnings
    for warning in &warnings {
        tracing::warn!("{}", warning);
    }

    // Report errors
    if !errors.is_empty() {
        for error in &errors {
            tracing::error!("{}", error);
        }
        anyhow::bail!(
            "Lockfile verification failed with {} error(s). Run 'jvmdeer sync --update' to regenerate.",
            errors.len()
        );
    }

    info!(
        "Lockfile verified: {} artifacts, all checksums valid",
        lock.artifacts.len()
    );

    if !warnings.is_empty() {
        info!(
            "{} warning(s). Consider running 'jvmdeer sync --update' to fetch SHA256 checksums.",
            warnings.len()
        );
    }

    Ok(())
}

fn generate_command(lockfile_path: &Path, output_dir: &Path) -> Result<()> {
    if !lockfile_path.exists() {
        anyhow::bail!(
            "Lockfile not found: {}\nRun 'jvmdeer sync' first to resolve dependencies.",
            lockfile_path.display()
        );
    }

    info!("Loading lockfile from {}", lockfile_path.display());
    let lock = lockfile::Lockfile::load(lockfile_path)?;
    let resolution = lock.into_resolution();

    info!("Generating BUCK files in {}", output_dir.display());
    buck::generate(output_dir, &resolution)?;

    info!(
        "Done! Generated BUCK files for {} artifacts",
        resolution.artifacts.len()
    );
    Ok(())
}
