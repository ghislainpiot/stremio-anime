mod dataset;
mod report;
mod score;
mod uncertainty;

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use dataset::Dataset;
use report::{Measurements, Profile, Report};
use score::Run;
use std::{
    ffi::OsString,
    fs::{self, File},
    io::{self, BufReader},
    num::NonZeroUsize,
    path::{Path, PathBuf},
    process::ExitCode,
};

/// Evaluate independent anime tasks using frozen metadata and JSON Lines.
#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run both adapters from PREFIX.inputs.jsonl in alternating order.
    Profile {
        prefix: PathBuf,
        repeats: NonZeroUsize,
        /// Supply the two program argument lists separated by --.
        #[arg(last = true, required = true, value_name = "BASELINE ... -- CANDIDATE")]
        commands: Vec<OsString>,
    },
    /// Check packs offline and detect overlap across the supplied splits.
    Validate {
        #[arg(required = true)]
        packs: Vec<PathBuf>,
    },
    /// Write the public task header and inputs to stdout.
    Inputs { pack: PathBuf },
    /// Print a checked manifest for the next revision without changing any files.
    Manifest { pack: PathBuf },
    /// Put independent JSON reports in one offline HTML file.
    Bundle {
        #[arg(required = true)]
        reports: Vec<PathBuf>,
        #[arg(long)]
        html: PathBuf,
    },
    /// Score predictions and optionally compare them with a saved baseline.
    Score {
        pack: PathBuf,
        /// A JSON Lines file, or - for stdin.
        #[arg(default_value = "-")]
        candidate: PathBuf,
        /// Compare case by case with these predictions from the same dataset.
        #[arg(long)]
        baseline: Option<PathBuf>,
        /// Attach the matching process and adapter measurements from a profiled run.
        #[arg(long, requires = "baseline")]
        measurements: Option<PathBuf>,
        /// Save the full report as JSON. Use - for stdout.
        #[arg(long)]
        json: Option<PathBuf>,
        /// Save an interactive report that works offline.
        #[arg(long)]
        html: Option<PathBuf>,
        /// Fail if any comparable case gets worse.
        #[arg(long, requires = "baseline")]
        fail_on_regression: bool,
        /// Fail if more than this many candidate cases contain a violation.
        #[arg(long)]
        max_violations: Option<usize>,
    },
}

fn load(pack: &Path) -> Result<Dataset> {
    Dataset::open(pack).with_context(|| pack.display().to_string())
}

fn predictions(pack: &Dataset, path: &Path, measured: Option<&Profile>) -> Result<Run> {
    if let Some(expected) = measured {
        ensure!(
            path != Path::new("-"),
            "measurements require saved predictions"
        );
        let data = fs::read(path).with_context(|| path.display().to_string())?;
        ensure!(
            dataset::sha256(&data) == expected.prediction_sha256,
            "measurements do not match {}",
            path.display()
        );
        Run::score(pack, data.as_slice())
    } else if path == Path::new("-") {
        Run::score(pack, io::stdin().lock())
    } else {
        File::open(path)
            .map_err(Into::into)
            .and_then(|file| Run::score(pack, BufReader::new(file)))
    }
    .with_context(|| format!("predictions from {}", path.display()))
}

fn run(cli: Cli) -> Result<ExitCode> {
    match cli.command {
        Command::Profile {
            prefix,
            repeats,
            commands,
        } => {
            report::profile::run(&prefix, repeats, &commands)?;
        }
        Command::Validate { packs } => {
            let mut splits = dataset::Splits::default();
            for path in packs {
                let pack = load(&path)?;
                splits
                    .register(&pack)
                    .with_context(|| path.display().to_string())?;
                println!(
                    "{} v{} · {} cases · {}",
                    pack.manifest.name,
                    pack.manifest.revision,
                    pack.cases.len(),
                    pack.header.fingerprint
                );
            }
        }
        Command::Inputs { pack } => load(&pack)?.export(io::stdout().lock())?,
        Command::Manifest { pack } => println!("{}", dataset::Manifest::refresh(&pack)?),
        Command::Bundle { reports, html } => report::bundle(&reports, &html)?,
        Command::Score {
            pack,
            candidate,
            baseline,
            measurements,
            json,
            html,
            fail_on_regression,
            max_violations,
        } => {
            ensure!(
                baseline.as_deref() != Some(Path::new("-")) || candidate != Path::new("-"),
                "only one run can read stdin"
            );
            ensure!(
                json.is_none() || json != html,
                "use separate JSON and HTML files"
            );
            let pack = load(&pack)?;
            let measurements = measurements
                .map(|path| Measurements::read(&path, &pack.header.fingerprint))
                .transpose()?;
            let candidate = predictions(
                &pack,
                &candidate,
                measurements.as_ref().map(|m| &m.candidate),
            )?;
            let baseline = baseline
                .map(|file| predictions(&pack, &file, measurements.as_ref().map(|m| &m.baseline)))
                .transpose()?;
            let report = Report::compare(&pack, &candidate, baseline.as_ref(), measurements);
            report.summary()?;
            if let Some(path) = json {
                report.json(&path)?;
            }
            if let Some(path) = html {
                report.html(&path)?;
            }
            if report.incomplete() {
                return Ok(ExitCode::FAILURE);
            }
            if (fail_on_regression && report.regressions() > 0)
                || max_violations.is_some_and(|limit| candidate.violations > limit)
            {
                return Ok(ExitCode::from(3));
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    run(Cli::parse()).unwrap_or_else(|error| {
        eprintln!("error: {error:#}");
        ExitCode::FAILURE
    })
}
