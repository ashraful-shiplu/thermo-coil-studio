//! Ratings of a coil in a cabinet whose face airflow is calculated.
//!
//! The airflow solution takes the coil's pressure loss over face velocity from
//! the airside correlation and gives the velocity over the face and, with a
//! fan curve, the flow of each fan. The coil is then rated with that face map.
//! The outlet air changes the density in the cabinet and the coil loss, so the
//! two steps repeat until the outlet air settles.

use std::{
    cell::RefCell,
    f64::consts::TAU,
    sync::{Arc, atomic::Ordering},
};

use serde::{Deserialize, Serialize};
use thermocoil_airflow::{
    Airflow, Case, CoilPatch, CoilSlab, CoilStretch, Failure, FanPatch, Resistance, State, Wall,
    solve,
};
pub use thermocoil_airflow::{Field, Slice, Streamline};
use thermocoil_core::{
    Error, Result,
    cabinet::{AirDirection, Cabinet, CoilRun, FanPosition, Side},
    circuit::{AirFaceMap, FaceTile, MAX_FACE_DIVISIONS},
    correlation::{Envelope, ExcursionLog},
    fan::{FanPressure, FanSystem},
    model::{
        AirProperties, AirState, AirsideModel, Applicability, FluidInput, FluidProperties, Project,
        RatedGeometry, RatingModel,
    },
    positive,
    units::{MassFlowKgS, TemperatureK},
};

use super::{
    Control, EXTRAPOLATION_WARNING, FanOperatingPoint, Progress, Rating,
    fan::check_efficiency,
    fan::on_curve,
    flow_need, louver,
    network::CoilStart,
    rate_selected_from, segments, selection,
    zones::{self, LOSS_EXPONENT, LossBank, RowGrid, ZoneBank},
};

/// Face velocities, over their mean, at which the coil loss is calculated.
const LOSS_VELOCITIES: [f64; 8] = [0.2, 0.35, 0.55, 0.8, 1.1, 1.6, 2.3, 3.2];
const MAX_ITERATIONS: usize = 1500;
const MAX_PASSES: usize = 6;
/// Accepted change of the outlet air volume between two passes.
const OUTLET_TOLERANCE: f64 = 2e-3;
/// Least share of the mean velocity that the rating gives any part of the face.
const LEAST_SHARE: f64 = 0.02;
/// Points along the longer side of a velocity section.
const SECTION_POINTS: usize = 48;

const REVERSE_FLOW_WARNING: &str = "Part of the coil face gets almost no air, or air flows back through it. The rating gives that part 2% of the mean face velocity. Move or lower the fan, or make the cabinet deeper.";
const COVERED_FAN_WARNING: &str = "A fan opening reaches over the coil, and the coil stands higher than the edge of the shroud there, so the coil covers part of the opening. Raise the cabinet or shorten the shroud.";
const NOT_SETTLED_WARNING: &str = "The cabinet airflow did not settle. Treat the face velocities as approximate. Try another airflow grid or check the cabinet dimensions.";
const DRY_LOSS_WARNING: &str = "The cabinet airflow uses the pressure drop of the dry fins. Water on a wet coil raises it, so with a fan curve the airflow may be too high. Enter a known coil pressure drop when you have one.";
const CLEAN_LOSS_WARNING: &str = "The cabinet airflow uses the pressure drop of clean fins. Fouling raises it, so with a fan curve the airflow may be too high. Enter a known coil pressure drop when you have one.";
const FIXED_FILM_WARNING: &str = "The air film is one entered value, which does not follow the airflow of the fans. Check that it fits the calculated face velocity. Where a correlation covers these fins, choose Correlation under Air film and select the models automatically.";
const V_WARNING: &str = "The slabs of the V are held as staircases of grid cells, and the fins are taken to turn the air to the slab normal. The split between the slabs has not been checked against measured V or A coils.";
const LOUVER_LOSS_WARNING: &str = "Part of the coil face runs outside the Kim–Bullard louver Reynolds range, where the cabinet airflow extends the coil pressure loss from the nearest calculated points. Treat the face velocities as unvalidated estimates.";
const OUTLET_WARNING: &str = "The coil outlet air still changed by more than 0.2% between the last two airflow and coil solutions. The face velocities and the duty are approximate. Try another airflow grid.";
const ROW_ENDS_NOTE: &str = "The cabinet airflow gives each stretch between two row ends the pressure loss of its own tube rows, so the air is faster where there are fewer. Its face velocities are means over 1/32 of the coil length, which spreads a row end over that much of the face.";
const CABINET_WARNING: &str = "The face air velocities come from a calculated cabinet airflow, not from measurements of this unit. Fan blades are not resolved: each fan moves an even flow through its ring.";

/// Where the coil pressure loss in the airflow calculation comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoilLossSource {
    /// The airside correlation of these fins.
    Correlation,
    /// The dry friction correlation of the same fins on a wet coil.
    DryFins,
    /// The friction correlation of the same fins without their fouling.
    CleanFins,
    /// The entered pressure drop.
    Entered,
}

