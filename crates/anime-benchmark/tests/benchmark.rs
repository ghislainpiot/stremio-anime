//! Drive the public CLI. No provider, sibling checkout or network is required.
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    str,
};
use tempfile::tempdir;

fn pack(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../benchmarks")
        .join(name)
}

fn bench() -> Command {
    Command::new(env!("CARGO_BIN_EXE_anime-benchmark"))
}

fn inputs(name: &str) -> Vec<Value> {
    let output = bench()
        .arg("inputs")
        .arg(pack(name))
        .output()
        .expect("run inputs");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    str::from_utf8(&output.stdout)
        .expect("UTF-8 input")
        .lines()
        .map(|line| serde_json::from_str(line).expect("input record"))
        .collect()
}

fn header(input: &Value) -> Value {
    json!({"fingerprint":input["fingerprint"],"name":"test"})
}

fn predictions(name: &str) -> Vec<Value> {
    let mut answers = vec![header(&inputs(name)[0])];
    let labels = fs::read_to_string(pack(name).join("judgments.jsonl")).expect("read judgments");
    for line in labels.lines().rev() {
        let j: Value = serde_json::from_str(line).expect("judgment record");
        let mut row = json!({"id":j["id"]});
        if let Some(groups) = j["groups"].as_array() {
            row["groups"] = json!(groups.iter().rev().collect::<Vec<_>>());
        } else if let Some(outcome) = j["expected"].as_str() {
            row["outcome"] = json!(outcome);
            if outcome == "pick" {
                row["item"] = j["acceptable"][0].clone();
            }
        } else if let Some(tiers) = j["tiers"].as_array() {
            row["ranked"] = Value::Array(
                tiers
                    .iter()
                    .flat_map(|t| t.as_array().expect("rank tier"))
                    .cloned()
                    .collect(),
            );
        } else {
            row["ranked"] = j["acceptable"].clone();
        }
        answers.push(row);
    }
    answers
}

fn jsonl(rows: &[Value]) -> String {
    rows.iter().map(|r| format!("{r}\n")).collect()
}

