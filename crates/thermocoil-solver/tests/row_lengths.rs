//! Coils whose tube rows have different lengths.
//!
//! Every case here is illustrative or analytical. None compares with a measured
//! coil. The checks are balances, hand calculations, limits in which the coil
//! becomes one with equal rows, and ratings of a stretch as a coil of its own.

use std::{collections::BTreeSet, path::Path, sync::atomic::AtomicBool};

use thermocoil_core::{
    Error,
    application::Application,
    cabinet::AirflowGrid,
    circuit::{AirFaceMap, CircuitLayout, CoilEnd, FaceTile, Subcooling, SubcoolingRow},
    fabrication::{ChargeBasis, ProcessCharge},
    fan::FanFlowWindow,
    geometry::{EnhancedFinProfile, EnhancedPlateFin, FinCut, FinSlits, RoundEnvelope},
    model::{AirsideModel, Applicability, CondenserFluid, FluidInput, HumidityInput, Project},
    segments::SecondSegment,
    shape::{AirInletSide, CoilShape, ShapePreset},
    units::{LengthM, PressurePa, TemperatureK},
};
use thermocoil_properties::{IdealMoistAir, providers_for};
use thermocoil_solver::{
    Rating, RowZoneRating, mesh_study, rate,
    selection::{AirFilm, AirFilmMode, Selection, configure},
    study::{Axis, Domain, Level, Study, StudyControl, StudySpec, Variable},
};

fn solve(project: &Project) -> Result<Rating, Error> {
    solve_with(project, None)
}

fn solve_with(project: &Project, library: Option<&Path>) -> Result<Rating, Error> {
    let providers = providers_for(project, library).unwrap();
    rate(
        project,
        providers.fluid.as_ref(),
        providers.air.as_ref(),
        None,
    )
}

fn rated(project: &Project) -> Rating {
    solve(project).unwrap_or_else(|error| panic!("{}: {error}", project.name))
}

fn example(text: &str) -> Project {
    serde_json::from_str(text).unwrap()
}

/// The coil with a finned length (m) for each row, from the air inlet.
fn with_rows(mut project: Project, lengths: &[f64]) -> Project {
    project.geometry.row_lengths_m = Some(lengths.iter().copied().map(LengthM).collect());
    project.resolve_row_lengths().unwrap();
    project
}

/// The coil with its last row this part of its length.
fn last_row(project: Project, part: f64) -> Project {
    let length = project.geometry.finned_length_m.0;
    let mut lengths = vec![length; project.geometry.rows as usize];
    *lengths.last_mut().unwrap() = part * length;
    with_rows(project, &lengths)
}

/// A water coil of four rows with six tubes of 480 mm each, and plain fins.
fn water() -> Project {
    Project::illustrative_predicted_airside(false)
}

/// The coil with two staggered rows close behind one another and tubes far
/// apart in each. The narrowest section of the two rows lies on the diagonal
/// from one row to the next. One row alone has it between its tubes.
fn close_rows(mut project: Project) -> Project {
    let g = &mut project.geometry;
    g.rows = 2;
    g.transverse_pitch_m = LengthM(0.03175);
    g.longitudinal_pitch_m = LengthM(0.0127);
    g.outside_diameter_m = LengthM(0.0103);
    project
}

fn noted(rating: &Rating, text: &str) -> bool {
    rating.warnings.iter().any(|note| note.contains(text))
}

fn close(a: f64, b: f64, relative: f64) -> bool {
    (a - b).abs() <= relative * a.abs().max(b.abs())
}

/// Velocity pressure of the inlet air at a face velocity.
fn velocity_pressure(rating: &Rating, velocity_m_s: f64) -> f64 {
    let air = rating.air_in;
    let density = (1.0 + air.humidity_ratio_kg_kgda) / air.volume_m3_kgda;
    0.5 * density * velocity_m_s.powi(2)
}

/// The total pressure ahead of a stretch less the static pressure behind it.
fn head(rating: &Rating, zone: &RowZoneRating) -> f64 {
    let loss = zone.air_pressure_loss_pa.expect("a predicted loss");
    loss + velocity_pressure(rating, zone.face_velocity_m_s)
}

