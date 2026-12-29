//! Ratings of a coil with two segments that share the refrigerant.
//!
//! Each segment is rated as a coil of its own with its share of the
//! refrigerant mass flow and of the inlet air. The refrigerant divides equally,
//! or, for a pressure-balanced split, by a Newton balance of the two segment
//! outlet pressures in which each trial rates both segments completely. The
//! air share follows the face. Without a cabinet that share is
//! proportional to the segment's frontal area, so both see the same face
//! velocity. The cabinet divides the air by its calculated flow instead. The
//! outlets join in a common header: the stream at the higher pressure throttles
//! adiabatically to the lower one, and the two mix at constant total
//! enthalpy. The mixed state is the coil outlet, and the refrigerant pressure
//! loss is the larger of the two.

use std::cell::RefCell;

use serde::{Deserialize, Serialize};
use thermocoil_core::{
    Error, FlowNeed, Result,
    correlation::{Envelope, ExcursionLog},
    model::{
        AirProperties, AirState, FluidInput, FluidProperties, FluidState, Phase, Project,
        RatedGeometry,
    },
    units::{EnthalpyJKg, MassFlowKgS, PressurePa},
};

use thermocoil_core::segments::SegmentSplit;

use super::{
    AirsideCondensationBalance, CircuitRating, Control, MicrochannelRating, PressureLoss, Rating,
    RowZoneRating, condenser, evaporator,
    network::{
        CoilStart,
        balance::{self, Tolerance},
    },
    rate_selected_from,
};

/// Rating note of a two-segment coil with an equal split.
pub(crate) const SEGMENTS_WARNING: &str = "Two coil segments: each carries half of the refrigerant mass flow from the common inlet, as from a balanced distributor, and their pressure losses are not balanced. The outlets mix at the lower outlet pressure. The airside, circuit and pass results shown for the whole coil are those of segment 1; the segment table lists both.";
/// Rating note of a two-segment coil with a pressure-balanced split.
pub(crate) const BALANCED_SEGMENTS_WARNING: &str = "Two coil segments share a common inlet and outlet: the refrigerant divides between them until both end at one outlet pressure, their own headers included. The airside, circuit and pass results shown for the whole coil are those of segment 1; the segment table lists both.";
/// Outlet pressure agreement of a pressure-balanced split (Pa), and the share
/// of the pressure drop accepted where a friction law steps between regimes.
const SPLIT_TOLERANCE: Tolerance = Tolerance {
    pressure_pa: 1.0,
    stalled_share: 1e-4,
};
/// Rating note of segments whose air divides by face area.
const FACE_AREA_WARNING: &str = "The inlet air divides between the segments by face area, at one face velocity, whatever their placement. The angle of a V and the recirculation or blockage near a joint between the segments are not modeled.";

/// Rating note of a pressure-balanced split accepted at a friction-law step.
const STALLED_SPLIT_WARNING: &str = "The segment outlet pressures could not be brought within 1 Pa: a friction law steps between flow regimes at the balanced split. The split was accepted with the outlet pressures within 0.01% of the pressure drop. The segment balance gives the spread reached.";

/// How closely a pressure-balanced split brought the segment outlets together.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct SegmentBalance {
    /// Higher less lower segment outlet pressure of the accepted split (Pa).
    pub outlet_pressure_spread_pa: f64,
    /// The spread the split had to meet (Pa): 1 Pa, or 0.01% of the pressure
    /// drop when no step of the balance narrowed it further.
    pub criterion_pa: f64,
    /// Accepted on the share of the pressure drop rather than on 1 Pa.
    pub stalled: bool,
    pub iterations: u32,
}

/// The result of one segment of a two-segment coil.
#[derive(Debug, Serialize, Deserialize)]
pub struct CoilSegmentRating {
    #[serde(deserialize_with = "thermocoil_core::persist::text")]
    pub model_version: thermocoil_core::persist::Text,
    pub refrigerant_mass_flow_kg_s: f64,
    pub dry_air_mass_flow_kg_s: f64,
    pub frontal_area_m2: f64,
    /// Inlet air volume flow over the frontal area.
    pub face_velocity_m_s: f64,
    pub heat_to_air_w: f64,
    pub sensible_heat_to_air_w: f64,
    pub latent_heat_to_air_w: f64,
    pub fluid_out: FluidState,
    pub air_out: AirState,
    pub fluid_out_subcooling_k: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fluid_out_superheat_k: Option<f64>,
    pub pressure: PressureLoss,
    pub total_fluid_pressure_loss_pa: f64,
    pub air_pressure_loss_pa: Option<f64>,
    pub ua_w_k: f64,
    pub energy_residual_w: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub circuits: Option<CircuitRating>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub microchannel: Option<MicrochannelRating>,
    /// The stretches between the row ends of segment 2, when its tube rows end
    /// at different places. Those of segment 1 are in the rating itself.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub row_zones: Vec<RowZoneRating>,
}