impl CoilLossSource {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Correlation => "fin correlation",
            Self::DryFins => "dry fin correlation",
            Self::CleanFins => "clean fin correlation",
            Self::Entered => "entered pressure drop",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct CabinetFanResult {
    /// Volume flow at the density in the cabinet.
    pub volume_flow_m3_s: f64,
    /// Static pressure against the coil and cabinet that the fan delivers, or
    /// needs when the airflow is entered.
    pub static_pressure_pa: f64,
}

/// Air velocities on a plane through the cabinet.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AirflowSection {
    /// A plan shows width and depth, a side view depth and height.
    pub plan: bool,
    /// Height of a plan above the floor, or distance of a side view from the
    /// left side.
    pub position_m: f64,
    pub size_m: [f64; 2],
    pub points: [usize; 2],
    /// Velocity along both section axes and its magnitude in space (m/s), the
    /// horizontal axis varying fastest. `None` inside a solid.
    pub velocities_m_s: Vec<Option<[f32; 3]>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CabinetAirflow {
    pub inlet_volume_flow_m3_s: f64,
    /// Face velocities at the inlet air state.
    pub mean_face_velocity_m_s: f64,
    pub least_face_velocity_m_s: f64,
    pub greatest_face_velocity_m_s: f64,
    /// Standard deviation of the face velocity over its mean.
    pub velocity_variation: f64,
    /// Share of the face that gets less than 2% of the mean velocity.
    pub starved_share: f64,
    /// Loss of total pressure in the coil, weighted with the flow.
    pub coil_pressure_loss_pa: f64,
    pub coil_loss_source: CoilLossSource,
    /// What the fans need beyond the coil loss: velocity pressure lost in the
    /// cabinet, obstacles and the shroud inlet. Negative when the jet of a
    /// blowing fan, which its static pressure leaves out, helps to push the air
    /// through the coil.
    pub cabinet_pressure_loss_pa: f64,
    pub cabinet_air_density_kg_m3: f64,
    pub fans: Vec<CabinetFanResult>,
    /// Face tiles along the tubes and across them. Two segments stand side by
    /// side: segment 1's tiles, then segment 2's, along the tubes.
    pub tiles: [u32; 2],
    /// Velocity of each tile, along the tubes fastest and from the bottom up.
    pub tile_velocities_m_s: Vec<f64>,
    pub sections: Vec<AirflowSection>,
    /// Velocity and gauge static pressure in every cell, for drawings. Not
    /// written to JSON.
    #[serde(skip)]
    pub field: Option<Arc<Field>>,
    pub grid_cells: usize,
    /// Airflow iterations of all passes.
    pub iterations: usize,
    /// Whether the airflow solution of the last pass settled.
    pub converged: bool,
    /// Airflow and coil solutions until the outlet air settled.
    pub passes: usize,
    /// Change of the coil outlet air volume over the last pass, relative.
    #[serde(default)]
    pub outlet_change: f64,
    /// Whether that change met the 0.2% tolerance of the coupled airflow and
    /// coil solution. With `converged` it tells whether the coupling settled.
    #[serde(default = "settled")]
    pub outlet_settled: bool,
}

const fn settled() -> bool {
    true
}

impl Progress {
    /// The value of [`Progress::trial`] while the cabinet airflow is solved.
    pub const AIRFLOW: u32 = u32::MAX;
}

/// The coil loss over the velocity in the cabinet next to the face.
struct CoilLoss {
    /// One for each stretch between two row ends, or that of the whole coil.
    curves: Vec<Resistance>,
    source: CoilLossSource,
}

struct Setup<'a> {
    project: &'a Project,
    cabinet: &'a Cabinet,
    geometry: RatedGeometry,
    /// The rows of the coil. Both segments of a pair are equal.
    rows: RowGrid,
    air: &'a dyn AirProperties,
    inlet: AirState,
}

/// One airflow solution and what the rating takes from it.
struct Pass {
    flow: Airflow,
    loss: CoilLoss,
    density: f64,
    /// Air volume in the cabinet over that at the coil inlet.
    expansion: f64,
}

impl<'a> Setup<'a> {
    fn new(
        project: &'a Project,
        cabinet: &'a Cabinet,
        air: &'a dyn AirProperties,
        inlet: AirState,
    ) -> Result<Self> {
        Ok(Self {
            project,
            cabinet,
            geometry: project.validate_run()?,
            rows: RowGrid::new(project)?,
            air,
            inlet,
        })
    }

    /// Frontal area of the coil, both segments of a pair included.
    fn face_area(&self) -> f64 {
        let one = match self.geometry {
            RatedGeometry::Round(d) => d.frontal_area_m2,
            RatedGeometry::Microchannel(d) => d.frontal_area_m2,
        };
        one * self.project.segment_count() as f64
    }

    fn wet(&self) -> bool {
        self.project.setup.dehumidifying || self.project.setup.model == RatingModel::WetChilledWater
    }

    /// Whether `model` gives the friction of this round-tube coil.
    fn has_friction(&self, model: AirsideModel) -> bool {
        // The friction equation of one louvered row is not implemented.
        let one_louvered_row =
            model == AirsideModel::WangLouverDry && self.project.geometry.rows < 2;
        zones::has_friction(model) && !one_louvered_row
    }

    /// What the friction of dry, clean fins stands for on this coil.
    fn dry_loss_source(&self) -> CoilLossSource {
        if self.wet() {
            CoilLossSource::DryFins
        } else if self.project.setup.air_fouling_m2k_w != 0.0 {
            CoilLossSource::CleanFins
        } else {
            CoilLossSource::Correlation
        }
    }

    /// The airside model whose friction stands for a round-tube coil.
    fn friction_model(&self) -> Result<(AirsideModel, CoilLossSource)> {
        let own = self.project.setup.airside_model;
        if own == AirsideModel::WangWet {
            return Ok((own, CoilLossSource::Correlation));
        }
        let model = if self.has_friction(own) {
            Some(own)
        } else {
            selection::dry_fin_model(self.project, self.air, self.inlet)
                .filter(|model| self.has_friction(*model))
        };
        let model = model.ok_or_else(|| {
            Error::Input(
                "the cabinet airflow needs the air pressure drop of the coil, and no correlation gives it for these fins. Enter a known coil pressure drop in the cabinet section".into(),
            )
        })?;
        Ok((model, self.dry_loss_source()))
    }

    /// The banks whose friction by `model` gives the loss of a round-tube
    /// coil: one for each stretch between two row ends, or the whole coil.
    fn loss_banks(&self, model: AirsideModel) -> Result<Vec<LossBank>> {
        let zones = self.rows.zones();
        if zones.is_empty() {
            return Ok(vec![LossBank::whole(self.project, model)?]);
        }
        zones.iter().map(|zone| LossBank::of(zone, model)).collect()
    }

    /// The coolant temperature for the friction of a wet coil.
    fn coolant(&self) -> TemperatureK {
        match self.project.fluid.state {
            FluidInput::Pt { temperature_k, .. } => temperature_k,
            _ => self.inlet.temperature_k,
        }
    }

