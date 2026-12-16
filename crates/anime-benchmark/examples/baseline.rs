//! Example JSON Lines programs with no access to the answer key.

use anime_benchmark::{
    Answer, Candidate, Decision, Entry, Episode, File, Input, Policy, Preference, Release,
    RequestHeader, ResponseHeader, Row, Target, Task,
};
use anime_playback::{ChoiceError, unique_file};
use anyhow::{Context, Result, bail};
use clap::Parser;
use debrid::{Selection, State};
use std::{
    cmp::Reverse,
    env, fs,
    io::{self, BufRead, Write},
    time::Instant,
};

/// Read exported cases on stdin. Write predictions on stdout.
#[derive(Parser)]
struct Cli {
    /// Use a deliberately weak method to check the scorer.
    #[arg(long)]
    control: bool,
    /// Search only the first title of each catalog entry.
    #[arg(long, conflicts_with = "control")]
    primary: bool,
    /// Match a whole catalog label after converting it to lowercase.
    #[arg(long, conflicts_with_all = ["control", "primary"])]
    exact: bool,
}

fn file_match(target: &Target, files: &[File]) -> Result<Decision> {
    let target = match target {
        Target::Path { path } => anime_playback::Target::Path(path),
        // This matcher has no season parameter. Keep that limitation visible in the scores.
        Target::Episode { episode, .. } => anime_playback::Target::SubsPleaseEpisode(episode.get()),
    };
    let state = State::NeedsSelection(
        files
            .iter()
            .enumerate()
            .map(|(i, f)| debrid::File::fixture(i as u64, &f.path, Selection::Unselected))
            .collect(),
    );
    match (unique_file(&state, target), &state) {
        (Ok(id), State::NeedsSelection(inventory)) => {
            let index = inventory
                .iter()
                .position(|f| f.id() == id)
                .context("unknown fixture file")?;
            Ok(Decision::Pick {
                item: files[index].id.clone(),
            })
        }
        (Err(ChoiceError::Ambiguous), _) => Ok(Decision::Uncertain {}),
        (Err(ChoiceError::NoMatch), _) => Ok(Decision::NoMatch {}),
        _ => bail!("unexpected file state"),
    }
}

fn mapping(episode: &Episode, candidates: &[Candidate], control: bool) -> Decision {
    let mut rows = candidates.iter().filter(|c| {
        if control {
            c.number == episode.number
        } else {
            c.air_date.as_ref() == Some(&episode.air_date)
        }
    });
    match (rows.next(), rows.next()) {
        (Some(c), None) => Decision::Pick { item: c.id.clone() },
        (None, _) => Decision::NoMatch {},
        _ => Decision::Uncertain {},
    }
}

fn grouping(entries: Vec<Entry>, control: bool) -> Vec<Vec<String>> {
    let mut groups = Vec::new();
    let mut series = Vec::new();
    for entry in entries {
        if control || entry.format == "MOVIE" {
            groups.push(vec![entry.id]);
        } else {
            series.push(entry.id);
        }
    }
    if !series.is_empty() {
        groups.push(series);
    }
    groups
}

fn ranking(policy: &Policy, mut releases: Vec<Release>, control: bool) -> Vec<String> {
    if !control {
        releases.retain(|r| {
            r.bytes <= policy.max_bytes
                && policy
                    .audio
                    .as_ref()
                    .is_none_or(|lang| r.audio.as_ref().is_some_and(|audio| audio.contains(lang)))
        });
    }
    if control || matches!(policy.prefer, Preference::Resolution) {
        releases.sort_by_key(|r| Reverse(r.height));
    } else {
        releases.sort_by_key(|r| r.bytes);
    }
    releases.into_iter().map(|r| r.id).collect()
}

fn predict(header: &RequestHeader, input: Input, options: &Cli) -> Result<Answer> {
    let control = options.control;
    Ok(match input {
        Input::Search { query, media_type } => {
            let text = query.trim().to_lowercase();
            let ranked = header
                .catalog
                .iter()
                .filter(|t| media_type.is_none() || t.media_type == media_type)
                .filter(|t| {
                    control
                        || t.titles.iter().any(|name| {
                            if options.exact {
                                name == &text
                            } else {
                                name.contains(&text)
                            }
                        })
                })
                .take(header.limit.context("missing result limit")?)
                .map(|t| t.id.clone())
                .collect();
            Answer::Ranked { ranked }
        }
        Input::Files { target, files, .. } => Answer::Decision(if control {
            Decision::Pick {
                item: files.first().context("empty inventory")?.id.clone(),
            }
        } else {
            file_match(&target, &files)?
        }),
        Input::Mapping {
            episode,
            candidates,
        } => Answer::Decision(mapping(&episode, &candidates, control)),
        Input::Grouping { entries } => Answer::Groups {
            groups: grouping(entries, control),
        },
        Input::Ranking { policy, releases } => Answer::Ranked {
            ranked: ranking(&policy, releases, control),
        },
    })
}

fn main() -> Result<()> {
    let options = Cli::parse();
    let usage = env::var_os("ANIME_BENCHMARK_USAGE");
    let mut case_ns = Vec::new();
    let mut input = io::stdin().lock().lines();
    let mut output = io::BufWriter::new(io::stdout().lock());
    let mut header: RequestHeader =
        serde_json::from_str(&input.next().context("missing header")??)?;
    if (options.primary || options.exact) && header.task != Task::Search {
        bail!("--primary and --exact apply only to search");
    }
    let setup = usage.as_ref().map(|_| Instant::now());
    let names = match header.task {
        Task::Search => ("Catalog order", "Alias substring"),
        Task::Files => ("First file", "anime_playback::unique_file"),
        Task::Grouping => ("Separate entries", "Split movies"),
        Task::Mapping => ("Same number", "Same air date"),
        Task::Ranking => ("Highest resolution", "Apply preferences"),
    };
    if header.task == Task::Search && !options.control {
        for title in &mut header.catalog {
            if options.primary {
                title.titles.truncate(1);
            }
            for alias in &mut title.titles {
                *alias = alias.to_lowercase();
            }
        }
        header
            .catalog
            .sort_by(|a, b| a.titles.first().cmp(&b.titles.first()));
    }
    let setup_ns = setup.map(|t| t.elapsed().as_nanos());
    let response = ResponseHeader {
        name: if options.exact {
            "Exact label"
        } else if options.primary {
            "Primary title"
        } else if options.control {
            names.0
        } else {
            names.1
        }
        .into(),
        fingerprint: header.fingerprint.clone(),
    };
    serde_json::to_writer(&mut output, &response)?;
    writeln!(output)?;
    for line in input {
        let Row { id, data } = serde_json::from_str(&line?)?;
        let start = usage.as_ref().map(|_| Instant::now());
        let answer = predict(&header, data, &options)?;
        if let Some(start) = start {
            case_ns.push(start.elapsed().as_nanos());
        }
        serde_json::to_writer(&mut output, &Row { id, data: answer })?;
        writeln!(output)?;
    }
    output.flush()?;
    if let Some(path) = usage {
        let metrics = serde_json::json!({
            "setup_ns": setup_ns, "case_ns": case_ns,
            "provider_requests": 0, "model_calls": 0, "cost_microusd": 0,
        });
        fs::write(path, serde_json::to_vec(&metrics)?)?;
    }
    Ok(())
}
