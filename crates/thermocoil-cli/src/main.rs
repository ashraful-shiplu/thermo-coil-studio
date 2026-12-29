use std::{
    error::Error,
    io,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::atomic::AtomicBool,
};

use clap::{Parser, Subcommand, ValueEnum};
use thermocoil_core::{
    application::{Application, CoilFamily, Duty},
    correlation::condensing_port::PortWallBoundary,
    model::{
        AirBackend, AirsideModel, Applicability, CondenserFluid, FluidBackend, FluidProperties,
        Project, RatingModel,
    },
    solid::CoilSolidsOptions,
    units::{PowerW, PressurePa, TemperatureK},
};
use thermocoil_io::validation::{
    import_dataset, load_dataset, load_port_dataset, write_comparisons,
};
use thermocoil_io::{
    ProgressFile, check_output_paths, coolprop_path, load_project, load_project_for_editing,
    load_workbook_project, materials::Catalog, read_json, rescue_study, save_project, write_json,
    write_rating_html, write_rating_workbook, write_segments_csv, write_step, write_study_csv,
};
use thermocoil_properties::{
    CoolProp, ExtendedCondenserTable, IdealMoistAir, R134aCondenserTable, providers_for,
};
use thermocoil_solver::{
    CondenserFrictionInput, PortCondensationInput, PortCondensationOptions, PortSectionInput,
    condenser_friction,
    header_distribution::{R410aHeaderInput, r410a_header_distribution},
    mesh_study, port_condensation_with_options, port_section, rate,
    selection::{AirFilmMode, configure},
    study::{Status, Study, StudyControl, StudyReport, StudySpec},
    validation::{
        Report as ExperimentReport, Tolerance, calibrate, compare_airside,
        port::{PortComparisonOptions, compare_port_sections_with_options},
        validate,
    },
};

/// Pairs of parts that run through each other that `step` prints.
const MAX_CLASHES_LISTED: usize = 20;