    /// Coil loss around `mean`, the expected face velocity at the inlet state.
    /// `outlet` is the coil outlet air of the pass before.
    fn coil_loss(&self, outlet: AirState, mean: f64, expansion: f64) -> Result<CoilLoss> {
        let (air, inlet) = (self.air, self.inlet);
        // About the velocity of each stretch over the mean.
        let ratios = if self.rows.zones().is_empty() {
            vec![1.0]
        } else {
            self.rows.fluxes_by_rows(&self.rows.face_shares())
        };
        let points = |ratio: f64, loss: &dyn Fn(f64) -> Result<f64>| -> Vec<[f64; 2]> {
            LOSS_VELOCITIES
                .iter()
                .map(|share| share * mean * ratio)
                .filter_map(|v| loss(v).ok().map(|p| [v, p]))
                .filter(|point| point[1] > 0.0)
                .collect()
        };
        let (points, source) = if let Some(known) = self.cabinet.known_coil_drop {
            let curves = ratios.iter().map(|ratio| {
                points(*ratio, &|v: f64| {
                    let ratio = v / (ratio * known.face_velocity_m_s);
                    Ok(known.pressure_drop_pa * ratio.powf(LOSS_EXPONENT))
                })
            });
            (curves.collect(), CoilLossSource::Entered)
        } else {
            match self.geometry {
                RatedGeometry::Round(_) => {
                    let (model, source) = self.friction_model()?;
                    let banks = self.loss_banks(model)?;
                    let curves = ratios.iter().zip(&banks).map(|(ratio, bank)| {
                        points(*ratio, &|v: f64| {
                            let mass = v * bank.derived.frontal_area_m2 / inlet.volume_m3_kgda;
                            bank.total_drop(air, inlet, outlet, mass, self.coolant())
                        })
                    });
                    (curves.collect(), source)
                }
                RatedGeometry::Microchannel(d) => {
                    let core = self.project.active_microchannel()?;
                    let Some(fin) = core.louver_fin.as_ref() else {
                        return Err(Error::Input(
                            "the cabinet airflow needs the air pressure drop of this flat-tube coil. Enter a known coil pressure drop in the cabinet section".into(),
                        ));
                    };
                    let loss = |v: f64| {
                        let mass = v * d.frontal_area_m2 / inlet.volume_m3_kgda;
                        let mut performance =
                            louver::predict(fin, core, d, air, inlet, mass, None)?;
                        let (end, drop) = performance.outlet(fin, d, air, inlet, outlet)?;
                        // Static drop less the velocity pressure gained.
                        let flux = mass * (1.0 + inlet.humidity_ratio_kg_kgda) / d.frontal_area_m2;
                        let specific = |state: AirState| {
                            state.volume_m3_kgda / (1.0 + state.humidity_ratio_kg_kgda)
                        };
                        Ok(drop - 0.5 * flux * flux * (specific(end) - specific(inlet)))
                    };
                    (vec![points(1.0, &loss)], self.dry_loss_source())
                }
            }
        };
        // A correlation may turn over far below its data. Keep the rising part.
        let curve = |points: Vec<[f64; 2]>| {
            let mut rising: Vec<[f64; 2]> = Vec::new();
            for [velocity, loss] in points {
                while rising.last().is_some_and(|last| last[1] >= loss) {
                    rising.pop();
                }
                rising.push([velocity * expansion, loss]);
            }
            Resistance::new(rising)
        };
        let curves: Option<Vec<Resistance>> = points.into_iter().map(curve).collect();
        curves.map(|curves| CoilLoss { curves, source }).ok_or_else(|| {
            Error::Input(
                "the cabinet airflow needs the air pressure drop of the coil, and the fin correlation does not cover this airflow. Enter a known coil pressure drop in the cabinet section".into(),
            )
        })
    }

    /// The loss of the whole face over its mean velocity, with air of `density`
    /// next to it.
    fn whole_face(&self, loss: &CoilLoss, density: f64) -> Result<Resistance> {
        if let [whole] = &loss.curves[..] {
            return Ok(whole.clone());
        }
        let shares = self.rows.face_shares();
        let parts: Vec<_> = shares.into_iter().zip(&loss.curves).collect();
        Resistance::side_by_side(&parts, density).ok_or_else(|| {
            Error::Numerical(
                "the pressure losses of the stretches with different tube rows do not add up to one of the whole coil".into(),
            )
        })
    }

    /// The parts of the coil on the sides of the cabinet that have fewer tube
    /// rows, with their own loss.
    fn stretches(&self, runs: &[CoilRun], loss: &CoilLoss) -> Vec<CoilStretch> {
        let mut stretches = Vec::new();
        for (zone, curve) in self.rows.zones().iter().zip(&loss.curves).skip(1) {
            for (patch, run) in runs.iter().enumerate() {
                let [first, last] = run.developed_m;
                let (from, to) = (zone.from_m.max(first), zone.to_m.min(last));
                if from >= to {
                    continue;
                }
                let along = |x: f64| {
                    let [start, end] = run.along_m;
                    start + (x - first) / (last - first) * (end - start)
                };
                let (a, b) = (along(from), along(to));
                stretches.push(CoilStretch {
                    patch,
                    from: a.min(b),
                    to: a.max(b),
                    resistance: curve.clone(),
                });
            }
        }
        stretches
    }