/// Balances of every coil whose rows end at different places: its stretches
/// divide the face, the air and the heat, the cells have the length of the
/// tubes, and the air of each cell is the air that left the row before it.
fn assert_balanced(rating: &Rating) {
    let name = &rating.inputs.name;
    let zones = &rating.row_zones;
    let plan = rating.inputs.row_plan().unwrap();
    assert_eq!(zones.len(), plan.zones.len(), "{name}");
    assert!(zones.len() > 1, "{name}");
    assert_eq!(zones[0].from_m, 0.0);
    for (zone, planned) in zones.iter().zip(&plan.zones) {
        assert_eq!((zone.from_m, zone.to_m), (planned.from_m, planned.to_m));
        assert_eq!(zone.rows, planned.rows, "{name}");
    }
    assert!(zones.windows(2).all(|pair| pair[0].to_m == pair[1].from_m));
    let sum = |value: fn(&RowZoneRating) -> f64| zones.iter().map(value).sum::<f64>();
    let mass = rating.dry_air_mass_flow_kg_s();
    assert!(close(sum(|z| z.dry_air_mass_flow_kg_s), mass, 1e-9));
    assert!(close(
        sum(|z| z.frontal_area_m2),
        rating.frontal_area_m2(),
        1e-9
    ));
    assert!(
        close(sum(|z| z.heat_to_air_w), rating.heat_to_air_w, 1e-6),
        "{name}: {} and {} W",
        sum(|z| z.heat_to_air_w),
        rating.heat_to_air_w
    );
    let vapor: f64 = zones
        .iter()
        .map(|z| z.dry_air_mass_flow_kg_s * z.air_out.humidity_ratio_kg_kgda)
        .sum();
    let mixed = vapor / mass;
    assert!(close(mixed, rating.air_out.humidity_ratio_kg_kgda, 1e-9));
    assert!(rating.relative_energy_residual.unwrap().abs() < 1e-5);

    let g = &rating.inputs.geometry;
    for (row, run) in (0..).zip(&plan.rows) {
        let cells = || rating.segments.iter().filter(move |cell| cell.row == row);
        let tubes: f64 = cells().map(|cell| cell.length_m).sum();
        let entered = f64::from(g.tubes_per_row) * run.length_m;
        assert!(close(tubes, entered, 1e-9), "{name}: row {}", row + 1);
        // No cell lies beyond the end of its row.
        let reached = zones[..run.zones]
            .iter()
            .map(|z| z.axial_cells)
            .sum::<u32>();
        assert!(cells().all(|cell| cell.axial_index < reached), "{name}");
        // A cell in which the refrigerant changes phase is listed in parts.
        let places: BTreeSet<_> = cells().map(|c| (c.position, c.axial_index)).collect();
        let every = reached * g.tubes_per_row;
        assert_eq!(places.len() as u32, every, "{name}: row {}", row + 1);
    }
    for lane in &rating.air_face_lanes {
        let cells = rating
            .segments
            .iter()
            .filter(|cell| (cell.position, cell.axial_index) == (lane.position, lane.axial_index));
        let heat: f64 = cells.map(|cell| cell.heat_to_air_w).sum();
        let gained = lane.air_out.enthalpy_j_kgda - lane.air_in.enthalpy_j_kgda;
        let gained = lane.dry_air_mass_flow_kg_s * gained;
        if rating.airside_condensation.is_none() {
            assert!((heat - gained).abs() < 1e-5 * rating.heat_to_air_w.abs());
        }
    }
}

/// The stretches of even approach air share one total pressure ahead of the
/// coil and one static pressure behind it. The coil's loss counts from the
/// velocity pressure of its mean face velocity.
fn assert_one_pressure(rating: &Rating) {
    let name = &rating.inputs.name;
    let common = head(rating, &rating.row_zones[0]);
    for zone in &rating.row_zones {
        let head = head(rating, zone);
        assert!(close(head, common, 1e-5), "{name}: {head} and {common} Pa");
    }
    let mean = rating.inlet_air_volume_flow_m3_s() / rating.frontal_area_m2();
    let loss = common - velocity_pressure(rating, mean);
    let reported = rating.air_pressure_loss_pa.unwrap();
    assert!(close(reported, loss, 1e-5), "{name}: {reported}, {loss} Pa");
    if let Some(bank) = rating.airside_performance {
        let terms = bank.friction_loss_pa + bank.acceleration_pa;
        assert!(close(reported, terms, 1e-9), "{name}: {terms} Pa");
    }
    let fewer = |pair: &[RowZoneRating]| pair[1].face_velocity_m_s > pair[0].face_velocity_m_s;
    assert!(rating.row_zones.windows(2).all(fewer), "{name}");
}

/// A list of equal lengths on a flat coil is the coil without a list, to the
/// last digit.
#[test]
fn analytical_equal_row_lengths_leave_a_flat_coil_as_it_was() {
    let mut circuits = water();
    circuits.circuit_layout = Some(CircuitLayout::parallel(&circuits.geometry, 3).unwrap());
    for project in [
        Project::illustrative(),
        water(),
        circuits,
        Project::illustrative_predicted_airside(true),
        Project::illustrative_predicted_condenser(CondenserFluid::R410a),
        Project::illustrative_condenser_fan(CondenserFluid::R410a, true),
    ] {
        let results = |project: &Project| {
            let mut rating = serde_json::to_value(rated(project)).unwrap();
            rating.as_object_mut().unwrap().remove("inputs").unwrap();
            rating
        };
        let equal = last_row(project.clone(), 1.0);
        assert!(equal.geometry.row_lengths_m.is_some() && !equal.rows_differ());
        assert_eq!(results(&equal), results(&project), "{}", project.name);
    }
}