#[derive(Parser)]
#[command(version, about = "ThermoCoil Studio headless engineering tools")]
struct Cli {
    #[arg(long, global = true, value_name = "ABSOLUTE_LIBRARY_PATH")]
    coolprop: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Write an illustrative rating project.
    Example {
        output: PathBuf,
        #[arg(long)]
        native_coolprop: bool,
        #[arg(long)]
        condensation: bool,
        #[arg(long, conflicts_with = "condensation")]
        condenser: bool,
        #[arg(long, value_enum, requires = "condenser")]
        condenser_fluid: Option<CondenserFluidArg>,
        /// Use the small-tube low-flow R134a condenser example.
        #[arg(long, requires = "condenser", conflicts_with_all = ["condenser_fluid", "predicted_airside", "herringbone_airside"])]
        condenser_low_flow: bool,
        /// Use the in-dome stratified R134a condenser example.
        #[arg(long, requires = "condenser", conflicts_with_all = ["condenser_fluid", "condenser_low_flow", "predicted_airside", "herringbone_airside"])]
        condenser_stratified: bool,
        #[arg(long, conflicts_with_all = ["condensation", "condenser"])]
        evaporation: bool,
        #[arg(long, value_enum, requires = "evaporation")]
        boiling_fluid: Option<CondenserFluidArg>,
        #[arg(long, requires = "evaporation")]
        dehumidifying: bool,
        #[arg(long, conflicts_with_all = ["condensation", "condenser", "evaporation"])]
        evaporator: bool,
        #[arg(long, value_enum, requires = "evaporator")]
        evaporator_fluid: Option<CondenserFluidArg>,
        #[arg(long, conflicts_with_all = ["condensation", "condenser", "evaporation", "evaporator"])]
        wet_chilled_water: bool,
        #[arg(long, requires = "wet_chilled_water")]
        plate_fin: bool,
        /// Write the illustrative partly wet plain-fin example with predicted heat and mass films.
        #[arg(long, requires = "wet_chilled_water", conflicts_with_all = ["plate_fin", "predicted_airside", "condensation", "condenser", "evaporation", "evaporator", "balanced_circuits", "microchannel"])]
        partly_wet_airside: bool,
        /// Write a staggered plain-fin example with a published airside correlation.
        #[arg(long, conflicts_with_all = ["condensation", "evaporation", "evaporator", "plate_fin"])]
        predicted_airside: bool,
        /// Write a dry staggered herringbone-fin example for hot water or a complete condenser.
        #[arg(long, conflicts_with_all = ["condensation", "evaporation", "evaporator", "wet_chilled_water", "predicted_airside", "balanced_circuits", "microchannel"])]
        herringbone_airside: bool,
        /// Add an illustrative fan curve to a complete dry condenser example.
        #[arg(long, requires = "condenser", conflicts_with_all = ["condenser_low_flow", "condenser_stratified"])]
        condenser_fan: bool,
        /// Write the illustrative two-circuit water coil and a nonuniform air map.
        #[arg(long, conflicts_with_all = ["condensation", "condenser", "evaporation", "evaporator", "wet_chilled_water", "plate_fin", "predicted_airside"])]
        balanced_circuits: bool,
        /// Write the illustrative dry flat multiport two-pass project.
        #[arg(long, conflicts_with_all = ["condensation", "condenser", "evaporation", "evaporator", "wet_chilled_water", "plate_fin", "predicted_airside", "balanced_circuits"])]
        microchannel: bool,
        /// Add dry multi-louvered fins to the illustrative flat multiport project.
        #[arg(long, requires = "microchannel")]
        louvered: bool,
        #[arg(long, requires = "microchannel", value_enum, conflicts_with_all = ["louvered", "distributed_headers"])]
        microchannel_condensing_fluid: Option<PortFluidArg>,
        #[arg(long, requires = "microchannel", value_enum, conflicts_with_all = ["louvered", "distributed_headers", "microchannel_condensing_fluid"])]
        microchannel_boiling_fluid: Option<PortFluidArg>,
        /// Write the illustrative louvered water coil with opposite-end distributed headers.
        #[arg(long, requires = "microchannel")]
        distributed_headers: bool,
        /// Place collector discharge beside the supply inlet in the distributed-header example.
        #[arg(long, requires = "distributed_headers")]
        same_end_headers: bool,
    },
    /// Validate the project and print derived geometry.
    Inspect { project: PathBuf },
    /// Run the selected coil rating.
    Rate {
        project: PathBuf,
        /// Select the rating and airside models automatically for this coil and duty.
        #[arg(long, value_enum)]
        duty: Option<DutyArg>,
        /// With --duty, use the project's air film instead of a published correlation.
        #[arg(long, requires = "duty")]
        entered_air_film: bool,
        /// Stop at the first published correlation limit instead of extrapolating.
        #[arg(long)]
        published_only: bool,
        #[arg(long)]
        json: Option<PathBuf>,
        #[arg(long)]
        csv: Option<PathBuf>,
        #[arg(long)]
        html: Option<PathBuf>,
        #[arg(long)]
        xlsx: Option<PathBuf>,
    },
    /// Restore the original project snapshot from a ThermoCoil XLSX export.
    ImportWorkbook { workbook: PathBuf, output: PathBuf },
    /// Export the coil's solids to a STEP file: the fin pack as one block
    /// with whole tubes through it, return bends and Y-joints.
    Step {
        project: PathBuf,
        output: PathBuf,
        /// Leave out the return bends and Y-joints.
        #[arg(long)]
        no_bends: bool,
        /// How far tubes reach past the fin pack at each end (m). Default: one
        /// and a half outside diameters.
        #[arg(long)]
        tube_extension_m: Option<f64>,
    },
    /// Estimate R410A phase take-off in a vertical header at specified branch flows.
    HeaderDistribution { input: PathBuf },
    /// Evaluate condenser straight friction at a fixed saturated state. All inputs are SI.
    CondenserFriction {
        #[arg(long, value_enum)]
        fluid: CondenserFluidArg,
        #[arg(long)]
        pressure_pa_absolute: f64,
        #[arg(long)]
        vapor_mass_quality: f64,
        #[arg(long)]
        mass_flux_kg_m2s: f64,
        #[arg(long)]
        inside_diameter_m: f64,
        #[arg(long)]
        roughness_m: f64,
        #[arg(long)]
        length_m: f64,
        #[arg(long)]
        native_coolprop: bool,
    },
    /// Evaluate saturated R32 or R410A condensation at one smooth horizontal rectangular port state.
    PortCondensation {
        #[command(flatten)]
        port: PortArgs,
        /// Add the Jige–Koyama film at the specified saturation-to-inner-wall temperature difference.
        #[arg(long, conflicts_with = "internal_heat_flux_w_m2")]
        wall_subcooling_k: Option<f64>,
        /// Add the Jige–Koyama film and solve for wall subcooling at this inner-surface heat flux.
        #[arg(long)]
        internal_heat_flux_w_m2: Option<f64>,
        /// Include the Jige, Inoue and Koyama straight-friction comparison.
        #[arg(long)]
        compare_jige_friction: bool,
    },
    /// March one saturated R32 or R410A port section at uniform internal heat flux.
    PortSection {
        #[command(flatten)]
        port: PortArgs,
        #[arg(long)]
        length_m: f64,
        #[arg(long, default_value_t = 32)]
        cells: usize,
        /// Heat removed per unit wetted area, W/m².
        #[arg(long)]
        internal_heat_flux_w_m2: f64,
        /// Also report the Jige–Koyama wall subcooling and effective film.
        #[arg(long)]
        wall_film: bool,
    },
    /// Compare matched R32 and R410A multiport test-section records.
    ValidatePortSections {
        dataset: PathBuf,
        #[arg(long)]
        json: PathBuf,
        #[arg(long)]
        native_coolprop: bool,
        /// Independently march the same cases with the Jige–Inoue–Koyama straight-friction model.
        #[arg(long)]
        compare_jige_friction: bool,
    },
    /// Compare strictly increasing segment counts on one project.
    Mesh {
        project: PathBuf,
        #[arg(long, value_delimiter = ',', default_value = "8,16,32,64")]
        segments: Vec<u32>,
    },
    /// List pure fluids and pseudo-pure blends advertised by the native library.
    Fluids {
        /// List the predefined mixtures instead.
        #[arg(long)]
        mixtures: bool,
    },
    /// Write the illustrative dry-water study definition.
    StudyExample { output: PathBuf },
    /// Run or resume a design study using a project and a separate study definition.
    Study {
        project: PathBuf,
        spec: PathBuf,
        #[arg(long)]
        json: PathBuf,
        #[arg(long)]
        csv: Option<PathBuf>,
        #[arg(long)]
        checkpoint: Option<PathBuf>,
        #[arg(long, requires = "checkpoint")]
        resume: bool,
        #[arg(long, default_value_t = 4)]
        workers: usize,
        #[arg(long, default_value_t = 256)]
        budget_mib: u32,
        #[arg(long)]
        best: Option<PathBuf>,
        #[arg(long, requires = "best")]
        candidate: Option<usize>,
    },
    /// Snapshot a CSV or XLSX measurement table and its referenced projects.
    ExperimentImport {
        table: PathBuf,
        campaign: PathBuf,
        output: PathBuf,
    },
    /// Compare solver predictions against a traceable dataset snapshot.
    Validate {
        dataset: PathBuf,
        #[arg(long)]
        tolerances: Option<PathBuf>,
        #[arg(long)]
        compare_airside: Option<AirsideChoice>,
        #[arg(long)]
        json: PathBuf,
        #[arg(long)]
        csv: Option<PathBuf>,
    },
    /// Fit a correction on one campaign and check it on an independent campaign.
    Calibrate {
        training: PathBuf,
        independent: PathBuf,
        settings: PathBuf,
        #[arg(long)]
        json: PathBuf,
        #[arg(long)]
        csv: Option<PathBuf>,
    },
    /// Open or seed a SQLite material catalog and print its contents.
    Materials { database: PathBuf },
}

#[derive(Clone, Copy, ValueEnum)]
enum DutyArg {
    FinTubeCondenser,
    FinTubeEvaporator,
    FinTubeWaterCoil,
    MicrochannelCondenser,
    MicrochannelEvaporator,
    MicrochannelWaterCoil,
}