    /// Checks the coil-loss correlation at the face velocities the accepted
    /// airflow gives the coil: those of the face tiles at the inlet state, at
    /// least `floor`. The trial points of the loss curve are evaluated quietly;
    /// the accepted states follow the project's applicability, as a rated
    /// correlation does: published applicability rejects a state outside the
    /// source data, extended applicability records it in `rating`.
    fn check_loss_states(&self, tiles: &[f64], floor: f64, rating: &mut Rating) -> Result<()> {
        if self.cabinet.known_coil_drop.is_some() {
            return Ok(());
        }
        // The least and the greatest velocity, of the tiles that reach into a
        // stretch between two row ends or of all.
        let columns = MAX_FACE_DIVISIONS as usize;
        let length = self.project.coil_size()?.length_m;
        let range = |zone: Option<&ZoneBank>| {
            let reaches = |column: usize| {
                let edge = |n: usize| n as f64 * length / columns as f64;
                zone.is_none_or(|zone| edge(column) < zone.to_m && edge(column + 1) > zone.from_m)
            };
            tiles
                .iter()
                .enumerate()
                .filter(|(tile, _)| reaches(tile % columns))
                .map(|(_, v)| v.max(floor))
                .fold([f64::INFINITY, 0.0], |[low, high], v| {
                    [low.min(v), high.max(v)]
                })
        };
        let published = self.project.setup.applicability == Applicability::Published;
        let inlet = self.inlet;
        let explain = |range: [f64; 2], name: &str, reason: String| {
            Error::Unsupported(format!(
                "the cabinet airflow takes the coil pressure loss from the {name} correlation at face velocities of {:.3}–{:.3} m/s, outside its source data: {reason}",
                range[0], range[1]
            ))
        };
        let log = RefCell::new(ExcursionLog::default());
        let envelope = if published {
            Envelope::STRICT
        } else {
            Envelope::recording(&log)
        };
        match self.geometry {
            RatedGeometry::Round(_) => {
                let (model, _) = self.friction_model()?;
                for (index, bank) in self.loss_banks(model)?.iter().enumerate() {
                    let zone = self.rows.zones().get(index);
                    let range = range(zone);
                    for v in range {
                        let mass = v * bank.derived.frontal_area_m2 / inlet.volume_m3_kgda;
                        bank.performance(self.air, inlet, mass, self.coolant(), envelope)
                            .map_err(|error| match error {
                                Error::Unsupported(reason) => explain(range, model.label(), reason),
                                other => other,
                            })
                            .map_err(|error| match zone {
                                Some(zone) if self.rows.differs() => zone.located(error),
                                _ => error,
                            })?;
                    }
                    if bank.is_half() && !rating.warnings.contains(&zones::ONE_ROW_NOTE) {
                        rating.warnings.push(zones::ONE_ROW_NOTE);
                    }
                }
            }
            RatedGeometry::Microchannel(d) => {
                let core = self.project.active_microchannel()?;
                let Some(fin) = core.louver_fin.as_ref() else {
                    return Ok(());
                };
                let range = range(None);
                for v in range {
                    let mass = v * d.frontal_area_m2 / inlet.volume_m3_kgda;
                    match louver::predict(fin, core, d, self.air, inlet, mass, None) {
                        Ok(_) => {}
                        Err(Error::Unsupported(reason)) if published => {
                            return Err(explain(range, "Kim–Bullard louver", reason));
                        }
                        Err(Error::Unsupported(_)) => {
                            louver::record_dry_flow(fin, d, self.air, inlet, mass, envelope)?;
                            if !rating.warnings.contains(&LOUVER_LOSS_WARNING) {
                                rating.warnings.push(LOUVER_LOSS_WARNING);
                            }
                        }
                        Err(other) => return Err(other),
                    }
                }
            }
        }
        let log = log.into_inner();
        if !log.is_empty() {
            let mut merged = ExcursionLog::default();
            merged.merge(&rating.extrapolations);
            merged.merge(log.entries());
            rating.extrapolations = merged.into_entries();
            if !rating.warnings.contains(&EXTRAPOLATION_WARNING) {
                rating.warnings.push(EXTRAPOLATION_WARNING);
            }
        }
        Ok(())
    }

    /// Solves the airflow with the coil outlet air at `outlet`.
    fn airflow(
        &self,
        runs: &[CoilRun],
        outlet: AirState,
        start: Option<&State>,
        control: Option<&Control<'_>>,
    ) -> Result<Pass> {
        let (project, cabinet, inlet) = (self.project, self.cabinet, self.inlet);
        let draws = cabinet.air_direction == AirDirection::Draw;
        let inside = if draws { outlet } else { inlet };
        let expansion = inside.volume_m3_kgda / inlet.volume_m3_kgda;
        let density = (1.0 + inside.humidity_ratio_kg_kgda) / inside.volume_m3_kgda;
        positive("air density in the cabinet", density)?;
        let area = self.face_area();
        let count = cabinet.fans.len() as f64;
        let supply = project
            .fan_system
            .as_ref()
            .map(|system| Supply::new(system, cabinet, density));
        let mean = |flow: f64| count * flow / area / expansion;
        let (flow, loss) = match &supply {
            Some(supply) => {
                let first = self.coil_loss(outlet, mean(0.6 * supply.last_flow()), expansion)?;
                let flow = supply.first_flow(&self.whole_face(&first, density)?, area);
                (flow, self.coil_loss(outlet, mean(flow), expansion)?)
            }
            None => {
                let mass = project.air.dry_air_mass_flow_kg_s.0;
                let flow = mass * inside.volume_m3_kgda / count;
                (flow, self.coil_loss(outlet, mean(flow), expansion)?)
            }
        };
        positive("expected fan flow", flow)?;
        let floor = cabinet.coil_from_floor_m.0;
        let coil = project.coil_size()?;
        let height = coil.height_m;
        let margin = cabinet.margins(coil).into_iter().fold(0.0, f64::max);
        // The slabs of a V are their own coil faces, in the order of the runs.
        let slabs: Vec<CoilSlab> = coil
            .v_slabs()
            .into_iter()
            .flatten()
            .map(|slab| CoilSlab {
                lower: slab.lower,
                upper: slab.upper,
            })
            .collect();
        let coils = runs
            .iter()
            .filter(|_| slabs.is_empty())
            .map(|run| {
                let [a, b] = run.along_m;
                CoilPatch {
                    depth: margin,
                    wall: wall(run.side),
                    low: [a.min(b), floor + run.raise_m],
                    high: [a.max(b), floor + run.raise_m + height],
                    stretch: (run.developed_m[1] - run.developed_m[0]) / (b - a).abs(),
                }
            })
            .collect();
        let shroud = &cabinet.shroud;
        let swirl = swirl(project, density, flow);
        let fans = cabinet
            .fans
            .iter()
            .map(|fan| FanPatch {
                wall: match cabinet.fan_position {
                    FanPosition::Front => wall(Side::Front),
                    FanPosition::Top => Wall {
                        axis: 2,
                        high: true,
                    },
                },
                centre: [fan.from_left_m.0, fan.across_m.0],
                radius: 0.5 * shroud.opening_diameter_m.0,
                hub_radius: 0.5 * shroud.hub_diameter_m.0,
                depth: shroud.depth_inside_m.0,
                flow,
                swirl,
            })
            .collect();
        let viscosity = self.air.transport(inside)?.viscosity_pa_s;
        positive("air viscosity", viscosity)?;
        let law = supply
            .as_ref()
            .map(|supply| move |flow: f64, total: f64| supply.inside(flow, total));
        let case = Case {
            size: cabinet.size(),
            cell_size: cell_size(cabinet),
            solids: cabinet.boxes.iter().map(|solid| solid.corners()).collect(),
            coils,
            slabs,
            fans,
            draws,
            density,
            dynamic_viscosity: viscosity,
            resistance: loss.curves[0].clone(),
            stretches: self.stretches(runs, &loss),
            fan_law: law.as_ref().map(|law| law as _),
            max_iterations: MAX_ITERATIONS,
        };
        let mut shown = 0;
        let flow = solve(&case, start, &mut |iteration, change| {
            let Some(control) = control else { return true };
            if iteration.is_multiple_of(5) {
                // The change falls by about the same factor per iteration.
                let left = (change.clamp(1e-3, 1.0) / 1e-3).ln() / 1e3_f64.ln();
                shown = shown.max((95.0 * (1.0 - left)) as usize);
                (control.progress)(Progress {
                    complete: shown,
                    total: 100,
                    trial: Progress::AIRFLOW,
                });
            }
            !control.cancelled.load(Ordering::Relaxed)
        })
        .map_err(|failure| match failure {
            Failure::Cancelled => Error::Cancelled,
            Failure::Blocked => Error::Input(
                "air has no free way between the coil and every fan. Check the fan positions and the boxes in the cabinet".into(),
            ),
            Failure::Diverged => Error::Numerical(
                "the cabinet airflow calculation failed. Try another airflow grid, and check the cabinet and fan dimensions".into(),
            ),
        })?;
        Ok(Pass {
            flow,
            loss,
            density,
            expansion,
        })
    }
}

