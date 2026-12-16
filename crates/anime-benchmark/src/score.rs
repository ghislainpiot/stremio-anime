use crate::dataset::{Case, Dataset, Truth, Verdict, lines, object, subset};
use anime_benchmark::{Answer, Decision, ResponseHeader, Row, Task};
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use std::{
    collections::{BTreeMap, HashMap},
    io::BufRead,
    slice,
};

#[derive(Serialize)]
pub(crate) struct Metric {
    pub key: &'static str,
    pub label: &'static str,
    pub unit: &'static str,
    pub higher_is_better: bool,
    pub numerator: f64,
    pub denominator: usize,
    pub value: Option<f64>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub by_franchise: BTreeMap<String, f64>,
}

impl Metric {
    fn rate(key: &'static str, label: &'static str, n: usize, d: usize) -> Self {
        Self::new(key, label, "rate", n as f64, d)
    }

    fn new(
        key: &'static str,
        label: &'static str,
        unit: &'static str,
        numerator: f64,
        denominator: usize,
    ) -> Self {
        Self {
            key,
            label,
            unit,
            numerator,
            denominator,
            higher_is_better: true,
            by_franchise: BTreeMap::new(),
            value: (denominator > 0).then(|| numerator / denominator as f64),
        }
    }

    fn lower(mut self) -> Self {
        self.higher_is_better = false;
        self
    }
}

#[derive(Serialize)]
pub(crate) struct Run {
    pub name: String,
    pub metrics: Vec<Metric>,
    by_tag: BTreeMap<String, Vec<Metric>>,
    pub errors: usize,
    pub violations: usize,
    #[serde(skip)]
    pub results: Vec<Evaluation>,
}

#[derive(Serialize)]
pub(crate) struct Evaluation {
    prediction: Option<Row<Answer>>,
    outcome: String,
    optimal: bool,
    violation: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip)]
    pub loss: Option<Loss>,
}

// Grades compare answers to one case in field order. Never add them across tasks.
#[derive(Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Loss {
    prohibited: usize,
    distance: usize,
    unordered: usize,
    unmatched: usize,
}

impl Loss {
    fn distance(distance: usize) -> Self {
        Self {
            distance,
            ..Self::default()
        }
    }
}

#[derive(Default)]
struct Fractions<'a>(BTreeMap<&'a str, (usize, usize)>);

impl<'a> Fractions<'a> {
    fn record(&mut self, group: &'a str, success: bool) {
        let (n, d) = self.0.entry(group).or_default();
        *n += usize::from(success);
        *d += 1;
    }

    fn mean(&self, key: &'static str, label: &'static str) -> Metric {
        self.summarize(key, label, "macro", |n, d| n as f64 / d as f64)
    }

    fn summarize(
        &self,
        key: &'static str,
        label: &'static str,
        unit: &'static str,
        score: fn(usize, usize) -> f64,
    ) -> Metric {
        let by_franchise: BTreeMap<_, _> = self
            .0
            .iter()
            .map(|(&name, &(n, d))| (name.to_owned(), score(n, d)))
            .collect();
        let total = by_franchise.values().sum();
        Metric {
            by_franchise,
            ..Metric::new(key, label, unit, total, self.0.len())
        }
    }
}

#[derive(Default)]
struct Order {
    eligible: usize,
    returned: usize,
    pairs: usize,
    correct: usize,
}

impl Order {
    fn compare(tiers: &[Vec<String>], ranked: &[String]) -> Self {
        let positions: HashMap<_, _> = ranked.iter().enumerate().map(|(i, id)| (id, i)).collect();
        let mut order = Self::default();
        let mut earlier = Vec::new();
        for tier in tiers {
            // Each pair of different tiers counts, even if either item is missing.
            order.pairs += order.eligible * tier.len();
            order.eligible += tier.len();
            let in_tier = tier.iter().filter_map(|id| positions.get(id));
            for position in in_tier.clone() {
                order.correct += earlier.iter().filter(|&prior| prior < position).count();
            }
            earlier.extend(in_tier.copied());
        }
        order.returned = earlier.len();
        order
    }
}

enum Tail<'a> {
    Pages(&'a [String]),
    Releases(Order),
}

#[derive(Default)]
struct Ranking<'a> {
    positive: usize,
    first: usize,
    top_three: usize,
    reciprocal: f64,
    absent: usize,
    rejected: usize,
    violations: usize,
    groups: Fractions<'a>,
    targets: usize,
    related: usize,
    pages: usize,
    clean_hits: usize,
    order: Order,
}