/// Coils of every kind, with a shorter last or first row.
#[test]
fn illustrative_coils_of_every_kind_stay_in_balance() {
    let mut serial = water();
    serial.name = "water, one path".into();
    let mut circuits = serial.clone();
    circuits.name = "water, three circuits".into();
    circuits.circuit_layout = Some(CircuitLayout::parallel(&circuits.geometry, 3).unwrap());
    let mut louvered = serial.clone();
    louvered.name = "water, louvered fins".into();
    louvered.geometry.fin.as_mut().unwrap().louver = Some(LOUVER);
    louvered.setup.airside_model = AirsideModel::WangLouverDry;
    let mut slit = serial.clone();
    slit.name = "water, slit fins".into();
    slit.geometry.fin.as_mut().unwrap().slit = Some(FinSlits {
        height_m: LengthM(0.0010),
        count_per_row: 5,
        width_m: Some(LengthM(0.0015)),
        both_sides: false,
    });
    slit.setup.airside_model = AirsideModel::WangSlitDry;
    // With more humid air, the slower air of the stretch with every row would
    // form fog, which the model refuses, as it does on equal rows.
    let mut wet = Project::illustrative_predicted_airside(true);
    wet.air.humidity = HumidityInput::RelativeHumidity(0.80);
    for project in [
        serial,
        circuits,
        louvered,
        slit,
        wet,
        Project::illustrative_predicted_condenser(CondenserFluid::R410a),
        Project::illustrative_evaporator(),
    ] {
        let first = {
            let length = project.geometry.finned_length_m.0;
            let mut lengths = vec![length; project.geometry.rows as usize];
            lengths[0] = 0.55 * length;
            with_rows(project.clone(), &lengths)
        };
        for own in [last_row(project, 0.6), first] {
            let rating = rated(&own);
            assert_balanced(&rating);
            if own.predicts_air_pressure_loss() {
                assert_one_pressure(&rating);
            }
            assert!(noted(&rating, "The tube rows end at different places"));
            let one_path = noted(&rating, "one horizontal serial path");
            assert_eq!(one_path, own.circuit_layout.is_none(), "{}", own.name);
        }
    }
}

/// A complete evaporator with circuits, dry and wet, whose last row is shorter.
#[test]
#[ignore = "requires native CoolProp set in THERMOCOIL_COOLPROP"]
fn illustrative_native_evaporator_stays_in_balance() {
    let native = std::env::var_os("THERMOCOIL_COOLPROP").expect("native CoolProp path");
    let mut wet = example(include_str!(
        "../../../examples/grooved-r410a-wet-evaporator.thermocoil.json"
    ));
    wet.setup.segments_per_leg = 6;
    let mut dry = wet.clone();
    dry.air.humidity = HumidityInput::RelativeHumidity(0.10);
    for (project, condenses) in [(wet, true), (dry, false)] {
        let own = last_row(project, 0.6);
        let rating = solve_with(&own, Some(Path::new(&native)))
            .unwrap_or_else(|error| panic!("{}: {error}", own.name));
        assert_balanced(&rating);
        assert!(noted(&rating, "The tube rows end at different places"));
        let condensate: f64 = rating
            .row_zones
            .iter()
            .map(|zone| {
                let removed =
                    rating.air_in.humidity_ratio_kg_kgda - zone.air_out.humidity_ratio_kg_kgda;
                zone.dry_air_mass_flow_kg_s * removed
            })
            .sum();
        assert_eq!(condensate > 1e-6, condenses, "{condensate}");
    }
}

const LOUVER: FinCut = FinCut {
    height_m: LengthM(0.0011),
    pitch_m: LengthM(0.0024),
};

/// Fins with supplied data have no friction correlation. The loss is then in
/// proportion to the rows and to the face velocity to the power of 1.6, so two
/// rows pass (3/2)^(1/1.6) = 1.2884 times the air of three.
#[test]
fn analytical_air_divides_by_rows_without_a_friction_correlation() {
    let mut project = Project::illustrative();
    project.geometry.fin.as_mut().unwrap().enhanced = Some(EnhancedPlateFin {
        profile: EnhancedFinProfile::Louvered,
        area_m2_per_fin: 0.02,
        mass_kg_per_fin: 0.004,
        efficiency: 0.9,
        wet_mass_film_kg_m2s: None,
        source: "Illustrative".into(),
    });
    // Three rows to 0.36 m and two on to 0.60 m: 60% and 40% of the face.
    let rating = rated(&with_rows(project, &[0.6, 0.6, 0.36]));
    assert_balanced(&rating);
    let mean = rating.face_velocity_m_s;
    let more = 1.5_f64.powf(1.0 / 1.6);
    let three = mean / (0.6 + 0.4 * more);
    let [first, second] = [0, 1].map(|k| rating.row_zones[k].face_velocity_m_s);
    assert!(close(first, three, 1e-9), "{first} and {three} m/s");
    assert!(close(second, three * more, 1e-9), "{second} m/s");
    assert!(rating.air_pressure_loss_pa.is_none());
    assert!(noted(&rating, "to the power of 1.6"));
}

/// The friction equation of louvered fins starts at two rows. A stretch with
/// one row then has half the friction of two rows at its face velocity. The
/// water is nearly as warm as the air, so the air hardly accelerates.
#[test]
fn analytical_one_louvered_row_has_half_the_friction_of_two() {
    let mut two = water();
    two.geometry.rows = 2;
    two.geometry.fin.as_mut().unwrap().louver = Some(LOUVER);
    two.setup.airside_model = AirsideModel::WangLouverDry;
    two.fluid.state = FluidInput::Pt {
        pressure_pa: PressurePa(300_000.0),
        temperature_k: TemperatureK(two.air.dry_bulb_k.0 + 0.5),
    };
    let rating = rated(&last_row(two.clone(), 0.53));
    assert_balanced(&rating);
    assert_one_pressure(&rating);
    assert!(noted(
        &rating,
        "taken to have half the friction of two rows"
    ));
    let one = &rating.row_zones[1];
    two.air.dry_air_mass_flow_kg_s.0 = one.dry_air_mass_flow_kg_s / 0.47;
    let friction = rated(&two).airside_performance.unwrap().friction_loss_pa;
    let loss = one.air_pressure_loss_pa.unwrap();
    assert!(close(loss, 0.5 * friction, 1e-3), "{loss}, {friction} Pa");
}

