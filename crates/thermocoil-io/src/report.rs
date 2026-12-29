pub(crate) mod xlsx;

use std::{
    collections::HashMap,
    fs::File,
    io::{self, BufReader, Read, Write},
    path::Path,
};

use serde::Serialize;
use serde_json::Value;
use thermocoil_core::{
    correlation::{Correlation, PLATE_FIN_ID, REGISTRY, grooved},
    geometry::PlateFin,
    model::{AirsideModel, Project, RatedGeometry, RatingModel},
    scene::{PathAssignment, TubeId, explicit_assignments, serial_round_assignment},
};
use thermocoil_solver::{
    CondenserZone, EvaporatorZone, Rating, RowZoneRating, SLOW_VAPOR_NOTE, postprocess::tube_totals,
};
use zip::ZipArchive;

use crate::{CsvSegment, Result, atomic_write};
use xlsx::{Cell, Workbook};

const VERSION: &str = "thermocoil-report/2";
const SNAPSHOT_MAX: u64 = 16 * 1024 * 1024;

pub fn load_workbook_project(path: &Path) -> Result<Project> {
    let mut workbook = ZipArchive::new(BufReader::new(File::open(path)?))?;
    let part = workbook.by_name(xlsx::PROJECT_PART)?;
    if part.size() > SNAPSHOT_MAX {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "workbook project snapshot exceeds 16 MiB",
        )
        .into());
    }
    let mut project: Project = serde_json::from_reader(part.take(SNAPSHOT_MAX + 1))?;
    project.resolve_row_lengths()?;
    project.validate_project()?;
    Ok(project)
}

/// A tube row of a coil in which each row has its own finned length.
struct RowLine {
    /// The segment of a coil of two, counted from 1.
    segment: Option<u32>,
    row: u32,
    length_m: f64,
    /// Where the row ends on the mid-depth line.
    end_m: f64,
    fins: u64,
    straight_tube_m: f64,
}

fn tube_rows(r: &Rating) -> Result<Vec<RowLine>> {
    let p = &r.inputs;
    let mut lines = Vec::new();
    if !p.has_row_lengths() {
        return Ok(lines);
    }
    let mut cores = Vec::with_capacity(2);
    if p.second_segment.is_some() {
        for index in 0..2 {
            cores.push((Some(index as u32 + 1), p.segment_project(index)?));
        }
    } else {
        cores.push((None, p.clone()));
    }
    for (segment, core) in cores {
        if core.own_row_lengths().is_none() {
            continue;
        }
        let runs = core.row_plan()?.rows;
        for (row, (run, part)) in (1..).zip(runs.iter().zip(core.row_parts()?)) {
            lines.push(RowLine {
                segment,
                row,
                length_m: run.length_m,
                end_m: run.end_m,
                fins: part.fin_count,
                straight_tube_m: part.tube_length_m,
            });
        }
    }
    Ok(lines)
}

/// The tube rows of a stretch, counted from 1 at the air inlet.
fn row_numbers(zone: &RowZoneRating) -> String {
    let rows: Vec<String> = zone.rows.iter().map(|row| (row + 1).to_string()).collect();
    rows.join(", ")
}

fn groups(r: &Rating) -> HashMap<TubeId, PathAssignment> {
    explicit_assignments(&r.inputs)
        .map(|p| (p.tube, p))
        .collect()
}