impl<'a> Ranking<'a> {
    fn record(
        &mut self,
        group: &'a str,
        best: &[String],
        tail: &Tail,
        prediction: Option<&[String]>,
    ) -> Grade {
        let ranked = prediction.unwrap_or_default();
        let hit = ranked.iter().position(|item| best.contains(item));
        let mut loss = Loss::default();
        let mut message;
        if best.is_empty() {
            self.absent += 1;
            self.rejected += usize::from(prediction.is_some() && ranked.is_empty());
            message = if ranked.is_empty() {
                "Empty"
            } else {
                "Expected empty"
            }
            .into();
        } else {
            self.positive += 1;
            self.groups.record(group, hit == Some(0));
            self.first += usize::from(hit == Some(0));
            self.top_three += usize::from(hit.is_some_and(|i| i < 3));
            if let Some(position) = hit {
                self.reciprocal += 1.0 / (position + 1) as f64;
            }
            loss.distance = hit.unwrap_or(usize::MAX);
            message = hit.map_or_else(|| "Miss".to_string(), |i| format!("Rank {}", i + 1));
        }

        match tail {
            Tail::Releases(o) => {
                self.order.eligible += o.eligible;
                self.order.returned += o.returned;
                self.order.pairs += o.pairs;
                self.order.correct += o.correct;
                loss.prohibited = ranked.len() - o.returned;
                loss.unmatched = o.eligible - o.returned;
                loss.unordered = o.pairs - o.correct;
                if loss.prohibited > 0 {
                    message.push_str(&format!(" · {} forbidden", loss.prohibited));
                }
                if loss.unmatched > 0 {
                    message.push_str(&format!(" · {} missing", loss.unmatched));
                }
                if loss.unordered > 0 {
                    message.push_str(&format!(" · {}/{} pairs", o.correct, o.pairs));
                }
            }
            Tail::Pages(related) => {
                let targets = ranked.iter().filter(|id| best.contains(id)).count();
                // A sequel cannot replace the requested installment or precede it.
                let extras = hit.map_or(0, |i| {
                    ranked[i + 1..]
                        .iter()
                        .filter(|id| related.contains(id))
                        .count()
                });
                self.targets += targets;
                self.related += extras;
                self.pages += ranked.len();
                loss.unmatched = ranked.len() - targets - extras;
                self.clean_hits += usize::from(targets > 0 && loss.unmatched == 0);
                if extras > 0 {
                    message.push_str(&format!(" · {extras} related"));
                }
                if best.is_empty() {
                    loss.prohibited = ranked.len();
                }
                if loss.unmatched > 0 {
                    message.push_str(&format!(" · {} off target", loss.unmatched));
                }
            }
        }
        let violation = loss.prohibited > 0;
        self.violations += usize::from(violation);
        (message, loss, violation)
    }

    fn metrics(&self, task: Task) -> Vec<Metric> {
        let search = task == Task::Search;
        let (first, third, franchise, violations) = if search {
            (
                ("hit_1", "Hit@1"),
                ("hit_3", "Hit@3"),
                self.groups.mean("macro_hit_1", "Hit@1 by franchise"),
                Metric::rate(
                    "false_positives",
                    "False positives on absent titles",
                    self.violations,
                    self.rejected + self.violations,
                ),
            )
        } else {
            (
                ("best_1", "Best@1"),
                ("best_3", "Best@3"),
                self.groups.mean("macro_best_1", "Best@1 by franchise"),
                Metric::rate(
                    "forbidden",
                    "Lists with forbidden releases",
                    self.violations,
                    self.positive + self.absent,
                ),
            )
        };
        let mut metrics = vec![
            Metric::rate(first.0, first.1, self.first, self.positive),
            Metric::rate(third.0, third.1, self.top_three, self.positive),
            Metric::new(
                "mrr",
                "Mean reciprocal rank",
                "rank",
                self.reciprocal,
                self.positive,
            ),
            franchise,
            Metric::rate("empty", "Correct empty lists", self.rejected, self.absent),
            violations.lower(),
        ];
        if search {
            metrics.extend([
                Metric::rate(
                    "clean_hit",
                    "Hits with only permitted pages",
                    self.clean_hits,
                    self.positive,
                ),
                Metric::rate(
                    "target_share",
                    "Target share of all results",
                    self.targets,
                    self.pages,
                ),
                Metric::rate(
                    "allowed_share",
                    "Target or permitted follow-up",
                    self.targets + self.related,
                    self.pages,
                ),
            ]);
        } else {
            metrics.extend([
                Metric::rate(
                    "eligible_recall",
                    "Eligible releases returned",
                    self.order.returned,
                    self.order.eligible,
                ),
                Metric::rate(
                    "ordered_pairs",
                    "Preferred pairs in order",
                    self.order.correct,
                    self.order.pairs,
                ),
            ]);
        }
        metrics
    }
}