/// The wet part of the surface is a mean over the surface of the cells. On bare
/// tubes, that is their length.
#[test]
fn analytical_wet_surface_counts_each_cell_by_its_length() {
    let project = Project::illustrative_wet_chilled_water();
    let rating = rated(&last_row(project, 0.53));
    assert_balanced(&rating);
    let cells = || rating.segments.iter();
    let wet = |cell: &thermocoil_solver::Segment| {
        let contact = cell.airside_condensation.unwrap().wet_contact_fraction;
        contact * cell.length_m
    };
    let length: f64 = cells().map(|cell| cell.length_m).sum();
    let by_hand = cells().map(wet).sum::<f64>() / length;
    let reported = rating.airside_condensation.unwrap().transfer;
    let fraction = reported.wet_contact_fraction;
    assert!((0.05..0.95).contains(&fraction), "{fraction}");
    assert!(close(fraction, by_hand, 1e-9), "{fraction} and {by_hand}");
}

/// Circuits at the bottom of the row that the air enters cool the liquid of the
/// others. The row that the air leaves is shorter.
#[test]
fn illustrative_subcooling_circuits_rate_beside_a_shorter_row() {
    let mut project = example(include_str!(
        "../../../examples/grooved-r410a-condenser.thermocoil.json"
    ));
    project.geometry.rows = 2;
    project.geometry.tubes_per_row = 24;
    project.fluid.mass_flow_kg_s.0 = 0.03;
    project.air.dry_air_mass_flow_kg_s.0 = 0.8;
    project.setup.segments_per_leg = 6;
    let mut layout = CircuitLayout::parallel(&project.geometry, 6).unwrap();
    let below = Subcooling {
        circuits: 3,
        row: SubcoolingRow::AirInlet,
        end: CoilEnd::Bottom,
    };
    layout.reserve_subcooling(&project.geometry, below).unwrap();
    layout.reverse_flow();
    project.circuit_layout = Some(layout);
    let rating = rated(&last_row(project, 0.6));
    assert_balanced(&rating);
    let circuits = rating.circuits.as_ref().unwrap();
    let header = circuits.liquid_header.expect("a liquid header");
    let others = circuits.branches.iter().filter(|branch| !branch.subcooling);
    let heat: f64 = others.map(|branch| branch.heat_to_air_w).sum();
    let lost = rating.fluid_in.enthalpy_j_kg.0 - header.fluid.enthalpy_j_kg.0;
    let lost = rating.inputs.fluid.mass_flow_kg_s.0 * lost;
    assert!((heat - lost).abs() < 3e-6 * rating.heat_to_air_w);
    // The stretches give the loss of the whole coil, not of the others alone.
    assert!(noted(&rating, "The bank airside values are those of"));
    if rating.inputs.predicts_air_pressure_loss() {
        assert_one_pressure(&rating);
    }
}

/// With much water, the water temperature is nearly the same everywhere. A
/// stretch then works as the same length of a coil that has the stretch's rows
/// and face velocity from end to end. The fin pack is measured, 5 mm deeper than
/// its rows, and the cells of the two stretches differ in length by an eighth.
#[test]
fn analytical_each_stretch_works_as_part_of_a_coil_with_its_rows() {
    let circuits = |mut project: Project| {
        project.circuit_layout = Some(CircuitLayout::parallel(&project.geometry, 3).unwrap());
        project.fluid.mass_flow_kg_s.0 = 1.2;
        project.fluid.state = FluidInput::Pt {
            pressure_pa: PressurePa(480_000.0),
            temperature_k: TemperatureK::from_celsius(60.0),
        };
        project
    };
    let measured = |rows: u32| {
        let mut project = water();
        project.geometry.rows = rows;
        project.geometry.envelope = Some(RoundEnvelope {
            height_m: LengthM(6.0 * 0.0254),
            depth_m: LengthM(0.093 * f64::from(rows) / 4.0),
        });
        project
    };
    let whole = rated(&circuits(last_row(measured(4), 0.53)));
    assert_balanced(&whole);
    let mut surface = 0.0;
    let mut conductance = 0.0;
    for (zone, rows) in whole.row_zones.iter().zip([4, 3]) {
        assert_eq!(zone.rows.len(), rows as usize);
        let share = (zone.to_m - zone.from_m) / 0.48;
        let mut equal = measured(rows);
        equal.air.dry_air_mass_flow_kg_s.0 = zone.dry_air_mass_flow_kg_s / share;
        let equal = rated(&circuits(equal));
        assert!(close(equal.face_velocity_m_s, zone.face_velocity_m_s, 1e-9));
        let heat = share * equal.heat_to_air_w;
        assert!(
            close(heat, zone.heat_to_air_w, 0.002),
            "{rows} rows: {heat} and {} W",
            zone.heat_to_air_w
        );
        let [a, b] = [equal.air_pressure_loss_pa, zone.air_pressure_loss_pa].map(Option::unwrap);
        assert!(close(a, b, 5e-4), "{rows} rows: {a} and {b} Pa");
        let film = equal.airside_performance.unwrap().film_w_m2k;
        let own = zone.air_film_w_m2k;
        assert!(close(film, own, 5e-4), "{rows} rows: {film} and {own}");
        let part = share * f64::from(rows);
        surface += part;
        conductance += part * equal.dry_effective_air_film_w_m2k.unwrap();
    }
    let effective = whole.dry_effective_air_film_w_m2k.unwrap();
    let mean = conductance / surface;
    assert!(close(effective, mean, 2e-3), "{effective} and {mean}");
}

