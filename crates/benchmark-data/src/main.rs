//! Rebuild or audit benchmark data. Run at the workspace root.
mod catalog;
mod episodes;
mod evidence;
mod fetch;
mod inventory;
mod pack;
mod search;
mod streamline;
mod traffic;

use anyhow::{Result, ensure};
use clap::{Parser, Subcommand, ValueEnum};
use std::{
    num::NonZeroU32,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, ValueEnum, Eq, PartialEq)]
enum Split {
    Validation,
    Holdout,
}

impl Split {
    const BOTH: [Self; 2] = [Self::Validation, Self::Holdout];
    fn name(self) -> &'static str {
        match self {
            Self::Validation => "validation",
            Self::Holdout => "holdout",
        }
    }
}

/// Offline benchmark data tools. Run from the root of the workspace.
#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    command: Operation,
}

#[derive(clap::Args)]
struct CaptureMode {
    /// Read the original metadata captures from disk.
    #[arg(long, conflicts_with = "fetch")]
    archive: Option<PathBuf>,
    /// Request public metadata. The default is offline.
    #[arg(long)]
    fetch: bool,
}

#[derive(Subcommand)]
enum Operation {
    /// Check source identities, then reproduce six evaluation packs offline.
    Check {
        /// Check direct relations against the pinned Anime Offline Database.
        #[arg(long)]
        database: Option<PathBuf>,
        /// Check the external IDs in the pinned Fribb crosswalk.
        #[arg(long)]
        mapping: Option<PathBuf>,
    },
    /// Rebuild both search packs from the reviewed titles.
    Search { output: PathBuf },
    /// Download the reviewed public search requests to a new directory.
    CaptureSearch { directory: PathBuf },
    /// Verify the catalog draw against an existing capture directory.
    AuditSearch { directory: PathBuf },
    /// Import the two historical controls from a Streamline catalog snapshot.
    ImportStreamline { source: PathBuf, output: PathBuf },
    /// Build both grouping packs from the pinned database and crosswalk.
    Grouping {
        database: PathBuf,
        mapping: PathBuf,
        output: PathBuf,
    },
    /// Build one seasonal mapping pack from complete episode guides.
    Guides {
        split: Split,
        cache: PathBuf,
        output: PathBuf,
        #[arg(long, default_value = "1")]
        revision: NonZeroU32,
        /// Fetch missing public series and guides.
        #[arg(long)]
        fetch: bool,
    },
    /// Check a reviewed inventory pack or write a new revision.
    Files {
        split: Split,
        /// Additional inventory captures, in JSON Lines format.
        #[arg(long)]
        captures: Option<PathBuf>,
        /// Write a new pack here instead of comparing it to the frozen files.
        #[arg(long)]
        output: Option<PathBuf>,
        #[arg(long, default_value = "1")]
        revision: NonZeroU32,
    },
    /// Verify batch metadata and print inventory records as JSON Lines.
    Capture {
        #[command(flatten)]
        mode: CaptureMode,
        mal: u64,
        #[arg(required = true)]
        releases: Vec<u64>,
    },
    /// Rebuild release rankings. Optionally verify original metadata.
    Ranking {
        output: PathBuf,
        #[command(flatten)]
        mode: CaptureMode,
    },
    /// Select distinct episodes from proxy logs on stdin and a service journal.
    Traffic {
        database: PathBuf,
        mapping: PathBuf,
        cache: PathBuf,
        output: PathBuf,
        #[arg(long)]
        journal: PathBuf,
        /// Request missing public series guides after checking split exclusions.
        #[arg(long)]
        fetch: bool,
    },
}

fn compare(output: &Path, name: &str) -> Result<()> {
    let generated = output.join(name);
    let frozen = Path::new("benchmarks").join(name);
    let mut files = vec!["inputs.jsonl", "judgments.jsonl", "manifest.json"];
    if name.starts_with("files-") {
        files.extend(["inventories.jsonl", "sources.json"]);
    }
    for file in files {
        let expected = frozen.join(file);
        ensure!(
            pack::read(generated.join(file))? == pack::read(&expected)?,
            "{} differs from its rebuilt version",
            expected.display()
        );
    }
    println!("{name} reproduced");
    Ok(())
}

fn check(database: Option<&Path>, mapping: Option<&Path>) -> Result<()> {
    evidence::check(database, mapping)?;
    let temp = tempfile::tempdir()?;
    let out = temp.path();
    search::build(out)?;
    inventory::ranking::build(out, None)?;
    for split in Split::BOTH {
        inventory::build(split, None, out, 1)?;
        for task in ["files", "ranking", "search"] {
            compare(out, &format!("{task}-{}", split.name()))?;
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Operation::Check { database, mapping } => check(database.as_deref(), mapping.as_deref()),
        Operation::Search { output } => search::build(&output),
        Operation::CaptureSearch { directory } => search::capture(&directory),
        Operation::AuditSearch { directory } => search::audit(&directory),
        Operation::ImportStreamline { source, output } => streamline::build(&source, &output),
        Operation::Grouping {
            database,
            mapping,
            output,
        } => catalog::build(&database, &mapping, &output),
        Operation::Guides {
            split,
            cache,
            output,
            fetch,
            revision,
        } => episodes::build(split, &cache, &output, fetch, revision.get()),
        Operation::Files {
            split,
            captures,
            output,
            revision,
        } => {
            if let Some(output) = output {
                inventory::build(split, captures.as_deref(), &output, revision.get())
            } else {
                let scratch = tempfile::tempdir()?;
                inventory::build(split, captures.as_deref(), scratch.path(), revision.get())?;
                compare(scratch.path(), &format!("files-{}", split.name()))
            }
        }
        Operation::Capture {
            mode,
            mal,
            releases,
        } => {
            let source = inventory::capture::Source::open(&mode)?
                .ok_or_else(|| anyhow::anyhow!("specify --archive DIR or --fetch"))?;
            source.capture(mal, &releases)
        }
        Operation::Ranking { output, mode } => {
            inventory::ranking::build(&output, inventory::capture::Source::open(&mode)?.as_ref())
        }
        Operation::Traffic {
            database,
            mapping,
            cache,
            output,
            journal,
            fetch,
        } => traffic::build(&database, &mapping, &cache, &output, &journal, fetch),
    }
}
