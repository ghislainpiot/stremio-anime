pub(crate) mod profile;

use crate::{
    dataset::{Case, Dataset, Manifest},
    score::{Evaluation, Run},
    uncertainty::{self, Estimate},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    collections::BTreeMap,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

const SCHEMA_VERSION: u32 = 2;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Measurements {
    fingerprint: String,
    system: String,
    cpu: String,
    revision: String,
    pub baseline: Profile,
    pub candidate: Profile,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Profile {
    pub prediction_sha256: String,
    wall: Distribution,
    #[serde(skip_serializing_if = "Option::is_none")]
    peak_rss_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    setup: Option<Distribution>,
    #[serde(skip_serializing_if = "Option::is_none")]
    first: Option<Distribution>,
    #[serde(skip_serializing_if = "Option::is_none")]
    later: Option<Distribution>,
    #[serde(skip_serializing_if = "Option::is_none")]
    provider_requests: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model_calls: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cost_microusd: Option<u64>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Distribution {
    n: usize,
    p50_ns: u64,
    p95_ns: Option<u64>,
}

impl Measurements {
    pub(crate) fn read(path: &Path, fingerprint: &str) -> Result<Self> {
        let m: Self = serde_json::from_reader(fs::File::open(path)?)
            .with_context(|| path.display().to_string())?;
        ensure!(
            m.fingerprint == fingerprint,
            "measurements belong to another dataset"
        );
        ensure!(
            m.baseline.wall.n > 0 && m.baseline.wall.n == m.candidate.wall.n,
            "measurements require equal run counts"
        );
        Ok(m)
    }
}

#[derive(Serialize)]
pub(crate) struct Report<'a> {
    schema_version: u32,
    dataset: &'a Manifest,
    fingerprint: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    baseline: Option<&'a Run>,
    candidate: &'a Run,
    #[serde(skip_serializing_if = "Option::is_none")]
    paired: Option<Estimate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    measurements: Option<Measurements>,
    cases: Vec<Comparison<'a>>,
    labels: BTreeMap<&'a str, &'a str>,
}

#[derive(Serialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Change {
    Improved,
    Regressed,
    Unchanged,
    Incomplete,
}

#[derive(Serialize)]
struct Comparison<'a> {
    id: &'a str,
    #[serde(flatten)]
    case: &'a Case,
    #[serde(skip_serializing_if = "Option::is_none")]
    baseline: Option<&'a Evaluation>,
    candidate: &'a Evaluation,
    #[serde(skip_serializing_if = "Option::is_none")]
    change: Option<Change>,
}

impl<'a> Report<'a> {
    pub(crate) fn compare(
        dataset: &'a Dataset,
        candidate: &'a Run,
        baseline: Option<&'a Run>,
        measurements: Option<Measurements>,
    ) -> Self {
        let cases = dataset
            .cases
            .iter()
            .enumerate()
            .map(|(index, case)| {
                let candidate = &candidate.results[index];
                let baseline = baseline.map(|b| &b.results[index]);
                let change = baseline.map(|a| match a.loss.as_ref().zip(candidate.loss.as_ref()) {
                    Some((before, after)) => match after.cmp(before) {
                        Ordering::Less => Change::Improved,
                        Ordering::Greater => Change::Regressed,
                        Ordering::Equal => Change::Unchanged,
                    },
                    None => Change::Incomplete,
                });
                Comparison {
                    id: &case.input.id,
                    case,
                    candidate,
                    baseline,
                    change,
                }
            })
            .collect();
        Self {
            schema_version: SCHEMA_VERSION,
            dataset: &dataset.manifest,
            fingerprint: &dataset.header.fingerprint,
            baseline,
            candidate,
            paired: baseline.and_then(|b| uncertainty::estimate(b, candidate)),
            measurements,
            cases,
            labels: dataset
                .header
                .catalog
                .iter()
                .map(|title| (title.id.as_str(), title.titles[0].as_str()))
                .collect(),
        }
    }

    pub(crate) fn incomplete(&self) -> bool {
        self.candidate.errors != 0 || self.baseline.is_some_and(|run| run.errors != 0)
    }

    pub(crate) fn regressions(&self) -> usize {
        self.cases
            .iter()
            .filter(|row| row.change == Some(Change::Regressed))
            .count()
    }