/// The shorter the last row, the less heat and air resistance. A last row that
/// ends within a fin pitch of the others counts as equal, and one that is
/// nearly gone leaves the coil of three rows.
#[test]
fn analytical_a_shorter_last_row_leads_from_four_rows_to_three() {
    let four = rated(&water());
    let mut three = water();
    three.geometry.rows = 3;
    let three = rated(&three);
    let mut before = (four.heat_to_air_w, four.air_pressure_loss_pa.unwrap());
    for part in [0.9, 0.7, 0.5, 0.3, 0.1, 0.02] {
        let rating = rated(&last_row(water(), part));
        assert_balanced(&rating);
        assert_one_pressure(&rating);
        let now = (rating.heat_to_air_w, rating.air_pressure_loss_pa.unwrap());
        assert!(now.0 < before.0 && now.1 < before.1, "{part}: {now:?}");
        before = now;
    }
    assert!(close(before.0, three.heat_to_air_w, 0.01), "{before:?}");
    let loss = three.air_pressure_loss_pa.unwrap();
    assert!(close(before.1, loss, 0.02), "{before:?} and {loss}");
    // 1 mm on fins 2.03 mm apart.
    let nearly = rated(&last_row(water(), 0.479 / 0.480));
    assert!(nearly.row_zones.is_empty());
    assert!(close(nearly.heat_to_air_w, four.heat_to_air_w, 1e-3));
}

/// The narrowest section of a coil is the mean over the lengths of its
/// stretches. The air's acceleration follows from the mean flow through it, as
/// in the equation of Kays and London for a coil of equal rows.
#[test]
fn analytical_acceleration_follows_from_the_mean_narrowest_section() {
    let rating = rated(&last_row(close_rows(water()), 0.53));
    assert_balanced(&rating);
    assert_one_pressure(&rating);
    // Full fin collars, and 237 fins of 0.13 mm on 480 mm.
    let collar = 0.0103 + 2.0 * 0.00013;
    let between = 0.03175 - collar;
    let diagonal = 2.0 * (0.0127_f64.hypot(0.5 * 0.03175) - collar);
    assert!(diagonal < 0.95 * between, "{diagonal} and {between} m");
    let open = |width: f64| 6.0 * width * (0.48 - 237.0 * 0.00013);
    let free = 0.53 * open(diagonal) + 0.47 * open(between);
    let bank = rating.airside_performance.unwrap();
    let reported = bank.minimum_free_flow_area_m2;
    assert!(close(reported, free, 1e-9), "{reported} and {free} m²");

    let moist = 1.0 + rating.air_in.humidity_ratio_kg_kgda;
    let flux = rating.dry_air_mass_flow_kg_s() * moist / free;
    let ratio = free / rating.frontal_area_m2();
    let [cold, warm] = [rating.air_in, rating.air_out].map(|air| air.volume_m3_kgda / moist);
    let by_hand = 0.5 * flux.powi(2) * (1.0 + ratio.powi(2)) * (warm - cold);
    let reported = bank.acceleration_pa;
    assert!(by_hand > 0.1);
    assert!(close(reported, by_hand, 1e-9), "{reported}, {by_hand} Pa");
}

/// A project can still hold the finned length that it had before its rows got
/// their own lengths. The rows govern in every rating.
#[test]
fn analytical_ratings_find_the_finned_length_of_their_rows() {
    let mut stale = water();
    let resolved = with_rows(stale.clone(), &[0.48, 0.48, 0.48, 0.60]);
    stale.geometry.row_lengths_m = resolved.geometry.row_lengths_m.clone();
    assert_eq!(stale.geometry.finned_length_m, LengthM(0.48));
    let [a, b] = [&stale, &resolved].map(rated);
    assert_eq!(a.inputs.geometry.finned_length_m, LengthM(0.60));
    assert_eq!(a.heat_to_air_w, b.heat_to_air_w);
    let providers = providers_for(&stale, None).unwrap();
    let (fluid, air) = (providers.fluid.as_ref(), providers.air.as_ref());
    let meshes = mesh_study(&stale, fluid, air, &[8, 16]).unwrap();
    assert_eq!(meshes[1].heat_to_air_w, b.heat_to_air_w);
}

/// The end of the row lies between the cells of an even mesh, so the cells
/// must follow it for the result to settle.
#[test]
fn analytical_finer_cells_settle_the_rating() {
    let heat = |segments: u32| {
        let mut project = last_row(water(), 0.65);
        project.setup.segments_per_leg = segments;
        let rating = rated(&project);
        assert_balanced(&rating);
        rating.heat_to_air_w
    };
    let [coarse, middle, fine] = [6, 12, 24].map(heat);
    assert!(
        (fine - middle).abs() < 0.5 * (middle - coarse).abs(),
        "{coarse}, {middle}, {fine} W"
    );
    assert!(close(fine, middle, 1e-3));
}

