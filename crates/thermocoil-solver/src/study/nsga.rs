//! The genetic search NSGA-II of Deb, Pratap, Agarwal and Meyarivan (2002),
//! "A fast and elitist multiobjective genetic algorithm: NSGA-II", IEEE
//! Transactions on Evolutionary Computation 6(2), 182–197.
//!
//! Each generation is a pure function of the seed and the designs rated so
//! far, so a study is replayed from its saved results and can be resumed.
//! Constraints use the constrained domination of Section VI: a design that
//! meets every limit beats one that does not, and between two that miss, the
//! smaller total shortfall wins. Offspring come from binary tournaments,
//! simulated binary crossover and polynomial mutation, as in the authors'
//! real-coded algorithm, on genes scaled to 0–1.

use std::cmp::Ordering;

use super::{
    Case, Constraint, Goal, Objective, Status,
    sampling::{Axis, Domain, Level, SplitMix64},
};

/// Crossover probability and distribution indices of the source.
const CROSSOVER: f64 = 0.9;
const ETA_CROSSOVER: f64 = 15.0;
const ETA_MUTATION: f64 = 20.0;
/// Violation of a design that was not rated: outside a manufacturing limit,
/// or failed.
const UNRATED: f64 = 1e6;
const FAILED: f64 = 1e9;

pub(super) struct Search<'a> {
    pub axes: &'a [Axis],
    pub objectives: &'a [Objective],
    pub constraints: &'a [Constraint],
    pub population: usize,
    pub generations: usize,
    pub seed: u64,
}

/// A rated design as the search sees it.
struct Member {
    /// Index in the rated cases.
    index: usize,
    violation: f64,
    /// Objectives to minimize.
    values: Vec<f64>,
    rank: usize,
    crowding: f64,
}