fn active_correlations(r: &Rating) -> Vec<&'static Correlation> {
    let mut selected = Vec::new();
    let mut add = |id| {
        if !selected.iter().any(|c: &&Correlation| c.id == id)
            && let Some(c) = REGISTRY.iter().find(|c| c.id == id)
        {
            selected.push(c);
        }
    };
    if let Some(a) = r.airside_performance {
        add(a.correlation_version);
    }
    if let Some(a) = r.channel_airside_performance {
        add(a.correlation_version);
    }
    if let Some(a) = r.louver_airside_performance {
        add(a.correlation_version);
    }
    if let Some(a) = r.partly_wet_airside_performance {
        add(a.correlation_version);
    }
    if r.inputs.setup.wet_mass_transfer.is_some() {
        add("prescribed-lewis-factor");
    }
    // Films without a friction equation report no airside performance.
    match r.inputs.setup.airside_model {
        AirsideModel::WangLouverDry => add("wang-lee-chang-lin-louver-dry/1"),
        AirsideModel::ChangWangLouverDry => add("chang-wang-louver-dry/1"),
        _ => {}
    }
    let model = r.inputs.setup.model;
    if model.is_microchannel() {
        if model.microchannel_evaporator_fluid().is_some() {
            add(thermocoil_core::correlation::condensing_port::PORT_BOILING_ID);
        } else if model.is_full_microchannel_condenser() {
            for s in &r.segments {
                if s.condenser_zone == Some(CondenserZone::CondensingPort) {
                    add(thermocoil_core::correlation::condensing_port::PORT_FILM_ID);
                    add(thermocoil_core::correlation::condensing_port::PORT_FRICTION_ID);
                } else if s.reynolds >= 4000.0 {
                    add("gnielinski-smooth");
                    add("jones-rectangular-turbulent-friction");
                    add("churchill-darcy");
                } else {
                    add("shah-london-rectangular-laminar");
                }
            }
        } else if model.microchannel_condenser_fluid().is_some() {
            add(thermocoil_core::correlation::condensing_port::PORT_FILM_ID);
            add(thermocoil_core::correlation::condensing_port::PORT_FRICTION_ID);
        } else {
            add("shah-london-rectangular-laminar");
        }
        if r.inputs
            .microchannel
            .as_ref()
            .is_some_and(|core| core.distributed_headers.is_some())
        {
            add("churchill-darcy");
        }
        return selected;
    }
    // Wet coils solve their own circular fin. Supplier data bring an efficiency.
    let plate_fin = |fin: &PlateFin| fin.enhanced.is_none();
    if r.airside_condensation.is_none() && r.inputs.geometry.fin.as_ref().is_some_and(plate_fin) {
        add(PLATE_FIN_ID);
    }
    for s in &r.segments {
        let friction = s.darcy_friction.is_some();
        // The saturated condensation closure also reports a liquid-only
        // reference Reynolds number. Only sensible spans use it to select Nu.
        let dry_span = s
            .condenser_zone
            .map_or(model != RatingModel::DryR134aCondensation, |z| {
                !z.is_condensing()
            })
            && model.boiling_fluid().is_none()
            && s.evaporator_zone.is_none_or(|z| {
                matches!(z, EvaporatorZone::Subcooled | EvaporatorZone::Superheated)
            });
        if s.condenser_zone == Some(CondenserZone::CondensingGrooved) {
            add(grooved::GROOVED_CONDENSATION_ID);
            add(grooved::GROOVED_TWO_PHASE_FRICTION_ID);
            continue;
        }
        if s.evaporator_zone == Some(EvaporatorZone::BoilingGrooved) {
            add(grooved::GROOVED_BOILING_ID);
            add(grooved::GROOVED_TWO_PHASE_FRICTION_ID);
            continue;
        }
        if dry_span && r.inputs.geometry.grooves.is_some() {
            add(grooved::GROOVED_FRICTION_ID);
            add("churchill-darcy");
            add(if s.reynolds < 2300.0 {
                "round-laminar-cwt"
            } else {
                grooved::GROOVED_CONVECTION_ID
            });
            continue;
        }
        if dry_span {
            add(if s.reynolds < 2300.0 {
                "round-laminar-cwt"
            } else {
                "gnielinski-smooth"
            });
        }
        if friction {
            add("churchill-darcy");
        }
        if model == RatingModel::DryR134aCondensation
            || s.condenser_zone.is_some_and(CondenserZone::is_condensing)
        {
            let film = match (model, s.condenser_zone) {
                (model, _) if model.is_low_flow_condenser() => "shah-2022-horizontal-low-flow",
                (RatingModel::DryR134aStratifiedCondenser, _) => {
                    "shah-2022-horizontal-stratified-r134a"
                }
                (_, Some(CondenserZone::CondensingRegimeII)) => "shah-2009-horizontal-II",
                _ => "shah-2009-horizontal-I",
            };
            add(film);
            if model == RatingModel::DryR410aLowFlowCondenser {
                add("bell-ghaly-condensation/1");
            }
            add("muller-steinhagen-heck");
        }
        if model.boiling_fluid().is_some() {
            add(if model == RatingModel::DryR134aEvaporation {
                "shah-2022-r134a-boiling"
            } else {
                "shah-2022-r32-r410a-boiling"
            });
            add("muller-steinhagen-heck");
        }
        if s.evaporator_zone == Some(EvaporatorZone::PreDryout) {
            add("shah-2022-r32-r410a-boiling");
            add("muller-steinhagen-heck");
        }
        if s.evaporator_zone.is_some_and(|z| {
            matches!(
                z,
                EvaporatorZone::Annular | EvaporatorZone::PartialDryout | EvaporatorZone::Mist
            )
        }) {
            add("wojtan-2005-horizontal-dryout");
            add("muller-steinhagen-heck");
        }
    }
    if r.warnings.contains(&SLOW_VAPOR_NOTE) {
        add("shah-2022-horizontal-slow-vapor");
    }
    selected
}