fn score(name: &str, rows: &[Value], args: &[&str]) -> Output {
    let mut child = bench()
        .arg("score")
        .arg(pack(name))
        .args(["--json", "-"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start scorer");
    let _ = child
        .stdin
        .take()
        .expect("scorer stdin")
        .write_all(jsonl(rows).as_bytes());
    child.wait_with_output().expect("finish scorer")
}

fn report(output: &Output, code: i32) -> Value {
    assert_eq!(
        output.status.code(),
        Some(code),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("JSON report")
}

fn metric<'a>(run: &'a Value, key: &str) -> &'a Value {
    run["metrics"]
        .as_array()
        .expect("metric list")
        .iter()
        .find(|m| m["key"] == key)
        .expect("metric key")
}

fn compare(name: &str, before: &[Value], after: &[Value], code: i32) -> Value {
    let temp = tempdir().expect("create comparison directory");
    let baseline = temp.path().join("before.jsonl");
    fs::write(&baseline, jsonl(before)).expect("save baseline");
    report(
        &score(
            name,
            after,
            &[
                "--baseline",
                baseline.to_str().expect("UTF-8 path"),
                "--fail-on-regression",
            ],
        ),
        code,
    )
}

#[test]
fn a_correct_first_hit_cannot_hide_forty_nine_extra_pages() {
    let before = predictions("search");
    let mut after = before.clone();
    let hits = after[1..]
        .iter_mut()
        .find_map(|r| r["ranked"].as_array_mut().filter(|ids| !ids.is_empty()))
        .unwrap();
    let title = hits[0].clone();
    hits.extend(
        inputs("search")[0]["catalog"]
            .as_array()
            .unwrap()
            .iter()
            .map(|page| &page["id"])
            .filter(|id| **id != title)
            .take(49)
            .cloned(),
    );
    let result = compare("search", &before, &after, 3);
    let run = &result["candidate"];
    assert_eq!(metric(run, "hit_1")["value"], 1.0);
    assert_eq!(metric(run, "clean_hit")["numerator"], 162.0);
    assert_eq!(metric(run, "target_share")["denominator"], 163 + 49);
    assert_eq!(run["violations"], 0);
}

#[test]
fn ranking_distinguishes_ties_inversions_and_missing_fallbacks() {
    let before = predictions("ranking");
    let five = before
        .iter()
        .position(|r| r["id"] == "f857c34f5e1b1889")
        .unwrap();
    let tied = before
        .iter()
        .position(|r| r["id"] == "03cdfe7f0accaed7")
        .unwrap();
    let mut after = before.clone();
    after[tied]["ranked"].as_array_mut().unwrap().swap(0, 1);
    compare("ranking", &before, &after, 0);
    let items = after[five]["ranked"].as_array_mut().unwrap();
    items[1..].reverse();
    let result = compare("ranking", &before, &after, 3);
    let lost_pairs = |report: &Value| {
        let pairs = |run: &str| {
            metric(&report[run], "ordered_pairs")["numerator"]
                .as_f64()
                .unwrap()
        };
        pairs("baseline") - pairs("candidate")
    };
    assert_eq!(lost_pairs(&result), 6.0);
    assert_eq!(
        metric(&result["candidate"], "eligible_recall")["value"],
        1.0
    );
    after[five]["ranked"].as_array_mut().unwrap().truncate(1);
    let result = compare("ranking", &before, &after, 3);
    assert_eq!(lost_pairs(&result), 10.0);
    assert_eq!(
        metric(&result["candidate"], "eligible_recall")["numerator"],
        85.0
    );
    assert_eq!(metric(&result["candidate"], "best_1")["value"], 1.0);
}

#[test]
fn a_related_page_is_permitted_only_after_the_target() {
    let before = predictions("search");
    let labels = fs::read_to_string(pack("search").join("judgments.jsonl")).unwrap();
    let label = labels
        .lines()
        .map(|s| serde_json::from_str::<Value>(s).unwrap())
        .find(|j| j["related"][0].is_string())
        .unwrap();
    let mut after = before.clone();
    let index = after.iter().position(|p| p["id"] == label["id"]).unwrap();
    let target = &label["acceptable"][0];
    let sibling = &label["related"][0];
    after[index]["ranked"] = json!([target, sibling]);
    let result = compare("search", &before, &after, 0);
    assert_eq!(metric(&result["candidate"], "allowed_share")["value"], 1.0);
    assert_eq!(
        metric(&result["candidate"], "target_share")["denominator"],
        164
    );
    after[index]["ranked"] = json!([sibling, target]);
    let result = compare("search", &before, &after, 3);
    assert_eq!(
        metric(&result["candidate"], "allowed_share")["numerator"],
        163.0
    );
    after[index]["ranked"] = json!([sibling]);
    let result = compare("search", &before, &after, 3);
    assert_eq!(metric(&result["candidate"], "hit_3")["numerator"], 162.0);
}

#[test]
fn validation_checks_disjoint_splits_without_running_the_holdout() {
    let mut validate = bench();
    validate.arg("validate").arg(pack("streamline"));
    for task in ["search", "mapping", "grouping", "ranking", "files"] {
        for suffix in ["", "-validation", "-holdout"] {
            validate.arg(pack(&format!("{task}{suffix}")));
        }
    }
    let output = validate.output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    // A new manifest alone must not turn familiar works into unseen ones.
    let temp = tempdir().unwrap();
    for file in ["inputs.jsonl", "judgments.jsonl"] {
        fs::copy(pack("grouping").join(file), temp.path().join(file)).unwrap();
    }
    let mut manifest: Value =
        serde_json::from_slice(&fs::read(pack("grouping").join("manifest.json")).unwrap()).unwrap();
    manifest["split"] = json!("holdout");
    fs::write(temp.path().join("manifest.json"), manifest.to_string()).unwrap();
    let output = bench()
        .arg("validate")
        .arg(pack("streamline"))
        .arg(temp.path())
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("franchise"));
}

#[test]
fn private_packs_hide_case_details_in_the_terminal_without_changing_scores() {
    let temp = tempdir().unwrap();
    let private = temp.path().to_str().unwrap();
    for file in ["inputs.jsonl", "judgments.jsonl"] {
        fs::copy(pack("mapping").join(file), temp.path().join(file)).unwrap();
    }
    let mut manifest: Value =
        serde_json::from_slice(&fs::read(pack("mapping").join("manifest.json")).unwrap()).unwrap();
    manifest["private"] = json!(true);
    fs::write(temp.path().join("manifest.json"), manifest.to_string()).unwrap();

    let mut rows = predictions("mapping");
    rows[1] = json!({"id":rows[1]["id"], "error":"sensitive title"});
    let public_run = score("mapping", &rows, &[]);
    rows[0] = header(&inputs(private)[0]);
    let private_run = score(private, &rows, &[]);
    assert!(
        str::from_utf8(&public_run.stderr)
            .unwrap()
            .contains("sensitive title")
    );
    assert!(
        !str::from_utf8(&private_run.stderr)
            .unwrap()
            .contains("sensitive title")
    );
    assert_eq!(
        report(&public_run, 1)["candidate"],
        report(&private_run, 1)["candidate"]
    );
}