/// Rates both segments with the air divided by frontal area.
pub(super) fn rate(
    project: &Project,
    fluid: &dyn FluidProperties,
    air: &dyn AirProperties,
    control: Option<Control<'_>>,
) -> Result<Rating> {
    project.validate_run()?;
    let areas = project.segment_face_areas()?;
    let total = areas[0] + areas[1];
    let mass = project.air.dry_air_mass_flow_kg_s.0;
    let mut parts = Vec::with_capacity(2);
    for (index, area) in areas.into_iter().enumerate() {
        let mut part = project.segment_project(index)?;
        part.air.dry_air_mass_flow_kg_s = MassFlowKgS(mass * area / total);
        part.air.volume_flow_m3_s = None;
        parts.push(part);
    }
    let parts: [Project; 2] = parts.try_into().expect("two segments");
    let starts = Default::default();
    let (ratings, balance) = rate_parts(project, &parts, fluid, air, control.as_ref(), &starts)?;
    let mut rating = combine(project, ratings, balance, fluid, air)?;
    rating.warnings.push(FACE_AREA_WARNING);
    Ok(rating)
}

/// Rates both segment projects, each with its air already set. An equal split
/// rates them as given. A pressure-balanced split divides the refrigerant of
/// `project` between them until their outlet pressures agree, and reports how
/// closely they do. Each segment starts from where its last rating in `starts`
/// ended.
pub(super) fn rate_parts(
    project: &Project,
    parts: &[Project; 2],
    fluid: &dyn FluidProperties,
    air: &dyn AirProperties,
    control: Option<&Control<'_>>,
    starts: &[RefCell<CoilStart>; 2],
) -> Result<([Rating; 2], Option<SegmentBalance>)> {
    let rate_one = |part: &Project, segment: usize| {
        rate_selected_from(part, fluid, air, control.copied(), Some(&starts[segment])).map_err(
            |error| match error {
                Error::FlowTooLow(need) => Error::FlowTooLow(in_segment(need, segment)),
                other => other,
            },
        )
    };
    let split = project
        .second_segment
        .as_ref()
        .map_or(SegmentSplit::Equal, |s| s.split);
    if split == SegmentSplit::Equal {
        return Ok(([rate_one(&parts[0], 0)?, rate_one(&parts[1], 1)?], None));
    }
    let total = project.fluid.mass_flow_kg_s.0;
    let trial = |shares: &[f64]| -> Result<[Rating; 2]> {
        let mut rated = Vec::with_capacity(2);
        for (segment, (part, share)) in parts.iter().zip(shares).enumerate() {
            let mut part = part.clone();
            part.fluid.mass_flow_kg_s = MassFlowKgS(share * total);
            rated.push(rate_one(&part, segment)?);
        }
        Ok(rated.try_into().expect("two segments"))
    };
    let inlet = fluid
        .flash(&project.fluid.name, project.fluid.state)?
        .pressure_pa
        .0;
    let balanced = balance::solve_fractions_reporting(
        vec![0.5, 0.5],
        inlet,
        SPLIT_TOLERANCE,
        |shares, pressures| {
            let [a, b] = trial(shares)?;
            pressures[0] = a.fluid_out.pressure_pa.0;
            pressures[1] = b.fluid_out.pressure_pa.0;
            Ok(())
        },
    )?;
    let rated = trial(&balanced.fractions)?;
    Ok((
        rated,
        Some(SegmentBalance {
            outlet_pressure_spread_pa: balanced.spread_pa,
            criterion_pa: balanced.criterion_pa,
            stalled: balanced.stalled,
            iterations: balanced.iterations,
        }),
    ))
}

fn in_segment(need: FlowNeed, segment: usize) -> FlowNeed {
    FlowNeed {
        segment: Some(segment as u32),
        ..need
    }
}

fn same_state(a: &FluidState, b: &FluidState) -> bool {
    a.pressure_pa == b.pressure_pa && a.enthalpy_j_kg == b.enthalpy_j_kg
}