type Fields = Vec<(String, Value)>;
type FieldSource<'a> = (&'a str, &'a dyn Fn() -> serde_json::Result<Value>);

fn properties(out: &mut Fields, key: &str, value: &Value) {
    match value {
        Value::Object(fields) => {
            for (name, value) in fields {
                let field = if key.is_empty() {
                    name.clone()
                } else {
                    format!("{key}.{name}")
                };
                properties(out, &field, value);
            }
        }
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                properties(out, &format!("{key}.{}", i + 1), item);
            }
        }
        Value::Null => {}
        other => out.push((key.into(), other.clone())),
    }
}

fn fields(tables: &[FieldSource<'_>]) -> Result<Fields> {
    let mut list = Vec::new();
    for (name, value) in tables {
        properties(&mut list, name, &value()?);
    }
    Ok(list)
}

fn value<T: Serialize + ?Sized>(input: &T) -> serde_json::Result<Value> {
    serde_json::to_value(input)
}

/// The airside results without the friction terms of clean dry fins, where the
/// rating predicts no air pressure loss.
fn air_side(r: &Rating, mut performance: Value) -> serde_json::Result<Value> {
    if r.air_pressure_loss_pa.is_none()
        && let Some(fields) = performance.as_object_mut()
    {
        for name in [
            "surface_friction_factor",
            "friction_loss_pa",
            "entrance_exit_loss_pa",
            "acceleration_pa",
        ] {
            fields.remove(name);
        }
    }
    Ok(performance)
}

struct Report {
    summary: Fields,
    geometry: Fields,
    materials: Fields,
    operating: Fields,
    validation: Fields,
    correlations: Vec<&'static Correlation>,
}

impl Report {
    fn new(r: &Rating) -> Result<Self> {
        use serde_json::json;
        let p = &r.inputs;
        let summary = fields(&[
            ("", &|| {
                value(&json!({
                    "project": p.name,
                    "notes": p.notes,
                    "application_version": r.software_version,
                    "report_version": VERSION,
                    "model_id": r.model_version,
                    "tube_fluid": p.fluid.name,
                    "fluid_provider_version": r.fluid_provider_version,
                    "air_provider_version": r.air_provider_version,
                    "heat_to_air_w": r.heat_to_air_w,
                    "sensible_heat_to_air_w": r.sensible_heat_to_air_w,
                    "latent_heat_to_air_w": r.latent_heat_to_air_w,
                    "total_fluid_pressure_loss_pa": r.total_fluid_pressure_loss_pa,
                    "air_pressure_loss_pa": r.air_pressure_loss_pa,
                    "straight_tube_inventory_kg": r.straight_tube_inventory_kg,
                    "outlet_superheat_k": r.fluid_out_superheat_k,
                    "outlet_subcooling_k": r.fluid_out_subcooling_k,
                    "refrigerant_condensed_kg_s": r.refrigerant_condensed_kg_s,
                    "refrigerant_evaporated_kg_s": r.refrigerant_evaporated_kg_s,
                    "ua_w_k": r.ua_w_k,
                    "face_velocity_m_s": r.face_velocity_m_s,
                    "cell_records": r.segments.len(),
                }))
            }),
            ("fluid_pressure_components", &|| value(&r.pressure)),
            ("airside_performance", &|| {
                air_side(r, value(&r.airside_performance)?)
            }),
            ("channel_airside_performance", &|| {
                value(&r.channel_airside_performance)
            }),
            ("louver_airside_performance", &|| {
                air_side(r, value(&r.louver_airside_performance)?)
            }),
            ("mean_air_film_w_m2k", &|| {
                // Shown where no other entry carries the calculated film.
                let shown = r.airside_performance.is_some()
                    || r.channel_airside_performance.is_some()
                    || r.louver_airside_performance.is_some()
                    || r.partly_wet_airside_performance.is_some();
                value(&r.mean_lane_film_w_m2k().filter(|_| !shown))
            }),
            ("partly_wet_airside_performance", &|| {
                value(&r.partly_wet_airside_performance)
            }),
            ("fan_operating_point", &|| value(&r.fan_operating_point)),
            ("cabinet_airflow", &|| {
                let mut summary = value(&r.cabinet_airflow)?;
                // The report draws the face map, and the JSON export has both.
                if let Some(fields) = summary.as_object_mut() {
                    fields.remove("tile_velocities_m_s");
                    fields.remove("sections");
                }
                Ok(summary)
            }),
            ("airside_condensation", &|| value(&r.airside_condensation)),
            ("coil_segments", &|| {
                let mut segments = value(&r.coil_segments)?;
                // Circuits, passes and row stretches have their own sheets and
                // JSON entries.
                if let Some(items) = segments.as_array_mut() {
                    for item in items.iter_mut().filter_map(Value::as_object_mut) {
                        item.remove("circuits");
                        item.remove("microchannel");
                        item.remove("row_zones");
                    }
                }
                Ok(segments)
            }),
        ])?;
        let geometry = fields(&[
            ("specified", &|| {
                let (mut spec, material) = match r.geometry {
                    RatedGeometry::Round(_) => (value(&p.geometry)?, "tube_material"),
                    RatedGeometry::Microchannel(_) => (
                        value(&p.active_microchannel().expect("rated flat core").tube)?,
                        "material",
                    ),
                };
                if let Some(fields) = spec.as_object_mut() {
                    fields.remove(material);
                    if let Some(fin) = fields.get_mut("fin").and_then(Value::as_object_mut) {
                        fin.remove("material");
                    }
                    if let Some(core) = &p.microchannel
                        && matches!(r.geometry, RatedGeometry::Microchannel(_))
                    {
                        fields.insert(
                            "transverse_pitch_m".into(),
                            Value::from(core.transverse_pitch_m.0),
                        );
                        if let Some(fin) = &core.louver_fin {
                            let mut spec = value(fin)?;
                            if let Some(fin) = spec.as_object_mut() {
                                fin.remove("material");
                            }
                            fields.insert("louver_fin".into(), spec);
                        }
                        if let Some(headers) = &core.distributed_headers {
                            fields.insert("distributed_headers".into(), value(headers)?);
                        }
                    }
                }
                Ok(spec)
            }),
            ("derived", &|| value(&r.geometry)),
            ("second_segment", &|| value(&p.second_segment)),
        ])?;
        let materials = match r.geometry {
            RatedGeometry::Round(_) => fields(&[
                ("tube", &|| value(&p.geometry.tube_material)),
                ("fin", &|| {
                    value(&p.geometry.fin.as_ref().map(|f| &f.material))
                }),
            ])?,
            RatedGeometry::Microchannel(_) => fields(&[
                ("tube", &|| {
                    value(&p.microchannel.as_ref().map(|m| &m.tube.material))
                }),
                ("fin", &|| {
                    value(
                        &p.microchannel
                            .as_ref()
                            .and_then(|m| m.louver_fin.as_ref())
                            .map(|f| &f.material),
                    )
                }),
            ])?,
        };
        let operating = fields(&[
            ("specified.fluid", &|| value(&p.fluid)),
            ("specified.air", &|| value(&p.air)),
            ("specified.fan_system", &|| value(&p.fan_system)),
            ("specified.cabinet", &|| value(&p.cabinet)),
            ("specified.setup", &|| value(&p.setup)),
            ("fluid_in", &|| value(&r.fluid_in)),
            ("fluid_out", &|| value(&r.fluid_out)),
            ("air_in", &|| value(&r.air_in)),
            ("air_out", &|| value(&r.air_out)),
        ])?;
        let validation = fields(&[
            ("", &|| {
                value(&json!({
                    "solver_status": r.solver_status().to_string(),
                    "quantities_outside_published_ranges": r.extrapolations.len(),
                    "energy_residual_w": r.energy_residual_w,
                    "relative_energy_residual": r.relative_energy_residual,
                    "momentum_residual_pa": r.momentum_residual_pa,
                    "warnings": r.warnings,
                }))
            }),
            ("condenser_boundaries", &|| value(&r.condenser_boundaries)),
            ("saturated_vapor_boundary", &|| {
                value(&r.saturated_vapor_boundary)
            }),
            ("circuit_pressure_spread_pa", &|| {
                value(&r.circuits.as_ref().map(|c| c.outlet_pressure_spread_pa))
            }),
            ("air_row_coupling", &|| {
                value(&r.circuits.as_ref().and_then(|c| c.air_coupling.as_ref()))
            }),
            ("circuit_headers", &|| {
                value(&r.circuits.as_ref().and_then(|c| c.headers.as_ref()))
            }),
        ])?;
        Ok(Self {
            summary,
            geometry,
            materials,
            operating,
            validation,
            correlations: active_correlations(r),
        })
    }

    fn sections(&self) -> [(&str, &Fields); 5] {
        [
            ("Summary", &self.summary),
            ("Geometry", &self.geometry),
            ("Materials", &self.materials),
            ("Operating Conditions", &self.operating),
            ("Validation", &self.validation),
        ]
    }
}

fn cell(value: &Value) -> Cell<'_> {
    match value {
        Value::Number(n) => n.as_f64().map_or(Cell::Empty, Cell::Number),
        Value::String(text) => Cell::Text(text),
        Value::Bool(enabled) => Cell::Text(if *enabled { "true" } else { "false" }),
        _ => Cell::Empty,
    }
}