impl Search<'_> {
    /// Every design whose generation is known from `cases`: the first
    /// generation, and one more for each complete generation of rated designs.
    pub fn points(&self, first: Vec<Vec<Level>>, cases: &[Case]) -> Vec<Vec<Level>> {
        let n = self.population;
        let mut points = first;
        let complete = (cases.len() / n).min(self.generations - 1);
        let mut parents: Vec<usize> = (0..n).collect();
        for generation in 1..=complete {
            if generation > 1 {
                let pool = parents
                    .iter()
                    .copied()
                    .chain((generation - 1) * n..generation * n);
                parents = self.survivors(cases, pool.collect());
            }
            let ranked = self.ranked(cases, &parents);
            let mut rng =
                SplitMix64(self.seed ^ (generation as u64).wrapping_mul(0x2545_f491_4f6c_dd1d));
            points.extend(self.offspring(cases, &ranked, &mut rng));
        }
        points
    }

    /// The generation, counted from 1, of a design ID.
    pub fn generation(&self, id: usize) -> usize {
        (id - 1) / self.population + 1
    }

    fn member(&self, cases: &[Case], index: usize) -> Member {
        let case = &cases[index];
        let values: Option<Vec<f64>> = self
            .objectives
            .iter()
            .map(|o| {
                case.metric(o.metric)
                    .map(|x| if o.goal == Goal::Maximize { -x } else { x })
            })
            .collect();
        let violation = match (case.status, &case.rating, &values) {
            (Status::Feasible, _, Some(_)) => 0.0,
            (Status::Failed, ..) => FAILED,
            (_, None, _) => UNRATED,
            _ => {
                // How far each result lies outside its limits, relative to
                // the limit.
                let mut shortfall = 0.0;
                for bound in self.constraints {
                    let Some(x) = case.metric(bound.metric) else {
                        shortfall += 1.0;
                        continue;
                    };
                    let relative = |limit: f64, by: f64| by.max(0.0) / limit.abs().max(1e-12);
                    shortfall += bound.min.map_or(0.0, |lo| relative(lo, lo - x))
                        + bound.max.map_or(0.0, |hi| relative(hi, x - hi));
                }
                if values.is_none() {
                    shortfall += 1.0;
                }
                shortfall.max(1e-12)
            }
        };
        Member {
            index,
            violation,
            values: values.unwrap_or_default(),
            rank: 0,
            crowding: 0.0,
        }
    }

    /// Fronts of constrained domination, each with its crowding distance.
    fn ranked(&self, cases: &[Case], indices: &[usize]) -> Vec<Member> {
        let mut members: Vec<Member> = indices.iter().map(|&i| self.member(cases, i)).collect();
        let count = members.len();
        let mut beaten_by = vec![0_usize; count];
        let mut beats = vec![Vec::new(); count];
        for a in 0..count {
            for b in a + 1..count {
                match dominance(&members[a], &members[b]) {
                    Ordering::Less => {
                        beats[a].push(b);
                        beaten_by[b] += 1;
                    }
                    Ordering::Greater => {
                        beats[b].push(a);
                        beaten_by[a] += 1;
                    }
                    Ordering::Equal => {}
                }
            }
        }
        let mut front: Vec<usize> = (0..count).filter(|&i| beaten_by[i] == 0).collect();
        let mut rank = 0;
        while !front.is_empty() {
            for &i in &front {
                members[i].rank = rank;
            }
            self.crowd(&mut members, &front);
            let mut next = Vec::new();
            for &i in &front {
                for &j in &beats[i] {
                    beaten_by[j] -= 1;
                    if beaten_by[j] == 0 {
                        next.push(j);
                    }
                }
            }
            next.sort_unstable();
            front = next;
            rank += 1;
        }
        members
    }

    /// Crowding distance over the objectives, scaled by their spread.
    fn crowd(&self, members: &mut [Member], front: &[usize]) {
        if front.iter().any(|&i| members[i].violation > 0.0) {
            return;
        }
        for objective in 0..self.objectives.len() {
            let mut order = front.to_vec();
            order.sort_by(|&a, &b| {
                members[a].values[objective]
                    .total_cmp(&members[b].values[objective])
                    .then(members[a].index.cmp(&members[b].index))
            });
            let (first, last) = (order[0], order[order.len() - 1]);
            members[first].crowding = f64::INFINITY;
            members[last].crowding = f64::INFINITY;
            let spread = members[last].values[objective] - members[first].values[objective];
            if spread <= 0.0 {
                continue;
            }
            for k in 1..order.len().saturating_sub(1) {
                let gap = members[order[k + 1]].values[objective]
                    - members[order[k - 1]].values[objective];
                members[order[k]].crowding += gap / spread;
            }
        }
    }

    /// The next parents: whole fronts, then the least crowded of the last.
    /// A design rated twice is kept once while there are enough others.
    fn survivors(&self, cases: &[Case], pool: Vec<usize>) -> Vec<usize> {
        let mut members = self.ranked(cases, &pool);
        members.sort_by(|a, b| {
            a.rank
                .cmp(&b.rank)
                .then(b.crowding.total_cmp(&a.crowding))
                .then(a.index.cmp(&b.index))
        });
        let mut chosen: Vec<usize> = Vec::with_capacity(self.population);
        let mut repeats = Vec::new();
        for m in &members {
            let levels = &cases[m.index].levels;
            if chosen
                .iter()
                .any(|&i| super::same_levels(&cases[i].levels, levels))
            {
                repeats.push(m.index);
            } else if chosen.len() < self.population {
                chosen.push(m.index);
            }
        }
        for index in repeats {
            if chosen.len() == self.population {
                break;
            }
            chosen.push(index);
        }
        chosen
    }

    fn offspring(
        &self,
        cases: &[Case],
        parents: &[Member],
        rng: &mut SplitMix64,
    ) -> Vec<Vec<Level>> {
        let genes = self.axes.len();
        let mutation = 1.0 / genes as f64;
        // The lower front wins, then the less crowded design.
        let tournament = |rng: &mut SplitMix64| {
            let a = &parents[rng.index(parents.len())];
            let b = &parents[rng.index(parents.len())];
            match a.rank.cmp(&b.rank).then(b.crowding.total_cmp(&a.crowding)) {
                Ordering::Less => a.index,
                Ordering::Greater => b.index,
                Ordering::Equal if rng.uniform() < 0.5 => a.index,
                Ordering::Equal => b.index,
            }
        };
        let mut children = Vec::with_capacity(self.population);
        while children.len() < self.population {
            let mother = self.encode(&cases[tournament(rng)].levels);
            let father = self.encode(&cases[tournament(rng)].levels);
            let (mut first, mut second) = (mother.clone(), father.clone());
            if rng.uniform() < CROSSOVER {
                for gene in 0..genes {
                    if rng.uniform() < 0.5 {
                        (first[gene], second[gene]) = crossover(mother[gene], father[gene], rng);
                    }
                }
            }
            for child in [&mut first, &mut second] {
                for gene in child.iter_mut() {
                    if rng.uniform() < mutation {
                        *gene = mutate(*gene, rng);
                    }
                }
            }
            for child in [first, second] {
                if children.len() < self.population {
                    children.push(self.decode(&child));
                }
            }
        }
        children
    }

    fn encode(&self, levels: &[Level]) -> Vec<f64> {
        self.axes
            .iter()
            .zip(levels)
            .map(|(axis, level)| match (&axis.domain, level) {
                (Domain::Continuous { min, max }, Level::Number(x)) => {
                    ((x - min) / (max - min)).clamp(0.0, 1.0)
                }
                (Domain::Levels { values }, _) => {
                    let rank = ordered(values)
                        .iter()
                        .position(|&i| values[i] == *level)
                        .unwrap_or(0);
                    (rank as f64 + 0.5) / values.len() as f64
                }
                _ => unreachable!("validated level"),
            })
            .collect()
    }

    fn decode(&self, genes: &[f64]) -> Vec<Level> {
        self.axes
            .iter()
            .zip(genes)
            .map(|(axis, &gene)| match &axis.domain {
                Domain::Continuous { min, max } => {
                    Level::Number((max - min).mul_add(gene, *min).clamp(*min, *max))
                }
                Domain::Levels { values } => {
                    let rank = ((gene * values.len() as f64) as usize).min(values.len() - 1);
                    values[ordered(values)[rank]]
                }
            })
            .collect()
    }
}

