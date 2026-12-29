//! Subcooling circuits after a liquid header.
//!
//! Every other circuit leaves to the liquid header, an ideal adiabatic
//! junction that mixes their outlets at the mass-weighted pressure and
//! enthalpy, as the coil's return junction does. The subcooling circuits,
//! hairpins in the air inlet or outlet row, start from that mixed state and
//! are balanced to equal outlet pressures at the coil outlet.
//!
//! Air reaching a tube has passed the tubes of the earlier rows of its face
//! lane, whichever stage they belong to. With the subcooling circuits in the
//! air outlet row, the other circuits are rated first and the subcooling
//! circuits then receive the air they leave. In the air inlet row, the
//! subcooling circuits warm the air the other circuits receive, while those
//! circuits set the liquid that feeds the subcooling circuits, so the two
//! stages are rated in turn until the liquid header state settles. Each round
//! hands back a share of the last change. On a deep coil in slow air that
//! share nears one, so a coil that has not settled after a few rounds goes on
//! from the state its changes lead to.

use thermocoil_core::{FlowNeed, circuit::CircuitLayout, correlation::ExcursionLog};

use super::{
    AirState, CellModel, CircuitRating, CoilStart, Common, Error, FluidState, LiquidHeaderRating,
    PressurePa, Rating, Result, Stage, add_pressure, face, rate_stage,
};

/// Ratings of the other circuits allowed before the liquid header settles.
const MAX_MAIN_RATINGS: u32 = 40;
/// Ratings of the other circuits before the loop extrapolates the liquid.
/// Most coils have settled by then.
const PLAIN_MAIN_RATINGS: u32 = 8;
/// The largest share of the last change that an extrapolation expects each
/// round to hand back.
const MAX_SHARE: f64 = 0.95;
/// Change of the liquid header's enthalpy flow between successive ratings,
/// relative to the coil's heat, at which it has settled.
const LIQUID_TOLERANCE: f64 = 1e-6;

/// The rating note on subcooling circuits, whose last sentence says which
/// values are those of the other circuits' stage.
macro_rules! subcooling_note {
    ($values:literal) => {
        concat!(
            "Subcooling circuits: every other circuit leaves to an ideal liquid header, which mixes their outlets adiabatically at their mass-weighted pressure and enthalpy. The subcooling circuits start from that state and balance to equal outlet pressures. The liquid header has no pressure loss, heat transfer or inventory, and liquid and vapor leave it mixed. Air reaching each tube has passed the tubes of the earlier rows of its face lane. The ",
            $values,
            " values are those of the other circuits' stage."
        )
    };
}
const SUBCOOLING_WARNING: &str = subcooling_note!("air pressure loss and bank airside");
/// The same where the air divides among stretches with different tube rows. The
/// loss is then that of the whole coil.
const DIVIDED_SUBCOOLING_WARNING: &str = subcooling_note!("bank airside");

