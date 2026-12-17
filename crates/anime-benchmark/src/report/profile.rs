//! Measure whole adapter processes. Keep usage out of the predictions.
use super::{Distribution, Measurements, Profile};
use crate::dataset::{lines, object, sha256};
use anime_benchmark::ResponseHeader;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::{
    env,
    ffi::OsString,
    fs::{self, File},
    io::{BufRead, BufReader, BufWriter, Write},
    num::NonZeroUsize,
    path::{Path, PathBuf},
    process::Command,
    time::Instant,
};

// Missing counters are allowed. A supplied counter must be an integer, even for zero.
fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Usage {
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    setup_ns: Option<u64>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    case_ns: Option<Vec<u64>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    provider_requests: Option<u64>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    model_calls: Option<u64>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    cost_microusd: Option<u64>,
}

impl Usage {
    fn parse(raw: &str, count: usize) -> Result<Self> {
        let data: Self = object(raw)?;
        ensure!(
            data.case_ns.as_ref().is_none_or(|v| v.len() == count),
            "expected one duration per case in processing order (case count {count})"
        );
        Ok(data)
    }
}

#[derive(Serialize)]
struct Sample {
    role: &'static str,
    run: usize,
    wall_ns: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    rss_bytes: Option<u64>,
    #[serde(flatten)]
    usage: Usage,
}

fn distribution(mut values: Vec<u64>) -> Option<Distribution> {
    let n = values.len();
    if n == 0 {
        return None;
    }
    values.sort_unstable();
    Some(Distribution {
        n,
        p50_ns: values[(n - 1) / 2],
        // Nearest rank. Below 20 runs, p95 would just be the maximum.
        p95_ns: (n >= 20).then(|| values[n - 1 - n / 20]),
    })
}

fn summarize(predictions: &Path, runs: &[Sample]) -> Result<Profile> {
    let collect =
        |value: fn(&Sample) -> Option<u64>| runs.iter().map(value).collect::<Option<Vec<_>>>();
    let total = |field: fn(&Sample) -> Option<u64>| -> Result<Option<u64>> {
        collect(field)
            .map(|values| {
                values
                    .into_iter()
                    .try_fold(0_u64, u64::checked_add)
                    .context("usage total overflow")
            })
            .transpose()
    };
    let mut first = Vec::new();
    let mut later = Vec::new();
    if runs.iter().all(|s| s.usage.case_ns.is_some()) {
        for s in runs {
            if let Some((one, rest)) = s.usage.case_ns.as_deref().and_then(<[_]>::split_first) {
                first.push(*one);
                later.extend_from_slice(rest);
            }
        }
    }
    Ok(Profile {
        prediction_sha256: sha256(&fs::read(predictions)?),
        wall: distribution(runs.iter().map(|s| s.wall_ns).collect()).context("no samples")?,
        peak_rss_bytes: collect(|s| s.rss_bytes).and_then(|v| v.into_iter().max()),
        setup: collect(|s| s.usage.setup_ns).and_then(distribution),
        first: distribution(first),
        later: distribution(later),
        provider_requests: total(|s| s.usage.provider_requests)?,
        model_calls: total(|s| s.usage.model_calls)?,
        cost_microusd: total(|s| s.usage.cost_microusd)?,
    })
}

// Case and partition order have no meaning. Ranked answers must retain order.
fn answers(bytes: &[u8]) -> Result<Vec<Value>> {
    let mut rows = lines::<Value>(bytes, 0).collect::<Result<Vec<_>>>()?;
    let (header, cases) = rows.split_first_mut().context("empty prediction file")?;
    serde_json::from_value::<ResponseHeader>(header.clone())?;
    for row in cases.iter_mut() {
        ensure!(row["id"].is_string(), "missing case ID");
        if let Some(groups) = row.get_mut("groups") {
            let mut partition: Vec<Vec<String>> = serde_json::from_value(groups.take())?;
            for group in &mut partition {
                group.sort_unstable();
            }
            partition.sort_unstable();
            *groups = serde_json::to_value(partition)?;
        }
    }
    cases.sort_unstable_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    Ok(rows)
}