/// Level indices in increasing order of value, so that neighbouring genes
/// are neighbouring values. Arrangements keep their order.
fn ordered(values: &[Level]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..values.len()).collect();
    order.sort_by(|&a, &b| match (values[a], values[b]) {
        (Level::Number(x), Level::Number(y)) => x.total_cmp(&y),
        _ => a.cmp(&b),
    });
    order
}

/// `Less` when `a` dominates `b`.
fn dominance(a: &Member, b: &Member) -> Ordering {
    match (a.violation > 0.0, b.violation > 0.0) {
        (false, true) => return Ordering::Less,
        (true, false) => return Ordering::Greater,
        (true, true) => return a.violation.total_cmp(&b.violation),
        (false, false) => {}
    }
    let (mut better, mut worse) = (false, false);
    for (x, y) in a.values.iter().zip(&b.values) {
        better |= x < y;
        worse |= x > y;
    }
    match (better, worse) {
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        _ => Ordering::Equal,
    }
}

/// Simulated binary crossover of two genes in 0–1, Deb and Agrawal (1995),
/// in the bounded form of the NSGA-II code.
fn crossover(a: f64, b: f64, rng: &mut SplitMix64) -> (f64, f64) {
    if (a - b).abs() <= 1e-14 {
        return (a, b);
    }
    let (low, high) = (a.min(b), a.max(b));
    let u = rng.uniform();
    let spread = |beta: f64| {
        let alpha = 2.0 - beta.powf(-(ETA_CROSSOVER + 1.0));
        if u <= 1.0 / alpha {
            (u * alpha).powf(1.0 / (ETA_CROSSOVER + 1.0))
        } else {
            (1.0 / (2.0 - u * alpha)).powf(1.0 / (ETA_CROSSOVER + 1.0))
        }
    };
    let gap = high - low;
    let first = 0.5 * ((low + high) - spread(1.0 + 2.0 * low / gap) * gap);
    let second = 0.5 * ((low + high) + spread(1.0 + 2.0 * (1.0 - high) / gap) * gap);
    let (first, second) = (first.clamp(0.0, 1.0), second.clamp(0.0, 1.0));
    if rng.uniform() < 0.5 {
        (second, first)
    } else {
        (first, second)
    }
}