#[test]
fn development_packs_score_perfect_answers_in_reverse_order() {
    for name in [
        "search",
        "streamline",
        "files",
        "mapping",
        "grouping",
        "ranking",
    ] {
        let answers = predictions(name);
        let result = report(&score(name, &answers, &[]), 0);
        let run = &result["candidate"];
        assert_eq!(result["cases"].as_array().unwrap().len(), answers.len() - 1);
        assert_eq!(run["violations"], 0);
        assert_eq!(run["errors"], 0);
        for m in run["metrics"].as_array().unwrap() {
            if m["denominator"] == 0 {
                assert!(m["value"].is_null());
            } else {
                let expected = if m["higher_is_better"] == true {
                    1.0
                } else {
                    0.0
                };
                assert_eq!(m["value"], expected, "{name}: {m}");
            }
        }
    }
}

#[test]
fn query_blind_search_cannot_reproduce_streamlines_perfect_discovery_score() {
    let data = inputs("streamline");
    let mut answers = vec![header(&data[0])];
    for query in &data[1..] {
        assert!(query.get("acceptable").is_none() && query.get("group").is_none());
        let ranked: Vec<_> = data[0]["catalog"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["type"] == query["type"])
            .map(|r| &r["id"])
            .collect();
        answers.push(json!({"id":query["id"],"ranked":ranked}));
    }
    let result = report(&score("streamline", &answers, &[]), 0);
    let run = &result["candidate"];
    assert_eq!(metric(run, "hit_1")["numerator"], 9.0);
    assert_eq!(metric(run, "hit_3")["numerator"], 26.0);
    let mrr = metric(run, "mrr");
    assert_eq!(mrr["denominator"], 143);
    assert!((mrr["value"].as_f64().unwrap() - 0.19433248891950722).abs() < 1e-12);
    assert!(metric(run, "false_positives")["value"].is_null());
}

#[test]
fn comparison_keeps_offsetting_changes_and_embeds_only_inert_data() {
    let temp = tempdir().unwrap();
    let baseline = temp.path().join("before.jsonl");
    let html = temp.path().join("report.html");
    let mut candidate = predictions("search");
    let mut before = candidate.clone();
    let mut positives = candidate
        .iter()
        .enumerate()
        .filter(|(_, r)| r["ranked"][0].is_string())
        .map(|(i, _)| i);
    let a = positives.next().unwrap();
    let b = positives.next().unwrap();
    before[a]["ranked"] = json!([]);
    candidate[b]["ranked"] = json!([]);
    candidate[0]["name"] = json!("</script><script>alert(1)</script>");
    fs::write(&baseline, jsonl(&before)).unwrap();
    let result = report(
        &score(
            "search",
            &candidate,
            &[
                "--baseline",
                baseline.to_str().unwrap(),
                "--html",
                html.to_str().unwrap(),
                "--fail-on-regression",
            ],
        ),
        3,
    );
    assert_eq!(
        metric(&result["baseline"], "hit_1"),
        metric(&result["candidate"], "hit_1")
    );
    let mean = |role: &str| {
        metric(&result[role], "macro_hit_1")["value"]
            .as_f64()
            .unwrap()
    };
    let delta = result["paired"]["delta"].as_f64().unwrap();
    assert!((mean("candidate") - mean("baseline") - delta).abs() < 1e-12);
    assert!(result["paired"]["interval"].is_null());
    for (i, change) in [(a, "improved"), (b, "regressed")] {
        assert!(
            result["cases"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["id"] == candidate[i]["id"] && c["change"] == change)
        );
    }
    let html = fs::read_to_string(html).unwrap();
    assert!(!html.contains("<script>alert"));
    let payload = html
        .split_once("id=\"report\">")
        .unwrap()
        .1
        .split_once("</script>")
        .unwrap()
        .0;
    assert_eq!(serde_json::from_str::<Value>(payload).unwrap(), result);
}

