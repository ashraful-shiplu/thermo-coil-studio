use std::f64::consts::PI;

use serde::{Deserialize, Serialize};
use thermocoil_core::{
    correlation::churchill_darcy,
    microchannel::{DistributedHeaders, HeaderLayout, HeaderPipe, MicrochannelBranch},
};

use super::{
    Error, FluidState, HEADER_PRESSURE_TOL_PA, MicrochannelTubeRating, PassRating, PassSolver,
    Phase, PressureLoss, Result, Segment, add_pressure, balance, positive,
};

const MAX_SPEED_M_S: f64 = 3.0;
const MAX_RELATIVE_DENSITY_CHANGE: f64 = 0.05;

#[derive(Debug, Serialize, Deserialize)]
pub struct DistributedHeaderRating {
    #[serde(default, skip_serializing_if = "HeaderLayout::is_opposite_end")]
    pub layout: HeaderLayout,
    pub supply_reference_density_kg_m3: f64,
    pub supply_reference_viscosity_pa_s: f64,
    pub collector_reference_density_kg_m3: f64,
    pub collector_reference_viscosity_pa_s: f64,
    /// Supply and collector path loss components, weighted by tube mass flow.
    pub equivalent_header_pressure: PressureLoss,
    pub stations: Vec<HeaderStationRating>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct HeaderStationRating {
    pub position: u32,
    pub supply_absolute_pa: f64,
    pub collector_absolute_pa: f64,
    pub supply_incoming_kg_s: f64,
    pub collector_outgoing_kg_s: f64,
    /// This tube's prediction for the absolute collector pressure at the outlet.
    pub outlet_candidate_absolute_pa: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supply_to_next: Option<PressureLoss>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collector_to_next: Option<PressureLoss>,
    /// Collector loss from this station to the preceding physical station.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collector_to_previous: Option<PressureLoss>,
}

struct Rail {
    pipe: HeaderPipe,
    span_m: f64,
    area_m2: f64,
    density_kg_m3: f64,
    viscosity_pa_s: f64,
}

impl Rail {
    fn new(pipe: HeaderPipe, span_m: f64, state: FluidState, total_mass: f64) -> Result<Self> {
        let area_m2 = PI / 4.0 * pipe.inside_diameter_m.0.powi(2);
        positive("header flow area", area_m2)?;
        let viscosity_pa_s = state
            .transport
            .ok_or_else(|| Error::Property("missing header liquid transport".into()))?
            .viscosity_pa_s;
        positive("header liquid viscosity", viscosity_pa_s)?;
        positive("header liquid density", state.density_kg_m3)?;
        let speed = total_mass / (area_m2 * state.density_kg_m3);
        if !speed.is_finite() || speed > MAX_SPEED_M_S {
            return Err(Error::Unsupported(format!(
                "distributed liquid header speed {speed:.3} m/s exceeds {MAX_SPEED_M_S:.1} m/s"
            )));
        }
        Ok(Self {
            pipe,
            span_m,
            area_m2,
            density_kg_m3: state.density_kg_m3,
            viscosity_pa_s,
        })
    }

    fn check_density(&self, state: FluidState) -> Result<()> {
        positive("local header liquid density", state.density_kg_m3)?;
        if (state.density_kg_m3 / self.density_kg_m3 - 1.0).abs() > MAX_RELATIVE_DENSITY_CHANGE {
            return Err(Error::Unsupported(
                "distributed liquid header density differs from its rail reference by more than 5%"
                    .into(),
            ));
        }
        Ok(())
    }