/// Says why the airflow of the project's cabinet cannot be calculated yet.
pub(crate) fn check(project: &Project, air: &dyn AirProperties, inlet: AirState) -> Result<()> {
    let Some(cabinet) = &project.cabinet else {
        return Ok(());
    };
    cabinet.validate(project.coil_size()?)?;
    let setup = Setup::new(project, cabinet, air, inlet)?;
    setup.coil_loss(inlet, 2.0, 1.0).map(|_| ())
}

/// The fan curve on the static basis at the density in the cabinet, less the
/// losses that the airflow solution does not contain.
struct Supply<'a> {
    system: &'a FanSystem,
    density: f64,
    fans: f64,
    opening_area: f64,
    inlet_loss: f64,
}

impl<'a> Supply<'a> {
    fn new(system: &'a FanSystem, cabinet: &Cabinet, density: f64) -> Self {
        Self {
            system,
            density,
            fans: cabinet.fans.len() as f64,
            opening_area: cabinet.shroud.opening_area_m2(),
            inlet_loss: cabinet.shroud.extra_inlet_loss() / cabinet.shroud.ring_area_m2().powi(2),
        }
    }

    fn scale(&self) -> f64 {
        self.density / self.system.reference_air_density_kg_m3
    }

    fn last_flow(&self) -> f64 {
        self.system.points[self.system.points.len() - 1].volume_flow_m3_s
    }

    /// Rise of one fan on the basis of its curve.
    fn rise(&self, flow: f64) -> f64 {
        self.scale() * on_curve(&self.system.points, flow, |p| p.pressure_rise_pa)
    }

    /// The external resistance is common to the fans and carries their total
    /// flow, so every fan sees the same loss `K (ΣQ)²`.
    fn external(&self, total: f64) -> f64 {
        self.scale() * self.system.external_resistance_pa_s2_m6 * total.powi(2)
    }

    /// Velocity pressure at the fan outlet, which a total pressure includes.
    fn outlet_head(&self, flow: f64) -> f64 {
        match self.system.pressure_basis {
            FanPressure::Static => 0.0,
            FanPressure::Total => 0.5 * self.density * (flow / self.opening_area).powi(2),
        }
    }

    fn shroud(&self, flow: f64) -> f64 {
        0.5 * self.density * self.inlet_loss * flow * flow
    }

    /// Pressure left for the coil and the inside of the cabinet by a fan
    /// moving `flow` while all fans move `total`.
    fn inside(&self, flow: f64, total: f64) -> f64 {
        self.rise(flow) - self.outlet_head(flow) - self.external(total) - self.shroud(flow)
    }

    /// Flow of one fan against the coil alone, where the airflow starts.
    fn first_flow(&self, curve: &Resistance, area: f64) -> f64 {
        let (mut low, mut high) = (0.0_f64, self.last_flow());
        for _ in 0..60 {
            let flow = low.midpoint(high);
            if self.inside(flow, self.fans * flow) > curve.at(self.fans * flow / area).0 {
                low = flow;
            } else {
                high = flow;
            }
        }
        low.midpoint(high)
    }

    fn shaft_power(&self, flow: f64) -> Option<f64> {
        let points = &self.system.points;
        points
            .iter()
            .all(|p| p.shaft_power_w.is_some())
            .then(|| self.scale() * on_curve(points, flow, |p| p.shaft_power_w.unwrap_or(0.0)))
    }
}

/// Angular momentum per air mass behind a blowing fan, from its shaft torque.
fn swirl(project: &Project, density: f64, flow: f64) -> f64 {
    let (Some(system), Some(cabinet)) = (&project.fan_system, &project.cabinet) else {
        return 0.0;
    };
    let power = Supply::new(system, cabinet, density).shaft_power(flow);
    match (system.speed_rpm, power) {
        (Some(rpm), Some(power)) if cabinet.air_direction == AirDirection::Blow => {
            power.max(0.0) / (TAU * rpm / 60.0 * density * flow)
        }
        _ => 0.0,
    }
}

const fn wall(side: Side) -> Wall {
    let (axis, high) = match side {
        Side::Left => (0, false),
        Side::Right => (0, true),
        Side::Back => (1, false),
        Side::Front => (1, true),
    };
    Wall { axis, high }
}

/// Edge of the grid cells for the cabinet's resolution.
fn cell_size(cabinet: &Cabinet) -> f64 {
    let volume: f64 = cabinet.size().iter().product();
    let aimed = (volume / cabinet.grid.cells()).cbrt();
    // A fan disc needs enough cells for the air to turn into it.
    aimed.min(cabinet.shroud.opening_diameter_m.0 / 9.0)
}