/// Polynomial mutation of a gene in 0–1, Deb and Goyal (1996).
fn mutate(gene: f64, rng: &mut SplitMix64) -> f64 {
    let u = rng.uniform();
    let power = 1.0 / (ETA_MUTATION + 1.0);
    let step = if u < 0.5 {
        let room = 1.0 - gene;
        let value = 2.0 * u + (1.0 - 2.0 * u) * room.powf(ETA_MUTATION + 1.0);
        value.powf(power) - 1.0
    } else {
        let room = gene;
        let value = 2.0 * (1.0 - u) + 2.0 * (u - 0.5) * room.powf(ETA_MUTATION + 1.0);
        1.0 - value.powf(power)
    };
    (gene + step).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::study::Metric;

    fn member(index: usize, violation: f64, values: &[f64]) -> Member {
        Member {
            index,
            violation,
            values: values.to_vec(),
            rank: 0,
            crowding: 0.0,
        }
    }

    #[test]
    fn analytical_constrained_domination() {
        let fit = member(0, 0.0, &[3.0, 3.0]);
        assert_eq!(
            dominance(&fit, &member(1, 0.1, &[0.0, 0.0])),
            Ordering::Less
        );
        assert_eq!(
            dominance(&member(2, 0.1, &[9.0]), &member(3, 0.2, &[0.0])),
            Ordering::Less
        );
        assert_eq!(
            dominance(&fit, &member(4, 0.0, &[3.0, 4.0])),
            Ordering::Less
        );
        assert_eq!(
            dominance(&fit, &member(5, 0.0, &[2.0, 4.0])),
            Ordering::Equal
        );
        assert_eq!(
            dominance(&fit, &member(6, 0.0, &[3.0, 3.0])),
            Ordering::Equal
        );
    }

    #[test]
    fn analytical_operators_stay_in_range_and_keep_the_mean() {
        let mut rng = SplitMix64(11);
        let (mut sum, trials) = (0.0, 20_000);
        for _ in 0..trials {
            let (a, b) = (rng.uniform(), rng.uniform());
            let (c, d) = crossover(a, b, &mut rng);
            assert!((0.0..=1.0).contains(&c) && (0.0..=1.0).contains(&d));
            sum += c + d - a - b;
            let m = mutate(a, &mut rng);
            assert!((0.0..=1.0).contains(&m));
        }
        // Children centre on their parents, up to the effect of the bounds.
        assert!(
            (sum / trials as f64).abs() < 0.01,
            "{}",
            sum / trials as f64
        );
        // A large distribution index keeps a mutation small on average.
        let mut rng = SplitMix64(5);
        let mean = (0..trials)
            .map(|_| (mutate(0.5, &mut rng) - 0.5).abs())
            .sum::<f64>()
            / trials as f64;
        assert!((0.01..0.05).contains(&mean), "{mean}");
    }

    #[test]
    fn analytical_genes_round_trip_through_levels() {
        let axes = vec![
            Axis {
                variable: crate::study::Variable::ParallelCircuits,
                domain: Domain::Levels {
                    values: [27.0, 10.0, 18.0].map(Level::Number).to_vec(),
                },
            },
            Axis {
                variable: crate::study::Variable::CircuitLengthRatio,
                domain: Domain::Continuous { min: 0.5, max: 3.0 },
            },
        ];
        let search = Search {
            axes: &axes,
            objectives: &[Objective {
                metric: Metric::HeatToAirW,
                goal: Goal::Maximize,
            }],
            constraints: &[],
            population: 4,
            generations: 2,
            seed: 1,
        };
        let levels = vec![Level::Number(18.0), Level::Number(2.25)];
        let genes = search.encode(&levels);
        // 18 is the middle of 10, 18 and 27.
        assert!((genes[0] - 0.5).abs() < 1e-12 && (genes[1] - 0.7).abs() < 1e-12);
        assert_eq!(search.decode(&genes), levels);
        assert_eq!(search.decode(&[0.0, 0.0])[0], Level::Number(10.0));
        assert_eq!(search.decode(&[1.0, 1.0]), [27.0, 3.0].map(Level::Number));
        assert_eq!((search.generation(4), search.generation(5)), (1, 2));
    }
}