#[derive(Default)]
struct Choices<'a> {
    picks: usize,
    correct: usize,
    positive: usize,
    absent: usize,
    rejected: usize,
    ambiguous: usize,
    uncertain: usize,
    groups: Fractions<'a>,
}

impl<'a> Choices<'a> {
    fn record(
        &mut self,
        group: &'a str,
        expected: Verdict,
        acceptable: &[String],
        decision: Option<&Decision>,
    ) -> (String, Loss, bool) {
        let correct =
            matches!(decision, Some(Decision::Pick { item }) if acceptable.contains(item));
        match expected {
            Verdict::Pick => {
                self.positive += 1;
                self.groups.record(group, correct);
            }
            Verdict::NoMatch => self.absent += 1,
            Verdict::Uncertain => self.ambiguous += 1,
        }
        match decision {
            Some(Decision::Pick { .. }) => {
                self.picks += 1;
                if correct {
                    self.correct += 1;
                    ("Correct pick".into(), Loss::default(), false)
                } else {
                    (
                        "Wrong pick".into(),
                        Loss {
                            prohibited: 1,
                            ..Loss::default()
                        },
                        true,
                    )
                }
            }
            Some(Decision::NoMatch {}) if expected == Verdict::NoMatch => {
                self.rejected += 1;
                ("Correct rejection".into(), Loss::default(), false)
            }
            Some(Decision::Uncertain {}) if expected == Verdict::Uncertain => {
                self.uncertain += 1;
                ("Correct uncertainty".into(), Loss::default(), false)
            }
            _ if expected == Verdict::Pick => ("Missed pick".into(), Loss::distance(1), false),
            _ => ("Incorrect abstention".into(), Loss::distance(1), false),
        }
    }

    fn metrics(&self) -> Vec<Metric> {
        vec![
            Metric::rate("precision", "Pick precision", self.correct, self.picks),
            Metric::rate("recall", "Positive recall", self.correct, self.positive),
            self.groups.mean("macro_recall", "Recall by franchise"),
            Metric::rate("no_match", "Correct rejection", self.rejected, self.absent),
            Metric::rate(
                "uncertain",
                "Correct uncertainty",
                self.uncertain,
                self.ambiguous,
            ),
            Metric::rate(
                "wrong_picks",
                "Wrong picks",
                self.picks - self.correct,
                self.positive + self.absent + self.ambiguous,
            )
            .lower(),
        ]
    }
}

#[derive(Default)]
struct Grouping<'a> {
    partitions: Fractions<'a>,
    expected: usize,
    actual: usize,
    exact: usize,
    split: usize,
    merged: usize,
    missing: usize,
    entries: usize,
}

fn membership(groups: &[Vec<String>]) -> HashMap<&str, usize> {
    groups
        .iter()
        .enumerate()
        .flat_map(|(index, group)| group.iter().map(move |s| (s.as_str(), index)))
        .collect()
}

fn divided(groups: &[Vec<String>], other: &HashMap<&str, usize>) -> usize {
    groups
        .iter()
        .filter(|g| {
            let mut owners = g.iter().filter_map(|id| other.get(id.as_str()));
            owners
                .next()
                .is_some_and(|first| owners.any(|id| id != first))
        })
        .count()
}