/// Mean velocity over each face tile of one coil segment, conserving the flow.
fn face_tiles(
    flow: &Airflow,
    runs: &[CoilRun],
    segment: usize,
    length: f64,
    height: f64,
) -> Vec<f64> {
    let n = MAX_FACE_DIVISIONS as usize;
    let (dx, dz) = (length / n as f64, height / n as f64);
    let range = |span: [f64; 2], width: f64| {
        let from = ((span[0] / width + 1e-9) as usize).min(n - 1);
        let to = ((span[1] / width - 1e-9).ceil() as usize).clamp(from + 1, n);
        from..to
    };
    let overlap = |span: [f64; 2], i: usize, width: f64| {
        (span[1].min((i + 1) as f64 * width) - span[0].max(i as f64 * width)).max(0.0) / width
    };
    let mut tiles = vec![0.0; n * n];
    for face in &flow.coil {
        let run = &runs[face.patch];
        if run.segment != segment {
            continue;
        }
        let [low, high] = flow.patches[face.patch];
        let rising = run.along_m[1] > run.along_m[0];
        let developed = |along: f64| {
            let share = (along - low[0]) / (high[0] - low[0]);
            let share = if rising { share } else { 1.0 - share };
            run.developed_m[0] + share * (run.developed_m[1] - run.developed_m[0])
        };
        let up = |z: f64| height * (z - low[1]) / (high[1] - low[1]);
        let (a, b) = (developed(face.low[0]), developed(face.high[0]));
        let x = [a.min(b), a.max(b)];
        let z = [up(face.low[1]), up(face.high[1])];
        for j in range(z, dz) {
            for i in range(x, dx) {
                tiles[j * n + i] += face.velocity * overlap(x, i, dx) * overlap(z, j, dz);
            }
        }
    }
    tiles
}

fn sections(flow: &Airflow, cabinet: &Cabinet) -> Vec<AirflowSection> {
    let size = cabinet.size();
    let fan = cabinet.fans[0];
    let middle = match cabinet.fan_position {
        FanPosition::Front => fan.across_m.0,
        FanPosition::Top => {
            cabinet.coil_from_floor_m.0 + 0.5 * (size[2] - cabinet.coil_from_floor_m.0)
        }
    };
    [(false, fan.from_left_m.0), (true, middle)]
        .into_iter()
        .map(|(plan, position_m)| {
            // Horizontal and vertical axis of the drawing, and the one across it.
            let (h, v, across) = if plan { (0, 1, 2) } else { (1, 2, 0) };
            let size_m = [size[h], size[v]];
            let step = size_m[0].max(size_m[1]) / SECTION_POINTS as f64;
            let points = size_m.map(|s| ((s / step).round() as usize).max(4));
            let mut velocities_m_s = Vec::with_capacity(points[0] * points[1]);
            for j in 0..points[1] {
                for i in 0..points[0] {
                    let mut at = [0.0; 3];
                    at[h] = size_m[0] * (i as f64 + 0.5) / points[0] as f64;
                    at[v] = size_m[1] * (j as f64 + 0.5) / points[1] as f64;
                    at[across] = position_m;
                    velocities_m_s.push(flow.velocity(at).map(|u| {
                        let speed = u.iter().map(|u| u * u).sum::<f64>().sqrt();
                        [u[h] as f32, u[v] as f32, speed as f32]
                    }));
                }
            }
            AirflowSection {
                plan,
                position_m,
                size_m,
                points,
                velocities_m_s,
            }
        })
        .collect()
}