pub(super) fn rate(
    model: CellModel<'_>,
    common: &Common<'_>,
    layout: &CircuitLayout,
    inlet: FluidState,
    inflow: Vec<face::Lane>,
    from: &mut CoilStart,
) -> Result<Rating> {
    let project = model.project;
    if project.setup.model.condenser_fluid().is_none() {
        return Err(Error::Unsupported(
            "subcooling circuits are for refrigerant condensers: choose a condenser rating model, or clear the subcooling circuits".into(),
        ));
    }
    let (main_index, sub_index): (Vec<usize>, Vec<usize>) =
        (0..layout.branches.len()).partition(|&i| !layout.branches[i].subcooling);
    let pick = |indices: &[usize]| CircuitLayout {
        branches: indices
            .iter()
            .map(|&i| layout.branches[i].clone())
            .collect(),
    };
    let (main, sub) = (pick(&main_index), pick(&sub_index));
    let row = layout.subcooling_row().unwrap_or(0);
    let mixed = project.air_face_map.is_some();
    let after = |air: &[AirState]| -> Vec<face::Lane> {
        inflow
            .iter()
            .zip(air)
            .map(|(lane, state)| face::Lane {
                inlet: *state,
                mass: lane.mass,
            })
            .collect()
    };
    let total_mass = project.fluid.mass_flow_kg_s.0;
    let parts = Parts {
        layout,
        main_index: &main_index,
        sub_index: &sub_index,
        row,
    };
    if row != 0 {
        // Air outlet row: the other circuits do not see the subcooling
        // circuits' air.
        let main_stage = rate_stage(
            model.clone(),
            common,
            Stage {
                layout: &main,
                circuits: Some(&main_index),
                inlet,
                inflow: inflow.clone(),
                mixed_inlet: mixed,
                headers: true,
                start: from.main.take(),
            },
        )?;
        from.main = Some(main_stage.end);
        let main_rating = main_stage.rating;
        let liquid = main_rating.fluid_out;
        let sub_stage = rate_stage(
            model.clone(),
            common,
            Stage {
                layout: &sub,
                circuits: Some(&sub_index),
                inlet: liquid,
                inflow: after(&main_stage.air),
                mixed_inlet: true,
                headers: false,
                start: from.subcooling.take(),
            },
        )?;
        from.subcooling = Some(sub_stage.end);
        let sub_rating = sub_stage.rating;
        return combine(
            &model,
            common,
            &parts,
            [main_rating, sub_rating],
            liquid,
            1,
            false,
        );
    }
    // Air inlet row. A first rating of the other circuits without the
    // subcooling circuits' air estimates the liquid.
    let mut main_stage = rate_stage(
        model.clone(),
        common,
        Stage {
            layout: &main,
            circuits: Some(&main_index),
            inlet,
            inflow: inflow.clone(),
            mixed_inlet: mixed,
            headers: true,
            start: from.main.take(),
        },
    )?;
    let mut ratings = 1;
    let mut liquid = main_stage.rating.fluid_out;
    let mut last_change = 0.0;
    let mut extrapolated = false;
    loop {
        let sub_stage = rate_stage(
            model.clone(),
            common,
            Stage {
                layout: &sub,
                circuits: Some(&sub_index),
                inlet: liquid,
                inflow: inflow.clone(),
                mixed_inlet: mixed,
                headers: false,
                start: from.subcooling.take(),
            },
        )?;
        let next = rate_stage(
            model.clone(),
            common,
            Stage {
                layout: &main,
                circuits: Some(&main_index),
                inlet,
                inflow: after(&sub_stage.air),
                mixed_inlet: true,
                headers: true,
                start: Some(main_stage.end),
            },
        )?;
        let sub_rating = sub_stage.rating;
        from.subcooling = Some(sub_stage.end);
        ratings += 1;
        let outlet = next.rating.fluid_out;
        let change = total_mass * (outlet.enthalpy_j_kg.0 - liquid.enthalpy_j_kg.0);
        let scale = (next.rating.heat_to_air_w.abs() + sub_rating.heat_to_air_w.abs()).max(1.0);
        main_stage = next;
        // The accepted liquid is one that the other circuits delivered.
        if !extrapolated && change.abs() <= LIQUID_TOLERANCE * scale {
            from.main = Some(main_stage.end);
            return combine(
                &model,
                common,
                &parts,
                [main_stage.rating, sub_rating],
                liquid,
                ratings,
                true,
            );
        }
        if ratings >= MAX_MAIN_RATINGS {
            return Err(Error::Numerical(format!(
                "the liquid header feeding the subcooling circuits did not settle after {ratings} ratings of the other circuits: its enthalpy flow still changed by {:.3} W",
                change.abs()
            )));
        }
        extrapolated = ratings >= PLAIN_MAIN_RATINGS && !extrapolated;
        liquid = outlet;
        if extrapolated {
            // The changes to come are a geometric series.
            let share = (change / last_change).clamp(0.0, MAX_SHARE);
            let to_come = change * share / (1.0 - share);
            liquid = model.mixed_outlet(
                common.kind,
                inlet.phase,
                outlet.pressure_pa.0,
                outlet.enthalpy_j_kg.0 + to_come / total_mass,
            )?;
        }
        last_change = change;
    }
}

/// How the stages map onto the layout.
struct Parts<'a> {
    layout: &'a CircuitLayout,
    main_index: &'a [usize],
    sub_index: &'a [usize],
    row: u32,
}

