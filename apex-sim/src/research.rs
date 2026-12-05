//! Parameter sweeps and walk-forward: choose on one window, judge on the next.
//!
//! The best of many trials looks better than it is. Only the out-of-sample figures are evidence.

use crate::metrics::from_returns;
use crate::{simulate, Event, Metrics, SimConfig, SimError, SimResult, Strategy, Time};
use apex_journal::Hash;
use apex_model::Notional;
use chrono::NaiveDate;
use std::collections::{BTreeMap, BTreeSet};

/// Parameters by name.
pub type Params = BTreeMap<String, f64>;

/// Every combination of the axes' values, the last axis turning fastest.
pub fn grid(axes: &[(&str, &[f64])]) -> Vec<Params> {
    axes.iter()
        .fold(vec![Params::new()], |sets, (name, values)| {
            sets.iter()
                .flat_map(|set| {
                    values.iter().map(move |value| {
                        let mut next = set.clone();
                        next.insert(name.to_string(), *value);
                        next
                    })
                })
                .collect()
        })
}

/// One run of a sweep.
#[derive(Debug, Clone)]
pub struct Trial<P> {
    pub params: P,
    /// What the objective made of it.
    pub score: Option<f64>,
    pub metrics: Metrics,
    pub final_equity: Notional,
    pub fills: usize,
    pub journal_hash: Hash,
}

/// Run every set of parameters over the same data. Trials keep the order of `params`.
pub fn sweep<P: Clone, S: Strategy>(
    config: &SimConfig,
    data: &[Event],
    params: &[P],
    strategy: impl Fn(&P) -> S,
    objective: impl Fn(&SimResult) -> Option<f64>,
) -> Result<Vec<Trial<P>>, SimError> {
    params
        .iter()
        .map(|set| {
            let result = simulate(config, data, &mut strategy(set))?;
            Ok(Trial {
                params: set.clone(),
                score: objective(&result),
                metrics: result.metrics.clone(),
                final_equity: result.final_equity,
                fills: result.fills.len(),
                journal_hash: result.journal_hash,
            })
        })
        .collect()
}

/// The trial with the highest score that is a number; of equals, the first.
pub fn best<P>(trials: &[Trial<P>]) -> Option<&Trial<P>> {
    let scored = trials
        .iter()
        .filter_map(|trial| Some((trial, trial.score.filter(|s| s.is_finite())?)));
    scored
        .fold(None, |best: Option<(&Trial<P>, f64)>, next| match best {
            Some(best) if best.1 >= next.1 => Some(best),
            _ => Some(next),
        })
        .map(|(trial, _)| trial)
}

/// How the trading days of the data are cut up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WalkForward {
    pub train_days: usize,
    pub test_days: usize,
    /// Every training window starts at the first day and grows, instead of moving along.
    pub anchored: bool,
}

#[derive(Debug, Clone)]
pub struct Fold<P> {
    /// First and last trading day fitted on.
    pub train: (NaiveDate, NaiveDate),
    /// First and last trading day judged on.
    pub test: (NaiveDate, NaiveDate),
    pub trials: usize,
    pub chosen: P,
    pub in_sample_score: f64,
    pub in_sample: Metrics,
    pub in_sample_hash: Hash,
    pub out_of_sample_score: Option<f64>,
    /// The chosen parameters over the test window, warmed up on the training window.
    pub out_of_sample: SimResult,
}

#[derive(Debug, Clone)]
pub struct WalkForwardReport<P> {
    pub folds: Vec<Fold<P>>,
    /// Over the test windows' returns, one after another.
    pub out_of_sample: Metrics,
    pub returns: Vec<f64>,
    /// Days at the end too few to make a test window.
    pub unused_days: usize,
}

fn day_of(config: &SimConfig, event: &Event) -> NaiveDate {
    match event.data {
        crate::Data::Bar(_) => config.calendar.date_ending(event.time),
        _ => config.calendar.date_of(event.time),
    }
}

/// For each training window, sweep `params` on it alone and run the best over the days that
/// follow.
pub fn walk_forward<P: Clone, S: Strategy>(
    config: &SimConfig,
    data: &[Event],
    plan: &WalkForward,
    params: &[P],
    strategy: impl Fn(&P) -> S,
    objective: impl Fn(&SimResult) -> Option<f64>,
) -> Result<WalkForwardReport<P>, SimError> {
    let refuse = |reason: &str| Err(SimError::Config(reason.into()));
    if plan.train_days == 0 || plan.test_days == 0 {
        return refuse("a walk-forward window needs at least one day");
    }
    if config.trade_from.is_some() {
        return refuse("walk-forward decides when trading starts: leave trade_from unset");
    }
    let dated: Vec<(NaiveDate, &Event)> = data.iter().map(|e| (day_of(config, e), e)).collect();
    let days: Vec<NaiveDate> = dated
        .iter()
        .map(|(day, _)| *day)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let window = |from: usize, to: usize| -> Vec<Event> {
        dated
            .iter()
            .filter(|(day, _)| *day >= days[from] && *day <= days[to - 1])
            .map(|(_, event)| (*event).clone())
            .collect()
    };
    let mut folds = Vec::new();
    let mut start = plan.train_days;
    while start
        .checked_add(plan.test_days)
        .is_some_and(|end| end <= days.len())
    {
        let end = start + plan.test_days;
        let from = if plan.anchored {
            0
        } else {
            start - plan.train_days
        };
        let train = window(from, start);
        let trials = sweep(config, &train, params, &strategy, &objective)?;
        let fitted = best(&trials).ok_or(SimError::Unscored { fold: folds.len() })?;
        // Trading opens on the last thing the fit saw, so that its last close can be acted on at
        // the first test open.
        let last_seen: Option<Time> = train.iter().map(|event| event.time).max();
        let mut testing = config.clone();
        testing.trade_from = last_seen;
        let result = simulate(&testing, &window(from, end), &mut strategy(&fitted.params))?;
        folds.push(Fold {
            train: (days[from], days[start - 1]),
            test: (days[start], days[end - 1]),
            trials: trials.len(),
            chosen: fitted.params.clone(),
            in_sample_score: fitted.score.unwrap_or_default(),
            in_sample: fitted.metrics.clone(),
            in_sample_hash: fitted.journal_hash,
            out_of_sample_score: objective(&result),
            out_of_sample: result,
        });
        start = end;
    }
    if folds.is_empty() {
        return refuse("the data has too few trading days for one training and one test window");
    }
    let returns: Vec<f64> = folds
        .iter()
        .flat_map(|fold| fold.out_of_sample.returns.iter().copied())
        .collect();
    Ok(WalkForwardReport {
        out_of_sample: from_returns(&returns, config.calendar.periods_per_year(config.interval)),
        returns,
        unused_days: days.len() - start,
        folds,
    })
}