/// Subcooling and superheat of the mixed refrigerant outlet.
fn outlet_conditions(
    project: &Project,
    fluid: &dyn FluidProperties,
    state: FluidState,
) -> Result<(Option<f64>, Option<f64>)> {
    let model = project.setup.model;
    let condenser_kind = model
        .condenser_fluid()
        .or(model.microchannel_condenser_fluid());
    let subcooling = match condenser_kind {
        Some(kind) if state.phase == Phase::Liquid => Some(
            condenser::saturation_in(fluid, kind, state.pressure_pa, Envelope::QUIET)?
                .endpoints
                .temperature_k
                .0
                - state.temperature_k.0,
        ),
        _ => None,
    };
    let superheat = match model.evaporator_fluid() {
        Some(kind) if state.phase == Phase::Gas => Some(
            state.temperature_k.0
                - evaporator::path_saturation_in(
                    fluid,
                    kind,
                    project.geometry.grooves.is_some(),
                    state.pressure_pa,
                    Envelope::QUIET,
                )?
                .dew_temperature_k
                .0,
        ),
        _ => None,
    };
    Ok((subcooling, superheat))
}

/// The coil outlet where the two streams meet, at the lower pressure and the
/// mass-weighted enthalpy.
fn mixed_fluid(
    project: &Project,
    fluid: &dyn FluidProperties,
    (a, ma): (&FluidState, f64),
    (b, mb): (&FluidState, f64),
) -> Result<FluidState> {
    if same_state(a, b) {
        return Ok(*a);
    }
    let pressure = a.pressure_pa.0.min(b.pressure_pa.0);
    let enthalpy = (ma * a.enthalpy_j_kg.0 + mb * b.enthalpy_j_kg.0) / (ma + mb);
    fluid.flash(
        &project.fluid.name,
        FluidInput::Ph {
            pressure_pa: PressurePa(pressure),
            enthalpy_j_kg: EnthalpyJKg(enthalpy),
        },
    )
}

/// The outlet air of both segments mixed by dry-air mass.
fn mixed_air(air: &dyn AirProperties, states: [(AirState, f64); 2]) -> Result<AirState> {
    let [(a, ma), (b, mb)] = states;
    if a.enthalpy_j_kgda == b.enthalpy_j_kgda
        && a.humidity_ratio_kg_kgda == b.humidity_ratio_kg_kgda
        && a.pressure_pa == b.pressure_pa
    {
        return Ok(a);
    }
    let total = ma + mb;
    if total.is_nan() || total <= 0.0 {
        return Err(Error::Numerical("no air through the coil segments".into()));
    }
    let mean = |x: f64, y: f64| (ma * x + mb * y) / total;
    air.at_enthalpy(
        PressurePa(mean(a.pressure_pa.0, b.pressure_pa.0)),
        mean(a.enthalpy_j_kgda, b.enthalpy_j_kgda),
        mean(a.humidity_ratio_kg_kgda, b.humidity_ratio_kg_kgda),
    )
}

/// Air-side surface of one rated core (m²): all of it, and its fins.
fn air_areas(geometry: &RatedGeometry) -> [f64; 2] {
    match geometry {
        RatedGeometry::Round(d) => [d.primary_area_m2 + d.secondary_area_m2, d.secondary_area_m2],
        RatedGeometry::Microchannel(d) => {
            let fins = d
                .louver
                .map(|l| l.wetted_fin_area_m2)
                .or(d.web_fin.map(|w| w.wetted_fin_area_m2))
                .unwrap_or(0.0);
            [d.active_external_area_m2, fins]
        }
    }
}

/// Area mean of two fractions. Equal weights when neither has area.
fn area_mean(x: f64, area_x: f64, y: f64, area_y: f64) -> f64 {
    let total = area_x + area_y;
    if total > 0.0 {
        (x * area_x + y * area_y) / total
    } else {
        0.5 * (x + y)
    }
}

