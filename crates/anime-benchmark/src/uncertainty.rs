//! Paired changes on the selected franchises. They describe this sample only.

use crate::score::Run;
use serde::Serialize;

const RESAMPLES: usize = 10_000;

#[derive(Serialize)]
pub(crate) struct Estimate {
    pub metric: &'static str,
    pub label: &'static str,
    pub wins: usize,
    pub ties: usize,
    pub losses: usize,
    pub delta: f64,
    pub interval: Option<[f64; 2]>,
    pub resamples: usize,
}

pub(crate) fn estimate(baseline: &Run, candidate: &Run) -> Option<Estimate> {
    if baseline.errors != 0 || candidate.errors != 0 {
        return None;
    }
    // Pair the exact rates shown in the report. Their sorted keys make
    // the draws independent of the order of requests and predictions.
    let after = candidate
        .metrics
        .iter()
        .find(|m| !m.by_franchise.is_empty())?;
    let before = baseline.metrics.iter().find(|m| m.key == after.key)?;
    let differences: Vec<_> = after
        .by_franchise
        .iter()
        .map(|(group, value)| value - before.by_franchise[group])
        .collect();
    let wins = differences.iter().filter(|&&d| d > 0.0).count();
    let losses = differences.iter().filter(|&&d| d < 0.0).count();
    let interval = bootstrap(&differences, wins + losses);
    Some(Estimate {
        metric: after.key,
        label: after.label,
        wins,
        losses,
        ties: differences.len() - wins - losses,
        delta: differences.iter().sum::<f64>() / differences.len() as f64,
        interval,
        resamples: if interval.is_some() { RESAMPLES } else { 0 },
    })
}

fn bootstrap(changes: &[f64], changed: usize) -> Option<[f64; 2]> {
    let n = changes.len();
    // Suppress unstable or degenerate ranges for small or sparse samples.
    // These reporting thresholds cannot establish statistical significance.
    if n < 20 || changed < 5 || changes.iter().all(|&d| d == changes[0]) {
        return None;
    }
    let mut rng = fastrand::Rng::with_seed(42);
    let mut means = Vec::with_capacity(RESAMPLES);
    for _ in 0..RESAMPLES {
        let mut sum = 0.0;
        for _ in 0..n {
            // Use the same random stream on 32-bit and 64-bit targets.
            let index =
                usize::try_from(rng.u64(..n as u64)).expect("index is below the slice length");
            sum += changes[index];
        }
        means.push(sum / n as f64);
    }
    means.sort_unstable_by(f64::total_cmp);
    let tail = RESAMPLES / 40;
    Some([means[tail], means[RESAMPLES - 1 - tail]])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paired_draws_follow_the_franchise_distribution() {
        let mut changes = [1.0; 20];
        assert!(bootstrap(&changes, 20).is_none());
        changes[4..].fill(0.0);
        assert!(bootstrap(&changes, 4).is_none());
        changes[4..10].fill(1.0);
        assert!(bootstrap(&changes[..19], 10).is_none());
        // Ten gains and ten ties give a Binomial(20, 0.5) count per draw.
        assert_eq!(bootstrap(&changes, 10), Some([0.3, 0.7]));
        assert_eq!(bootstrap(&changes.map(|d| -d), 10), Some([-0.7, -0.3]));
    }
}
