pub mod materials;
mod progress;
mod report;
mod results;
mod step;
pub mod validation;

pub use progress::{ProgressFile, rescue_study};
pub use report::{load_workbook_project, write_rating_html, write_rating_workbook};
pub use results::{
    ProjectResults, RESULTS_FORMAT, ResultsToSave, is_results_file, load_project_results,
    results_path, save_project_results,
};
pub use step::{StepSummary, write_step};

use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufReader, BufWriter, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use serde::{Serialize, de::DeserializeOwned};
use thermocoil_core::model::Project;
use thermocoil_solver::Rating;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Io(#[from] io::Error),
    #[error("JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("CSV: {0}")]
    Csv(#[from] csv::Error),
    #[error("Workbook: {0}")]
    Workbook(#[from] zip::result::ZipError),
    #[error("{0}")]
    Domain(#[from] thermocoil_core::Error),
    #[error("SQLite: {0}")]
    Sqlite(String),
}

pub type Result<T> = std::result::Result<T, Error>;
static SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub fn coolprop_path(explicit: Option<PathBuf>) -> Option<PathBuf> {
    explicit
        .or_else(|| {
            std::env::var_os("THERMOCOIL_COOLPROP")
                .filter(|path| !path.is_empty())
                .map(PathBuf::from)
        })
        .or_else(|| {
            let exe = std::env::current_exe().ok()?;
            let folder = exe.parent()?.join("runtime").join("coolprop");
            ["CoolProp.dll", "libCoolProp.dll"]
                .into_iter()
                .map(|name| folder.join(name))
                .find(|path| path.is_file())
        })
        .or_else(|| {
            let folder = PathBuf::from(std::env::var_os("APPDATA")?).join("CoolProp");
            ["CoolProp_x64.dll", "CoolProp.dll", "libCoolProp.dll"]
                .into_iter()
                .map(|name| folder.join(name))
                .find(|path| path.is_file())
        })
}

/// Reads a project. A finned length for each tube row governs that of the coil.
pub fn load_project(path: &Path) -> Result<Project> {
    let mut project: Project = read_json(path)?;
    project.resolve_row_lengths()?;
    project.validate_project()?;
    Ok(project)
}

pub fn load_project_for_editing(path: &Path) -> Result<Project> {
    let mut project: Project = read_json(path)?;
    project.validate_schema()?;
    // The row lengths of a draft may be unfinished.
    let _ = project.resolve_row_lengths();
    Ok(project)
}

pub fn save_project_for_editing(path: &Path, project: &Project) -> Result<()> {
    project.validate_schema()?;
    // JSON encodes nonfinite numbers as null. Reject a draft that cannot be reopened.
    let data = serde_json::to_vec_pretty(project)?;
    serde_json::from_slice::<Project>(&data)?;
    atomic_write(path, |out| {
        out.write_all(&data)?;
        out.write_all(b"\n")?;
        Ok(())
    })
}

pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    Ok(serde_json::from_reader(BufReader::new(File::open(path)?))?)
}

pub fn write_study_csv(path: &Path, report: &thermocoil_solver::study::StudyReport) -> Result<()> {
    use thermocoil_solver::study::{Metric, Status};
    let metrics = [
        Metric::HeatToAirW,
        Metric::CoolingDutyW,
        Metric::FluidPressureLossPa,
        Metric::AirPressureLossPa,
        Metric::InventoryKg,
        Metric::MetalMassKg,
        Metric::CoreVolumeM3,
        Metric::TotalCost,
        Metric::OutletSuperheatK,
        Metric::OutletSubcoolingK,
        Metric::MaxPassFlowCv,
        Metric::AirVolumeFlowM3S,
        Metric::FaceVelocityVariation,
        Metric::LowestSegmentSuperheatK,
        Metric::LowestSegmentSubcoolingK,
    ];
    atomic_write(path, |file| {
        // The byte-order mark makes Excel read the headings as UTF-8.
        file.write_all("\u{feff}".as_bytes())?;
        let mut csv = csv::Writer::from_writer(file);
        let mut headers = vec![
            "stage".into(),
            "candidate".into(),
            "segments_per_leg".into(),
            "status".into(),
            "recommended".into(),
            "cost_currency".into(),
            "reasons".into(),
            "fluid_outlet_pressure_pa_absolute".into(),
            "energy_residual_w".into(),
            "momentum_residual_pa".into(),
        ];
        // Only a genetic search has generations.
        let generations = report.spec.generation(1).is_some();
        if generations {
            headers.push("generation".into());
        }
        headers.extend(
            report
                .spec
                .axes
                .iter()
                .map(|a| a.variable.label().to_owned()),
        );
        // Only a study that calculates air films has one for each design.
        let films = report.air_film_model.is_some();
        if films {
            headers.push("Air film (W/(m²·K))".into());
        }
        headers.extend(metrics.iter().map(|m| m.label().to_owned()));
        headers.extend(["warnings".into(), "extrapolations".into()]);
        csv.write_record(headers)?;
        for (stage, case) in report
            .baseline
            .iter()
            .map(|c| ("baseline", c))
            .chain(report.designs().map(|c| ("screen", c)))
            .chain(report.verified.iter().map(|c| ("verified", c)))
        {
            let n = |value: Option<f64>| value.map_or_else(String::new, |v| v.to_string());
            let mut values = vec![
                stage.into(),
                case.id.to_string(),
                case.segments_per_leg.to_string(),
                match case.status {
                    Status::Feasible => "feasible",
                    Status::Infeasible => "infeasible",
                    Status::Failed => "failed",
                }
                .into(),
                (stage == "verified" && report.verified_front.contains(&case.id)).to_string(),
                case.cost
                    .as_ref()
                    .map_or_else(String::new, |c| c.currency.clone()),
                case.reasons.join(" | "),
                n(case
                    .rating
                    .as_ref()
                    .map(|r| r.fluid_outlet_pressure_pa_absolute)),
                n(case.rating.as_ref().map(|r| r.energy_residual_w)),
                n(case.rating.as_ref().map(|r| r.momentum_residual_pa)),
            ];
            if generations {
                values.push(
                    report
                        .spec
                        .generation(case.id)
                        .map_or_else(String::new, |g| g.to_string()),
                );
            }
            values.extend((0..report.spec.axes.len()).map(|i| {
                case.levels
                    .get(i)
                    .map_or_else(String::new, ToString::to_string)
            }));
            if films {
                values.push(n(case.air_film_w_m2k));
            }
            values.extend(metrics.iter().map(|&m| n(case.metric(m))));
            let (warnings, extrapolations) = case.rating.as_ref().map_or_else(
                || (String::new(), String::new()),
                |r| {
                    let outside: Vec<_> =
                        r.extrapolations.iter().map(ToString::to_string).collect();
                    (r.warnings.join(" | "), outside.join(" | "))
                },
            );
            values.extend([warnings, extrapolations]);
            csv.write_record(values)?;
        }
        csv.flush()?;
        Ok(())
    })
}

pub fn save_project(path: &Path, project: &Project) -> Result<()> {
    project.validate_project()?;
    write_json(path, project)
}

/// Check before writing any output so input snapshots and other outputs survive aliases.
pub fn check_output_paths(input: Option<&Path>, outputs: &[&Path]) -> Result<()> {
    let identity = |path: &Path| -> io::Result<PathBuf> {
        let name = path.file_name().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "path must contain a filename")
        })?;
        match fs::canonicalize(path) {
            Ok(resolved) => Ok(resolved),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let parent = path
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or(Path::new("."));
                Ok(fs::canonicalize(parent)?.join(name))
            }
            Err(error) => Err(error),
        }
    };
    let mut seen = Vec::with_capacity(outputs.len() + usize::from(input.is_some()));
    for path in input.into_iter().chain(outputs.iter().copied()) {
        let resolved = identity(path)?;
        if seen.iter().any(|other: &PathBuf| {
            if cfg!(windows) {
                resolved
                    .as_os_str()
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&other.as_os_str().to_string_lossy())
            } else {
                resolved == *other
            }
        }) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "output collides with a project or another output at {}",
                    path.display()
                ),
            )
            .into());
        }
        seen.push(resolved);
    }
    Ok(())
}