/// Sums the condensation of both segments. The wet contact fraction of each
/// is a share of its whole air-side surface, so the coil's is their mean
/// weighted by that surface; fin wet area and fin efficiency are weighted by
/// the fin surface alone. `areas` holds each segment's [`air_areas`].
fn sum_condensation(
    a: Option<AirsideCondensationBalance>,
    b: Option<AirsideCondensationBalance>,
    areas: [[f64; 2]; 2],
) -> Option<AirsideCondensationBalance> {
    let (Some(a), Some(b)) = (a, b) else {
        return a.or(b);
    };
    let (ta, tb) = (a.transfer, b.transfer);
    let [[surface_a, fins_a], [surface_b, fins_b]] = areas;
    let mut transfer = ta;
    transfer.wet_contact_fraction = area_mean(
        ta.wet_contact_fraction,
        surface_a,
        tb.wet_contact_fraction,
        surface_b,
    );
    transfer.condensate_kg_s = ta.condensate_kg_s + tb.condensate_kg_s;
    transfer.condensate_enthalpy_w = ta.condensate_enthalpy_w + tb.condensate_enthalpy_w;
    transfer.sensible_heat_to_air_w = ta.sensible_heat_to_air_w + tb.sensible_heat_to_air_w;
    transfer.fin = match (ta.fin, tb.fin) {
        (Some(mut fin), Some(other)) => {
            fin.wet_area_fraction = area_mean(
                fin.wet_area_fraction,
                fins_a,
                other.wet_area_fraction,
                fins_b,
            );
            fin.efficiency = area_mean(fin.efficiency, fins_a, other.efficiency, fins_b);
            Some(fin)
        }
        // A bare segment has no fin surface to add.
        (fin, other) => fin.or(other),
    };
    Some(AirsideCondensationBalance {
        transfer,
        coolant_heat_gain_w: a.coolant_heat_gain_w + b.coolant_heat_gain_w,
        moisture_residual_kg_s: a.moisture_residual_kg_s + b.moisture_residual_kg_s,
    })
}

fn sum_options(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a + b),
        (a, b) => a.or(b),
    }
}