impl From<DutyArg> for Application {
    fn from(value: DutyArg) -> Self {
        let (family, duty) = match value {
            DutyArg::FinTubeCondenser => (CoilFamily::FinTube, Duty::Condenser),
            DutyArg::FinTubeEvaporator => (CoilFamily::FinTube, Duty::Evaporator),
            DutyArg::FinTubeWaterCoil => (CoilFamily::FinTube, Duty::WaterCoil),
            DutyArg::MicrochannelCondenser => (CoilFamily::Microchannel, Duty::Condenser),
            DutyArg::MicrochannelEvaporator => (CoilFamily::Microchannel, Duty::Evaporator),
            DutyArg::MicrochannelWaterCoil => (CoilFamily::Microchannel, Duty::WaterCoil),
        };
        Self::new(family, duty)
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum CondenserFluidArg {
    R134a,
    R32,
    R410a,
}

impl From<CondenserFluidArg> for CondenserFluid {
    fn from(value: CondenserFluidArg) -> Self {
        match value {
            CondenserFluidArg::R134a => Self::R134a,
            CondenserFluidArg::R32 => Self::R32,
            CondenserFluidArg::R410a => Self::R410a,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum AirsideChoice {
    Prescribed,
    WangDry,
    WangHerringboneDry,
    WangLouverDry,
    NasutaSlitDry,
    WangSlitDry,
    WangWet,
    PirompugdPartlyWet,
}

impl From<AirsideChoice> for AirsideModel {
    fn from(value: AirsideChoice) -> Self {
        match value {
            AirsideChoice::Prescribed => Self::Prescribed,
            AirsideChoice::WangDry => Self::WangDry,
            AirsideChoice::WangHerringboneDry => Self::WangHerringboneDry,
            AirsideChoice::WangLouverDry => Self::WangLouverDry,
            AirsideChoice::NasutaSlitDry => Self::NasutaSlitDry,
            AirsideChoice::WangSlitDry => Self::WangSlitDry,
            AirsideChoice::WangWet => Self::WangWet,
            AirsideChoice::PirompugdPartlyWet => Self::PirompugdPartlyWet,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum PortFluidArg {
    R32,
    R410a,
}

impl From<PortFluidArg> for CondenserFluid {
    fn from(value: PortFluidArg) -> Self {
        match value {
            PortFluidArg::R32 => Self::R32,
            PortFluidArg::R410a => Self::R410a,
        }
    }
}

#[derive(clap::Args)]
struct PortArgs {
    #[arg(long, value_enum)]
    fluid: PortFluidArg,
    #[arg(long)]
    pressure_pa_absolute: f64,
    #[arg(long)]
    vapor_mass_quality: f64,
    #[arg(long)]
    mass_flux_kg_m2s: f64,
    #[arg(long)]
    hydraulic_diameter_m: f64,
    /// Short-to-long side ratio of the rectangular passage.
    #[arg(long)]
    aspect_ratio: f64,
    #[arg(long)]
    roughness_m: f64,
    #[arg(long)]
    native_coolprop: bool,
}

impl PortArgs {
    fn input(&self) -> PortCondensationInput {
        PortCondensationInput {
            fluid: self.fluid.into(),
            pressure_pa_absolute: PressurePa(self.pressure_pa_absolute),
            vapor_mass_quality: self.vapor_mass_quality,
            mass_flux_kg_m2s: self.mass_flux_kg_m2s,
            hydraulic_diameter_m: self.hydraulic_diameter_m,
            aspect_ratio: self.aspect_ratio,
            roughness_m: self.roughness_m,
        }
    }
}

fn with_condenser_provider<T>(
    fluid: CondenserFluid,
    native: bool,
    path: Option<&Path>,
    compute: impl FnOnce(&dyn FluidProperties) -> thermocoil_core::Result<T>,
) -> Result<T, Box<dyn Error>> {
    if native {
        let provider = open_condenser_coolprop(path)?;
        return Ok(compute(&provider)?);
    }
    Ok(compute(embedded_condenser_provider(fluid))?)
}

fn embedded_condenser_provider(fluid: CondenserFluid) -> &'static dyn FluidProperties {
    match fluid {
        CondenserFluid::R134a => &R134aCondenserTable,
        CondenserFluid::R32 => &ExtendedCondenserTable::R32,
        CondenserFluid::R410a => &ExtendedCondenserTable::R410A,
    }
}

fn open_condenser_coolprop(path: Option<&Path>) -> Result<CoolProp, Box<dyn Error>> {
    Ok(CoolProp::open(path.ok_or(
        "Supply the absolute shared-library path with --coolprop or THERMOCOIL_COOLPROP.",
    )?)?)
}

fn run(cli: Cli) -> Result<(), Box<dyn Error>> {
    let path = coolprop_path(cli.coolprop);
    match cli.command {
        Command::HeaderDistribution { input } => {
            let input: R410aHeaderInput = read_json(&input)?;
            let provider = open_condenser_coolprop(path.as_deref())?;
            let report = r410a_header_distribution(input, &provider)?;
            println!("{}", serde_json::to_string_pretty(&report)?);
        }
        Command::CondenserFriction {
            fluid,
            pressure_pa_absolute,
            vapor_mass_quality,
            mass_flux_kg_m2s,
            inside_diameter_m,
            roughness_m,
            length_m,
            native_coolprop,
        } => {
            let fluid = fluid.into();
            let result =
                with_condenser_provider(fluid, native_coolprop, path.as_deref(), |provider| {
                    condenser_friction(
                        CondenserFrictionInput {
                            fluid,
                            pressure_pa_absolute: PressurePa(pressure_pa_absolute),
                            vapor_mass_quality,
                            mass_flux_kg_m2s,
                            inside_diameter_m,
                            roughness_m,
                            length_m,
                        },
                        provider,
                    )
                })?;
            println!("{}", serde_json::to_string_pretty(&result)?);
        }
        Command::PortCondensation {
            port,
            wall_subcooling_k,
            internal_heat_flux_w_m2,
            compare_jige_friction,
        } => {
            let input = port.input();
            let result = with_condenser_provider(
                input.fluid,
                port.native_coolprop,
                path.as_deref(),
                |provider| {
                    let boundary = wall_subcooling_k
                        .map(PortWallBoundary::WallSubcoolingK)
                        .or_else(|| {
                            internal_heat_flux_w_m2.map(PortWallBoundary::InternalHeatFluxWM2)
                        });
                    port_condensation_with_options(
                        input,
                        provider,
                        PortCondensationOptions {
                            wall_boundary: boundary,
                            compare_jige_friction,
                        },
                    )
                },
            )?;
            println!("{}", serde_json::to_string_pretty(&result)?);
        }
        Command::PortSection {
            port,
            length_m,
            cells,
            internal_heat_flux_w_m2,
            wall_film,
        } => {
            let inlet = port.input();
            let result = with_condenser_provider(
                inlet.fluid,
                port.native_coolprop,
                path.as_deref(),
                |provider| {
                    port_section(
                        PortSectionInput {
                            inlet,
                            length_m,
                            cells,
                            internal_heat_flux_w_m2,
                            include_jige_koyama_film: wall_film,
                        },
                        provider,
                    )
                },
            )?;
            println!("{}", serde_json::to_string_pretty(&result)?);
        }
        Command::ValidatePortSections {
            dataset,
            json,
            native_coolprop,
            compare_jige_friction,
        } => {
            check_output_paths(Some(&dataset), &[&json])?;
            let dataset = load_port_dataset(&dataset)?;
            let native = native_coolprop
                .then(|| open_condenser_coolprop(path.as_deref()))
                .transpose()?;
            let report = compare_port_sections_with_options(
                &dataset,
                |fluid| match &native {
                    Some(provider) => provider,
                    None => embedded_condenser_provider(fluid),
                },
                PortComparisonOptions {
                    compare_jige_friction,
                },
            )?;
            write_json(&json, &report)?;
            let successes = report
                .cases
                .iter()
                .filter(|case| case.prediction.is_some())
                .count();
            println!("Compared {successes} of {} port tests", report.cases.len());
        }
        Command::ExperimentImport {
            table,
            campaign,
            output,
        } => {
            check_output_paths(Some(&campaign), &[&output])?;
            let imported = import_dataset(&table, read_json(&campaign)?)?;
            for source in &imported.sources {
                check_output_paths(Some(source), &[&output])?;
            }
            write_json(&output, &imported.dataset)?;
            println!(
                "Imported {} tests from campaign {}",
                imported.dataset.cases.len(),
                imported.dataset.campaign.id
            );
        }
        Command::Validate {
            dataset,
            tolerances,
            compare_airside: alternate,
            json,
            csv,
        } => {
            experiment_destinations(
                &json,
                csv.as_deref(),
                [&dataset].into_iter().chain(tolerances.iter()),
            )?;
            let dataset = load_dataset(&dataset)?;
            let bands: Vec<Tolerance> = tolerances
                .as_deref()
                .map(read_json)
                .transpose()?
                .unwrap_or_default();
            let stop = AtomicBool::new(false);
            let resolve = |p: &Project| {
                let props = providers_for(p, path.as_deref())?;
                Ok((props.fluid, props.air))
            };
            let report = if let Some(model) = alternate {
                ExperimentReport::AirsideComparison(Box::new(compare_airside(
                    &dataset,
                    &bands,
                    model.into(),
                    resolve,
                    &stop,
                )?))
            } else {
                ExperimentReport::Validation(validate(&dataset, &bands, resolve, &stop)?)
            };
            for (stage, assessment) in report.stages().into_iter().flatten() {
                for metric in assessment.summary.iter().filter(|s| s.regime.is_none()) {
                    println!(
                        "{stage} / {}: {}/{} predictions, RMSE {}",
                        metric.metric.label(),
                        metric.available,
                        metric.total,
                        metric
                            .rmse
                            .map(|e| format!("{e:.6}"))
                            .unwrap_or_else(|| "unavailable".into()),
                    );
                }
            }
            save_experiment(report, &json, csv.as_deref())?;
        }
        Command::Calibrate {
            training,
            independent,
            settings,
            json,
            csv,
        } => {
            experiment_destinations(&json, csv.as_deref(), [&training, &independent, &settings])?;
            let result = calibrate(
                &load_dataset(&training)?,
                &load_dataset(&independent)?,
                &read_json(&settings)?,
                |p| {
                    let props = providers_for(p, path.as_deref())?;
                    Ok((props.fluid, props.air))
                },
                &AtomicBool::new(false),
            )?;
            println!(
                "{:?} multiplier: {:.8} (baseline 1.0, {} objective trials{})",
                result.settings.factor,
                result.fitted_multiplier,
                result.trials.len(),
                if result.at_bound { ", at bound" } else { "" }
            );
            save_experiment(
                ExperimentReport::Calibration(Box::new(result)),
                &json,
                csv.as_deref(),
            )?;
        }
        Command::Example {
            output,
            native_coolprop,
            condensation,
            condenser,
            condenser_fluid,
            condenser_low_flow,
            condenser_stratified,
            evaporation,
            boiling_fluid,
            dehumidifying,
            evaporator,
            evaporator_fluid,
            wet_chilled_water,
            plate_fin,
            partly_wet_airside,
            predicted_airside,
            herringbone_airside,
            condenser_fan,
            balanced_circuits,
            microchannel,
            louvered,
            microchannel_condensing_fluid,
            microchannel_boiling_fluid,
            distributed_headers,
            same_end_headers,
        } => {
            let mut project = if same_end_headers {
                Project::illustrative_same_end_headers()
            } else if distributed_headers {
                Project::illustrative_distributed_headers()
            } else if let Some(fluid) = microchannel_boiling_fluid {
                Project::illustrative_boiling_microchannel(fluid.into())
            } else if let Some(fluid) = microchannel_condensing_fluid {
                Project::illustrative_condensing_microchannel(fluid.into())
            } else if louvered {
                Project::illustrative_louvered_microchannel()
            } else if microchannel {
                Project::illustrative_microchannel()
            } else if balanced_circuits {
                Project::illustrative_balanced_circuits()
            } else if condenser_fan {
                Project::illustrative_condenser_fan(
                    condenser_fluid.map_or(CondenserFluid::R134a, Into::into),
                    herringbone_airside,
                )
            } else if herringbone_airside {
                Project::illustrative_herringbone_airside(
                    condenser.then(|| condenser_fluid.map_or(CondenserFluid::R134a, Into::into)),
                )
            } else if condenser && predicted_airside {
                Project::illustrative_predicted_condenser(
                    condenser_fluid.map_or(CondenserFluid::R134a, Into::into),
                )
            } else if predicted_airside {
                Project::illustrative_predicted_airside(wet_chilled_water)
            } else if partly_wet_airside {
                Project::illustrative_partly_wet_airside()
            } else if plate_fin {
                Project::illustrative_wet_plate_fin()
            } else if wet_chilled_water {
                Project::illustrative_wet_chilled_water()
            } else if evaporator {
                Project::illustrative_full_evaporator(
                    evaporator_fluid.map_or(CondenserFluid::R134a, Into::into),
                )
            } else if evaporation {
                Project::illustrative_boiling(
                    boiling_fluid.map_or(CondenserFluid::R134a, Into::into),
                    dehumidifying,
                )
            } else if condenser_stratified {
                Project::illustrative_stratified_condenser()
            } else if condenser_low_flow {
                Project::illustrative_low_flow_condenser()
            } else if condenser {
                Project::illustrative_refrigerant_condenser(
                    condenser_fluid.map_or(CondenserFluid::R134a, Into::into),
                )
            } else if condensation {
                Project::illustrative_condensation()
            } else {
                Project::illustrative()
            };
            if native_coolprop {
                project.fluid.backend = FluidBackend::CoolProp;
                if project.setup.model != RatingModel::WetChilledWater
                    && !project.setup.dehumidifying
                {
                    project.air.backend = AirBackend::CoolProp;
                }
            }
            save_project(&output, &project)?;
            println!("Wrote {}", output.display());
        }
        Command::StudyExample { output } => write_json(&output, &StudySpec::illustrative())?,
        Command::Study {
            project,
            spec,
            json,
            csv,
            checkpoint,
            resume,
            workers,
            budget_mib,
            best,
            candidate,
        } => {
            let mut paths = vec![spec.as_path(), json.as_path()];
            paths.extend(
                [csv.as_deref(), checkpoint.as_deref(), best.as_deref()]
                    .into_iter()
                    .flatten(),
            );
            check_output_paths(Some(&project), &paths)?;
            let project = load_project(&project)?;
            let spec = read_json(&spec)?;
            let providers = providers_for(&project, path.as_deref())?;
            let study = Study::prepare(
                &project,
                &spec,
                providers.fluid.as_ref(),
                providers.air.as_ref(),
            )?
            .with_film_air(&IdealMoistAir);
            if let Some(model) = study.air_film_model() {
                println!("Air film calculated for each design by {}.", model.label());
            } else if project.setup.airside_model.is_prescribed() {
                println!(
                    "Air film {:.1} W/(m²·K) from the project in every design.",
                    project.setup.air_film_w_m2k
                );
            }
            let mut report = if resume {
                read_json(checkpoint.as_deref().expect("checkpoint required by CLI"))?
            } else {
                study.empty_report()
            };
            let earlier = report.result_count();
            let cancelled = AtomicBool::new(false);
            let mut progress = checkpoint.clone().map(ProgressFile::new);
            let mut warned = false;
            let ended = study.run(
                &mut report,
                &StudyControl {
                    cancelled: &cancelled,
                    workers,
                    budget_mib,
                    rated: None,
                },
                |current| {
                    let Some(file) = &mut progress else {
                        return Ok(());
                    };
                    file.save(current)?;
                    if file.problem().is_some() != warned {
                        warned = !warned;
                        match file.problem() {
                            Some(problem) => {
                                eprintln!("Warning: {problem}. The study goes on and tries again.");
                            }
                            None => eprintln!("The progress is saved again."),
                        }
                    }
                    Ok(())
                },
            );
            let unsaved = progress.and_then(|mut file| file.finish(&report).err());
            if warned && unsaved.is_none() {
                eprintln!("The progress is saved again.");
            }
            // The progress file holds every design, unless it could not be saved.
            let kept = checkpoint.filter(|_| unsaved.is_none());
            if let Err(error) = ended {
                return Err(if report.result_count() > earlier {
                    format!("{error}\n{}", keep_study(&report, &json, kept.as_deref())).into()
                } else {
                    error.into()
                });
            }
            if let Err(error) = write_json(&json, &report) {
                return Err(format!(
                    "The results cannot be written to {}: {error}\n{}",
                    json.display(),
                    keep_study(&report, &json, kept.as_deref())
                )
                .into());
            }
            if let Some(problem) = unsaved {
                eprintln!("Warning: {problem}. That file lacks the last designs.");
            }
            if let Some(path) = csv {
                write_study_csv(&path, &report)?;
            }
            println!(
                "{} of {} screened candidates feasible. {} verified recommendations.",
                report
                    .cases
                    .iter()
                    .filter(|c| c.status == Status::Feasible)
                    .count(),
                report.candidate_count,
                report.verified_front.len()
            );
            if let Some(path) = best {
                let id = candidate
                    .or_else(|| report.verified_front.first().copied())
                    .ok_or_else(|| {
                        io::Error::other("the study found no verified feasible recommendation")
                    })?;
                let verified = report.recommended_project(id)?;
                save_project(&path, &verified)?;
                println!("Saved verified case {id} to {}", path.display());
            }
        }
        Command::Inspect { project } => {
            let derived = load_project(&project)?.validate_project()?;
            println!("{}", serde_json::to_string_pretty(&derived)?);
        }
        Command::Rate {
            project,
            duty,
            entered_air_film,
            published_only,
            json,
            csv,
            html,
            xlsx,
        } => {
            let outputs: Vec<_> = [
                json.as_deref(),
                csv.as_deref(),
                html.as_deref(),
                xlsx.as_deref(),
            ]
            .into_iter()
            .flatten()
            .collect();
            check_output_paths(Some(&project), &outputs)?;
            let mut project = load_project(&project)?;
            if published_only {
                project.setup.applicability = Applicability::Published;
            }
            if let Some(duty) = duty {
                let application = Application::from(duty);
                let mode = if entered_air_film {
                    AirFilmMode::Entered
                } else {
                    AirFilmMode::Automatic
                };
                let selection = configure(&mut project, application, mode, &IdealMoistAir);
                println!("{}", application.label());
                println!("  Rating model  {}", selection.model.label());
                println!("  Air side      {}", selection.air_film.label());
                for note in &selection.notes {
                    println!("  · {note}");
                }
                if !selection.is_ready() {
                    let issues: Vec<_> = selection
                        .issues
                        .iter()
                        .map(|issue| {
                            let fixes: Vec<_> = issue.fixes.iter().map(|f| f.label()).collect();
                            if fixes.is_empty() {
                                issue.message.clone()
                            } else {
                                format!("{} Options: {}.", issue.message, fixes.join("; "))
                            }
                        })
                        .collect();
                    return Err(format!(
                        "the project cannot be rated as a {}:\n  {}",
                        application.label().to_lowercase(),
                        issues.join("\n  ")
                    )
                    .into());
                }
            }
            let providers = providers_for(&project, path.as_deref())?;
            let r = rate(
                &project,
                providers.fluid.as_ref(),
                providers.air.as_ref(),
                None,
            )?;
            if let Some(path) = json {
                write_json(&path, &r)?;
            }
            if let Some(path) = csv {
                write_segments_csv(&path, &r)?;
            }
            if let Some(path) = html {
                write_rating_html(&path, &r)?;
            }
            if let Some(path) = xlsx {
                write_rating_workbook(&path, &r)?;
            }
            println!("{}  |  {}", project.name, r.model_version);
            println!(
                "Heat to air       {:>10.3} kW",
                PowerW(r.heat_to_air_w).kw()
            );
            println!(
                "Air outlet        {:>10.3} °C",
                r.air_out.temperature_k.celsius()
            );
            println!(
                "Fluid outlet      {:>10.3} °C",
                TemperatureK(r.fluid_out.temperature_k.0).celsius()
            );
            println!(
                "Fluid Δp          {:>10.3} kPa",
                r.total_fluid_pressure_loss_pa / 1000.0
            );
            println!("Energy residual   {:>10.3e} W", r.energy_residual_w);
            println!("Momentum residual {:>10.3e} Pa", r.momentum_residual_pa);
            for (index, segment) in r.coil_segments.iter().enumerate() {
                println!(
                    "Segment {}   {:.6} kg/s   {:.6} kg/s dry air   {:.3} kW to air   {:.6} kPa abs out   {:.3} kPa loss",
                    index + 1,
                    segment.refrigerant_mass_flow_kg_s,
                    segment.dry_air_mass_flow_kg_s,
                    segment.heat_to_air_w / 1000.0,
                    segment.fluid_out.pressure_pa.kpa_absolute(),
                    segment.total_fluid_pressure_loss_pa / 1000.0
                );
            }
            if !r.coil_segments.is_empty() {
                println!("Circuit and pass lines below describe segment 1.");
            }
            if let Some(microchannel) = &r.microchannel {
                for pass in &microchannel.passes {
                    println!(
                        "Pass {}   {:.4} kPa abs   {:.2}% flow CV   {:.3e} Pa pressure spread",
                        pass.pass_index + 1,
                        pass.mixed_out.pressure_pa.kpa_absolute(),
                        pass.flow_coefficient_of_variation * 100.0,
                        pass.outlet_pressure_spread_pa
                    );
                    for tube in &pass.tubes {
                        println!(
                            "  Tube {:>3}   {:.5} g/s   {:.3} W to air",
                            tube.position + 1,
                            tube.mass_flow_kg_s * 1000.0,
                            tube.heat_to_air_w
                        );
                    }
                }
            }
            if let Some(circuits) = &r.circuits {
                println!(
                    "Circuit outlet pressure spread {:.6e} Pa",
                    circuits.outlet_pressure_spread_pa
                );
                if let Some(coupling) = &circuits.air_coupling {
                    println!(
                        "Air row interface residual {:.6e} J/kg dry air after {} sweeps",
                        coupling.maximum_interface_residual_j_kgda, coupling.sweeps
                    );
                }
                for branch in &circuits.branches {
                    println!(
                        "Circuit {}   {:.6} kg/s at {:.6} kPa abs   {:.3} kW to air{}",
                        branch.circuit_index + 1,
                        branch.mass_flow_kg_s,
                        branch.fluid_out.pressure_pa.kpa_absolute(),
                        branch.heat_to_air_w / 1000.0,
                        if branch.subcooling {
                            "   subcooling"
                        } else {
                            ""
                        }
                    );
                    if let Some(tee) = &branch.tee {
                        println!(
                            "  Y-joint: path 1 {:.6} kg/s at {:.6} kPa abs, path 2 {:.6} kg/s at {:.6} kPa abs",
                            tee.first_inlet_mass_flow_kg_s,
                            tee.first_inlet_fluid.pressure_pa.kpa_absolute(),
                            tee.second_inlet_mass_flow_kg_s,
                            tee.second_inlet_fluid.pressure_pa.kpa_absolute()
                        );
                    }
                }
                if let Some(liquid) = &circuits.liquid_header {
                    println!(
                        "Liquid header     {:.6} kPa abs   {:.4} °C   {}   after {} rating(s) of the other circuits",
                        liquid.fluid.pressure_pa.kpa_absolute(),
                        liquid.fluid.temperature_k.celsius(),
                        liquid.subcooling_k.map_or_else(
                            || "not subcooled".to_string(),
                            |k| format!("{k:.4} K subcooled")
                        ),
                        liquid.main_stage_ratings
                    );
                }
                if let Some(headers) = &circuits.headers {
                    println!(
                        "Header losses     in {:.6} kPa   out {:.6} kPa (flow-weighted)",
                        headers.inlet_header_pressure.total() / 1000.0,
                        headers.outlet_header_pressure.total() / 1000.0
                    );
                    for ends in &headers.branches {
                        let second = ends
                            .second_inlet_header_pa
                            .map(|p| format!(" and {:.6}", p / 1000.0))
                            .unwrap_or_default();
                        println!(
                            "  circuit {} leaves the inlet header at {:.6}{second} kPa abs, joins the outlet header at {:.6} kPa abs",
                            ends.circuit_index + 1,
                            ends.inlet_header_pa / 1000.0,
                            ends.outlet_header_pa / 1000.0
                        );
                    }
                }
            }
            if let Some(airside) = r.airside_performance {
                println!("Airside correlation {}", airside.correlation_version);
                println!("Air film          {:>10.3} W/(m²·K)", airside.film_w_m2k);
                println!(
                    "Airside j / f     {:>10.5} / {:.5}",
                    airside.colburn_j, airside.surface_friction_factor
                );
                if let Some(drop) = r.air_pressure_loss_pa {
                    println!("Air core static Δp {:>9.3} Pa", drop);
                }
            }
            if let (Some(airside), Some(drop)) =
                (r.louver_airside_performance, r.air_pressure_loss_pa)
            {
                println!("Airside correlation {}", airside.correlation_version);
                println!("Louver Reynolds    {:>10.1}", airside.reynolds_louver);
                println!("Air film          {:>10.3} W/(m²·K)", airside.film_w_m2k);
                println!(
                    "Fin efficiency    {:>10.3}%",
                    100.0 * airside.fin_efficiency
                );
                println!("Air core static Δp {:>9.3} Pa", drop);
            }
            if let Some(airside) = r.partly_wet_airside_performance {
                println!("Airside correlation {}", airside.correlation_version);
                println!(
                    "Air film          {:>10.3} W/(m²·K)",
                    airside.sensible_film_w_m2k
                );
                println!(
                    "Mass film         {:>10.6} kg/(m²·s)",
                    airside.mass_film_kg_m2s
                );
                println!(
                    "Bank wet area     {:>10.3}%",
                    100.0 * airside.wet_area_fraction
                );
            }
            if let Some(flow) = &r.cabinet_airflow {
                println!(
                    "Cabinet airflow        {:.6} m³/s, {} cells, {} iterations{}",
                    flow.inlet_volume_flow_m3_s,
                    flow.grid_cells,
                    flow.iterations,
                    if flow.converged { "" } else { ", not settled" }
                );
                println!(
                    "Face velocity          {:.4} m/s mean, {:.4} to {:.4} m/s, variation {:.2}%",
                    flow.mean_face_velocity_m_s,
                    flow.least_face_velocity_m_s,
                    flow.greatest_face_velocity_m_s,
                    100.0 * flow.velocity_variation
                );
                println!(
                    "Cabinet losses         {:.4} Pa coil ({}), {:.4} Pa cabinet and shroud",
                    flow.coil_pressure_loss_pa,
                    flow.coil_loss_source.label(),
                    flow.cabinet_pressure_loss_pa
                );
                for (index, fan) in flow.fans.iter().enumerate() {
                    println!(
                        "Fan {:<18} {:.6} m³/s at {:.4} Pa static",
                        index + 1,
                        fan.volume_flow_m3_s,
                        fan.static_pressure_pa
                    );
                }
            }
            if let Some(point) = r.fan_operating_point {
                println!("Fan inlet volume       {:.6} m³/s", point.volume_flow_m3_s);
                println!(
                    "Resolved dry-air mass  {:.6} kg/s",
                    point.dry_air_mass_flow_kg_s
                );
                if let Some(speed) = point.speed_rpm {
                    println!("Fan speed              {speed} rpm");
                }
                println!(
                    "{:<22} {:.6} Pa",
                    format!("Fan {} rise", point.pressure_basis.label()),
                    point.fan_pressure_rise_pa
                );
                if let (Some(power), Some(efficiency)) = (point.shaft_power_w, point.fan_efficiency)
                {
                    println!("Fan shaft power        {power:.3} W");
                    println!(
                        "{:<22} {:.3} %",
                        format!("Fan {} efficiency", point.pressure_basis.label()),
                        100.0 * efficiency
                    );
                }
                println!(
                    "Coil total loss        {:.6} Pa",
                    point.coil_total_pressure_loss_pa
                );
                println!(
                    "External total loss    {:.6} Pa",
                    point.external_total_pressure_loss_pa
                );
                println!(
                    "Fan pressure residual  {:.3e} Pa ({} ratings)",
                    point.pressure_residual_pa, point.evaluations
                );
            }
            if let Some(airside) = r.airside_condensation {
                println!(
                    "Sensible to air   {:>10.3} kW",
                    r.sensible_heat_to_air_w / 1000.0
                );
                println!(
                    "Latent to air     {:>10.3} kW",
                    r.latent_heat_to_air_w / 1000.0
                );
                println!(
                    "Fluid heat gain   {:>10.3} kW",
                    airside.coolant_heat_gain_w / 1000.0
                );
                println!(
                    "Condensate        {:>10.4} kg/h",
                    airside.transfer.condensate_kg_s * 3600.0
                );
                println!(
                    "Wet contact       {:>10.3} %",
                    airside.transfer.wet_contact_fraction * 100.0
                );
                if let Some(fin) = airside.transfer.fin {
                    println!(
                        "Wet fin area      {:>10.3} %",
                        100.0 * fin.wet_area_fraction
                    );
                    println!("Fin efficiency    {:>10.3} %", 100.0 * fin.efficiency);
                }
                println!(
                    "Moisture residual {:>10.3e} kg/s",
                    airside.moisture_residual_kg_s
                );
            }
            if let Some(volume) = r.inputs.air.volume_flow_m3_s {
                println!(
                    "Air volume flow   {:>10.5} m³/s = {:.5} kg/s dry air",
                    volume, r.inputs.air.dry_air_mass_flow_kg_s.0
                );
            }
            if let Some(c) = r.channel_airside_performance {
                println!(
                    "Air film          {:>10.3} W/(m²·K) plain-fin channel: s {:.3} mm, D_h {:.3} mm, face {:.3} m/s, channel {:.3} m/s, Re_Dh {:.0}, Nu {:.3}",
                    c.film_w_m2k,
                    1000.0 * c.clear_fin_spacing_m,
                    1000.0 * c.hydraulic_diameter_m,
                    c.face_velocity_m_s,
                    c.channel_velocity_m_s,
                    c.reynolds_hydraulic,
                    c.nusselt
                );
            } else if let Some(a) = r.airside_performance {
                println!(
                    "Air film          {:>10.3} W/(m²·K) {}: collar Re {:.0}, D_h {:.3} mm",
                    a.film_w_m2k,
                    a.correlation_version,
                    a.reynolds_collar,
                    1000.0 * a.hydraulic_diameter_m
                );
            } else if r.air_pressure_loss_pa.is_none()
                && r.partly_wet_airside_performance.is_none()
                && let Some(film) = r.mean_lane_film_w_m2k()
            {
                println!(
                    "Air film          {film:>10.3} W/(m²·K) {}, mean over the face",
                    r.inputs.setup.airside_model.label()
                );
            }
            let length: f64 = r.segments.iter().map(|s| s.length_m).sum();
            if length > 0.0 {
                let mean = r
                    .segments
                    .iter()
                    .map(|s| s.fluid_film_w_m2k * s.length_m)
                    .sum::<f64>()
                    / length;
                println!("Tube film (mean)  {mean:>10.3} W/(m²·K), length-weighted over cells");
            }
            if let Some(quality) = r.fluid_out.molar_quality {
                println!("Vapor quality out {:>10.5}", quality);
            }
            if let Some(condensed) = r.refrigerant_condensed_kg_s {
                println!(
                    "{:<17} {:>10.4} g/s",
                    format!("{} condensed", r.inputs.fluid.name),
                    1000.0 * condensed
                );
            }
            if let Some(evaporated) = r.refrigerant_evaporated_kg_s {
                println!(
                    "{:<17} {:>10.4} g/s",
                    format!("{} evaporated", r.inputs.fluid.name),
                    1000.0 * evaporated
                );
            }
            if let Some(subcooling) = r.fluid_out_subcooling_k {
                println!("Outlet subcooling {:>10.4} K", subcooling);
            }
            if let Some(superheat) = r.fluid_out_superheat_k {
                println!("Outlet superheat  {:>10.4} K", superheat);
            }
            if let Some(boundary) = r.saturated_vapor_boundary {
                println!(
                    "Saturated vapor   {:>10.4} m at {:.3} kPa abs",
                    boundary.path_distance_m,
                    boundary.pressure_pa_absolute.kpa_absolute()
                );
            }
            for boundary in &r.condenser_boundaries {
                println!(
                    "{:<23} {:>8.4} m at {:.3} kPa abs",
                    boundary.boundary.label(),
                    boundary.path_distance_m,
                    boundary.pressure_pa_absolute.kpa_absolute()
                );
            }
            for warning in &r.warnings {
                println!("• {warning}");
            }
            if !r.extrapolations.is_empty() {
                println!("Outside published correlation ranges:");
                for excursion in &r.extrapolations {
                    println!("  ! {excursion}");
                }
            }
        }
        Command::Step {
            project,
            output,
            no_bends,
            tube_extension_m,
        } => {
            check_output_paths(Some(&project), &[&output])?;
            let project = load_project_for_editing(&project)?;
            let options = CoilSolidsOptions {
                return_bends: !no_bends,
                tube_extension_m,
            };
            let s = write_step(&output, &project, options)?;
            println!(
                "Wrote {}: {} fin pack {}, {} tubes, {} return bends, {} Y-joints",
                output.display(),
                s.fin_packs,
                if s.fin_packs == 1 { "body" } else { "bodies" },
                s.tubes,
                s.return_bends,
                s.y_joints
            );
            if s.skipped_bends > 0 {
                println!(
                    "  {} return bends left out: those passes run the same way along the tubes",
                    s.skipped_bends
                );
            }
            if let Some(note) = s.clash_note() {
                println!("  ! {note}:");
                for clash in s.clashes.iter().take(MAX_CLASHES_LISTED) {
                    println!(
                        "    {} | {} ({:.1} mm)",
                        clash.parts[0],
                        clash.parts[1],
                        clash.depth_m * 1e3
                    );
                }
                if s.clashes.len() > MAX_CLASHES_LISTED {
                    println!("    and {} more", s.clashes.len() - MAX_CLASHES_LISTED);
                }
            }
        }
        Command::ImportWorkbook { workbook, output } => {
            check_output_paths(Some(&workbook), &[&output])?;
            let project = load_workbook_project(&workbook)?;
            save_project(&output, &project)?;
            println!("Restored {} to {}", project.name, output.display());
        }
        Command::Mesh { project, segments } => {
            let project = load_project(&project)?;
            let providers = providers_for(&project, path.as_deref())?;
            let points = mesh_study(
                &project,
                providers.fluid.as_ref(),
                providers.air.as_ref(),
                &segments,
            )?;
            println!("{}", serde_json::to_string_pretty(&points)?);
        }
        Command::Fluids { mixtures } => {
            let path = path.ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "provide --coolprop or THERMOCOIL_COOLPROP",
                )
            })?;
            let library = CoolProp::open(&path)?;
            let names = if mixtures {
                library.predefined_mixtures()?
            } else {
                library.fluids()?
            };
            println!("{}", names.join("\n"));
        }
        Command::Materials { database } => println!(
            "{}",
            serde_json::to_string_pretty(&Catalog::open(&database)?.list()?)?
        ),
    }
    Ok(())
}

fn experiment_destinations<'a>(
    json: &std::path::Path,
    csv: Option<&std::path::Path>,
    sources: impl IntoIterator<Item = &'a PathBuf>,
) -> Result<(), Box<dyn Error>> {
    let outputs: Vec<_> = std::iter::once(json).chain(csv).collect();
    for source in sources {
        check_output_paths(Some(source), &outputs)?;
    }
    Ok(())
}

fn save_experiment(
    report: ExperimentReport,
    json: &std::path::Path,
    csv: Option<&std::path::Path>,
) -> Result<(), Box<dyn Error>> {
    write_json(json, &report)?;
    if let Some(csv) = csv {
        write_comparisons(csv, &report)?;
    }
    Ok(())
}

/// Keeps a study that ended without its results file `json`: in its progress
/// file, if that holds every design, or else in a new file. Returns where it
/// is and the options that go on from there.
fn keep_study(study: &StudyReport, json: &Path, progress: Option<&Path>) -> String {
    let (path, options) = match progress {
        Some(path) => (path.to_path_buf(), "--resume".to_owned()),
        None => match rescue_study(json, study) {
            Ok(path) => {
                let options = format!("--checkpoint \"{}\" --resume", path.display());
                (path, options)
            }
            Err(error) => return format!("Its designs cannot be written to a file: {error}"),
        },
    };
    format!(
        "{} of {} designs are rated and kept in {}. To go on from there, repeat the command with {options}.",
        study.designs().count(),
        study.candidate_count,
        path.display()
    )
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
