use std::{cell::RefCell, mem::size_of, sync::atomic::Ordering};

use serde::{Deserialize, Serialize};
use thermocoil_core::{
    correlation::{Envelope, ExcursionLog, RectangularLaminar},
    microchannel::{MicrochannelBranch, MicrochannelCore, MicrochannelDerived},
    model::{AirsideModel, Applicability, CondenserFluid},
    units::{EnthalpyJKg, PressurePa},
};

use super::{
    AirProperties, AirState, CellModel, Control, EXTRAPOLATION_WARNING, Error, FluidProperties,
    FluidState, Phase, PressureLoss, Progress, Project, RatedGeometry, Rating, Result, Segment,
    allocate, close, louver, mesh_budget,
    network::{AirFaceLane, add_pressure, balance, face},
    positive,
    wet::{AirsideCondensation, AirsideCondensationBalance},
};

mod headers;
mod phase_path;
mod two_phase;
pub use headers::{DistributedHeaderRating, HeaderStationRating};

const CELL_PRESSURE_TOL_PA: f64 = 1e-7;
const HEADER_PRESSURE_TOL_PA: f64 = 1e-4;
/// Outlet pressure mismatch accepted between two-phase tubes, as a share of the
/// tube loss, where the friction correlation steps between flow regimes.
const STEPPED_FRICTION_SHARE: f64 = 0.01;
const STEPPED_FRICTION_WARNING: &str = "The port friction correlation steps where liquid or vapor turns turbulent, so the tube outlet pressures of a pass could not be matched exactly. They agree within 1% of the tube pressure loss.";

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct MicrochannelTubeRating {
    pub position: u32,
    pub mass_flow_kg_s: f64,
    pub fluid_out: FluidState,
    pub heat_to_air_w: f64,
    pub pressure: PressureLoss,
    pub momentum_residual_pa: f64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PassRating {
    pub pass_index: u32,
    pub reverse_axial: bool,
    pub fluid_in: FluidState,
    pub mixed_out: FluidState,
    pub outlet_pressure_spread_pa: f64,
    pub mass_residual_kg_s: f64,
    pub flow_coefficient_of_variation: f64,
    pub balance_iterations: u32,
    pub tubes: Vec<MicrochannelTubeRating>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub distributed_headers: Option<DistributedHeaderRating>,
}

impl PassRating {
    /// Whether the tube outlet pressures were accepted on the share of the tube
    /// loss rather than on the header tolerance.
    pub(crate) fn stepped(&self) -> bool {
        let drop = self.fluid_in.pressure_pa.0 - self.mixed_out.pressure_pa.0;
        self.outlet_pressure_spread_pa > 2.0 * (HEADER_PRESSURE_TOL_PA + 1e-8 * drop.abs())
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct MicrochannelRating {
    pub passes: Vec<PassRating>,
}

#[derive(Clone, Copy)]
pub(super) struct RectangularTransport {
    coefficients: RectangularLaminar,
    diameter_m: f64,
    diameter_to_length: f64,
    wall_scale_over_k: f64,
}

impl RectangularTransport {
    fn new(core: &MicrochannelCore, geometry: MicrochannelDerived) -> Result<Self> {
        let t = &core.tube;
        let aspect =
            t.port_height_m.0.min(t.port_width_m.0) / t.port_height_m.0.max(t.port_width_m.0);
        let diameter = geometry.tube.hydraulic_diameter_m;
        if !(0.0003..=0.003).contains(&diameter)
            || !(0.1..=1.0).contains(&aspect)
            || t.height_m.0 / t.width_m.0 > 0.25
        {
            return Err(Error::Unsupported("microchannel rating requires hydraulic diameter 0.30–3.00 mm, port aspect ratio 0.10–1.00 and tube thickness at most one quarter of its width".into()));
        }
        // The largest cross-sectional conduction distance bounds the wall Biot test.
        let port_span = f64::from(t.ports) * t.port_width_m.0 + f64::from(t.ports - 1) * t.web_m.0;
        let wall_scale = t
            .port_width_m
            .0
            .max(t.port_height_m.0)
            .max(t.web_m.0)
            .max((t.width_m.0 - port_span) * 0.5)
            .max((t.height_m.0 - t.port_height_m.0) * 0.5);
        Ok(Self {
            coefficients: RectangularLaminar::uniform_wall_temperature(aspect)?,
            diameter_m: diameter,
            diameter_to_length: diameter / t.length_m.0,
            wall_scale_over_k: wall_scale / t.material.conductivity_w_mk,
        })
    }

    pub(super) fn evaluate(self, re: f64, pr: f64, conductivity: f64) -> Result<(f64, f64)> {
        let pe = re * pr;
        let gz = re.max(pe) * self.diameter_to_length;
        if !(0.0 < re && re <= 1000.0 && (0.5..=20.0).contains(&pr) && pe >= 50.0 && gz <= 2.0) {
            return Err(Error::Unsupported(format!(
                "developed rectangular-port envelope requires Re ≤ 1000, Pr 0.5–20, Pe ≥ 50 and max(Re, Pe)·Dh/L ≤ 2 (Re={re:.2}, Pr={pr:.3}, Pe={pe:.2}, length criterion={gz:.3})"
            )));
        }
        positive("port liquid thermal conductivity", conductivity)?;
        let nusselt = self.coefficients.nusselt;
        self.check_wall_biot(nusselt * conductivity / self.diameter_m)?;
        Ok((nusselt, self.coefficients.darcy_poiseuille / re))
    }

    fn check_wall_biot(self, film: f64) -> Result<()> {
        if film * self.wall_scale_over_k > 0.1 {
            return Err(Error::Unsupported("microchannel wall Biot estimate exceeds 0.1 for the uniform-perimeter-temperature closure".into()));
        }
        Ok(())
    }
}

pub(super) fn storage(
    project: &Project,
    d: MicrochannelDerived,
    mesh: u32,
) -> Result<(usize, usize, usize)> {
    let tubes = d.tube_count as usize;
    let count = tubes
        .checked_mul(mesh as usize)
        .ok_or_else(|| Error::Input("microchannel cell count exceeds addressable range".into()))?;
    let bytes = count
        .checked_add(extra_portions(project, tubes))
        .and_then(|cells| cells.checked_mul(size_of::<Segment>()))
        .and_then(|bytes| {
            bytes.checked_add(tubes * (size_of::<MicrochannelTubeRating>() + 64) + 16 * 1024)
        })
        .ok_or_else(|| Error::Input("microchannel mesh storage estimate overflow".into()))?;
    if bytes as u64 > mesh_budget(project) {
        return Err(Error::Input(format!(
            "microchannel mesh requires approximately {:.1} MiB, over the {} MiB result budget",
            bytes as f64 / 1_048_576.0,
            project.setup.result_budget_mb
        )));
    }
    Ok((count, tubes, bytes))
}

fn extra_portions(project: &Project, tubes: usize) -> usize {
    if project.setup.model.is_full_microchannel_condenser() {
        2 * tubes
    } else if project.setup.model.is_microchannel_pre_dryout_evaporator() {
        tubes
    } else {
        0
    }
}

pub(super) fn rate(
    project: &Project,
    geometry: MicrochannelDerived,
    fluid: &dyn FluidProperties,
    air: &dyn AirProperties,
    control: Option<&Control<'_>>,
) -> Result<Rating> {
    check_cancelled(control)?;
    let core = project.active_microchannel()?;
    let nx = project.setup.segments_per_leg;
    let (count, _, _) = storage(project, geometry, nx)?;
    let phase_mode = two_phase::Mode::of(project.setup.model);
    let full = project.setup.model.resolves_microchannel_phase_interfaces();
    let inlet = if let Some(mode) = phase_mode {
        if full && mode.boiling {
            super::evaporator::inlet(fluid, mode.fluid, project.fluid.state)?
        } else if full {
            super::condenser::inlet(fluid, mode.fluid, project.fluid.state)?
        } else {
            two_phase::inlet(mode, fluid, project.fluid.state)?
        }
    } else {
        fluid.flash(&project.fluid.name, project.fluid.state)?
    };
    if phase_mode.is_none() && inlet.phase != Phase::Liquid {
        return Err(Error::Unsupported(
            "microchannel inlet must be a subcooled single-phase liquid".into(),
        ));
    }
    positive("microchannel inlet fluid density", inlet.density_kg_m3)?;
    let air_in = air.at_temperature(
        project.air.pressure_pa,
        project.air.dry_bulb_k,
        project.air.humidity,
    )?;
    let mass = project.fluid.mass_flow_kg_s.0;
    let total_air_mass = project.air.dry_air_mass_flow_kg_s.0;
    let section = geometry.tube;
    let dx = core.tube.length_m.0 / f64::from(nx);
    let fin = core.louver_fin.as_ref();
    let web_fin = core.web_fin.as_ref();
    let finned = fin.is_some() || web_fin.is_some();
    let wet_louver = project.setup.airside_model == AirsideModel::KimBullardLouverWet;
    // Chang and Wang give a film only.
    let louver_film_only = project.setup.airside_model == AirsideModel::ChangWangLouverDry;
    let excursions = RefCell::new(ExcursionLog::default());
    let envelope = match project.setup.applicability {
        Applicability::Published => Envelope::STRICT,
        Applicability::Extended => Envelope::recording(&excursions),
    };
    // The film of the slab carrying a dry-air flow at one inlet state, with
    // the louver evaluation that also gives its friction.
    let slab_film = |inlet_air, slab_mass, envelope| -> Result<_> {
        match fin {
            Some(fin) if louver_film_only => {
                let film = louver::chang_wang_film(
                    fin, core, geometry, air, inlet_air, slab_mass, envelope,
                )?;
                Ok((film.film_w_m2k, None))
            }
            Some(fin) if !project.setup.airside_model.is_prescribed() => {
                let louver = louver::predict(
                    fin,
                    core,
                    geometry,
                    air,
                    inlet_air,
                    slab_mass,
                    wet_louver.then_some(inlet.temperature_k),
                )?;
                Ok((louver.film_w_m2k, Some(louver)))
            }
            _ => Ok((project.setup.air_film_w_m2k, None)),
        }
    };
    // With a face map each strip has its own film, and the slab evaluation
    // only seeds the shared terms.
    let bank_envelope = if project.air_face_map.is_some() {
        Envelope::QUIET
    } else {
        envelope
    };
    let (film, mut performance) = slab_film(air_in, total_air_mass, bank_envelope)?;
    // Fouled film, fin efficiency and effective area of the slab.
    let strip_terms = |film: f64, performance: Option<louver::LouverPerformance>| {
        let fouled_film = (film.recip() + project.setup.air_fouling_m2k_w).recip();
        let straight_fin = |length: f64, thickness: f64, conductivity: f64| {
            let m_l = 0.5 * length * (2.0 * fouled_film / (conductivity * thickness)).sqrt();
            if m_l > 1e-8 { m_l.tanh() / m_l } else { 1.0 }
        };
        let (efficiency, effective_area) =
            if let Some((fin, geometry)) = web_fin.zip(geometry.web_fin) {
                let efficiency = straight_fin(
                    geometry.web_length_m,
                    fin.thickness_m.0,
                    fin.material.conductivity_w_mk,
                );
                (
                    efficiency,
                    geometry.exposed_tube_area_m2 + efficiency * geometry.wetted_fin_area_m2,
                )
            } else if let Some((fin, geometry)) = fin.zip(geometry.louver) {
                let efficiency = performance.map_or_else(
                    || {
                        straight_fin(
                            geometry.gap_height_m.hypot(fin.fin_pitch_m.0),
                            fin.thickness_m.0,
                            fin.material.conductivity_w_mk,
                        )
                    },
                    |p| p.fin_efficiency,
                );
                (
                    efficiency,
                    geometry.exposed_tube_area_m2 + efficiency * geometry.wetted_fin_area_m2,
                )
            } else {
                (1.0, geometry.active_external_area_m2)
            };
        (fouled_film, efficiency, effective_area)
    };
    // The film with its fouling, for the reported effective film.
    let with_fouling = |film: f64, fouled_film: f64| {
        if project.setup.air_fouling_m2k_w == 0.0 {
            film
        } else {
            fouled_film
        }
    };
    let (fouled_film, efficiency, effective_area) = strip_terms(film, performance);
    let air_strips = if finned { count - nx as usize } else { count } as f64;
    let mass_conductance = core
        .wet_airside
        .as_ref()
        .filter(|_| project.setup.dehumidifying && !wet_louver)
        .map(|wet| wet.mass_film_kg_m2s * geometry.active_external_area_m2 / air_strips);
    let mut lanes = Vec::new();
    if let Some(map) = &project.air_face_map {
        let tubes = core.tube_count;
        // A finned slab splits each intertube gap into two half strips, one
        // per adjacent tube. Bare tubes each own one full pitch band.
        let bands = if finned { 2 * (tubes - 1) } else { tubes };
        if bands == 0 {
            return Err(Error::Unsupported(
                "an air face map needs at least two finned flat tubes".into(),
            ));
        }
        let grid = face::remap_grid(project, map, air, air_in, nx, bands, control)?;
        lanes = allocate(tubes as usize * nx as usize)?;
        for position in 0..tubes {
            let owned = if finned {
                [
                    (position > 0).then(|| 2 * position - 1),
                    (position + 1 < tubes).then(|| 2 * position),
                ]
            } else {
                [Some(position), None]
            };
            let air_fraction = if finned && (position == 0 || position + 1 == tubes) {
                0.5
            } else {
                1.0
            };
            for axial in 0..nx {
                check_cancelled(control)?;
                let parts = owned
                    .into_iter()
                    .flatten()
                    .map(|band| grid[(band * nx + axial) as usize]);
                let mass = parts.clone().map(|lane| lane.mass).sum::<f64>();
                let lane_inlet = face::mix(
                    air,
                    air_in.pressure_pa,
                    parts.map(|lane| (lane.mass, lane.inlet)),
                    mass,
                )?;
                // The strip's face mass flux, expressed as a whole-slab flow.
                let slab_mass = mass * air_strips / air_fraction;
                let (film, performance) = slab_film(lane_inlet, slab_mass, envelope)
                    .map_err(|error| face::lane_error(error, position as usize, axial as usize))?;
                let (fouled, efficiency, area) = strip_terms(film, performance);
                lanes.push(StripLane {
                    inlet: lane_inlet,
                    mass,
                    film,
                    dry_effective_film: with_fouling(film, fouled) * area
                        / geometry.active_external_area_m2,
                    efficiency,
                    conductance: fouled * area / air_strips * air_fraction,
                    mass_conductance: mass_conductance.map(|k| k * air_fraction),
                    performance,
                });
            }
        }
    }
    let rectangle = (phase_mode.is_none() || full)
        .then(|| RectangularTransport::new(core, geometry))
        .transpose()?;
    let wall_thickness = 0.5 * (core.tube.height_m.0 - core.tube.port_height_m.0);
    let wall_area = 2.0 * f64::from(core.tube.ports) * core.tube.port_width_m.0 * dx;
    let mut model = CellModel {
        project,
        fluid,
        air,
        cell_dx: dx,
        cell_count: count,
        diameter: section.hydraulic_diameter_m,
        grooves: None,
        rectangular: rectangle,
        mass_flux: mass / section.flow_area_m2,
        fluid_mass: mass,
        air_mass: total_air_mass / air_strips,
        internal_area: section.internal_area_m2 / f64::from(nx),
        volume: section.flow_area_m2 * dx,
        air_conductance: fouled_film * effective_area / air_strips,
        air_film: film,
        tube_resistance: wall_thickness / (core.tube.material.conductivity_w_mk * wall_area),
        fin_efficiency: efficiency,
        plate_fin: None,
        characterized_wet_mass_conductance: mass_conductance,
        bend_k: project.setup.bend_loss_k,
        excursions,
        seed: std::cell::Cell::default(),
        path: None,
        flow_need: std::cell::Cell::default(),
        channel_airside: None,
        // A single flat-tube slab bends within each tube's depth, so the
        // bends do not change the tube length.
        rows: std::sync::Arc::default(),
        nominal: super::CellNominal::default(),
        warnings: vec![
            if wet_louver {
                "Fully wet louvered fins use the Kim–Bullard sensible film and static pressure-loss regression with equilibrium condensate drainage and the Lewis relation."
            } else if performance.is_some() {
                "Louvered fins use a bank-average film and a half-gap fin efficiency. Each intertube gap is split into two independent air strips. Airside static loss includes any supplied face-loss coefficients."
            } else if louver_film_only {
                "Louvered fins use the film of Chang and Wang (1997) and a half-span fin efficiency. Each intertube gap is split into two air strips. Airside pressure loss is unavailable."
            } else if finned {
                "Finned slab uses a prescribed air film and a half-span fin efficiency. Each intertube gap is split into two air strips. Airside pressure loss is unavailable."
            } else {
                "Bare flat tubes exchange heat on their two broad faces with a prescribed air film. Air pressure loss is unavailable."
            },
            match core.distributed_headers {
                Some(headers) if headers.layout.is_opposite_end() => {
                    "Distributed opposite-end headers use straight-run friction, Bernoulli velocity changes and supplied junction run losses. Tube entry K is referenced to port velocity. Header mixing uses bulk liquid properties."
                }
                Some(_) => {
                    "Distributed same-end headers use straight-run friction, Bernoulli velocity changes and supplied junction run losses. Tube entry K is referenced to port velocity. Header mixing uses bulk liquid properties."
                }
                None => {
                    "Tubes within a pass share isobaric header nodes. Each tube entry uses its specified loss coefficient and equal flow among identical ports."
                }
            },
            if full && phase_mode.is_some_and(|mode| mode.boiling) {
                "The microchannel evaporator resolves the bubble point and integrates Kim–Mudawar boiling to the pre-dryout limit. The sensible liquid closure assumes developed flow without subcooled nucleation."
            } else if phase_mode.is_some_and(|mode| mode.boiling) {
                "Saturated ports use Kim–Mudawar pre-dryout boiling and boiling friction with Zivi separated momentum and inventory. Pass inlets assume uniform vapor quality."
            } else if full {
                "The condenser tracks pressure-dependent dew and bubble boundaries. Ideal headers mix enthalpy at a common pressure and assume the same vapor quality for all downstream tubes."
            } else if phase_mode.is_some() {
                "Saturated rectangular ports use Kim–Mudawar film and friction with Zivi separated momentum and inventory. Pass inlets assume uniform vapor quality."
            } else {
                "Rectangular port transport uses fully developed laminar flow. The model omits entrance corrections."
            },
        ],
    };
    if !lanes.is_empty() {
        model.warnings.push(if performance.is_some() {
            "Each tube cell takes its share of the adjacent air gaps from the inlet face map. Louver films are evaluated per strip at its own inlet state and face mass flux. The air pressure change is the flow-weighted mean of the strips."
        } else if louver_film_only {
            "Each tube cell takes its share of the adjacent air gaps from the inlet face map. The louver film is evaluated per strip at its own inlet state and face mass flux."
        } else {
            "Each tube cell takes its share of the adjacent air gaps from the inlet face map. All strips share the prescribed air film."
        });
    }
    if let Some(shape) = &project.coil_shape {
        model.warnings.push("Bent flat-tube slab: each tube bends within its own depth, so the bends leave the tube length and areas of the flat slab. The air film follows the face strips without the radial change in face velocity across the depth of a bend.");
        if !shape.uniform_air() {
            model.warnings.push(super::BEND_AIR_WARNING);
        }
    }
    if super::dry_film_on_wet_surface(project) {
        model.warnings.push("The dry louver film is applied as the sensible film on wet surfaces. Air pressure loss is not predicted.");
    }
    if mass_conductance.is_some() {
        model.warnings.push("Wet microchannel air contact uses characterized effective mass transfer, the sensible film above and one interface temperature per air integration point. Wet contact is an equivalent area fraction.");
    }
    let mut reports = allocate(core.passes.len())?;
    let mut segments = allocate(count + extra_portions(project, geometry.tube_count as usize))?;
    let mut state = inlet;
    let mut pressure = PressureLoss::default();
    let air_mass = model.air_mass;
    let air_conductance = model.air_conductance;
    let mut completed_base_cells = 0;
    if let Some(c) = control {
        (c.progress)(Progress {
            complete: 0,
            total: count,
            trial: 0,
        });
    }
    for (index, pass) in core.passes.iter().enumerate() {
        let mut solve = PassSolver {
            model: &mut model,
            fluid_in: state,
            air_in,
            lanes: &lanes,
            pass_index: index as u32,
            total_mass: mass,
            flow_area: section.flow_area_m2,
            air_mass,
            air_conductance,
            mass_conductance,
            outer_tube: finned.then_some(core.tube_count - 1),
            phase_mode,
            full,
            completed_base_cells: &mut completed_base_cells,
            control,
        };
        let (report, pass_pressure) = if let Some(headers) = core.distributed_headers {
            solve.balance_distributed(
                &pass.tubes,
                core.transverse_pitch_m.0,
                headers,
                &mut segments,
            )?
        } else {
            solve.balance(&pass.tubes, &mut segments)?
        };
        add_pressure(&mut pressure, pass_pressure, 1.0);
        state = report.mixed_out;
        reports.push(report);
    }
    if reports.iter().any(PassRating::stepped) {
        model.warnings.push(STEPPED_FRICTION_WARNING);
    }
    if !model.excursions.borrow().is_empty() {
        model.warnings.push(EXTRAPOLATION_WARNING);
    }
    check_cancelled(control)?;
    segments.sort_unstable_by(|a, b| {
        a.position
            .cmp(&b.position)
            .then(a.path_distance_m.total_cmp(&b.path_distance_m))
    });
    let total_heat = segments.iter().map(|s| s.heat_to_air_w).sum::<f64>();
    let lane_of =
        |segment: &Segment| segment.position as usize * nx as usize + segment.axial_index as usize;
    // Heat and removed water of each face-mapped strip.
    let mut lane_heat = vec![(0.0, 0.0); lanes.len()];
    let (transfer, removed_water) = segments.iter().fold(
        (AirsideCondensation::default(), 0.0),
        |(mut sum, mut removed), segment| {
            let lane = lanes.get(lane_of(segment));
            if lane.is_some() {
                lane_heat[lane_of(segment)].0 += segment.heat_to_air_w;
            }
            if let Some(wet) = segment.airside_condensation {
                let strip = if finned
                    && (segment.position == 0 || segment.position == core.tube_count - 1)
                {
                    0.5
                } else {
                    1.0
                };
                let (strip_mass, strip_in) =
                    lane.map_or((strip * air_mass, air_in), |lane| (lane.mass, lane.inlet));
                let water = strip_mass
                    * (strip_in.humidity_ratio_kg_kgda - segment.air_out.humidity_ratio_kg_kgda);
                removed += water;
                if lane.is_some() {
                    lane_heat[lane_of(segment)].1 += water;
                }
                sum.wet_contact_fraction += strip * wet.wet_contact_fraction / air_strips;
                sum.condensate_kg_s += wet.condensate_kg_s;
                sum.condensate_enthalpy_w += wet.condensate_enthalpy_w;
                sum.sensible_heat_to_air_w += wet.sensible_heat_to_air_w;
            }
            (sum, removed)
        },
    );
    // The mixed face inlet. With a face map, the bank-level louver
    // evaluation is replaced by the flow-weighted mean of the strips.
    let air_in = if lanes.is_empty() {
        air_in
    } else {
        face::mix(
            air,
            air_in.pressure_pa,
            lanes.iter().map(|lane| (lane.mass, lane.inlet)),
            total_air_mass,
        )?
    };
    let isobaric_out = air.at_enthalpy(
        air_in.pressure_pa,
        air_in.enthalpy_j_kgda + total_heat / total_air_mass,
        air_in.humidity_ratio_kg_kgda - removed_water / total_air_mass,
    )?;
    let mut air_face_lanes = allocate(lanes.len())?;
    let mut lane_film = 0.0;
    // Flow-weighted static change, friction, acceleration and face losses.
    let mut loss_terms = [0.0; 4];
    let pressure_predicted = project.predicts_air_pressure_loss();
    for (index, (lane, (heat, water))) in lanes.iter().zip(&lane_heat).enumerate() {
        let outlet = air.at_enthalpy(
            lane.inlet.pressure_pa,
            lane.inlet.enthalpy_j_kgda + heat / lane.mass,
            lane.inlet.humidity_ratio_kg_kgda - water / lane.mass,
        )?;
        let loss = match (lane.performance, fin) {
            (Some(mut strip), Some(fin)) if pressure_predicted => {
                let (_, loss) = strip
                    .outlet(fin, geometry, air, lane.inlet, outlet)
                    .map_err(|error| {
                        face::lane_error(error, index / nx as usize, index % nx as usize)
                    })?;
                let w = lane.mass / total_air_mass;
                loss_terms[0] += w * loss;
                loss_terms[1] += w * strip.friction_loss_pa;
                loss_terms[2] += w * strip.acceleration_pa;
                loss_terms[3] += w * strip.entrance_exit_loss_pa;
                Some(loss)
            }
            _ => None,
        };
        lane_film += lane.mass * lane.dry_effective_film / total_air_mass;
        air_face_lanes.push(AirFaceLane {
            position: (index / nx as usize) as u32,
            axial_index: (index % nx as usize) as u32,
            dry_air_mass_flow_kg_s: lane.mass,
            air_in: lane.inlet,
            air_out: outlet,
            air_film_w_m2k: lane.film,
            air_pressure_loss_pa: loss,
            wet_area_fraction: None,
        });
    }
    if let Some(bank) = performance.as_mut().filter(|_| !lanes.is_empty()) {
        let mean = |field: fn(&louver::LouverPerformance) -> f64| {
            lanes
                .iter()
                .filter_map(|lane| lane.performance.as_ref().map(|p| lane.mass * field(p)))
                .sum::<f64>()
                / total_air_mass
        };
        bank.reynolds_louver = mean(|p| p.reynolds_louver);
        bank.prandtl = mean(|p| p.prandtl);
        bank.inlet_moist_air_mass_flux_kg_m2s = mean(|p| p.inlet_moist_air_mass_flux_kg_m2s);
        bank.colburn_j = mean(|p| p.colburn_j);
        bank.surface_friction_factor = mean(|p| p.surface_friction_factor);
        bank.film_w_m2k = mean(|p| p.film_w_m2k);
        bank.fin_efficiency = mean(|p| p.fin_efficiency);
    }
    let (air_out, air_pressure_loss) = match (performance.as_mut(), fin) {
        (Some(_), Some(_)) if !pressure_predicted => (isobaric_out, None),
        (Some(bank), Some(_)) if !lanes.is_empty() => {
            // Each strip leaves at its own static pressure. Report the mixed
            // outlet at the flow-weighted mean change and mean loss terms.
            let [drop, friction, acceleration, entrance] = loss_terms;
            bank.friction_loss_pa = friction;
            bank.acceleration_pa = acceleration;
            bank.entrance_exit_loss_pa = entrance;
            let outlet = air.at_enthalpy(
                PressurePa(air_in.pressure_pa.0 - drop),
                isobaric_out.enthalpy_j_kgda,
                isobaric_out.humidity_ratio_kg_kgda,
            )?;
            (outlet, Some(drop))
        }
        (Some(airside), Some(fin)) => {
            let (outlet, loss) = airside.outlet(fin, geometry, air, air_in, isobaric_out)?;
            (outlet, Some(loss))
        }
        _ => (isobaric_out, None),
    };
    let air_heat = total_air_mass * (air_out.enthalpy_j_kgda - air_in.enthalpy_j_kgda);
    let heat_to_fluid = mass * (state.enthalpy_j_kg.0 - inlet.enthalpy_j_kg.0);
    let energy_residual = air_heat + transfer.condensate_enthalpy_w + heat_to_fluid;
    let moisture_residual = removed_water - transfer.condensate_kg_s;
    if !close(energy_residual, air_heat, 1e-6 * count as f64)
        || !close(air_heat - total_heat, total_heat, 1e-7)
        || !close(moisture_residual, removed_water, 1e-12)
    {
        return Err(Error::Numerical(
            "microchannel heat or air-moisture balance exceeds tolerance".into(),
        ));
    }
    let drop = inlet.pressure_pa.0 - state.pressure_pa.0;
    let momentum_residual = drop - pressure.total();
    let pressure_tolerance = CELL_PRESSURE_TOL_PA * f64::from(nx) * core.passes.len() as f64;
    if !close(momentum_residual, drop, pressure_tolerance) {
        return Err(Error::Numerical(format!(
            "whole microchannel momentum residual {momentum_residual:.6e} Pa exceeds tolerance"
        )));
    }
    let (condensed, subcooling) = if let Some(mode) =
        phase_mode.filter(|mode| full && !mode.boiling)
    {
        let decrease = phase_path::quality(inlet) - phase_path::quality(state);
        let subcooling = if state.phase == Phase::Liquid {
            let saturation = super::condenser::saturation_at(fluid, mode.fluid, state.pressure_pa)?;
            Some(saturation.endpoints.temperature_k.0 - state.temperature_k.0)
        } else {
            None
        };
        ((decrease > 0.0).then_some(mass * decrease), subcooling)
    } else {
        (
            inlet
                .molar_quality
                .zip(state.molar_quality)
                .and_then(|(xi, xo)| (xi > xo).then_some(mass * (xi - xo))),
            None,
        )
    };
    let inlet_quality = if project.setup.model.is_microchannel_pre_dryout_evaporator() {
        Some(phase_path::quality(inlet))
    } else {
        inlet.molar_quality
    };
    Ok(Rating {
        model_version: if let Some(mode) = phase_mode {
            match (mode.fluid, mode.boiling, project.setup.dehumidifying) {
                (CondenserFluid::R32, false, _) if full => "dry-r32-microchannel-condenser/1",
                (CondenserFluid::R410a, false, _) if full => "dry-r410a-microchannel-condenser/1",
                (CondenserFluid::R32, true, _) if full => "dry-r32-microchannel-pre-dryout/1",
                (CondenserFluid::R410a, true, _) if full => "dry-r410a-microchannel-pre-dryout/1",
                (CondenserFluid::R32, false, _) => "dry-r32-saturated-microchannel-condensing/1",
                (CondenserFluid::R410a, false, _) => {
                    "dry-r410a-saturated-microchannel-condensing/1"
                }
                (CondenserFluid::R32, true, false) => "dry-r32-saturated-microchannel-boiling/1",
                (CondenserFluid::R410a, true, false) => {
                    "dry-r410a-saturated-microchannel-boiling/1"
                }
                (CondenserFluid::R32, true, true) => "wet-r32-saturated-microchannel-boiling/1",
                (CondenserFluid::R410a, true, true) => "wet-r410a-saturated-microchannel-boiling/1",
                (CondenserFluid::R134a, _, _) => unreachable!("microchannel phase fluid"),
            }
        } else if core.distributed_headers.is_some() {
            "dry-liquid-distributed-microchannel/1"
        } else if performance.is_some() {
            "dry-liquid-louvered-microchannel/1"
        } else if louver_film_only {
            "dry-liquid-chang-wang-microchannel/1"
        } else if finned {
            "dry-liquid-prescribed-fin-microchannel/1"
        } else {
            "dry-liquid-rectangular-microchannel/1"
        },
        software_version: env!("CARGO_PKG_VERSION"),
        fluid_provider_version: fluid.version().into(),
        air_provider_version: air.version().into(),
        inputs: project.clone(),
        geometry: RatedGeometry::Microchannel(geometry),
        fluid_in: inlet,
        fluid_out: state,
        air_in,
        air_out,
        heat_to_air_w: air_heat,
        sensible_heat_to_air_w: if project.setup.dehumidifying {
            transfer.sensible_heat_to_air_w
        } else {
            air_heat
        },
        latent_heat_to_air_w: if project.setup.dehumidifying {
            air_heat - transfer.sensible_heat_to_air_w
        } else {
            0.0
        },
        airside_condensation: project
            .setup
            .dehumidifying
            .then_some(AirsideCondensationBalance {
                transfer,
                coolant_heat_gain_w: heat_to_fluid,
                moisture_residual_kg_s: moisture_residual,
            }),
        straight_tube_inventory_kg: segments.iter().map(|s| s.fluid_inventory_kg).sum(),
        refrigerant_condensed_kg_s: condensed,
        refrigerant_evaporated_kg_s: inlet_quality
            .zip(state.molar_quality)
            .and_then(|(xi, xo)| (xo > xi).then_some(mass * (xo - xi))),
        fluid_out_subcooling_k: subcooling,
        fluid_out_superheat_k: None,
        condenser_boundaries: Vec::new(),
        condensing: None,
        saturated_vapor_boundary: None,
        face_velocity_m_s: if lanes.is_empty() {
            total_air_mass * air_in.volume_m3_kgda
        } else {
            lanes
                .iter()
                .map(|lane| lane.mass * lane.inlet.volume_m3_kgda)
                .sum::<f64>()
        } / geometry.frontal_area_m2,
        ua_w_k: segments.iter().map(|s| s.ua_w_k).sum(),
        pressure,
        total_fluid_pressure_loss_pa: drop,
        energy_residual_w: energy_residual,
        relative_energy_residual: (air_heat.abs() > 0.001)
            .then(|| energy_residual / air_heat.abs()),
        momentum_residual_pa: momentum_residual,
        air_pressure_loss_pa: air_pressure_loss,
        dry_effective_air_film_w_m2k: ((performance.is_some() && !wet_louver) || louver_film_only)
            .then(|| {
                if lanes.is_empty() {
                    with_fouling(film, fouled_film) * effective_area
                        / geometry.active_external_area_m2
                } else {
                    lane_film
                }
            }),
        airside_performance: None,
        channel_airside_performance: None,
        louver_airside_performance: performance,
        partly_wet_airside_performance: None,
        fan_operating_point: None,
        cabinet_airflow: None,
        circuits: None,
        microchannel: Some(MicrochannelRating { passes: reports }),
        air_face_lanes,
        row_zones: Vec::new(),
        extrapolations: model.extrapolations(),
        warnings: model.warnings,
        coil_segments: Vec::new(),
        segment_balance: None,
        segments,
        flow_need: None,
    })
}

/// The inlet air and air-film terms of one tube cell under a face map: the
/// tube's share of the adjacent air gaps over one axial cell.
#[derive(Clone, Copy)]
struct StripLane {
    inlet: AirState,
    mass: f64,
    film: f64,
    /// Film times effective area per active external area.
    dry_effective_film: f64,
    efficiency: f64,
    conductance: f64,
    mass_conductance: Option<f64>,
    performance: Option<louver::LouverPerformance>,
}

struct PassSolver<'a, 'b, 'c> {
    model: &'a mut CellModel<'b>,
    fluid_in: FluidState,
    air_in: AirState,
    /// Face-mapped strips at `position × segments + axial`. Empty for
    /// uniform inlet air.
    lanes: &'a [StripLane],
    pass_index: u32,
    total_mass: f64,
    flow_area: f64,
    air_mass: f64,
    air_conductance: f64,
    mass_conductance: Option<f64>,
    outer_tube: Option<u32>,
    phase_mode: Option<two_phase::Mode>,
    full: bool,
    completed_base_cells: &'a mut usize,
    control: Option<&'c Control<'c>>,
}

struct BranchGroup {
    representative: MicrochannelBranch,
    half_strip: bool,
    count: usize,
}

impl PassSolver<'_, '_, '_> {
    fn stalled_share(&self) -> f64 {
        if self.phase_mode.is_some() {
            STEPPED_FRICTION_SHARE
        } else {
            0.0
        }
    }

    fn half_strip(&self, tube: MicrochannelBranch) -> bool {
        self.outer_tube
            .is_some_and(|last| tube.position == 0 || tube.position == last)
    }

    fn balance(
        &mut self,
        tubes: &[MicrochannelBranch],
        segments: &mut Vec<Segment>,
    ) -> Result<(PassRating, PressureLoss)> {
        // The common inlet, identical ports and uniform air make tubes with
        // identical entry losses and active faces interchangeable during
        // pressure balancing. A face map gives every tube its own air.
        let mut groups: Vec<BranchGroup> = Vec::new();
        let uniform_air = self.lanes.is_empty();
        let assignments: Vec<_> = tubes
            .iter()
            .map(|&tube| {
                let half_strip = self.half_strip(tube);
                if let Some(i) = groups.iter().position(|g| {
                    uniform_air
                        && g.representative.entry_loss_k == tube.entry_loss_k
                        && g.half_strip == half_strip
                }) {
                    groups[i].count += 1;
                    i
                } else {
                    groups.push(BranchGroup {
                        representative: tube,
                        half_strip,
                        count: 1,
                    });
                    groups.len() - 1
                }
            })
            .collect();
        let seed = self.predict_fractions(&groups)?;
        let inlet_pressure = self.fluid_in.pressure_pa.0;
        // A tube depends on its own flow alone. The last flows of each tube cover
        // the trials that change only other tubes.
        let mut rated = vec![[(f64::NAN, 0.0); 2]; groups.len()];
        let (fractions, iterations) = balance::solve_fractions(
            seed,
            inlet_pressure,
            balance::Tolerance {
                pressure_pa: HEADER_PRESSURE_TOL_PA,
                stalled_share: self.stalled_share(),
            },
            |flows, pressures| {
                for (((group, &flow), pressure), known) in
                    groups.iter().zip(flows).zip(pressures).zip(&mut rated)
                {
                    if known[0].0 != flow {
                        known.swap(0, 1);
                    }
                    if known[0].0 != flow {
                        let outlet = self.rate_tube(
                            group.representative,
                            flow * self.total_mass / group.count as f64,
                            self.fluid_in,
                            None,
                        )?;
                        known[0] = (flow, outlet.fluid_out.pressure_pa.0);
                    }
                    *pressure = known[0].1;
                }
                Ok(())
            },
        )?;
        let mut reports = allocate(tubes.len())?;
        let mut recorded: Vec<Option<(MicrochannelTubeRating, std::ops::Range<usize>)>> =
            vec![None; groups.len()];
        for (tube, group) in tubes.iter().zip(assignments) {
            let report = if let Some((report, range)) = &recorded[group] {
                let mut report = *report;
                for index in range.clone() {
                    check_cancelled(self.control)?;
                    let mut segment = segments[index];
                    segment.position = tube.position;
                    segments.push(segment);
                    if index + 1 == range.end
                        || segment.axial_index != segments[index + 1].axial_index
                    {
                        record_progress(
                            self.control,
                            self.model.cell_count,
                            self.completed_base_cells,
                        );
                    }
                }
                report.position = tube.position;
                report
            } else {
                let start = segments.len();
                let flow = fractions[group] * self.total_mass / groups[group].count as f64;
                let report = self.rate_tube(*tube, flow, self.fluid_in, Some(segments))?;
                recorded[group] = Some((report, start..segments.len()));
                report
            };
            reports.push(report);
        }
        self.finish_pass(reports, iterations, None)
    }

    fn finish_pass(
        &self,
        reports: Vec<MicrochannelTubeRating>,
        iterations: u32,
        headers: Option<DistributedHeaderRating>,
    ) -> Result<(PassRating, PressureLoss)> {
        let (mut pressure, mut mass, mut h) = (0.0, 0.0, 0.0);
        let mut parts = PressureLoss::default();
        let candidate = |index: usize, tube: &MicrochannelTubeRating| {
            headers
                .as_ref()
                .map_or(tube.fluid_out.pressure_pa.0, |headers| {
                    headers.stations[index].outlet_candidate_absolute_pa
                })
        };
        for (index, report) in reports.iter().enumerate() {
            let fraction = report.mass_flow_kg_s / self.total_mass;
            pressure += fraction * candidate(index, report);
            h += fraction * report.fluid_out.enthalpy_j_kg.0;
            mass += report.mass_flow_kg_s;
            add_pressure(&mut parts, report.pressure, fraction);
        }
        if let Some(headers) = &headers {
            add_pressure(&mut parts, headers.equivalent_header_pressure, 1.0);
        }
        let spread = balance::span(
            reports
                .iter()
                .enumerate()
                .map(|(index, tube)| candidate(index, tube)),
        );
        let drop = self.fluid_in.pressure_pa.0 - pressure;
        let residual = mass - self.total_mass;
        // The balance measures the drop at one tube, and this is the mean.
        let allowed = (1e-8 + 1.02 * self.stalled_share()) * drop.abs();
        if spread > HEADER_PRESSURE_TOL_PA + allowed || !close(residual, self.total_mass, 1e-12) {
            return Err(Error::Numerical(format!(
                "microchannel pass {} outlet pressure or mass balance did not close",
                self.pass_index + 1
            )));
        }
        let fluid_out = if let Some(mode) = self.phase_mode {
            if self.full {
                phase_path::mixed_state(
                    self.model.fluid,
                    mode,
                    PressurePa(pressure),
                    EnthalpyJKg(h),
                )?
            } else {
                two_phase::state(self.model.fluid, mode, PressurePa(pressure), EnthalpyJKg(h))?
            }
        } else {
            self.model.outlet_fluid(pressure, h, Phase::Liquid)?
        };
        let mean = mass / reports.len() as f64;
        let variation = (reports
            .iter()
            .map(|tube| (tube.mass_flow_kg_s / mean - 1.0).powi(2))
            .sum::<f64>()
            / reports.len() as f64)
            .sqrt();
        Ok((
            PassRating {
                pass_index: self.pass_index,
                reverse_axial: !self.pass_index.is_multiple_of(2),
                fluid_in: self.fluid_in,
                mixed_out: fluid_out,
                outlet_pressure_spread_pa: spread,
                mass_residual_kg_s: residual,
                flow_coefficient_of_variation: variation,
                balance_iterations: iterations,
                tubes: reports,
                distributed_headers: headers,
            },
            parts,
        ))
    }

    fn predict_fractions(&self, groups: &[BranchGroup]) -> Result<Vec<f64>> {
        if groups.len() == 1 {
            return Ok(vec![1.0]);
        }
        if self.phase_mode.is_some() {
            let total = groups.iter().map(|entry| entry.count).sum::<usize>() as f64;
            return Ok(groups
                .iter()
                .map(|group| group.count as f64 / total)
                .collect());
        }
        let viscosity = self
            .fluid_in
            .transport
            .ok_or_else(|| Error::Property("missing microchannel inlet transport".into()))?
            .viscosity_pa_s;
        positive("microchannel inlet viscosity", viscosity)?;
        let duct = self.model.rectangular.expect("rectangular pass solver");
        let density = self.fluid_in.density_kg_m3;
        let linear = duct.coefficients.darcy_poiseuille
            * viscosity
            * self.model.project.active_microchannel()?.tube.length_m.0
            / (2.0 * density * self.model.diameter.powi(2) * self.flow_area);
        let quadratic = |tube: &MicrochannelBranch| {
            tube.entry_loss_k / (2.0 * density * self.flow_area.powi(2))
        };
        let flow = |dp: f64, tube: &MicrochannelBranch| {
            2.0 * dp / (linear + linear.hypot(2.0 * (quadratic(tube) * dp).sqrt()))
        };
        // Constant inlet properties give monotone linear duct and quadratic entry losses.
        let upper = groups
            .iter()
            .map(|group| {
                let average = self.total_mass / group.count as f64;
                linear * average + quadratic(&group.representative) * average.powi(2)
            })
            .fold(f64::INFINITY, f64::min);
        positive(
            "microchannel hydraulic predictor upper pressure drop",
            upper,
        )?;
        let (mut lo, mut hi) = (0.0, upper);
        for _ in 0..45 {
            let mid = 0.5 * (lo + hi);
            if groups
                .iter()
                .map(|group| group.count as f64 * flow(mid, &group.representative))
                .sum::<f64>()
                > self.total_mass
            {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        let mut fractions: Vec<_> = groups
            .iter()
            .map(|group| group.count as f64 * flow(0.5 * (lo + hi), &group.representative))
            .collect();
        let sum = fractions.iter().sum::<f64>();
        positive("microchannel hydraulic predictor total flow", sum)?;
        fractions.iter_mut().for_each(|f| *f /= sum);
        Ok(fractions)
    }

    fn rate_tube(
        &mut self,
        tube: MicrochannelBranch,
        mass: f64,
        inlet: FluidState,
        mut segments: Option<&mut Vec<Segment>>,
    ) -> Result<MicrochannelTubeRating> {
        positive("balanced microchannel tube flow", mass)?;
        self.model.fluid_mass = mass;
        self.model.mass_flux = mass / self.flow_area;
        let air_fraction = if self.half_strip(tube) { 0.5 } else { 1.0 };
        self.model.air_mass = self.air_mass * air_fraction;
        self.model.air_conductance = self.air_conductance * air_fraction;
        self.model.characterized_wet_mass_conductance =
            self.mass_conductance.map(|k| k * air_fraction);
        let mut state = inlet;
        let mut pressure = PressureLoss::default();
        let mut heat = 0.0;
        let n = self.model.project.setup.segments_per_leg;
        let dx = self.model.cell_dx;
        for step in 0..n {
            check_cancelled(self.control)?;
            let axial = if self.pass_index.is_multiple_of(2) {
                step
            } else {
                n - 1 - step
            };
            let k = if step == 0 { tube.entry_loss_k } else { 0.0 };
            let air_in = if let Some(lane) = self
                .lanes
                .get(tube.position as usize * n as usize + axial as usize)
            {
                self.model.air_mass = lane.mass;
                self.model.air_conductance = lane.conductance;
                self.model.air_film = lane.film;
                self.model.fin_efficiency = lane.efficiency;
                self.model.characterized_wet_mass_conductance = lane.mass_conductance;
                lane.inlet
            } else {
                self.air_in
            };
            // The phase-change path reads the cell's air terms from the model.
            let phase_path = self
                .phase_mode
                .filter(|_| self.full)
                .map(|mode| phase_path::PhaseChangeTube::new(self.model, mode))
                .transpose()?;
            let portions = if let Some(path) = &phase_path {
                path.rate(state, air_in)
            } else {
                let cell = if let Some(mode) = self.phase_mode {
                    self.model
                        .two_phase_port_cell(mode, state, air_in, CELL_PRESSURE_TOL_PA)
                } else {
                    self.model
                        .rate_cell_with_connector(state, air_in, k, CELL_PRESSURE_TOL_PA)
                };
                cell.map(|cell| {
                    [
                        Some(phase_path::Portion {
                            fraction: 1.0,
                            zone: None,
                            evaporator_zone: None,
                            cell,
                        }),
                        None,
                        None,
                    ]
                })
            }
            .map_err(|error| tube_error(error, self.pass_index, tube.position, axial))?;
            let mut fraction_start = 0.0;
            for part in portions.into_iter().flatten() {
                let cell = part.cell;
                state = cell.fluid_out;
                heat += cell.q;
                add_pressure(&mut pressure, cell.pressure, 1.0);
                if let Some(records) = segments.as_deref_mut() {
                    records.push(Segment {
                        row: 0,
                        position: tube.position,
                        axial_index: axial,
                        circuit_index: None,
                        microchannel_pass: Some(self.pass_index),
                        coil_segment: 0,
                        second_inlet: false,
                        path_distance_m: (f64::from(step) + fraction_start + 0.5 * part.fraction)
                            * dx,
                        length_m: dx * part.fraction,
                        condenser_zone: part.zone,
                        evaporator_zone: part.evaporator_zone,
                        heat_to_air_w: cell.q,
                        fluid_out: cell.fluid_out,
                        air_out: cell.air_out,
                        fluid_film_w_m2k: cell.h_i,
                        air_film_w_m2k: self.model.air_film,
                        reynolds: cell.reynolds,
                        prandtl: cell.prandtl,
                        nusselt: cell.nusselt,
                        darcy_friction: cell.friction,
                        fin_efficiency: self.model.fin_efficiency,
                        tube_surface_k: cell.tube_surface_k,
                        ua_w_k: cell.ua,
                        pressure: cell.pressure,
                        fluid_inventory_kg: cell.inventory,
                        iterations: cell.iteration,
                        momentum_residual_pa: cell.momentum_residual,
                        thermal_residual_w: cell.thermal_residual,
                        airside_condensation: cell.airside_condensation,
                    });
                }
                fraction_start += part.fraction;
            }
            if segments.is_some() {
                record_progress(
                    self.control,
                    self.model.cell_count,
                    self.completed_base_cells,
                );
            }
        }
        let drop = inlet.pressure_pa.0 - state.pressure_pa.0;
        let residual = drop - pressure.total();
        if !close(residual, drop, CELL_PRESSURE_TOL_PA * f64::from(n)) {
            return Err(Error::Numerical(format!(
                "microchannel pass {}, tube {} momentum balance failed",
                self.pass_index + 1,
                tube.position + 1
            )));
        }
        Ok(MicrochannelTubeRating {
            position: tube.position,
            mass_flow_kg_s: mass,
            fluid_out: state,
            heat_to_air_w: heat,
            pressure,
            momentum_residual_pa: residual,
        })
    }
}

fn record_progress(control: Option<&Control<'_>>, total: usize, completed: &mut usize) {
    *completed += 1;
    if let Some(control) = control
        && (completed.is_multiple_of(16) || *completed == total)
    {
        (control.progress)(Progress {
            complete: *completed,
            total,
            trial: 0,
        });
    }
}

fn check_cancelled(control: Option<&Control<'_>>) -> Result<()> {
    if control.is_some_and(|c| c.cancelled.load(Ordering::Relaxed)) {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}

fn tube_error(error: Error, pass: u32, tube: u32, axial: u32) -> Error {
    let location = |reason: String| {
        format!(
            "microchannel pass {}, tube {}, axial cell {}: {reason}",
            pass + 1,
            tube + 1,
            axial + 1
        )
    };
    match error {
        Error::Unsupported(reason) => Error::Unsupported(location(reason)),
        Error::Property(reason) => Error::Property(location(reason)),
        Error::Numerical(reason) => Error::Numerical(location(reason)),
        other => other,
    }
}