/// Combines the ratings of both segments into the rating of the coil. The
/// segment ratings carry the dry-air mass flow each one was given.
pub(super) fn combine(
    project: &Project,
    ratings: [Rating; 2],
    balance: Option<SegmentBalance>,
    fluid: &dyn FluidProperties,
    air: &dyn AirProperties,
) -> Result<Rating> {
    let [mut first, mut second] = ratings;
    let areas = [first.frontal_area_m2(), second.frontal_area_m2()];
    let masses = [
        first.dry_air_mass_flow_kg_s(),
        second.dry_air_mass_flow_kg_s(),
    ];
    let fluid_out = mixed_fluid(
        project,
        fluid,
        (&first.fluid_out, first.inputs.fluid.mass_flow_kg_s.0),
        (&second.fluid_out, second.inputs.fluid.mass_flow_kg_s.0),
    )?;
    let (subcooling, superheat) = if same_state(&first.fluid_out, &second.fluid_out) {
        (first.fluid_out_subcooling_k, first.fluid_out_superheat_k)
    } else {
        outlet_conditions(project, fluid, fluid_out)?
    };
    let air_out = mixed_air(
        air,
        [(first.air_out, masses[0]), (second.air_out, masses[1])],
    )?;
    let total_mass = masses[0] + masses[1];
    let total_area = areas[0] + areas[1];
    // The segment with the larger loss sets the common outlet pressure.
    let (pressure, momentum) =
        if second.total_fluid_pressure_loss_pa > first.total_fluid_pressure_loss_pa {
            (second.pressure, second.momentum_residual_pa)
        } else {
            (first.pressure, first.momentum_residual_pa)
        };
    let heat = first.heat_to_air_w + second.heat_to_air_w;
    let energy_residual = first.energy_residual_w + second.energy_residual_w;
    let heat_scale = [&first, &second]
        .iter()
        .map(|r| {
            r.relative_energy_residual
                .filter(|share| *share != 0.0)
                .map_or(r.heat_to_air_w.abs(), |share| {
                    (r.energy_residual_w / share).abs()
                })
        })
        .sum::<f64>();
    let air_pressure_loss = match (first.air_pressure_loss_pa, second.air_pressure_loss_pa) {
        (Some(a), Some(b)) => Some((masses[0] * a + masses[1] * b) / total_mass),
        _ => None,
    };
    let dry_film = match (
        first.dry_effective_air_film_w_m2k,
        second.dry_effective_air_film_w_m2k,
    ) {
        (Some(a), Some(b)) => Some((areas[0] * a + areas[1] * b) / total_area),
        (a, _) => a,
    };
    let mut warnings = first.warnings.clone();
    for warning in &second.warnings {
        if !warnings.contains(warning) {
            warnings.push(warning);
        }
    }
    let balanced = project
        .second_segment
        .as_ref()
        .is_some_and(|s| s.split == SegmentSplit::PressureBalanced);
    warnings.push(if balanced {
        BALANCED_SEGMENTS_WARNING
    } else {
        SEGMENTS_WARNING
    });
    if balance.is_some_and(|b| b.stalled) {
        warnings.push(STALLED_SPLIT_WARNING);
    }
    // One entry per correlation and quantity, spanning both segments.
    let mut log = ExcursionLog::default();
    log.merge(&first.extrapolations);
    log.merge(&second.extrapolations);
    let extrapolations = log.into_entries();
    let segment_record = |rating: &mut Rating, index: usize, circuits: bool| CoilSegmentRating {
        model_version: rating.model_version,
        refrigerant_mass_flow_kg_s: rating.inputs.fluid.mass_flow_kg_s.0,
        dry_air_mass_flow_kg_s: masses[index],
        frontal_area_m2: areas[index],
        face_velocity_m_s: rating.face_velocity_m_s,
        heat_to_air_w: rating.heat_to_air_w,
        sensible_heat_to_air_w: rating.sensible_heat_to_air_w,
        latent_heat_to_air_w: rating.latent_heat_to_air_w,
        fluid_out: rating.fluid_out,
        air_out: rating.air_out,
        fluid_out_subcooling_k: rating.fluid_out_subcooling_k,
        fluid_out_superheat_k: rating.fluid_out_superheat_k,
        pressure: rating.pressure,
        total_fluid_pressure_loss_pa: rating.total_fluid_pressure_loss_pa,
        air_pressure_loss_pa: rating.air_pressure_loss_pa,
        ua_w_k: rating.ua_w_k,
        energy_residual_w: rating.energy_residual_w,
        circuits: if circuits {
            rating.circuits.take()
        } else {
            None
        },
        microchannel: if circuits {
            rating.microchannel.take()
        } else {
            None
        },
        row_zones: if circuits {
            std::mem::take(&mut rating.row_zones)
        } else {
            Vec::new()
        },
    };
    let total_loss = first.fluid_in.pressure_pa.0 - fluid_out.pressure_pa.0;
    let flow_need = FlowNeed::larger(
        first.flow_need.map(|need| in_segment(need, 0)),
        second.flow_need.map(|need| in_segment(need, 1)),
    );
    // Segment 1 keeps its circuits and passes at the top of the rating.
    let records = vec![
        segment_record(&mut first, 0, false),
        segment_record(&mut second, 1, true),
    ];
    let mut segments = std::mem::take(&mut first.segments);
    segments.extend(second.segments.drain(..).map(|mut segment| {
        segment.coil_segment = 1;
        segment
    }));
    Ok(Rating {
        model_version: first.model_version,
        software_version: first.software_version,
        fluid_provider_version: first.fluid_provider_version,
        air_provider_version: first.air_provider_version,
        inputs: project.clone(),
        geometry: first.geometry,
        fluid_in: first.fluid_in,
        fluid_out,
        air_in: first.air_in,
        air_out,
        heat_to_air_w: heat,
        sensible_heat_to_air_w: first.sensible_heat_to_air_w + second.sensible_heat_to_air_w,
        latent_heat_to_air_w: first.latent_heat_to_air_w + second.latent_heat_to_air_w,
        airside_condensation: sum_condensation(
            first.airside_condensation,
            second.airside_condensation,
            [air_areas(&first.geometry), air_areas(&second.geometry)],
        ),
        straight_tube_inventory_kg: first.straight_tube_inventory_kg
            + second.straight_tube_inventory_kg,
        refrigerant_condensed_kg_s: sum_options(
            first.refrigerant_condensed_kg_s,
            second.refrigerant_condensed_kg_s,
        ),
        refrigerant_evaporated_kg_s: sum_options(
            first.refrigerant_evaporated_kg_s,
            second.refrigerant_evaporated_kg_s,
        ),
        fluid_out_subcooling_k: subcooling,
        fluid_out_superheat_k: superheat,
        condenser_boundaries: first.condenser_boundaries,
        condensing: None,
        saturated_vapor_boundary: first.saturated_vapor_boundary,
        face_velocity_m_s: (areas[0] * first.face_velocity_m_s
            + areas[1] * second.face_velocity_m_s)
            / total_area,
        ua_w_k: first.ua_w_k + second.ua_w_k,
        pressure,
        total_fluid_pressure_loss_pa: total_loss,
        energy_residual_w: energy_residual,
        relative_energy_residual: (heat_scale > 0.001).then(|| energy_residual / heat_scale),
        momentum_residual_pa: momentum,
        air_pressure_loss_pa: air_pressure_loss,
        dry_effective_air_film_w_m2k: dry_film,
        airside_performance: first.airside_performance,
        channel_airside_performance: first.channel_airside_performance,
        louver_airside_performance: first.louver_airside_performance,
        partly_wet_airside_performance: first.partly_wet_airside_performance,
        fan_operating_point: None,
        cabinet_airflow: None,
        circuits: first.circuits,
        microchannel: first.microchannel,
        air_face_lanes: first.air_face_lanes,
        row_zones: first.row_zones,
        warnings,
        extrapolations,
        coil_segments: records,
        segment_balance: balance,
        segments,
        flow_need,
    })
}