/// Rates the coil in the calculated air of its cabinet. With `find_flow`, a
/// refusal for too little refrigerant flow names a flow at which the coil rates
/// in that air.
pub(super) fn rate(
    project: &Project,
    cabinet: &Cabinet,
    fluid: &dyn FluidProperties,
    air: &dyn AirProperties,
    control: Option<Control<'_>>,
    find_flow: bool,
) -> Result<Rating> {
    project.validate_run()?;
    let inlet = air.at_temperature(
        project.air.pressure_pa,
        project.air.dry_bulb_k,
        project.air.humidity,
    )?;
    let coil = project.coil_size()?;
    let runs = cabinet.coil_runs(coil)?;
    let setup = Setup::new(project, cabinet, air, inlet)?;
    // The coil, or each of its two segments, as rated without the cabinet.
    let mut parts = if project.second_segment.is_some() {
        (0..2)
            .map(|index| project.segment_project(index))
            .collect::<Result<Vec<_>>>()?
    } else {
        let mut trial = project.clone();
        trial.cabinet = None;
        trial.fan_system = None;
        vec![trial]
    };
    for part in &mut parts {
        part.air.volume_flow_m3_s = None;
    }
    let tiles_per_segment = (MAX_FACE_DIVISIONS * MAX_FACE_DIVISIONS) as usize;
    // Each rating of the coil starts from where the one before it ended.
    let starts = Default::default();
    let mut outlet = setup.even_outlet(&parts, fluid, control.as_ref(), &starts)?;
    if parts.len() == 2 {
        let even = starts[0].borrow().clone();
        starts[1].replace(even);
    }
    let mut state: Option<State> = None;
    let (mut passes, mut iterations) = (0, 0);
    loop {
        passes += 1;
        let pass = setup.airflow(&runs, outlet, state.as_ref(), control.as_ref())?;
        iterations += pass.flow.iterations;
        let mass = match &project.fan_system {
            Some(_) => {
                let volume: f64 = pass.flow.fans.iter().map(|fan| fan.flow).sum();
                volume / (pass.expansion * inlet.volume_m3_kgda)
            }
            None => project.air.dry_air_mass_flow_kg_s.0,
        };
        // At the inlet air state, for each segment.
        let segment_tiles: Vec<Vec<f64>> = (0..parts.len())
            .map(|segment| {
                face_tiles(&pass.flow, &runs, segment, coil.length_m, coil.height_m)
                    .into_iter()
                    .map(|v| v / pass.expansion)
                    .collect()
            })
            .collect();
        let sums: Vec<f64> = segment_tiles.iter().map(|t| t.iter().sum()).collect();
        let all: f64 = sums.iter().sum();
        let mean = all / (parts.len() * tiles_per_segment) as f64;
        positive("mean calculated face velocity", mean)?;
        for (part, (velocities, sum)) in parts.iter_mut().zip(segment_tiles.iter().zip(&sums)) {
            let own = sum / velocities.len() as f64;
            positive("mean calculated face velocity of a coil segment", own)?;
            // Equal segments divide the air as the flow through their faces.
            part.air.dry_air_mass_flow_kg_s = MassFlowKgS(mass * sum / all);
            part.air_face_map = Some(AirFaceMap {
                x_tiles: MAX_FACE_DIVISIONS,
                y_tiles: MAX_FACE_DIVISIONS,
                tiles: velocities
                    .iter()
                    .map(|v| FaceTile {
                        mass_flux_weight: (v / own).max(LEAST_SHARE),
                        dry_bulb_k: None,
                        humidity: None,
                    })
                    .collect(),
            });
        }
        // Another refrigerant flow through the coil in the same air.
        let at_flow = |flow: f64| {
            let scale = flow / project.fluid.mass_flow_kg_s.0;
            let scaled = |project: &Project| {
                let mut project = project.clone();
                project.fluid.mass_flow_kg_s.0 *= scale;
                project
            };
            let parts: Vec<Project> = parts.iter().map(scaled).collect();
            let project = scaled(project);
            rate_parts(&project, &parts, fluid, air, control.as_ref(), &starts)
        };
        let mut rating = flow_need::check(
            rate_parts(project, &parts, fluid, air, control.as_ref(), &starts),
            project.fluid.mass_flow_kg_s.0,
            find_flow.then_some(&at_flow),
        )?;
        // Both segments side by side, along the tubes fastest.
        let n = MAX_FACE_DIVISIONS as usize;
        let velocities: Vec<f64> = (0..n)
            .flat_map(|row| {
                segment_tiles
                    .iter()
                    .flat_map(move |tiles| tiles[row * n..(row + 1) * n].iter().copied())
            })
            .collect();
        let moved = (rating.air_out.volume_m3_kgda / outlet.volume_m3_kgda - 1.0).abs();
        outlet = rating.air_out;
        if moved > OUTLET_TOLERANCE && passes < MAX_PASSES {
            state = Some(pass.flow.state);
            continue;
        }
        if let Some(system) = &project.fan_system {
            check_curve(system, &pass.flow)?;
        }
        // The rating applies the same floor to a starved part of the face.
        setup.check_loss_states(&velocities, LEAST_SHARE * mean, &mut rating)?;
        let airflow = CabinetAirflow {
            iterations,
            passes,
            outlet_change: moved,
            outlet_settled: moved <= OUTLET_TOLERANCE,
            ..summary(&setup, &pass, velocities, mean, mass)
        };
        rating.fan_operating_point = project
            .fan_system
            .as_ref()
            .map(|system| operating_point(&setup, system, &airflow, mass))
            .transpose()?;
        // The face map of the rating is the calculated one.
        for note in &mut rating.warnings {
            if *note == zones::MAPPED_NOTE {
                *note = ROW_ENDS_NOTE;
            }
        }
        rating.warnings.push(CABINET_WARNING);
        if coil.v().is_some() {
            rating.warnings.push(V_WARNING);
        }
        if airflow.starved_share > 0.0 {
            rating.warnings.push(REVERSE_FLOW_WARNING);
        }
        if cabinet.coil_covers_fan(coil) {
            rating.warnings.push(COVERED_FAN_WARNING);
        }
        if !airflow.converged {
            rating.warnings.push(NOT_SETTLED_WARNING);
        }
        if !airflow.outlet_settled {
            rating.warnings.push(OUTLET_WARNING);
        }
        match airflow.coil_loss_source {
            CoilLossSource::DryFins => rating.warnings.push(DRY_LOSS_WARNING),
            CoilLossSource::CleanFins => rating.warnings.push(CLEAN_LOSS_WARNING),
            CoilLossSource::Correlation | CoilLossSource::Entered => {}
        }
        if project.fan_system.is_some() && project.setup.airside_model.is_prescribed() {
            rating.warnings.push(FIXED_FILM_WARNING);
        }
        rating.inputs = project.clone();
        rating.cabinet_airflow = Some(airflow);
        return Ok(rating);
    }
}

/// Rates the coil, or its two segments, each with its own air.
fn rate_parts(
    project: &Project,
    parts: &[Project],
    fluid: &dyn FluidProperties,
    air: &dyn AirProperties,
    control: Option<&Control<'_>>,
    starts: &[RefCell<CoilStart>; 2],
) -> Result<Rating> {
    match parts {
        [a, b] => {
            let pair = [a.clone(), b.clone()];
            let (rated, balance) =
                segments::rate_parts(project, &pair, fluid, air, control, starts)?;
            segments::combine(project, rated, balance, fluid, air)
        }
        [one] => rate_selected_from(one, fluid, air, control.copied(), Some(&starts[0])),
        _ => unreachable!("one coil or two segments"),
    }
}

impl Setup<'_> {
    /// Dry air mass flow that the fans move against the coil alone, at the
    /// inlet state, or the entered one.
    fn expected_mass(&self) -> Result<f64> {
        let Some(system) = &self.project.fan_system else {
            return Ok(self.project.air.dry_air_mass_flow_kg_s.0);
        };
        let inlet = self.inlet;
        let density = (1.0 + inlet.humidity_ratio_kg_kgda) / inlet.volume_m3_kgda;
        let supply = Supply::new(system, self.cabinet, density);
        let (area, count) = (self.face_area(), self.cabinet.fans.len() as f64);
        let loss = self.coil_loss(inlet, count * 0.6 * supply.last_flow() / area, 1.0)?;
        let loss = self.whole_face(&loss, density)?;
        Ok(count * supply.first_flow(&loss, area) / inlet.volume_m3_kgda)
    }

    /// Outlet air of the coil with the expected air spread evenly over its
    /// face. The first airflow then starts close to its final density, and
    /// one pass is usually enough. The inlet air when that rating fails.
    fn even_outlet(
        &self,
        parts: &[Project],
        fluid: &dyn FluidProperties,
        control: Option<&Control<'_>>,
        starts: &[RefCell<CoilStart>; 2],
    ) -> Result<AirState> {
        let even = self.expected_mass().and_then(|mass| {
            let parts: Vec<Project> = parts
                .iter()
                .map(|part| {
                    let mut part = part.clone();
                    part.air_face_map = None;
                    part.air.dry_air_mass_flow_kg_s = MassFlowKgS(mass / parts.len() as f64);
                    part
                })
                .collect();
            // Segments in a cabinet are equal, and under even air so are their
            // ratings: the first gives the outlet air of both.
            let alone = match &parts[..] {
                [a, b] if a.geometry == b.geometry && a.circuit_layout == b.circuit_layout => 1,
                _ => parts.len(),
            };
            rate_parts(
                self.project,
                &parts[..alone],
                fluid,
                self.air,
                control,
                starts,
            )
        });
        match even {
            Ok(rating) => Ok(rating.air_out),
            Err(Error::Cancelled) => Err(Error::Cancelled),
            Err(_) => Ok(self.inlet),
        }
    }
}