fn output(cmd: &str, args: &[&str]) -> Option<String> {
    let result = Command::new(cmd).args(args).output().ok()?;
    result
        .status
        .success()
        .then(|| String::from_utf8_lossy(&result.stdout).trim().to_owned())
}

fn revision() -> String {
    let Some(mut sha) = output("git", &["rev-parse", "HEAD"]) else {
        return "unknown".into();
    };
    if output("git", &["diff", "--quiet", "HEAD"]).is_none() {
        sha.push_str("-dirty");
    }
    sha
}

struct Adapter<'a> {
    role: &'static str,
    args: &'a [OsString],
    saved: PathBuf,
    first: Option<Vec<Value>>,
    samples: Vec<Sample>,
}

struct Session {
    timer: Option<&'static str>,
    inputs: PathBuf,
    count: usize,
    scratch: tempfile::TempDir,
}

impl Session {
    fn sample(&self, adapter: &mut Adapter<'_>, run: usize) -> Result<Sample> {
        let dir = self.scratch.path();
        let output = if run == 1 {
            adapter.saved.clone()
        } else {
            dir.join("replay")
        };
        let usage = dir.join("usage.json");
        let rss = dir.join("rss");
        // GNU time starts a small child so the harness's own high-water mark
        // does not inflate the adapter's peak resident memory.
        let mut command = if let Some(timer) = self.timer {
            let mut cmd = Command::new(timer);
            cmd.args(["-f", "%M", "-o"])
                .arg(&rss)
                .arg("--")
                .args(adapter.args);
            cmd
        } else {
            let mut cmd = Command::new(&adapter.args[0]);
            cmd.args(&adapter.args[1..]);
            cmd
        };
        command
            .stdin(File::open(&self.inputs)?)
            .stdout(File::create(&output)?)
            .env("ANIME_BENCHMARK_USAGE", &usage);
        let start = Instant::now();
        let status = command.status()?;
        let wall_ns = start.elapsed().as_nanos().try_into()?;
        ensure!(status.success(), "adapter failed with {status}");
        let usage = if usage.try_exists()? {
            let data = Usage::parse(&fs::read_to_string(&usage)?, self.count)?;
            fs::remove_file(usage)?;
            data
        } else {
            Usage::default()
        };
        let rss_bytes = if self.timer.is_some() {
            let kib: u64 = fs::read_to_string(rss)?.trim().parse()?;
            kib.checked_mul(1024).filter(|v| *v > 0)
        } else {
            None
        };
        let current = answers(&fs::read(&output)?)?;
        if let Some(first) = &adapter.first {
            ensure!(*first == current, "predictions changed across runs");
        } else {
            adapter.first = Some(current);
        }
        Ok(Sample {
            role: adapter.role,
            run,
            wall_ns,
            rss_bytes,
            usage,
        })
    }
}