/// The fan meets the coil at the airflow where its pressure is used up. The
/// coil rated with that airflow gives the same result, and it resists the air
/// less than with four full rows.
#[test]
fn illustrative_fan_finds_the_airflow_of_a_coil_with_a_shorter_row() {
    let fan = Project::illustrative_condenser_fan(CondenserFluid::R410a, false);
    let equal = rated(&fan);
    let own = last_row(fan, 0.5);
    let rating = rated(&own);
    assert_balanced(&rating);
    assert_one_pressure(&rating);
    let [point, before] = [&rating, &equal].map(|r| r.fan_operating_point.unwrap());
    // Behind the coil, the mixed air has the velocity pressure of the mean face
    // velocity. The rest of the total pressure ahead of it is lost.
    let flux = rating.dry_air_mass_flow_kg_s() / rating.frontal_area_m2();
    let out = rating.air_out;
    let behind = 0.5 * flux.powi(2) * (1.0 + out.humidity_ratio_kg_kgda) * out.volume_m3_kgda;
    let lost = head(&rating, &rating.row_zones[0]) - behind;
    let coil = point.coil_total_pressure_loss_pa;
    assert!(close(coil, lost, 1e-5), "{coil} and {lost} Pa");
    assert!(point.pressure_residual_pa.abs() < 1e-3 * point.fan_pressure_rise_pa);
    assert!(point.volume_flow_m3_s > before.volume_flow_m3_s);
    assert!(rating.heat_to_air_w < equal.heat_to_air_w);

    let mut entered = own;
    entered.fan_system = None;
    entered.air.dry_air_mass_flow_kg_s.0 = rating.dry_air_mass_flow_kg_s();
    let entered = rated(&entered);
    assert!(close(entered.heat_to_air_w, rating.heat_to_air_w, 1e-6));
    let losses = [&entered, &rating].map(|r| r.air_pressure_loss_pa.unwrap());
    assert!(close(losses[0], losses[1], 1e-5), "{losses:?}");
}

/// The same on a wet coil. A search range in which fog would form is named.
#[test]
fn illustrative_wet_fan_rating_follows_the_row_ends() {
    let mut project = last_row(
        example(include_str!(
            "../../../examples/wet-fan-system.thermocoil.json"
        )),
        0.7,
    );
    let rating = rated(&project);
    assert_balanced(&rating);
    assert_one_pressure(&rating);
    let point = rating.fan_operating_point.unwrap();
    assert!(point.pressure_residual_pa.abs() < 1e-3 * point.fan_pressure_rise_pa);
    project.fan_system.as_mut().unwrap().flow_window = Some(FanFlowWindow {
        minimum_m3_s: 0.10,
        maximum_m3_s: 0.12,
    });
    let refusal = solve(&project).unwrap_err().to_string();
    assert!(refusal.contains("wet fan trial at"), "{refusal}");
    assert!(refusal.contains("fan search flow window"), "{refusal}");
}

/// The fan search ends where one of the stretches leaves the airflow range of
/// its correlation: the stretch with fewer rows in fast air, and the one with
/// every row in slow air. The range counts from the narrowest section, which is
/// wider where one row of the second coil stands alone.
#[test]
fn analytical_fan_range_keeps_every_stretch_in_its_correlation() {
    let fan = example(include_str!(
        "../../../examples/dry-fan-system.thermocoil.json"
    ));
    let specific = rated(&water()).air_in.volume_m3_kgda;
    for coil in [fan.clone(), close_rows(fan)] {
        let mut project = last_row(coil, 0.5);
        // A fan far beyond the airflow of this coil is refused with the range.
        for point in &mut project.fan_system.as_mut().unwrap().points {
            point.volume_flow_m3_s += 50.0;
        }
        let refusal = solve(&project).unwrap_err().to_string();
        let range = refusal.split("coil envelope of ").nth(1).unwrap();
        let range = range.split(" m³/s").next().unwrap();
        let ends: Vec<f64> = range.split('–').map(|end| end.parse().unwrap()).collect();
        project.fan_system = None;
        project.setup.applicability = Applicability::Published;
        let mut at = |volume: f64| {
            project.air.dry_air_mass_flow_kg_s.0 = volume / specific;
            solve(&project)
        };
        let [slow, fast] = [at(ends[0]), at(ends[1])].map(Result::unwrap);
        assert!(slow.row_zones[0].face_velocity_m_s < slow.row_zones[1].face_velocity_m_s);
        let every = at(0.96 * ends[0]).unwrap_err().to_string();
        assert!(every.contains("from 0.000 m to 0.240 m"), "{every}");
        let fewer = at(1.04 * ends[1]).unwrap_err().to_string();
        assert!(fewer.contains("from 0.240 m to 0.480 m"), "{fewer}");
        assert!(fast.heat_to_air_w > slow.heat_to_air_w);
    }
}