    fn run(&self, incoming: f64, outgoing: f64) -> Result<PressureLoss> {
        let dynamic = |mass: f64| 0.5 * (mass / self.area_m2).powi(2) / self.density_kg_m3;
        let (upstream, downstream) = (dynamic(incoming), dynamic(outgoing));
        // Only the smaller stream travels between junctions. The larger stream
        // sets the velocity reference for the supplied junction run coefficient.
        let through = incoming.min(outgoing);
        let diameter = self.pipe.inside_diameter_m.0;
        let re = (through / self.area_m2) * diameter / self.viscosity_pa_s;
        let f = churchill_darcy(re, self.pipe.roughness_m.0 / diameter)?;
        let parts = PressureLoss {
            friction_pa: f * (self.span_m / diameter) * upstream.min(downstream),
            bends_pa: self.pipe.run_loss_k * upstream.max(downstream),
            acceleration_pa: downstream - upstream,
        };
        if !parts.total().is_finite() {
            return Err(Error::Numerical("nonfinite distributed header loss".into()));
        }
        Ok(parts)
    }
}

struct Trial {
    tubes: Vec<MicrochannelTubeRating>,
    supply_mass: Vec<f64>,
    collector_mass: Vec<f64>,
    supply_paths: Vec<PressureLoss>,
    collector_paths: Vec<PressureLoss>,
    supply_runs: Vec<PressureLoss>,
    collector_runs: Vec<PressureLoss>,
    collector: Rail,
}

impl Trial {
    fn outlet_candidate(&self, index: usize) -> f64 {
        self.tubes[index].fluid_out.pressure_pa.0 - self.collector_paths[index].total()
    }

    fn outlet_candidates(&self) -> impl Iterator<Item = f64> + '_ {
        (0..self.tubes.len()).map(|index| self.outlet_candidate(index))
    }
}