    pub(crate) fn summary(&self) -> Result<()> {
        let mut writer = io::stderr().lock();
        writeln!(
            writer,
            "{} v{} · {} · {} cases",
            self.dataset.name,
            self.dataset.revision,
            self.dataset.split,
            self.cases.len()
        )?;
        for run in self.baseline.into_iter().chain([self.candidate]) {
            writeln!(
                writer,
                "{} · violations {} · errors {}",
                run.name, run.violations, run.errors
            )?;
            for metric in &run.metrics {
                let number = match metric.value {
                    None => "—".to_owned(),
                    Some(v) if metric.unit == "rank" => format!("{v:.3}"),
                    Some(v) => format!("{:.1}%", 100.0 * v),
                };
                let counts = match metric.unit {
                    "rate" => format!("{} / {}", metric.numerator, metric.denominator),
                    "macro" => format!("{} franchises", metric.denominator),
                    _ => format!("{} cases", metric.denominator),
                };
                writeln!(writer, "  {:<34} {number:>7}  {counts}", metric.label)?;
            }
        }
        if self.baseline.is_some() {
            let count = |change| {
                self.cases
                    .iter()
                    .filter(|r| r.change == Some(change))
                    .count()
            };
            writeln!(
                writer,
                "{} improved · {} regressed · {} unchanged · {} incomplete",
                count(Change::Improved),
                self.regressions(),
                count(Change::Unchanged),
                count(Change::Incomplete)
            )?;
        }
        if let Some(paired) = &self.paired {
            write!(
                writer,
                "{} · {:+.1} pp · {} wins, {} ties, {} losses",
                paired.label,
                paired.delta * 100.,
                paired.wins,
                paired.ties,
                paired.losses
            )?;
            if let Some([lo, hi]) = paired.interval {
                write!(
                    writer,
                    " · 95% resampled range {:+.1} to {:+.1} pp",
                    lo * 100.,
                    hi * 100.
                )?;
            }
            writeln!(writer)?;
        }
        if let Some(m) = &self.measurements {
            for (role, p) in [("Baseline", &m.baseline), ("Candidate", &m.candidate)] {
                write!(
                    writer,
                    "{role} · {} full runs · p50 {:.3} ms",
                    p.wall.n,
                    p.wall.p50_ns as f64 / 1e6
                )?;
                if let Some(ns) = p.wall.p95_ns {
                    write!(writer, " · p95 {:.3} ms", ns as f64 / 1e6)?;
                }
                if let Some(bytes) = p.peak_rss_bytes {
                    write!(writer, " · peak {:.1} MiB", bytes as f64 / 1048576.)?;
                }
                writeln!(writer)?;
            }
        }
        // Group names and adapter errors can reveal titles in private samples.
        if self.dataset.private {
            return Ok(());
        }
        let mut problems = self.cases.iter().filter(|row| {
            row.change == Some(Change::Regressed)
                || row.candidate.error.is_some()
                || row.baseline.is_some_and(|b| b.error.is_some())
        });
        for row in problems.by_ref().take(5) {
            let message = row
                .candidate
                .error
                .as_deref()
                .or_else(|| row.baseline.and_then(|b| b.error.as_deref()))
                .unwrap_or("regressed");
            writeln!(
                writer,
                "  {} · {} · {}",
                row.id, row.case.expected.group, message
            )?;
        }
        let extra = problems.count();
        if extra > 0 {
            writeln!(
                writer,
                "  {extra} more. Use --html or --json for the full list."
            )?;
        }
        Ok(())
    }

    pub(crate) fn json(&self, path: &Path) -> Result<()> {
        let mut writer: Box<dyn Write> = if path == Path::new("-") {
            Box::new(io::stdout().lock())
        } else {
            Box::new(io::BufWriter::new(
                fs::File::create(path).with_context(|| path.display().to_string())?,
            ))
        };
        serde_json::to_writer(&mut writer, self)?;
        writeln!(writer)?;
        writer.flush()?;
        Ok(())
    }

    pub(crate) fn html(&self, path: &Path) -> Result<()> {
        write_html(path, self)
    }
}

pub(crate) fn bundle(files: &[PathBuf], output: &Path) -> Result<()> {
    let mut reports = Vec::new();
    for path in files {
        ensure!(path != output, "use a separate HTML output file");
        let report: serde_json::Value =
            serde_json::from_slice(&fs::read(path)?).with_context(|| path.display().to_string())?;
        ensure!(
            report["schema_version"] == SCHEMA_VERSION
                && report["dataset"]["name"].is_string()
                && report["candidate"]["metrics"].is_array()
                && report["cases"].is_array(),
            "unsupported benchmark report: {}",
            path.display()
        );
        reports.push(report);
    }
    write_html(output, &reports)
}

fn write_html(path: &Path, report: &impl Serialize) -> Result<()> {
    // A title or a program's error message could otherwise close the script element.
    let data = serde_json::to_string(report)?.replace('<', "\\u003c");
    let html = include_str!("report.html").replacen("__REPORT_JSON__", &data, 1);
    fs::write(path, html).with_context(|| path.display().to_string())
}