/// Two tiles pass one and three quarters of the air. The last row ends 60% of
/// the way along the first tile, so its stretch takes 60% of one quarter.
#[test]
fn analytical_a_face_map_sets_the_air_of_each_stretch() {
    let mut project = last_row(water(), 0.3);
    project.air_face_map = Some(AirFaceMap {
        x_tiles: 2,
        y_tiles: 1,
        tiles: [1.0, 3.0]
            .map(|mass_flux_weight| FaceTile {
                mass_flux_weight,
                dry_bulb_k: None,
                humidity: None,
            })
            .to_vec(),
    });
    let rating = rated(&project);
    assert_balanced(&rating);
    let share = rating.row_zones[0].dry_air_mass_flow_kg_s / rating.dry_air_mass_flow_kg_s();
    assert!(close(share, 0.6 * 0.25, 1e-9), "{share}");
    assert!(noted(&rating, "The air face map sets the air"));
    assert!(!noted(&rating, "divides among these stretches"));
}

/// The front-fan cabinet on a coarse grid. The second of its two rows covers
/// 60% of the back wall, so the calculated air passes faster beyond it.
#[test]
fn illustrative_cabinet_air_prefers_the_stretch_with_fewer_rows() {
    let mut project = example(include_str!(
        "../../../examples/r410a-front-fan-cabinet.thermocoil.json"
    ));
    project.setup.segments_per_leg = 6;
    project.cabinet.as_mut().unwrap().grid = AirflowGrid::Coarse;
    let equal = rated(&project);
    let rating = rated(&last_row(project, 0.6));
    assert_balanced(&rating);
    let [flow, before] = [&rating, &equal].map(|r| r.cabinet_airflow.as_ref().unwrap());
    assert!(flow.converged && before.converged);
    assert!(flow.inlet_volume_flow_m3_s > before.inlet_volume_flow_m3_s);
    assert!(rating.heat_to_air_w < equal.heat_to_air_w);
    let [two, one] = [0, 1].map(|k| rating.row_zones[k].face_velocity_m_s);
    assert!(one > 1.2 * two, "{one} and {two} m/s");
    // Without the shorter row the two parts of the face pass nearly alike.
    let [nx, ny] = before.tiles.map(|n| n as usize);
    let beyond = 3 * nx / 5 + 1;
    let mean = |from: usize, to: usize| {
        let tiles = (0..ny).flat_map(|y| (from..to).map(move |x| y * nx + x));
        let sum: f64 = tiles.map(|tile| before.tile_velocities_m_s[tile]).sum();
        sum / (ny * (to - from)) as f64
    };
    assert!(close(mean(beyond, nx), mean(0, beyond), 0.15));
}

/// Three rows 22 mm apart around one bend of 90°. Cut to one length, the outer
/// row ends 22 mm × π/2 before the middle row, and the inner row as much after
/// it.
#[test]
fn analytical_bent_rows_of_one_length_end_in_steps() {
    let mut project = Project::illustrative_predicted_condenser(CondenserFluid::R410a);
    let depth = project.geometry.envelope_dimensions().1;
    project.coil_shape = Some(CoilShape::preset(
        ShapePreset::L,
        0.9,
        depth,
        0.05,
        AirInletSide::Outside,
    ));
    let rating = rated(&with_rows(project.clone(), &[0.9; 3]));
    assert_balanced(&rating);
    assert_one_pressure(&rating);
    let step = 0.022 * std::f64::consts::FRAC_PI_2;
    let ends: Vec<f64> = rating.row_zones.iter().map(|zone| zone.to_m).collect();
    for (end, by_hand) in ends.iter().zip([0.9 - step, 0.9, 0.9 + step]) {
        assert!((end - by_hand).abs() < 1e-12, "{ends:?}");
    }
    let rows: Vec<_> = rating.row_zones.iter().map(|zone| &zone.rows[..]).collect();
    assert_eq!(rows, [&[0, 1, 2][..], &[1, 2], &[2]]);
    assert!(noted(
        &rating,
        "each tube row has the finned length entered"
    ));

    // Cut so that they end flush, the rows are those of the bent coil without a
    // list, whose fins are spread evenly along the mid-depth line.
    let flush = rated(&with_rows(project.clone(), &[0.9 + step, 0.9, 0.9 - step]));
    assert!(flush.row_zones.is_empty());
    let even = rated(&project);
    assert!(close(flush.heat_to_air_w, even.heat_to_air_w, 2e-3));
    let [a, b] = [&flush, &even].map(|r| r.air_pressure_loss_pa.unwrap());
    assert!(close(a, b, 2e-3), "{a} and {b} Pa");
}

/// The second segment has a core of its own, with a shorter last row.
#[test]
fn illustrative_second_segment_lists_its_own_stretches() {
    let mut project = example(include_str!(
        "../../../examples/dry-r134a-condenser-v-pair.thermocoil.json"
    ));
    project.setup.segments_per_leg = 6;
    let mut own = SecondSegment::own_from(&project);
    let length = own.geometry.finned_length_m;
    own.geometry.row_lengths_m = Some(vec![length, length, LengthM(0.5 * length.0)]);
    project.second_segment.as_mut().unwrap().own = Some(own);
    project.resolve_row_lengths().unwrap();
    let rating = rated(&project);
    assert!(rating.row_zones.is_empty());
    assert!(rating.coil_segments[0].row_zones.is_empty());
    let second = &rating.coil_segments[1];
    let sum = |value: fn(&RowZoneRating) -> f64| second.row_zones.iter().map(value).sum::<f64>();
    assert!(close(sum(|z| z.heat_to_air_w), second.heat_to_air_w, 1e-6));
    let air = second.dry_air_mass_flow_kg_s;
    assert!(close(sum(|z| z.dry_air_mass_flow_kg_s), air, 1e-9));
    let listed = rating.row_stretches();
    assert_eq!(listed.len(), 2);
    assert!(listed.iter().all(|(segment, _)| *segment == Some(2)));

    // Both segments with the shorter row.
    let mut both = project.clone();
    both.geometry = both
        .second_segment
        .as_ref()
        .unwrap()
        .own
        .as_ref()
        .unwrap()
        .geometry
        .clone();
    both.second_segment.as_mut().unwrap().own = None;
    let rating = rated(&both);
    let segments: Vec<_> = rating.row_stretches().iter().map(|(s, _)| *s).collect();
    assert_eq!(segments, [Some(1), Some(1), Some(2), Some(2)]);
}