impl<'a> Grouping<'a> {
    fn record(
        &mut self,
        family: &'a str,
        expected: &[Vec<String>],
        groups: &[Vec<String>],
    ) -> Grade {
        let gold = membership(expected);
        let found = membership(groups);
        let missing = gold.len() - found.len();
        let merged = divided(groups, &gold);
        let split = divided(expected, &found);
        self.expected += expected.len();
        self.actual += groups.len();
        self.merged += merged;
        self.split += split;
        self.missing += missing;
        self.entries += gold.len();
        // A cross-group pair counts once, even when the two group sizes differ.
        let mut intersections = HashMap::new();
        for (item, &actual) in &found {
            *intersections.entry((gold[item], actual)).or_insert(0usize) += 1;
        }
        let pairs = |size: usize| size * (size - 1) / 2;
        let mut errors = expected
            .iter()
            .chain(groups)
            .map(|g| pairs(g.len()))
            .sum::<usize>();
        for ((a, b), n) in intersections {
            self.exact += usize::from(expected[a].len() == n && groups[b].len() == n);
            errors -= 2 * pairs(n);
        }
        let exact = errors + missing == 0;
        self.partitions.record(family, exact);
        let outcome = if exact {
            "Exact".into()
        } else {
            format!("{merged} merged, {split} split, {missing} missing")
        };
        // A new cross-series merge must trip the gate even if it repairs
        // many splits within the two series.
        let loss = Loss {
            prohibited: usize::from(merged > 0),
            ..Loss::distance(errors + missing)
        };
        (outcome, loss, merged > 0)
    }

    fn metrics(&self) -> Vec<Metric> {
        vec![
            self.partitions.summarize(
                "exact_partition",
                "Exact partitions by franchise",
                "rate",
                |n, d| f64::from(n == d),
            ),
            Metric::rate(
                "exact_recall",
                "Exact group recall",
                self.exact,
                self.expected,
            ),
            Metric::rate(
                "exact_precision",
                "Exact group precision",
                self.exact,
                self.actual,
            ),
            Metric::rate("merged", "Merged groups", self.merged, self.actual).lower(),
            Metric::rate("split", "Split groups", self.split, self.expected).lower(),
            Metric::rate("missing", "Missing entries", self.missing, self.entries).lower(),
        ]
    }
}

#[derive(Default)]
struct Totals<'a> {
    ranking: Ranking<'a>,
    choices: Choices<'a>,
    grouping: Grouping<'a>,
}

impl Totals<'_> {
    fn metrics(&self, task: Task) -> Vec<Metric> {
        match task {
            Task::Search | Task::Ranking => self.ranking.metrics(task),
            Task::Files | Task::Mapping => self.choices.metrics(),
            Task::Grouping => self.grouping.metrics(),
        }
    }
}

#[derive(Default)]
struct Breakdown<'a> {
    all: Totals<'a>,
    by_tag: BTreeMap<&'a str, Totals<'a>>,
}

type Grade = (String, Loss, bool);

impl<'a> Breakdown<'a> {
    fn record(&mut self, tags: &'a [String], update: impl Fn(&mut Totals<'a>) -> Grade) -> Grade {
        for tag in tags {
            update(self.by_tag.entry(tag).or_default());
        }
        update(&mut self.all)
    }

    fn evaluate(
        &mut self,
        case: &'a Case,
        prediction: Option<Row<Answer>>,
        limit: Option<usize>,
    ) -> Result<Evaluation> {
        let (answer, error) = match prediction.as_ref().map(|r| &r.data) {
            None => (None, Some("missing prediction".to_owned())),
            Some(Answer::Error { error }) => {
                ensure!(
                    !error.trim().is_empty(),
                    "missing error description for {}",
                    case.input.id
                );
                (None, Some(error.clone()))
            }
            Some(answer) => (Some(answer), None),
        };
        let Case {
            input,
            expected,
            allowed,
        } = case;
        let check =
            |ids: &[String]| subset(ids, allowed).with_context(|| format!("case {}", input.id));
        let (outcome, loss, violation) = match (&expected.truth, answer) {
            (truth @ (Truth::Search { .. } | Truth::Ranking { .. }), answer) => {
                let ranked = match answer {
                    Some(Answer::Ranked { ranked }) => {
                        ensure!(
                            limit.is_none_or(|max| ranked.len() <= max),
                            "too many results for {}",
                            input.id
                        );
                        check(ranked)?;
                        Some(ranked.as_slice())
                    }
                    None => None,
                    _ => bail!("expected ranking for {}", input.id),
                };
                let (best, tail) = match truth {
                    Truth::Search {
                        acceptable,
                        related,
                    } => (acceptable.as_slice(), Tail::Pages(related)),
                    Truth::Ranking { tiers, .. } => (
                        tiers.first().map_or(&[][..], Vec::as_slice),
                        Tail::Releases(Order::compare(tiers, ranked.unwrap_or_default())),
                    ),
                    _ => unreachable!(),
                };
                self.record(&expected.tags, |t| {
                    t.ranking.record(&expected.group, best, &tail, ranked)
                })
            }
            (
                Truth::Decision {
                    expected: verdict,
                    acceptable,
                },
                answer,
            ) => {
                let decision = match answer {
                    Some(Answer::Decision(d)) => Some(d),
                    None => None,
                    _ => bail!("expected decision for {}", input.id),
                };
                if let Some(Decision::Pick { item }) = decision {
                    check(slice::from_ref(item))?;
                }
                self.record(&expected.tags, |t| {
                    t.choices
                        .record(&expected.group, *verdict, acceptable, decision)
                })
            }
            (Truth::Grouping { groups }, answer) => {
                let predicted = match answer {
                    Some(Answer::Groups { groups }) => groups.as_slice(),
                    None => &[],
                    _ => bail!("expected groups for {}", input.id),
                };
                ensure!(
                    predicted.iter().all(|g| !g.is_empty()),
                    "empty group for {}",
                    input.id
                );
                subset(predicted.iter().flatten(), allowed)
                    .with_context(|| format!("case {}", input.id))?;
                self.record(&expected.tags, |t| {
                    t.grouping.record(&expected.group, groups, predicted)
                })
            }
        };
        Ok(Evaluation {
            prediction,
            optimal: error.is_none() && loss == Loss::default(),
            outcome: if error.is_some() {
                "Error".into()
            } else {
                outcome
            },
            violation,
            loss: error.is_none().then_some(loss),
            error,
        })
    }
}