pub fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    atomic_write(path, |file| {
        serde_json::to_writer_pretty(&mut *file, value)?;
        writeln!(file)?;
        Ok(())
    })
}

fn atomic_write(
    path: &Path,
    writer: impl FnOnce(&mut BufWriter<File>) -> Result<()>,
) -> Result<()> {
    let suffix = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let name = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "output path must contain a filename",
        )
    })?;
    let mut temporary_name = name.to_os_string();
    temporary_name.push(format!(".{}.{}.tmp", std::process::id(), suffix));
    let temporary = path.with_file_name(temporary_name);
    let file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temporary)?;
    let result = (|| {
        let mut output = BufWriter::new(file);
        writer(&mut output)?;
        output.flush()?;
        output.get_ref().sync_all()?;
        drop(output);
        fs::rename(&temporary, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

macro_rules! segment_columns {
    ($($field:ident: $ty:ty,)*) => {
        #[derive(Serialize)]
        struct CsvSegment {
            $($field: $ty,)*
        }

        impl CsvSegment {
            const HEADERS: &'static [&'static str] = &[$(stringify!($field)),*];

            fn spreadsheet_row(&self, sheet: &mut report::xlsx::Sheet<'_>) -> Result<()> {
                sheet.row(&[$(report::xlsx::ToCell::cell(&self.$field)),*])
            }
        }
    };
}

segment_columns! {
    row: u32,
    tube_position: u32,
    axial_segment: u32,
    path_distance_m: f64,
    heat_to_air_w: f64,
    fluid_out_k: f64,
    fluid_out_pa_absolute: f64,
    fluid_out_j_per_kg: f64,
    air_out_k: f64,
    air_out_kg_water_per_kg_dry_air: f64,
    fluid_film_w_per_m2_k: f64,
    air_film_w_per_m2_k: f64,
    ua_w_per_k: f64,
    tube_surface_k: f64,
    reynolds: f64,
    prandtl: f64,
    nusselt: f64,
    darcy_friction_factor: Option<f64>,
    fin_efficiency: f64,
    friction_loss_pa: f64,
    bend_loss_pa: f64,
    acceleration_loss_pa: f64,
    fluid_inventory_kg: f64,
    iterations: u32,
    fluid_out_molar_quality: Option<f64>,
    tube_dimensionless_basis: &'static str,
    segment_length_m: f64,
    condenser_zone: Option<thermocoil_solver::CondenserZone>,
    evaporator_zone: Option<thermocoil_solver::EvaporatorZone>,
    wet_contact_fraction: Option<f64>,
    condensate_kg_s: Option<f64>,
    condensate_enthalpy_w: Option<f64>,
    sensible_heat_to_air_w: Option<f64>,
    wet_fin_area_fraction: Option<f64>,
    circuit: Option<u32>,
    microchannel_pass: Option<u32>,
    coil_segment: Option<u32>,
}

impl CsvSegment {
    fn from_segment(s: &thermocoil_solver::Segment, rating: &Rating) -> Self {
        let model = rating.inputs.setup.model;
        Self {
            row: s.row + 1,
            tube_position: s.position + 1,
            axial_segment: s.axial_index + 1,
            path_distance_m: s.path_distance_m,
            heat_to_air_w: s.heat_to_air_w,
            fluid_out_k: s.fluid_out.temperature_k.0,
            fluid_out_pa_absolute: s.fluid_out.pressure_pa.0,
            fluid_out_j_per_kg: s.fluid_out.enthalpy_j_kg.0,
            air_out_k: s.air_out.temperature_k.0,
            air_out_kg_water_per_kg_dry_air: s.air_out.humidity_ratio_kg_kgda,
            fluid_film_w_per_m2_k: s.fluid_film_w_m2k,
            air_film_w_per_m2_k: s.air_film_w_m2k,
            ua_w_per_k: s.ua_w_k,
            tube_surface_k: s.tube_surface_k,
            reynolds: s.reynolds,
            prandtl: s.prandtl,
            nusselt: s.nusselt,
            darcy_friction_factor: s.darcy_friction,
            fin_efficiency: s.fin_efficiency,
            friction_loss_pa: s.pressure.friction_pa,
            bend_loss_pa: s.pressure.bends_pa,
            acceleration_loss_pa: s.pressure.acceleration_pa,
            fluid_inventory_kg: s.fluid_inventory_kg,
            iterations: s.iterations,
            fluid_out_molar_quality: s.fluid_out.molar_quality,
            tube_dimensionless_basis: if s.microchannel_pass.is_some() {
                "rectangular_port_hydraulic_diameter"
            } else if model.boiling_fluid().is_some() {
                "saturated_liquid_superficial"
            } else if let Some(zone) = s.evaporator_zone {
                if matches!(
                    zone,
                    thermocoil_solver::EvaporatorZone::Subcooled
                        | thermocoil_solver::EvaporatorZone::Superheated
                ) {
                    "single_phase_bulk"
                } else if zone == thermocoil_solver::EvaporatorZone::PreDryout {
                    "saturated_liquid_superficial"
                } else if zone == thermocoil_solver::EvaporatorZone::BoilingGrooved {
                    "saturated_liquid"
                } else {
                    "saturated_vapor_homogeneous_velocity"
                }
            } else if s.condenser_zone.map_or(
                s.fluid_out.molar_quality.is_some(),
                thermocoil_solver::CondenserZone::is_condensing,
            ) {
                "saturated_liquid"
            } else {
                "single_phase_bulk"
            },
            segment_length_m: s.length_m,
            condenser_zone: s.condenser_zone,
            evaporator_zone: s.evaporator_zone,
            wet_contact_fraction: s.airside_condensation.map(|w| w.wet_contact_fraction),
            condensate_kg_s: s.airside_condensation.map(|w| w.condensate_kg_s),
            condensate_enthalpy_w: s.airside_condensation.map(|w| w.condensate_enthalpy_w),
            sensible_heat_to_air_w: s.airside_condensation.map(|w| w.sensible_heat_to_air_w),
            circuit: s.circuit_index.map(|index| index + 1),
            microchannel_pass: s.microchannel_pass.map(|index| index + 1),
            coil_segment: (!rating.coil_segments.is_empty()).then_some(s.coil_segment + 1),
            wet_fin_area_fraction: s
                .airside_condensation
                .and_then(|w| w.fin)
                .map(|fin| fin.wet_area_fraction),
        }
    }
}

pub fn write_segments_csv(path: &Path, rating: &Rating) -> Result<()> {
    atomic_write(path, |file| {
        let mut csv = csv::Writer::from_writer(file);
        for s in &rating.segments {
            csv.serialize(CsvSegment::from_segment(s, rating))?;
        }
        csv.flush()?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use thermocoil_core::units::LengthM;

    #[test]
    fn analytical_blank_drafts_round_trip_and_remain_ineligible_for_rating() {
        for microchannel in [false, true] {
            let path = std::env::temp_dir().join(format!(
                "thermocoil-draft-{}-{microchannel}.json",
                std::process::id()
            ));
            let mut draft = Project::blank(microchannel);
            draft.name = "Unfinished design".into();
            save_project_for_editing(&path, &draft).unwrap();
            assert_eq!(load_project_for_editing(&path).unwrap(), draft);
            assert!(load_project(&path).is_err());
            fs::remove_file(&path).unwrap();
        }
    }

    #[test]
    fn analytical_loading_finds_the_finned_length_of_own_rows() {
        let path =
            std::env::temp_dir().join(format!("thermocoil-rows-{}.json", std::process::id()));
        let lengths = |rows: &[f64]| Some(rows.iter().map(|&row| LengthM(row)).collect());
        // The file still gives the finned length of the coil with equal rows.
        let mut project = Project::illustrative();
        project.geometry.row_lengths_m = lengths(&[0.5, 0.7, 0.3]);
        assert_eq!(project.geometry.finned_length_m.0, 0.6);
        for load in [load_project, load_project_for_editing] {
            write_json(&path, &project).unwrap();
            let loaded = load(&path).unwrap();
            assert_eq!(loaded.geometry.finned_length_m.0, 0.7);
            assert_eq!(
                loaded.geometry.row_lengths_m,
                project.geometry.row_lengths_m
            );
            // Saved and loaded again, nothing changes.
            write_json(&path, &loaded).unwrap();
            assert_eq!(load(&path).unwrap(), loaded);
        }
        // Three rows need three lengths, each above zero. A draft that still
        // lacks one opens for editing, as it is.
        for unfinished in [&[0.5, 0.7][..], &[0.5, 0.7, 0.0]] {
            project.geometry.row_lengths_m = lengths(unfinished);
            write_json(&path, &project).unwrap();
            assert_eq!(load_project_for_editing(&path).unwrap(), project);
            assert!(load_project(&path).is_err());
        }
        fs::remove_file(&path).unwrap();
    }

    /// Simulates a disk that fills up while the file is written.
    #[test]
    fn analytical_a_write_that_fails_halfway_leaves_the_last_file() {
        let folder = std::env::temp_dir().join(format!("thermocoil-full-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir(&folder).unwrap();
        let path = folder.join("study.json");
        write_json(&path, &"the last good file").unwrap();
        let full = atomic_write(&path, |file| {
            file.write_all(&[b' '; 100_000])?;
            Err(io::Error::from(io::ErrorKind::StorageFull).into())
        });
        assert!(full.is_err());
        assert_eq!(read_json::<String>(&path).unwrap(), "the last good file");
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn illustrative_project_overwrite_round_trip_and_schema_gate() {
        let path =
            std::env::temp_dir().join(format!("thermocoil-{}-test.json", std::process::id()));
        let mut project = Project::illustrative();
        save_project(&path, &project).unwrap();
        project.notes = "Changed".into();
        save_project(&path, &project).unwrap();
        let saved = load_project(&path).unwrap();
        assert_eq!(saved.notes, "Changed");
        assert_eq!(saved.geometry, project.geometry);
        project.schema_version = 99;
        write_json(&path, &project).unwrap();
        let rejected = load_project(&path);
        fs::remove_file(&path).unwrap();
        assert!(rejected.is_err());
    }
}