/// The coil's rating from the other circuits' stage and the subcooling
/// stage. `sub_upstream` is true when the subcooling circuits are in the
/// air inlet row, so the other circuits' stage holds the coil's outlet air.
fn combine(
    model: &CellModel<'_>,
    common: &Common<'_>,
    parts: &Parts<'_>,
    [main, sub]: [Rating; 2],
    liquid: FluidState,
    ratings: u32,
    sub_upstream: bool,
) -> Result<Rating> {
    let project = model.project;
    let (upstream, downstream) = if sub_upstream {
        (&sub, &main)
    } else {
        (&main, &sub)
    };
    let air_in = upstream.air_in;
    let face_velocity = upstream.face_velocity_m_s;
    let final_air = downstream.air_out;
    let air_face_lanes: Vec<_> = if downstream.air_face_lanes.len() == upstream.air_face_lanes.len()
    {
        downstream
            .air_face_lanes
            .iter()
            .zip(&upstream.air_face_lanes)
            .map(|(lane, first)| {
                let mut lane = *lane;
                lane.air_in = first.air_in;
                lane
            })
            .collect()
    } else {
        downstream.air_face_lanes.clone()
    };
    // Thermal cells use the inlet air pressure. The coil's air pressure loss
    // is that of the other circuits' stage.
    let air_out = match main.air_pressure_loss_pa {
        Some(drop) => model.air.at_enthalpy(
            PressurePa(air_in.pressure_pa.0 - drop),
            final_air.enthalpy_j_kgda,
            final_air.humidity_ratio_kg_kgda,
        )?,
        None => model.air.at_enthalpy(
            air_in.pressure_pa,
            final_air.enthalpy_j_kgda,
            final_air.humidity_ratio_kg_kgda,
        )?,
    };
    let heat = common.air_mass * (air_out.enthalpy_j_kgda - air_in.enthalpy_j_kgda);
    let total_mass = project.fluid.mass_flow_kg_s.0;
    let fluid_in = main.fluid_in;
    let fluid_out = sub.fluid_out;
    let tube_heat = total_mass * (fluid_in.enthalpy_j_kg.0 - fluid_out.enthalpy_j_kg.0);
    let residual = heat - tube_heat;
    let heat_scale = heat.abs().max(tube_heat.abs());
    if !(residual.is_finite() && residual.abs() <= 0.001_f64.max(0.001 * heat_scale)) {
        return Err(Error::Numerical(
            "whole-coil energy balance of the subcooling circuits and the other circuits failed"
                .into(),
        ));
    }
    let remap =
        |stage: &[usize], index: u32| stage.get(index as usize).map_or(index, |&i| i as u32);
    let mut pressure = main.pressure;
    add_pressure(&mut pressure, sub.pressure, 1.0);
    let drop = fluid_in.pressure_pa.0 - fluid_out.pressure_pa.0;
    let (Some(main_circuits), Some(sub_circuits)) = (main.circuits, sub.circuits) else {
        return Err(Error::Numerical(
            "a stage of the subcooling rating has no circuit results".into(),
        ));
    };
    let mut branches = Vec::with_capacity(parts.layout.branches.len());
    for (stage, circuits) in [
        (parts.main_index, &main_circuits),
        (parts.sub_index, &sub_circuits),
    ] {
        branches.extend(circuits.branches.iter().map(|branch| {
            let mut branch = *branch;
            branch.circuit_index = remap(stage, branch.circuit_index);
            branch
        }));
    }
    branches.sort_by_key(|branch| branch.circuit_index);
    let mut headers = main_circuits.headers;
    if let Some(headers) = headers.as_mut() {
        for branch in &mut headers.branches {
            branch.circuit_index = remap(parts.main_index, branch.circuit_index);
        }
    }
    let circuits = CircuitRating {
        branches,
        outlet_pressure_spread_pa: main_circuits
            .outlet_pressure_spread_pa
            .max(sub_circuits.outlet_pressure_spread_pa),
        tube_mass_residual_kg_s: if main_circuits.tube_mass_residual_kg_s.abs()
            >= sub_circuits.tube_mass_residual_kg_s.abs()
        {
            main_circuits.tube_mass_residual_kg_s
        } else {
            sub_circuits.tube_mass_residual_kg_s
        },
        air_mass_residual_kg_s: main_circuits.air_mass_residual_kg_s,
        air_vapor_residual_kg_s: main_circuits.air_vapor_residual_kg_s
            + sub_circuits.air_vapor_residual_kg_s,
        balance_iterations: main_circuits.balance_iterations + sub_circuits.balance_iterations,
        air_coupling: main_circuits.air_coupling,
        headers,
        liquid_header: Some(LiquidHeaderRating {
            fluid: liquid,
            subcooling_k: main.fluid_out_subcooling_k,
            subcooling_row: parts.row,
            main_stage_ratings: ratings,
        }),
    };
    let relabel = |index: Option<u32>, stage: &[usize]| index.map(|i| remap(stage, i));
    let mut segments = main.segments;
    for segment in &mut segments {
        segment.circuit_index = relabel(segment.circuit_index, parts.main_index);
    }
    segments.extend(sub.segments.iter().map(|segment| {
        let mut segment = *segment;
        segment.circuit_index = relabel(segment.circuit_index, parts.sub_index);
        segment
    }));
    segments.sort_by(|a, b| {
        a.circuit_index
            .cmp(&b.circuit_index)
            .then(a.second_inlet.cmp(&b.second_inlet))
            .then(a.path_distance_m.total_cmp(&b.path_distance_m))
    });
    let mut boundaries = main.condenser_boundaries;
    for point in &mut boundaries {
        point.circuit_index = relabel(point.circuit_index, parts.main_index);
    }
    boundaries.extend(sub.condenser_boundaries.iter().map(|point| {
        let mut point = *point;
        point.circuit_index = relabel(point.circuit_index, parts.sub_index);
        point
    }));
    boundaries.sort_by(|a, b| {
        a.circuit_index
            .cmp(&b.circuit_index)
            .then(a.path_distance_m.total_cmp(&b.path_distance_m))
    });
    let mut warnings = main.warnings.clone();
    for warning in &sub.warnings {
        if !warnings.contains(warning) {
            warnings.push(warning);
        }
    }
    warnings.push(if model.rows.differs() && project.air_face_map.is_none() {
        DIVIDED_SUBCOOLING_WARNING
    } else {
        SUBCOOLING_WARNING
    });
    let mut log = ExcursionLog::default();
    log.merge(&main.extrapolations);
    log.merge(&sub.extrapolations);
    let sum = |a: Option<f64>, b: Option<f64>| match (a, b) {
        (None, None) => None,
        (a, b) => Some(a.unwrap_or(0.0) + b.unwrap_or(0.0)),
    };
    Ok(Rating {
        fluid_in,
        fluid_out,
        air_in,
        air_out,
        heat_to_air_w: heat,
        sensible_heat_to_air_w: main.sensible_heat_to_air_w + sub.sensible_heat_to_air_w,
        latent_heat_to_air_w: main.latent_heat_to_air_w + sub.latent_heat_to_air_w,
        straight_tube_inventory_kg: main.straight_tube_inventory_kg
            + sub.straight_tube_inventory_kg,
        refrigerant_condensed_kg_s: sum(
            main.refrigerant_condensed_kg_s,
            sub.refrigerant_condensed_kg_s,
        ),
        refrigerant_evaporated_kg_s: None,
        fluid_out_subcooling_k: sub.fluid_out_subcooling_k,
        fluid_out_superheat_k: sub.fluid_out_superheat_k,
        condenser_boundaries: boundaries,
        face_velocity_m_s: face_velocity,
        ua_w_k: main.ua_w_k + sub.ua_w_k,
        pressure,
        total_fluid_pressure_loss_pa: drop,
        energy_residual_w: residual,
        relative_energy_residual: (heat_scale > 0.001).then(|| residual / heat_scale),
        momentum_residual_pa: drop - pressure.total(),
        circuits: Some(circuits),
        air_face_lanes,
        warnings,
        extrapolations: log.entries().to_vec(),
        segments,
        flow_need: FlowNeed::larger(main.flow_need, sub.flow_need),
        ..main
    })
}