#[test]
fn abstention_is_distinct_from_wrong_picks_and_missing_predictions() {
    let mut answers = predictions("files");
    for a in &mut answers[1..] {
        *a = json!({"id":a["id"],"outcome":"no_match"});
    }
    let complete = report(&score("files", &answers, &[]), 0);
    let run = &complete["candidate"];
    assert!(metric(run, "precision")["value"].is_null());
    assert_eq!(metric(run, "recall")["value"], 0.0);
    assert_eq!(metric(run, "no_match")["value"], 1.0);
    assert_eq!(metric(run, "uncertain")["value"], 0.0);
    let missing = report(&score("files", &answers[..1], &[]), 1);
    assert_eq!(missing["candidate"]["errors"], answers.len() - 1);
    assert_eq!(metric(&missing["candidate"], "no_match")["value"], 0.0);
}

#[test]
fn guessing_on_an_ambiguous_inventory_hurts_precision_without_gaining_recall() {
    let data = inputs("files");
    let mut answers = predictions("files");
    let row = answers
        .iter_mut()
        .find(|r| r["outcome"] == "uncertain")
        .unwrap();
    let case = data.iter().find(|c| c["id"] == row["id"]).unwrap();
    row["outcome"] = json!("pick");
    row["item"] = case["files"][0]["id"].clone();
    let result = report(&score("files", &answers, &["--max-violations", "0"]), 3);
    let run = &result["candidate"];
    let precision = metric(run, "precision");
    assert_eq!(run["violations"], 1);
    assert_eq!(metric(run, "recall")["value"], 1.0);
    assert_eq!(
        precision["numerator"].as_f64().unwrap() + 1.0,
        precision["denominator"].as_f64().unwrap()
    );
}

#[test]
fn unanswered_absences_never_earn_credit_for_rejections() {
    let mut answers = predictions("search");
    answers.retain(|row| row["ranked"].as_array().is_none_or(|r| !r.is_empty()));
    let result = report(&score("search", &answers, &[]), 1);
    let run = &result["candidate"];
    let absent = &run["by_tag"]["absent"];
    assert_eq!(run["errors"], metric(run, "empty")["denominator"]);
    assert_eq!(metric(run, "empty")["value"], 0.0);
    assert!(metric(run, "false_positives")["value"].is_null());
    assert_eq!(
        absent
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["key"] == "empty")
            .unwrap(),
        metric(run, "empty")
    );
}

#[test]
fn a_forbidden_tail_fails_even_when_the_best_release_is_first() {
    let mut rows = predictions("ranking");
    let golden = fs::read_to_string(pack("ranking").join("judgments.jsonl")).unwrap();
    let case: Value = golden
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|v| v["tiers"][0][0].is_string() && v["forbidden"][0].is_string())
        .unwrap();
    let row = rows.iter_mut().find(|r| r["id"] == case["id"]).unwrap();
    row["ranked"]
        .as_array_mut()
        .unwrap()
        .push(case["forbidden"][0].clone());
    let result = report(&score("ranking", &rows, &["--max-violations", "0"]), 3);
    assert_eq!(result["candidate"]["violations"], 1);
    assert_eq!(metric(&result["candidate"], "best_1")["value"], 1.0);
}

#[test]
fn malformed_predictions_and_changed_inputs_cannot_pass_as_a_run() {
    let data = inputs("streamline");
    let h = header(&data[0]);
    let query = &data[1];
    let catalog = data[0]["catalog"].as_array().unwrap();
    let item = &catalog.iter().find(|t| t["type"] == query["type"]).unwrap()["id"];
    let other = &catalog.iter().find(|t| t["type"] != query["type"]).unwrap()["id"];
    let valid = json!({"id":query["id"],"ranked":[item]});
    for rows in [
        vec![json!({"fingerprint":"stale","name":"test"})],
        vec![json!([h["fingerprint"], "test"])],
        vec![h.clone(), valid.clone(), valid],
        vec![h.clone(), json!({"id":query["id"],"ranked":[item,item]})],
        vec![h.clone(), json!({"id":query["id"],"ranked":[other]})],
        vec![h.clone(), json!({"id":query["id"],"ranked":["missing"]})],
        vec![h.clone(), json!({"id":query["id"],"outcome":"no_match"})],
        vec![h, json!({"id":"foreign","ranked":[]})],
    ] {
        let result = score("streamline", &rows, &[]);
        assert_eq!(result.status.code(), Some(1));
        assert!(result.stdout.is_empty());
    }
    let temp = tempdir().unwrap();
    for name in [
        "manifest.json",
        "inputs.jsonl",
        "judgments.jsonl",
        "catalog.jsonl",
    ] {
        fs::copy(pack("streamline").join(name), temp.path().join(name)).unwrap();
    }
    fs::write(temp.path().join("inputs.jsonl"), "{}\n").unwrap();
    let result = bench().arg("validate").arg(temp.path()).output().unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("SHA-256"));
}