impl PassSolver<'_, '_, '_> {
    pub(super) fn balance_distributed(
        &mut self,
        tubes: &[MicrochannelBranch],
        pitch_m: f64,
        headers: DistributedHeaders,
        segments: &mut Vec<Segment>,
    ) -> Result<(PassRating, PressureLoss)> {
        let mut ordered = tubes.to_vec();
        ordered.sort_unstable_by_key(|tube| tube.position);
        let supply = Rail::new(headers.supply, pitch_m, self.fluid_in, self.total_mass)?;
        let inlet_pa = self.fluid_in.pressure_pa.0;
        let (fractions, iterations) = balance::solve_fractions(
            vec![1.0 / ordered.len() as f64; ordered.len()],
            inlet_pa,
            balance::Tolerance::exact(HEADER_PRESSURE_TOL_PA),
            |fractions, pressures| {
                let trial = self.trace_headers(&ordered, fractions, &supply, headers, None)?;
                for (pressure, candidate) in pressures.iter_mut().zip(trial.outlet_candidates()) {
                    *pressure = candidate;
                }
                Ok(())
            },
        )?;
        let trial = self.trace_headers(&ordered, &fractions, &supply, headers, Some(segments))?;
        let outlet_pa = trial
            .outlet_candidates()
            .zip(&trial.tubes)
            .map(|(p, tube)| (tube.mass_flow_kg_s / self.total_mass) * p)
            .sum::<f64>();
        let mut equivalent = PressureLoss::default();
        let mut stations = Vec::with_capacity(ordered.len());
        let mut collector_enthalpy_flow = 0.0;
        let opposite_end = headers.layout.is_opposite_end();
        let indices = (0..ordered.len()).map(|step| {
            if opposite_end {
                step
            } else {
                ordered.len() - 1 - step
            }
        });
        // Mix in collector flow order before returning stations in physical order.
        for i in indices {
            let tube = &trial.tubes[i];
            let weight = tube.mass_flow_kg_s / self.total_mass;
            let supply_path = trial.supply_paths[i];
            let collector_path = trial.collector_paths[i];
            add_pressure(&mut equivalent, supply_path, weight);
            add_pressure(&mut equivalent, collector_path, weight);
            let collector_pa = outlet_pa + collector_path.total();
            collector_enthalpy_flow += tube.mass_flow_kg_s * tube.fluid_out.enthalpy_j_kg.0;
            let collector_state = self.model.outlet_fluid(
                collector_pa,
                collector_enthalpy_flow / trial.collector_mass[i],
                Phase::Liquid,
            )?;
            trial.collector.check_density(collector_state)?;
            stations.push(HeaderStationRating {
                position: tube.position,
                supply_absolute_pa: inlet_pa - supply_path.total(),
                collector_absolute_pa: collector_pa,
                supply_incoming_kg_s: trial.supply_mass[i],
                collector_outgoing_kg_s: trial.collector_mass[i],
                outlet_candidate_absolute_pa: trial.outlet_candidate(i),
                supply_to_next: trial.supply_runs.get(i).copied(),
                collector_to_next: if opposite_end {
                    trial.collector_runs.get(i).copied()
                } else {
                    None
                },
                collector_to_previous: if opposite_end {
                    None
                } else {
                    i.checked_sub(1).map(|prior| trial.collector_runs[prior])
                },
            });
        }
        if !opposite_end {
            stations.reverse();
        }
        self.finish_pass(
            trial.tubes,
            iterations,
            Some(DistributedHeaderRating {
                layout: headers.layout,
                supply_reference_density_kg_m3: supply.density_kg_m3,
                supply_reference_viscosity_pa_s: supply.viscosity_pa_s,
                collector_reference_density_kg_m3: trial.collector.density_kg_m3,
                collector_reference_viscosity_pa_s: trial.collector.viscosity_pa_s,
                equivalent_header_pressure: equivalent,
                stations,
            }),
        )
    }

    fn trace_headers(
        &mut self,
        ordered: &[MicrochannelBranch],
        fractions: &[f64],
        supply: &Rail,
        headers: DistributedHeaders,
        mut segments: Option<&mut Vec<Segment>>,
    ) -> Result<Trial> {
        let masses: Vec<_> = fractions.iter().map(|f| f * self.total_mass).collect();
        let mut supply_mass = cumulative(masses.iter().rev().copied());
        supply_mass.reverse();
        let opposite_end = headers.layout.is_opposite_end();
        let collector_mass = if opposite_end {
            cumulative(masses.iter().copied())
        } else {
            supply_mass.clone()
        };
        let supply_runs = runs(supply, &supply_mass, false)?;
        let mut supply_paths = vec![PressureLoss::default(); ordered.len()];
        let mut tubes = Vec::with_capacity(ordered.len());
        let mut mixed_enthalpy = 0.0;
        for (i, (&tube, mass)) in ordered.iter().zip(masses).enumerate() {
            let inlet = if i == 0 {
                self.fluid_in
            } else {
                let mut path = supply_paths[i - 1];
                add_pressure(&mut path, supply_runs[i - 1], 1.0);
                supply_paths[i] = path;
                let p = self.fluid_in.pressure_pa.0 - path.total();
                self.model
                    .outlet_fluid(p, self.fluid_in.enthalpy_j_kg.0, Phase::Liquid)?
            };
            supply.check_density(inlet)?;
            let rated = self.rate_tube(tube, mass, inlet, segments.as_deref_mut())?;
            mixed_enthalpy += (mass / self.total_mass) * rated.fluid_out.enthalpy_j_kg.0;
            tubes.push(rated);
        }
        let last = ordered.len() - 1;
        let discharge = if opposite_end { last } else { 0 };
        let reference = self.model.outlet_fluid(
            tubes[discharge].fluid_out.pressure_pa.0,
            mixed_enthalpy,
            Phase::Liquid,
        )?;
        let collector = Rail::new(headers.collector, supply.span_m, reference, self.total_mass)?;
        let collector_runs = runs(&collector, &collector_mass, !opposite_end)?;
        let mut collector_paths = vec![PressureLoss::default(); ordered.len()];
        if opposite_end {
            for i in (0..last).rev() {
                let mut path = collector_paths[i + 1];
                add_pressure(&mut path, collector_runs[i], 1.0);
                collector_paths[i] = path;
            }
        } else {
            for i in 1..=last {
                let mut path = collector_paths[i - 1];
                add_pressure(&mut path, collector_runs[i - 1], 1.0);
                collector_paths[i] = path;
            }
        }
        Ok(Trial {
            tubes,
            supply_mass,
            collector_mass,
            supply_paths,
            collector_paths,
            supply_runs,
            collector_runs,
            collector,
        })
    }
}

fn cumulative(masses: impl Iterator<Item = f64>) -> Vec<f64> {
    masses
        .scan(0.0, |sum, mass| {
            *sum += mass;
            Some(*sum)
        })
        .collect()
}

fn runs(rail: &Rail, through_mass: &[f64], decreasing_position: bool) -> Result<Vec<PressureLoss>> {
    through_mass
        .windows(2)
        .map(|pair| {
            if decreasing_position {
                rail.run(pair[1], pair[0])
            } else {
                rail.run(pair[0], pair[1])
            }
        })
        .collect()
}