fn select(project: &mut Project) -> Selection {
    let application = Application::of_model(project.setup.model);
    configure(project, application, AirFilmMode::Automatic, &IdealMoistAir)
}

/// The correlation has to fit every stretch, not only the whole coil.
#[test]
fn illustrative_selection_checks_every_stretch() {
    let mut project = last_row(water(), 0.5);
    let selection = select(&mut project);
    assert!(selection.is_ready(), "{:?}", selection.issues);
    assert_eq!(project.setup.airside_model, AirsideModel::WangDry);
    rated(&project);

    // Herringbone fins need two rows. One of these two ends early.
    let mut waves = Project::illustrative_herringbone_airside(None);
    waves.geometry.rows = 2;
    assert!(select(&mut waves.clone()).is_ready());
    let mut waves = last_row(waves, 0.5);
    let selection = select(&mut waves);
    let reason = "along a stretch with 1 tube row, herringbone fins are covered only on";
    assert!(selection.notes.iter().any(|note| note.contains(reason)));
    assert!(!matches!(
        selection.air_film,
        AirFilm::Predicted {
            model: AirsideModel::WangHerringboneDry,
            ..
        }
    ));
}

/// With published ranges only, a stretch outside of them is named.
#[test]
fn illustrative_published_ranges_hold_for_every_stretch() {
    let mut project = water();
    project.geometry.rows = 2;
    project.setup.applicability = Applicability::Published;
    // Nearly the most air that the correlation covers on two rows.
    let mut low = 0.19;
    let mut high = 2.0;
    for _ in 0..12 {
        let middle = 0.5 * (low + high);
        project.air.dry_air_mass_flow_kg_s.0 = middle;
        if solve(&project).is_ok() {
            low = middle;
        } else {
            high = middle;
        }
    }
    project.air.dry_air_mass_flow_kg_s.0 = low;
    let own = last_row(project, 0.5);
    let refusal = solve(&own).unwrap_err().to_string();
    let stretch = "from 0.240 m to 0.480 m along the coil, with 1 tube row: ";
    assert!(refusal.contains(stretch), "{refusal}");
}

/// A study makes every row longer or shorter by the same amount, and pays for
/// the tubes that are there.
#[test]
fn analytical_a_study_of_the_length_moves_every_row_end_alike() {
    let project = last_row(water(), 0.5);
    let mut spec = StudySpec::illustrative();
    spec.objectives.clear();
    spec.constraints.clear();
    spec.manufacturing = Default::default();
    spec.cost.as_mut().unwrap().charges = vec![ProcessCharge {
        name: "Expansion".into(),
        basis: ChargeBasis::StraightTubeMeter,
        rate: 2.0,
        source: "Illustrative".into(),
    }];
    spec.verification = None;
    spec.axes = vec![Axis {
        variable: Variable::LengthM,
        domain: Domain::Levels {
            values: [0.42, 0.48, 0.60].map(Level::Number).to_vec(),
        },
    }];
    let providers = providers_for(&project, None).unwrap();
    let (fluid, air) = (providers.fluid.as_ref(), providers.air.as_ref());
    let study = Study::prepare(&project, &spec, fluid, air).unwrap();
    let mut report = study.empty_report();
    let stop = AtomicBool::new(false);
    let control = StudyControl {
        cancelled: &stop,
        workers: 2,
        budget_mib: 32,
        rated: None,
    };
    study.run(&mut report, &control, |_| Ok(())).unwrap();
    assert_eq!(report.cases.len(), 3);
    for (case, by_hand) in report.cases.iter().zip([0.42, 0.48, 0.60]) {
        let shorter = by_hand - 0.24;
        let lengths = [by_hand, by_hand, by_hand, shorter];
        let direct = rated(&with_rows(water(), &lengths));
        let rating = case.rating.as_ref().unwrap();
        assert!(close(rating.heat_to_air_w, direct.heat_to_air_w, 1e-9));
        let expansion = case.cost.as_ref().unwrap().lines.last().unwrap();
        let metres = 6.0 * lengths.iter().sum::<f64>();
        assert!(close(expansion.quantity, metres, 1e-9), "{expansion:?}");
    }
    spec.axes[0].variable = Variable::Rows;
    spec.axes[0].domain = Domain::Levels {
        values: [3.0, 4.0].map(Level::Number).to_vec(),
    };
    let refusal = Study::prepare(&project, &spec, fluid, air).err().unwrap();
    assert!(
        refusal
            .to_string()
            .contains("cannot change the number of tube rows")
    );
}