fn check_curve(system: &FanSystem, flow: &Airflow) -> Result<()> {
    let first = system.points[0].volume_flow_m3_s;
    let last = system.points[system.points.len() - 1].volume_flow_m3_s;
    for (index, fan) in flow.fans.iter().enumerate() {
        if !(first..=last).contains(&fan.flow) {
            return Err(Error::Unsupported(format!(
                "fan {} would run at {:.4} m³/s, outside its curve of {first:.4}–{last:.4} m³/s. Enter more of the curve, or change the fan or the cabinet",
                index + 1,
                fan.flow
            )));
        }
    }
    Ok(())
}

fn summary(
    setup: &Setup<'_>,
    pass: &Pass,
    velocities: Vec<f64>,
    mean: f64,
    mass: f64,
) -> CabinetAirflow {
    let count = velocities.len() as f64;
    let spread = velocities
        .iter()
        .map(|v| (v / mean - 1.0).powi(2))
        .sum::<f64>()
        / count;
    let starved = velocities
        .iter()
        .filter(|v| **v < LEAST_SHARE * mean)
        .count();
    let (mut lost, mut through) = (0.0, 0.0);
    for face in &pass.flow.coil {
        let area = (face.high[0] - face.low[0]) * (face.high[1] - face.low[1]);
        let flow = face.velocity.max(0.0) * area;
        lost += flow * pass.flow.losses[face.loss].at(face.velocity.max(0.0)).0;
        through += flow;
    }
    let shroud = &setup.cabinet.shroud;
    let inlet_loss = 0.5 * pass.density * shroud.extra_inlet_loss();
    let fans: Vec<CabinetFanResult> = pass
        .flow
        .fans
        .iter()
        .map(|fan| CabinetFanResult {
            volume_flow_m3_s: fan.flow,
            static_pressure_pa: fan.pressure
                + inlet_loss * (fan.flow / shroud.ring_area_m2()).powi(2),
        })
        .collect();
    let total: f64 = fans.iter().map(|f| f.volume_flow_m3_s).sum();
    let needed = fans
        .iter()
        .map(|f| f.volume_flow_m3_s * f.static_pressure_pa)
        .sum::<f64>()
        / total;
    let coil = lost / through;
    let inlet_volume = mass * setup.inlet.volume_m3_kgda;
    CabinetAirflow {
        inlet_volume_flow_m3_s: inlet_volume,
        mean_face_velocity_m_s: inlet_volume / setup.face_area(),
        least_face_velocity_m_s: velocities.iter().copied().fold(f64::INFINITY, f64::min),
        greatest_face_velocity_m_s: velocities.iter().copied().fold(0.0, f64::max),
        velocity_variation: spread.sqrt(),
        starved_share: starved as f64 / count,
        coil_pressure_loss_pa: coil,
        coil_loss_source: pass.loss.source,
        cabinet_pressure_loss_pa: needed - coil,
        cabinet_air_density_kg_m3: pass.density,
        fans,
        tiles: [
            MAX_FACE_DIVISIONS * setup.project.segment_count() as u32,
            MAX_FACE_DIVISIONS,
        ],
        tile_velocities_m_s: velocities,
        sections: sections(&pass.flow, setup.cabinet),
        field: Some(Arc::new(pass.flow.field.clone())),
        grid_cells: pass.flow.cells,
        iterations: pass.flow.iterations,
        converged: pass.flow.converged,
        passes: 1,
        outlet_change: 0.0,
        outlet_settled: true,
    }
}

/// The mean operating point of the fans, weighted with their flows. The
/// residual is that of the fan furthest from its curve.
fn operating_point(
    setup: &Setup<'_>,
    system: &FanSystem,
    airflow: &CabinetAirflow,
    mass: f64,
) -> Result<FanOperatingPoint> {
    let supply = Supply::new(system, setup.cabinet, airflow.cabinet_air_density_kg_m3);
    let flows = || airflow.fans.iter().map(|f| f.volume_flow_m3_s);
    let total: f64 = flows().sum();
    let mean = |value: &dyn Fn(f64) -> f64| flows().map(|q| q * value(q)).sum::<f64>() / total;
    let rise = mean(&|q| supply.rise(q));
    let coil = airflow.coil_pressure_loss_pa;
    // The common external loss is the same for every fan.
    let external = airflow.cabinet_pressure_loss_pa
        + mean(&|q| supply.outlet_head(q))
        + supply.external(total);
    let residual = airflow
        .fans
        .iter()
        .map(|fan| {
            let q = fan.volume_flow_m3_s;
            supply.rise(q) - supply.outlet_head(q) - supply.external(total) - fan.static_pressure_pa
        })
        .max_by(|a, b| a.abs().total_cmp(&b.abs()))
        .unwrap_or(0.0);
    for (index, q) in flows().enumerate() {
        if let Some(power) = supply.shaft_power(q) {
            check_efficiency(q, supply.rise(q), power, Some(index))?;
        }
    }
    let shaft_power_w: Option<f64> = flows().map(|q| supply.shaft_power(q)).sum();
    let inlet = setup.inlet;
    Ok(FanOperatingPoint {
        volume_flow_m3_s: mass * inlet.volume_m3_kgda,
        dry_air_mass_flow_kg_s: mass,
        inlet_moist_air_density_kg_m3: (1.0 + inlet.humidity_ratio_kg_kgda) / inlet.volume_m3_kgda,
        pressure_basis: system.pressure_basis,
        speed_rpm: system.speed_rpm,
        fan_pressure_rise_pa: rise,
        coil_total_pressure_loss_pa: coil,
        external_total_pressure_loss_pa: external,
        pressure_residual_pa: residual,
        shaft_power_w,
        fan_efficiency: shaft_power_w.map(|power| total * rise / power),
        evaluations: airflow.passes,
    })
}