impl Run {
    pub(crate) fn score(dataset: &Dataset, mut reader: impl BufRead) -> Result<Self> {
        let mut header = String::new();
        reader.read_line(&mut header)?;
        let header: ResponseHeader = object(&header).context("invalid prediction header")?;
        ensure!(
            header.fingerprint == dataset.header.fingerprint,
            "dataset fingerprint mismatch"
        );
        ensure!(!header.name.trim().is_empty(), "missing run name");
        let mut predictions = HashMap::new();
        for row in lines::<Row<Answer>>(reader, 1) {
            let row = row?;
            ensure!(
                !predictions.contains_key(&row.id),
                "duplicate prediction for {}",
                row.id
            );
            predictions.insert(row.id.clone(), row);
        }

        let mut totals = Breakdown::default();
        let mut results = Vec::with_capacity(dataset.cases.len());
        for case in &dataset.cases {
            let prediction = predictions.remove(&case.input.id);
            results.push(totals.evaluate(case, prediction, dataset.header.limit)?);
        }
        if let Some(id) = predictions.keys().next() {
            bail!("unknown case ID {id}");
        }
        Ok(Self {
            name: header.name,
            metrics: totals.all.metrics(dataset.header.task),
            by_tag: totals
                .by_tag
                .into_iter()
                .map(|(tag, t)| (tag.to_owned(), t.metrics(dataset.header.task)))
                .collect(),
            errors: results.iter().filter(|r| r.error.is_some()).count(),
            violations: results.iter().filter(|r| r.violation).count(),
            results,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn partition(assignments: impl Iterator<Item = Option<u8>>) -> Vec<Vec<String>> {
        let mut result = BTreeMap::<u8, Vec<String>>::new();
        for (i, group) in assignments.enumerate() {
            if let Some(g) = group {
                result.entry(g).or_default().push(i.to_string());
            }
        }
        result.into_values().collect()
    }

    proptest! {
        // Check the intersection-based score against an explicit comparison of every pair.
        #[test]
        fn merges_and_omissions_count_even_when_group_sizes_change(
            rows in prop::collection::vec((0u8..5,prop::option::of(0u8..5)),1..32)
        ) {
            let expected=partition(rows.iter().map(|(a,_)|Some(*a)));
            let mut actual=partition(rows.iter().map(|(_,b)|*b));
            actual.reverse();
            let mut errors=0;
            let mut merge=false;
            for (i,(a,b)) in rows.iter().enumerate() {
                errors+=usize::from(b.is_none());
                for (c,d) in &rows[i+1..] {
                    let same=b.is_some() && b==d;
                    errors+=usize::from((a==c)!=same);
                    merge|=a!=c && same;
                }
            }
            let mut grouping=Grouping::default();
            let (_,loss,violation)=grouping.record("family",&expected,&actual);
            prop_assert_eq!(violation,merge);
            prop_assert_eq!(grouping.exact,expected.iter().filter(|g|actual.contains(g)).count());
            prop_assert_eq!(loss.distance, errors);
            prop_assert_eq!(loss.prohibited, usize::from(merge));
        }
    }
}