pub(crate) fn run(prefix: &Path, repeats: NonZeroUsize, commands: &[OsString]) -> Result<()> {
    let split = commands
        .iter()
        .position(|a| a == "--")
        .context("separate commands with --")?;
    ensure!(
        split > 0 && split + 1 < commands.len(),
        "expected two programs"
    );
    let file = |suffix: &str| {
        let mut path = prefix.as_os_str().to_os_string();
        path.push(suffix);
        PathBuf::from(path)
    };
    let inputs = file(".inputs.jsonl");
    let mut reader = BufReader::new(File::open(&inputs)?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let header: Value = object(&line)?;
    let fingerprint = header["fingerprint"]
        .as_str()
        .context("missing input fingerprint")?
        .to_owned();
    let count = reader.lines().try_fold(0, |n, l| l.map(|_| n + 1))?;
    ensure!(count > 0, "no input cases");
    let session = Session {
        timer: ["gtime", "time"]
            .into_iter()
            .find(|s| output(s, &["--version"]).is_some_and(|v| v.contains("GNU Time"))),
        inputs,
        count,
        scratch: tempfile::tempdir()?,
    };
    let mut programs = [
        Adapter {
            role: "baseline",
            args: &commands[..split],
            saved: file(".reference.jsonl"),
            first: None,
            samples: vec![],
        },
        Adapter {
            role: "candidate",
            args: &commands[split + 1..],
            saved: file(".candidate.jsonl"),
            first: None,
            samples: vec![],
        },
    ];
    let revision = revision();
    let mut writer = BufWriter::new(File::create(file(".samples.jsonl"))?);
    for run in 1..=repeats.get() {
        for i in if run % 2 == 1 { [0, 1] } else { [1, 0] } {
            let adapter = &mut programs[i];
            let sample = session
                .sample(adapter, run)
                .with_context(|| format!("{} run {run}", adapter.role))?;
            serde_json::to_writer(&mut writer, &sample)?;
            writeln!(writer)?;
            adapter.samples.push(sample);
        }
    }
    writer.flush()?;
    let [before, after] = programs;
    let cpu = fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|info| {
            info.lines().find_map(|l| {
                let (key, value) = l.split_once(':')?;
                (key.trim() == "model name").then(|| value.trim().to_owned())
            })
        })
        .unwrap_or_else(|| env::consts::ARCH.into());
    let report = Measurements {
        fingerprint,
        cpu,
        system: output("uname", &["-srm"]).unwrap_or_else(|| env::consts::OS.into()),
        revision,
        baseline: summarize(&before.saved, &before.samples)?,
        candidate: summarize(&after.saved, &after.samples)?,
    };
    let mut bytes = serde_json::to_vec_pretty(&report)?;
    bytes.push(b'\n');
    fs::write(file(".measurements.json"), bytes)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_ignores_partition_order_only() {
        let header = r#"{"fingerprint":"abc","name":"test"}"#;
        let replay =
            |a: &str, b: &str| answers(format!("{header}\n{a}\n{b}\n").as_bytes()).unwrap();
        let a = r#"{"id":"a","groups":[["1","2"],["3"]]}"#;
        let b = r#"{"id":"b","groups":[["4"]]}"#;
        assert_eq!(
            replay(a, b),
            replay(b, r#"{"id":"a","groups":[["3"],["2","1"]]}"#)
        );
        assert_ne!(
            replay(a, b),
            replay(b, r#"{"id":"a","groups":[["3","2"],["1"]]}"#)
        );
        assert_ne!(
            replay(a, r#"{"id":"b","ranked":["1","2"]}"#),
            replay(a, r#"{"id":"b","ranked":["2","1"]}"#)
        );
    }

    #[test]
    fn measurements_require_one_duration_per_case_and_valid_counters() {
        for invalid in [
            r#"{"case_ns":[1]}"#,
            r#"{"case_ns":[1,true]}"#,
            r#"{"model_calls":null}"#,
            r#"{"cost_microusd":-1}"#,
            r#"{"requests":0}"#,
            "[]",
        ] {
            assert!(Usage::parse(invalid, 2).is_err(), "{invalid}");
        }
        let usage = Usage::parse(r#"{"case_ns":[30,2],"provider_requests":0}"#, 2).unwrap();
        assert_eq!(usage.provider_requests, Some(0));
        assert_eq!(usage.model_calls, None);
    }

    #[test]
    fn partial_telemetry_does_not_become_zero() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let mut runs: Vec<_> = (1..=20)
            .map(|n| Sample {
                role: "baseline",
                run: 1,
                wall_ns: n,
                rss_bytes: Some(n * 1024),
                usage: Usage {
                    case_ns: Some(vec![30, 2]),
                    model_calls: Some(1),
                    cost_microusd: Some(1300),
                    ..Usage::default()
                },
            })
            .collect();
        let full = summarize(file.path(), &runs).unwrap();
        assert_eq!(full.wall.p95_ns, Some(19));
        assert_eq!(full.first.unwrap().p50_ns, 30);
        assert_eq!(full.later.unwrap().p50_ns, 2);
        assert_eq!(full.cost_microusd, Some(26000));
        runs[0].usage.cost_microusd = None;
        let partial = summarize(file.path(), &runs[..19]).unwrap();
        assert_eq!(partial.wall.p95_ns, None);
        assert_eq!(partial.cost_microusd, None);
        assert_eq!(partial.model_calls, Some(19));
    }
}