pub fn write_rating_workbook(path: &Path, rating: &Rating) -> Result<()> {
    atomic_write(path, |file| {
        let report = Report::new(rating)?;
        let mut book = Workbook::new(file);
        book.project(&rating.inputs)?;
        for (name, fields) in report.sections() {
            book.worksheet(
                name,
                &["Field (SI and absolute pressure)", "Value"],
                |sheet| {
                    for (key, value) in fields {
                        sheet.row(&[Cell::Text(key), cell(value)])?;
                    }
                    Ok(())
                },
            )?;
        }
        book.table(
            "Extrapolations",
            &[
                "correlation",
                "quantity",
                "unit",
                "published_low",
                "published_high",
                "used_low",
                "used_high",
            ],
            &rating.extrapolations,
            |s, outside| {
                s.row(&[
                    Cell::Text(outside.correlation),
                    Cell::Text(outside.quantity),
                    Cell::Text(outside.unit),
                    outside.published_low.map_or(Cell::Empty, Cell::Number),
                    outside.published_high.map_or(Cell::Empty, Cell::Number),
                    Cell::Number(outside.minimum),
                    Cell::Number(outside.maximum),
                ])
            },
        )?;
        let number = |n| Cell::Number(f64::from(n));
        book.table(
            "Tube Rows",
            &[
                "coil_segment",
                "row",
                "finned_length_m",
                "end_on_mid_depth_line_m",
                "fins",
                "straight_tube_m",
            ],
            &tube_rows(rating)?,
            |s, line| {
                s.row(&[
                    line.segment.map_or(Cell::Empty, number),
                    number(line.row),
                    Cell::Number(line.length_m),
                    Cell::Number(line.end_m),
                    Cell::Number(line.fins as f64),
                    Cell::Number(line.straight_tube_m),
                ])
            },
        )?;
        book.table(
            "Row Stretches",
            &[
                "coil_segment",
                "from_m",
                "to_m",
                "tube_rows",
                "axial_segments",
                "frontal_area_m2",
                "face_velocity_m_s",
                "dry_air_mass_flow_kg_s",
                "air_film_w_m2k",
                "heat_to_air_w",
                "air_out_k",
                "air_out_kg_water_per_kg_dry_air",
                "air_pressure_loss_pa",
            ],
            &rating.row_stretches(),
            |s, (segment, zone)| {
                s.row(&[
                    segment.map_or(Cell::Empty, number),
                    Cell::Number(zone.from_m),
                    Cell::Number(zone.to_m),
                    Cell::Text(&row_numbers(zone)),
                    number(zone.axial_cells),
                    Cell::Number(zone.frontal_area_m2),
                    Cell::Number(zone.face_velocity_m_s),
                    Cell::Number(zone.dry_air_mass_flow_kg_s),
                    Cell::Number(zone.air_film_w_m2k),
                    Cell::Number(zone.heat_to_air_w),
                    Cell::Number(zone.air_out.temperature_k.0),
                    Cell::Number(zone.air_out.humidity_ratio_kg_kgda),
                    zone.air_pressure_loss_pa.map_or(Cell::Empty, Cell::Number),
                ])
            },
        )?;
        let mut tubes: Vec<_> = tube_totals(rating).into_iter().collect();
        tubes.sort_unstable_by_key(|(id, _)| *id);
        let layout = groups(rating);
        book.table(
            "Circuitry",
            &[
                "row",
                "tube",
                "group_kind",
                "group",
                "serial_sequence",
                "direction_x",
                "local_inlet_K",
            ],
            &tubes,
            |s, (id, _)| {
                let a = layout
                    .get(id)
                    .copied()
                    .unwrap_or_else(|| serial_round_assignment(&rating.inputs.geometry, *id));
                s.row(&[
                    number(id.row + 1),
                    number(id.position + 1),
                    Cell::Text(if a.sequence.is_some() {
                        "Circuit"
                    } else {
                        "Pass"
                    }),
                    number(a.group + 1),
                    a.sequence
                        .map_or(Cell::Empty, |n| Cell::Number((n + 1) as f64)),
                    Cell::Text(if a.reverse { "-X" } else { "+X" }),
                    Cell::Number(a.inlet_loss_k),
                ])
            },
        )?;
        book.table(
            "Tubes",
            &[
                "row",
                "tube",
                "physical_length_m",
                "heat_to_air_w",
                "friction_pa",
                "connector_loss_pa",
                "acceleration_pa",
                "inventory_kg",
                "mean_surface_k",
                "fluid_out_k",
                "fluid_out_pa_absolute",
                "cell_records",
            ],
            &tubes,
            |s, (id, data)| {
                s.row(&[
                    number(id.row + 1),
                    number(id.position + 1),
                    Cell::Number(data.length_m),
                    Cell::Number(data.heat_to_air_w),
                    Cell::Number(data.pressure.friction_pa),
                    Cell::Number(data.pressure.bends_pa),
                    Cell::Number(data.pressure.acceleration_pa),
                    Cell::Number(data.inventory_kg),
                    Cell::Number(data.mean_surface_k()),
                    Cell::Number(data.fluid_outlet_k),
                    Cell::Number(data.fluid_outlet_pa_absolute),
                    Cell::Number(data.segments as f64),
                ])
            },
        )?;
        let group_fields = fields(&[
            ("circuit", &|| value(&rating.circuits)),
            ("microchannel", &|| value(&rating.microchannel)),
        ])?;
        if !group_fields.is_empty() {
            book.worksheet(
                "Group Results",
                &["Field (SI and absolute pressure)", "Value"],
                |s| {
                    for (name, data) in &group_fields {
                        s.row(&[Cell::Text(name), cell(data)])?;
                    }
                    Ok(())
                },
            )?;
        }
        book.table(
            "Segments",
            CsvSegment::HEADERS,
            &rating.segments,
            |sheet, segment| CsvSegment::from_segment(segment, rating).spreadsheet_row(sheet),
        )?;
        book.table(
            "Air Distribution",
            &[
                "tube_position",
                "axial_segment",
                "dry_air_mass_flow_kg_s",
                "air_in_k",
                "air_out_k",
                "air_in_j_kgda",
                "air_out_j_kgda",
                "humidity_in_kg_kgda",
                "humidity_out_kg_kgda",
                "air_in_pa_absolute",
                "air_out_pa_absolute",
                "air_film_w_m2k",
                "air_pressure_loss_pa",
                "wet_area_fraction",
            ],
            &rating.air_face_lanes,
            |s, lane| {
                s.row(&[
                    number(lane.position + 1),
                    number(lane.axial_index + 1),
                    Cell::Number(lane.dry_air_mass_flow_kg_s),
                    Cell::Number(lane.air_in.temperature_k.0),
                    Cell::Number(lane.air_out.temperature_k.0),
                    Cell::Number(lane.air_in.enthalpy_j_kgda),
                    Cell::Number(lane.air_out.enthalpy_j_kgda),
                    Cell::Number(lane.air_in.humidity_ratio_kg_kgda),
                    Cell::Number(lane.air_out.humidity_ratio_kg_kgda),
                    Cell::Number(lane.air_in.pressure_pa.0),
                    Cell::Number(lane.air_out.pressure_pa.0),
                    Cell::Number(lane.air_film_w_m2k),
                    lane.air_pressure_loss_pa.map_or(Cell::Empty, Cell::Number),
                    lane.wet_area_fraction.map_or(Cell::Empty, Cell::Number),
                ])
            },
        )?;
        book.worksheet(
            "Correlations",
            &[
                "ID",
                "Name",
                "Authors",
                "Year",
                "Source",
                "Applicability",
                "Equation",
                "Inputs",
                "Output",
            ],
            |s| {
                for c in report.correlations {
                    s.row(&[
                        Cell::Text(c.id),
                        Cell::Text(c.name),
                        Cell::Text(c.authors),
                        number(u32::from(c.year)),
                        Cell::Text(c.source),
                        Cell::Text(c.applicability),
                        Cell::Text(c.equation),
                        Cell::Text(c.inputs),
                        Cell::Text(c.output),
                    ])?;
                }
                Ok(())
            },
        )?;
        book.finish()
    })
}

mod html;
pub use html::write_rating_html;

fn markup(output: &mut impl Write, text: &str) -> io::Result<()> {
    let mut start = 0;
    for (i, c) in text.char_indices() {
        let escape = match c {
            '<' => "&lt;",
            '>' => "&gt;",
            '&' => "&amp;",
            '"' => "&quot;",
            '\r' => "&#13;",
            '\u{fffe}' | '\u{ffff}' => "�",
            c if c < ' ' && c != '\n' && c != '\t' => "�",
            _ => continue,
        };
        output.write_all(&text.as_bytes()[start..i])?;
        output.write_all(escape.as_bytes())?;
        start = i + c.len_utf8();
    }
    output.write_all(&text.as_bytes()[start..])
}
