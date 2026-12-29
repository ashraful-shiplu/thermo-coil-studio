mod air_line;
mod airside;
mod cabinet;
mod condensation;
mod condenser;
mod dry_fin;
mod evaporation;
mod evaporator;
mod fan;
mod flow_need;
pub mod header_distribution;
mod louver;
mod microchannel;
mod network;
mod partly_wet;
mod path;
mod port_condensation;
pub mod postprocess;
mod segments;
pub mod selection;
mod status;
pub mod study;
mod threads;
pub mod validation;
mod wet;
mod wet_fin;
mod zones;
pub use airside::{AirsidePerformance, ChannelPerformance};
pub use cabinet::{
    AirflowSection, CabinetAirflow, CabinetFanResult, CoilLossSource, Field, Slice, Streamline,
};
pub use evaporator::{EvaporatorZone, VaporBoundary};
pub use fan::FanOperatingPoint;
pub use louver::LouverPerformance;
pub use microchannel::{
    DistributedHeaderRating, HeaderStationRating, MicrochannelRating, MicrochannelTubeRating,
    PassRating,
};
pub use network::{AirCoupling, AirFaceLane, BranchRating, CircuitRating};
pub use partly_wet::PartlyWetAirsidePerformance;
use path::PathKind;
pub use port_condensation::{
    PortCondensationInput, PortCondensationOptions, PortCondensationResult, PortSectionInput,
    PortSectionResult, PortSectionSegment, PortSectionState, port_condensation,
    port_condensation_with_options, port_condensation_with_wall, port_section,
};
pub use segments::{CoilSegmentRating, SegmentBalance};
pub use status::SolverStatus;
pub use wet::{AirsideCondensation, AirsideCondensationBalance, FinPerformance};
use wet_fin::PlateFin;
pub use zones::RowZoneRating;
use zones::{RowCell, RowGrid};

use condenser::MAX_BOUNDARIES;
pub use condenser::{
    BoundaryPoint, CondenserBoundary, CondenserFrictionInput, CondenserFrictionResult,
    CondenserZone, SLOW_VAPOR_NOTE, condenser_friction,
};

use std::{
    cell::{Cell, RefCell},
    mem::size_of,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
pub use thermocoil_core::correlation::Excursion;
use thermocoil_core::{
    Error, FlowNeed, Result,
    correlation::{
        Envelope, ExcursionLog, churchill_darcy_in, grooved::GroovedBore, round_tube_nusselt_in,
    },
    geometry::RoundDerived,
    model::{
        AirBackend, AirProperties, AirState, AirsideModel, Applicability, FluidInput,
        FluidProperties, FluidState, Phase, Project, RatedGeometry, RatingModel,
    },
    positive,
    units::{EnthalpyJKg, MassFlowKgS, PressurePa, TemperatureK},
};

pub const MODEL_VERSION: &str = "dry-round-inline/3";
/// Rating note of a list of extrapolations.
const EXTRAPOLATION_WARNING: &str = "Some correlations were evaluated outside the range of their source data. The extrapolation list gives each quantity and its published range. Treat these results as unvalidated estimates.";
/// Rating note of a coil without circuits.
const SERIAL_PATH_NOTE: &str = "The fluid follows one horizontal serial path. Connectors contribute specified minor losses only.";
/// The notes of a round-tube rating whose air film is a number in the project:
/// one air state over the face, and face lanes.
const SUPPLIED_FILM_NOTES: [&str; 2] = [
    "Air film coefficient is supplied by the project. Air pressure loss is unavailable.",
    "Air film is supplied by the project for all face lanes. Air pressure loss is unavailable.",
];
/// The notes of a round-tube rating with the plain-fin channel film: one air
/// state over the face, and face lanes. `airside` tests the numbers.
const FIN_CHANNEL_NOTES: [&str; 2] = [
    "The air film treats the plain fins as continuous parallel plates with developing laminar flow, evaluated at the air inlet. It leaves out how the tubes disturb the air, so it can be too high or too low. Compared with the Wang et al. (2000) correlation on 80 illustrative coils with staggered tubes and fins 1.3 to 2.6 mm apart, it mostly gave more heat below 2 m/s face velocity, by up to 23%, and less above 2.5 m/s, by up to 38%. On four-row coils with fins 3.8 to 8.7 mm apart, it gave less heat from 0.8 m/s on, by up to 57%. Air pressure loss is unavailable.",
    "Each face lane's air film treats the plain fins as continuous parallel plates with developing laminar flow, at the lane's inlet state and face velocity. It leaves out how the tubes disturb the air, so it can be too high or too low. Compared with the Wang et al. (2000) correlation on 80 illustrative coils with staggered tubes and fins 1.3 to 2.6 mm apart, it mostly gave more heat below 2 m/s face velocity, by up to 23%, and less above 2.5 m/s, by up to 38%. On four-row coils with fins 3.8 to 8.7 mm apart, it gave less heat from 0.8 m/s on, by up to 57%. Air pressure loss is unavailable.",
];
/// Rating note of a bent round-tube coil.
const BENT_COIL_WARNING: &str = "Bent coil: each tube row follows its own developed length through the bends, between the fins of the flat coil. The mid-depth line keeps the finned length. A cell's air film is that of its face lane, without the radial change in face velocity across the depth of a bend.";
/// Rating note of bends that pass a different air mass flux.
const BEND_AIR_WARNING: &str = "Bend air flow factors scale the face mass flux over each bend arc. The total airflow is unchanged, so the straight faces carry the difference.";
/// Rating note of a refrigerant pressure drop that uses up most of the
/// condensing temperature difference.
const CONDENSING_DROP_WARNING: &str = "Refrigerant pressure drop lowers the condensing (dew) temperature by more than half of its inlet difference to the air, so capacity falls steeply as the flow per circuit rises. Compare the inlet and outlet dew temperatures and each circuit's mass flux: more or shorter parallel circuits lower the drop. The entered mass flow is the total supply, split among the circuits; the inlet pressure is held fixed, so no compressor head rise is modeled.";
/// Rating note of a refrigerant pressure drop that carries the condensing
/// temperature down to the air temperature.
const CONDENSING_COLLAPSE_WARNING: &str = "At the refrigerant outlet pressure the dew temperature is at or below the inlet air temperature: the pressure drop has used up the whole condensing temperature difference, so the downstream tubes condense little or nothing. Compare each circuit's mass flux: more or shorter parallel circuits lower the drop. The entered mass flow is the total supply, split among the circuits; the inlet pressure is held fixed, so no compressor head rise is modeled.";
/// Share of the inlet condensing temperature difference that the pressure
/// drop may use before the rating notes it.
const CONDENSING_DROP_NOTE_SHARE: f64 = 0.5;
const Q_ABS_TOL_W: f64 = 1e-6;
const PRESSURE_ABS_TOL_PA: f64 = 1e-3;
const DRY_SERIAL_PRESSURE_ABS_TOL_PA: f64 = 1e-6;
const REL_TOL: f64 = 1e-8;
/// Relative resolution of a cell's enthalpy flow. Native P–H flashes return
/// enthalpy to about 1e-10 relative, but the heat balance compares nearby
/// states, so their errors largely cancel.
const HEAT_RESOLUTION: f64 = 1e-13;
/// Relative resolution of a cell's absolute pressure. The acceleration term
/// multiplies density round-off by the mass flux squared.
const PRESSURE_RESOLUTION: f64 = 1e-11;

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize)]
pub struct PressureLoss {
    pub friction_pa: f64,
    pub bends_pa: f64,
    pub acceleration_pa: f64,
}

impl PressureLoss {
    pub fn total(self) -> f64 {
        self.friction_pa + self.bends_pa + self.acceleration_pa
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Segment {
    pub row: u32,
    pub position: u32,
    pub axial_index: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub circuit_index: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub microchannel_pass: Option<u32>,
    /// The cell lies on a circuit's second inlet path, before its tee.
    /// Its path distance is measured from the second inlet.
    #[serde(default, skip_serializing_if = "is_false")]
    pub second_inlet: bool,
    /// The coil segment: 0, or 1 for the second segment of a two-segment coil.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub coil_segment: u32,
    pub path_distance_m: f64,
    pub length_m: f64,
    pub condenser_zone: Option<CondenserZone>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evaporator_zone: Option<EvaporatorZone>,
    pub heat_to_air_w: f64,
    pub fluid_out: FluidState,
    pub air_out: AirState,
    pub fluid_film_w_m2k: f64,
    pub air_film_w_m2k: f64,
    pub reynolds: f64,
    pub prandtl: f64,
    pub nusselt: f64,
    pub darcy_friction: Option<f64>,
    pub fin_efficiency: f64,
    pub tube_surface_k: f64,
    pub ua_w_k: f64,
    pub pressure: PressureLoss,
    pub fluid_inventory_kg: f64,
    pub iterations: u32,
    pub momentum_residual_pa: f64,
    pub thermal_residual_w: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub airside_condensation: Option<AirsideCondensation>,
}

/// A rating reads back from its JSON, so a saved project keeps its results.
#[derive(Debug, Serialize, Deserialize)]
pub struct Rating {
    #[serde(deserialize_with = "thermocoil_core::persist::text")]
    pub model_version: thermocoil_core::persist::Text,
    #[serde(deserialize_with = "thermocoil_core::persist::text")]
    pub software_version: thermocoil_core::persist::Text,
    pub fluid_provider_version: String,
    pub air_provider_version: String,
    pub inputs: Project,
    pub geometry: RatedGeometry,
    pub fluid_in: FluidState,
    pub fluid_out: FluidState,
    pub air_in: AirState,
    pub air_out: AirState,
    pub heat_to_air_w: f64,
    pub sensible_heat_to_air_w: f64,
    pub latent_heat_to_air_w: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub airside_condensation: Option<AirsideCondensationBalance>,
    pub straight_tube_inventory_kg: f64,
    pub refrigerant_condensed_kg_s: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refrigerant_evaporated_kg_s: Option<f64>,
    pub fluid_out_subcooling_k: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fluid_out_superheat_k: Option<f64>,
    pub condenser_boundaries: Vec<BoundaryPoint>,
    /// Condenser dew temperatures at the inlet and outlet pressures.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub condensing: Option<CondensingTemperatures>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saturated_vapor_boundary: Option<VaporBoundary>,
    pub face_velocity_m_s: f64,
    pub ua_w_k: f64,
    pub pressure: PressureLoss,
    pub total_fluid_pressure_loss_pa: f64,
    pub energy_residual_w: f64,
    pub relative_energy_residual: Option<f64>,
    pub momentum_residual_pa: f64,
    pub air_pressure_loss_pa: Option<f64>,
    /// Dry surface sensible conductance divided by total external area.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dry_effective_air_film_w_m2k: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub airside_performance: Option<AirsidePerformance>,
    /// The plain-fin channel air film, when that model sets the film.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel_airside_performance: Option<ChannelPerformance>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub louver_airside_performance: Option<LouverPerformance>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub partly_wet_airside_performance: Option<PartlyWetAirsidePerformance>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fan_operating_point: Option<FanOperatingPoint>,
    /// The calculated airflow in the cabinet, when the project has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cabinet_airflow: Option<CabinetAirflow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub circuits: Option<CircuitRating>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub microchannel: Option<MicrochannelRating>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub air_face_lanes: Vec<AirFaceLane>,
    /// The stretches of a round-tube coil between its row ends, when its tube
    /// rows end at different places.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub row_zones: Vec<RowZoneRating>,
    #[serde(deserialize_with = "thermocoil_core::persist::texts")]
    pub warnings: Vec<&'static str>,
    /// Correlations evaluated outside the range of their source data.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extrapolations: Vec<Excursion>,
    /// Both segments of a two-segment coil, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub coil_segments: Vec<CoilSegmentRating>,
    /// How closely a pressure-balanced two-segment split met its outlet
    /// pressures. `None` for one segment and for an equal split.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub segment_balance: Option<SegmentBalance>,
    pub segments: Vec<Segment>,
    /// The smooth condensing path that comes closest to the lowest refrigerant
    /// flow of its film correlation, or furthest below it. [`rate`] returns no
    /// rating with a path below it.
    #[serde(skip)]
    flow_need: Option<FlowNeed>,
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

/// Refrigerant dew temperatures at the condenser inlet and outlet pressures.
/// The refrigerant pressure drop lowers the condensing temperature, and with
/// it the temperature difference that drives heat to the air.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct CondensingTemperatures {
    pub inlet_dew_temperature_k: f64,
    /// At the mixed outlet pressure.
    pub outlet_dew_temperature_k: f64,
    /// Inlet dew temperature less the inlet air dry bulb.
    pub inlet_temperature_difference_k: f64,
    /// Fraction of the inlet difference taken by the pressure drop.
    pub pressure_drop_share: f64,
}

impl Rating {
    pub fn dry_air_mass_flow_kg_s(&self) -> f64 {
        self.fan_operating_point
            .map_or(self.inputs.air.dry_air_mass_flow_kg_s.0, |p| {
                p.dry_air_mass_flow_kg_s
            })
    }

    pub fn inlet_air_volume_flow_m3_s(&self) -> f64 {
        if let Some(point) = self.fan_operating_point {
            return point.volume_flow_m3_s;
        }
        if !self.coil_segments.is_empty() {
            return self
                .coil_segments
                .iter()
                .map(|segment| segment.face_velocity_m_s * segment.frontal_area_m2)
                .sum();
        }
        self.face_velocity_m_s * self.frontal_area_m2()
    }

    /// Calculated air film of the face lanes, weighted by their dry-air flow.
    /// `None` without face lanes or with an entered film.
    pub fn mean_lane_film_w_m2k(&self) -> Option<f64> {
        let mean = |value: fn(&AirFaceLane) -> f64| {
            self.air_face_lanes
                .iter()
                .map(|lane| lane.dry_air_mass_flow_kg_s * value(lane))
                .sum::<f64>()
        };
        let mass = mean(|_| 1.0);
        (mass > 0.0 && !self.inputs.setup.airside_model.is_prescribed())
            .then(|| mean(|lane| lane.air_film_w_m2k) / mass)
    }

    /// The stretches between two row ends, where tube rows end at different
    /// places. In a coil of two segments each comes with its segment, 1 or 2.
    pub fn row_stretches(&self) -> Vec<(Option<u32>, &RowZoneRating)> {
        let second = self.coil_segments.get(1);
        let first = self.row_zones.iter().map(|zone| (second.map(|_| 1), zone));
        let others = second.into_iter().flat_map(|segment| &segment.row_zones);
        first.chain(others.map(|zone| (Some(2), zone))).collect()
    }

    /// Frontal area of the rated core, of segment 1 in a two-segment coil.
    pub fn frontal_area_m2(&self) -> f64 {
        match self.geometry {
            RatedGeometry::Round(geometry) => geometry.frontal_area_m2,
            RatedGeometry::Microchannel(geometry) => geometry.frontal_area_m2,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Progress {
    pub complete: usize,
    pub total: usize,
    /// The circuit flow-balancing trial being rated, from 1. Zero for the
    /// recorded rating and for models without circuit balancing.
    pub trial: u32,
}

#[derive(Clone, Copy)]
pub struct Control<'a> {
    pub cancelled: &'a AtomicBool,
    pub progress: &'a dyn Fn(Progress),
}

/// Per-cell inputs and scratch state. Parallel circuit groups each march with
/// their own clone.
#[derive(Clone)]
struct CellModel<'a> {
    project: &'a Project,
    fluid: &'a dyn FluidProperties,
    air: &'a dyn AirProperties,
    cell_dx: f64,
    cell_count: usize,
    /// Inside diameter, at the groove roots of a grooved tube. Hydraulic
    /// diameter of a rectangular port.
    diameter: f64,
    /// The bore of an inner-grooved round tube.
    grooves: Option<GroovedBore>,
    rectangular: Option<microchannel::RectangularTransport>,
    mass_flux: f64,
    fluid_mass: f64,
    air_mass: f64,
    internal_area: f64,
    volume: f64,
    air_conductance: f64,
    air_film: f64,
    tube_resistance: f64,
    fin_efficiency: f64,
    plate_fin: Option<PlateFin>,
    characterized_wet_mass_conductance: Option<f64>,
    warnings: Vec<&'static str>,
    /// Loss coefficient of the connector upstream of a cell flagged with a bend.
    bend_k: f64,
    /// Published-range excursions of accepted correlation evaluations.
    excursions: RefCell<ExcursionLog>,
    /// Refrigerant heat loss (W) and straight-tube pressure loss (Pa) of this
    /// cell in the sweep before, where its iteration starts.
    seed: Cell<Option<[f64; 2]>>,
    /// The circuit rated now, and whether on the second path to its Y-joint.
    /// Absent for one serial path.
    path: Option<(u32, bool)>,
    /// The largest need for refrigerant flow of the condensing tubes rated.
    flow_need: Cell<Option<FlowNeed>>,
    /// The plain-fin channel film evaluation, when it sets the air film.
    channel_airside: Option<ChannelPerformance>,
    /// The cells of a round-tube coil, row by row.
    rows: Arc<RowGrid>,
    /// The cell terms that `rows` changes.
    nominal: CellNominal,
}

/// The mean cell of a coil: that of every row on a flat coil with rows of one
/// length. A bend lengthens or shortens a row's tube between the same fins, so
/// it scales the tube terms and adds or removes bare tube area, while the fin
/// area stays. A row of its own length has cells with their own fin area too.
#[derive(Clone, Copy, Default)]
struct CellNominal {
    dx: f64,
    internal_area: f64,
    volume: f64,
    tube_resistance: f64,
    tube_area: f64,
    fin_area: f64,
    /// Bare outside tube area per metre of tube.
    perimeter: f64,
    air_conductance: f64,
    wet_mass_conductance: Option<f64>,
}

impl CellNominal {
    fn cell(&self) -> RowCell {
        RowCell {
            scale: 1.0,
            tube_area: self.tube_area,
            fin_area: self.fin_area,
            weight: 1.0,
            fin_weight: 1.0,
        }
    }
}

impl CellModel<'_> {
    /// Sets the terms of axial cell `axial` of `row`, where the cells of the
    /// coil differ, and returns them.
    fn set_row_cell(&mut self, row: u32, axial: u32) -> RowCell {
        let Some(cell) = self.rows.cell(row, axial) else {
            return self.nominal.cell();
        };
        self.apply_cell(cell);
        cell
    }

    fn apply_cell(&mut self, cell: RowCell) {
        let n = self.nominal;
        self.cell_dx = n.dx * cell.scale;
        self.internal_area = n.internal_area * cell.scale;
        self.volume = n.volume * cell.scale;
        self.tube_resistance = n.tube_resistance / cell.scale;
        let eta = self.fin_efficiency;
        self.air_conductance = n.air_conductance * (cell.tube_area + eta * cell.fin_area)
            / (n.tube_area + eta * n.fin_area);
        if let Some(fin) = self.plate_fin.as_mut() {
            fin.set_areas(cell.tube_area, cell.fin_area);
        }
        self.characterized_wet_mass_conductance = n
            .wet_mass_conductance
            .map(|k| k * (cell.tube_area + cell.fin_area) / (n.tube_area + n.fin_area));
    }

    /// The correlation envelope for accepted states.
    fn envelope(&self) -> Envelope<'_> {
        match self.project.setup.applicability {
            Applicability::Published => Envelope::STRICT,
            Applicability::Extended => Envelope::recording(&self.excursions),
        }
    }

    fn extrapolations(&self) -> Vec<Excursion> {
        self.excursions.borrow().entries().to_vec()
    }

    /// Absolute heat (W) and pressure (Pa) tolerances of one cell's fixed
    /// point. The cells share a 10 µW and 10 mPa whole-coil allowance, so
    /// refinement does not enlarge the accepted cumulative imbalance. The
    /// share never falls below `HEAT_RESOLUTION` of the cell's own enthalpy
    /// flow or `PRESSURE_RESOLUTION` of its absolute pressure. Below that, property round-off and
    /// floating-point cancellation set the residual, and a finer mesh would
    /// only make the fixed point unreachable.
    fn cell_tolerances(&self, enthalpy_flow_w: f64, pressure_pa: f64) -> (f64, f64) {
        let cells = self.cell_count as f64;
        (
            (1e-5 / cells).max(HEAT_RESOLUTION * enthalpy_flow_w.abs()),
            (0.01 / cells).max(PRESSURE_RESOLUTION * pressure_pa.abs()),
        )
    }

    /// Dry sensible conductance of the air side of a cell with this bare tube
    /// area.
    fn dry_conductance(&self, tube_area: f64) -> f64 {
        self.plate_fin.as_ref().map_or_else(
            || {
                if self.project.setup.model == RatingModel::WetChilledWater
                    && self.characterized_wet_mass_conductance.is_none()
                {
                    self.air_film * tube_area
                } else {
                    self.air_conductance
                }
            },
            PlateFin::dry_conductance,
        )
    }

    fn dry_effective_air_film(&self, geometry: RoundDerived) -> f64 {
        let conductance = self.dry_conductance(geometry.primary_area_m2 / self.cell_count as f64);
        conductance * self.cell_count as f64
            / (geometry.primary_area_m2 + geometry.secondary_area_m2)
    }
}

pub fn crossflow_effectiveness(ntu: f64, capacity_ratio: f64) -> f64 {
    if ntu == 0.0 {
        return 0.0;
    }
    let exponent = capacity_ratio * ntu.powf(0.78);
    let factor = if exponent == 0.0 {
        1.0
    } else {
        -(-exponent).exp_m1() / exponent
    };
    -(-ntu * factor).exp_m1()
}

/// A condenser rejects heat to the air, so the refrigerant can condense only
/// where its dew temperature at the inlet pressure exceeds the inlet air
/// temperature. A lower dew temperature usually means a gauge or default
/// pressure was entered instead of the absolute condensing pressure.
fn condensation_possible(
    fluid: &dyn FluidProperties,
    kind: thermocoil_core::model::CondenserFluid,
    pressure: PressurePa,
    project: &Project,
) -> Result<()> {
    let dew = condenser::saturation_in(fluid, kind, pressure, Envelope::QUIET)?.dew_temperature_k;
    let air = project.air.dry_bulb_k;
    if dew.0 > air.0 {
        return Ok(());
    }
    Err(Error::Unsupported(format!(
        "{} at the {:.1} kPa absolute inlet pressure has a dew point of {:.1} °C, not above the {:.1} °C inlet air, so no refrigerant can condense on this coil. Enter the absolute condensing pressure, whose saturation temperature must exceed the air temperature.",
        kind.name(),
        pressure.0 / 1000.0,
        dew.celsius(),
        air.celsius()
    )))
}

fn ensure_single_phase(state: FluidState, inlet_phase: Phase) -> Result<FluidState> {
    if !matches!(state.phase, Phase::Liquid | Phase::Gas) || state.phase != inlet_phase {
        return Err(Error::Unsupported(format!(
            "dry single-phase rating cannot continue from {inlet_phase:?} into {:?}",
            state.phase
        )));
    }
    positive("local fluid density", state.density_kg_m3)?;
    Ok(state)
}

fn close(residual: f64, current: f64, absolute: f64) -> bool {
    residual.abs() <= absolute + REL_TOL * current.abs()
}

/// Undamped cell iterations before a coupled heat and pressure iteration
/// returns to fixed damping.
const SECANT_ITERATIONS: u32 = 12;

/// Slope of a cell heat residual through the last two trials. The heat a cell
/// transfers hardly depends on its own trial value, so the slope is near one.
/// The bounds keep a pressure change between trials from distorting the step.
fn secant_slope(last: &mut Option<(f64, f64)>, heat: f64, residual: f64) -> f64 {
    let slope = last.map_or(1.0, |(h, r)| (residual - r) / (heat - h));
    *last = Some((heat, residual));
    if slope.is_finite() {
        slope.clamp(0.6, 8.0)
    } else {
        1.0
    }
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn midpoint(a: f64, b: f64) -> f64 {
    a + (b - a) * 0.5
}

fn round_wall_log(outer: f64, inner: f64) -> f64 {
    let relative_wall = (outer - inner) / inner;
    if relative_wall.is_finite() {
        relative_wall.ln_1p()
    } else {
        outer.ln() - inner.ln()
    }
}

fn specific_volume_change(inlet_density: f64, outlet_density: f64) -> f64 {
    // Subtract densities before dividing so near-equal specific volumes retain
    // their change. The two divisions also avoid overflowing a density product.
    ((inlet_density - outlet_density) / inlet_density.max(outlet_density))
        / inlet_density.min(outlet_density)
}

fn tube_surface_temperature(
    air_bulk_k: f64,
    fluid_bulk_k: f64,
    air_resistance_fraction: f64,
) -> f64 {
    air_bulk_k + (fluid_bulk_k - air_bulk_k) * air_resistance_fraction
}

fn verify_dry_surface(air: AirState, surface_bound_k: f64) -> Result<()> {
    if !surface_bound_k.is_finite() || surface_bound_k <= 0.0 {
        return Err(Error::Numerical(
            "nonphysical dry-surface temperature bound".into(),
        ));
    }
    if !air.humidity_ratio_kg_kgda.is_finite() || air.humidity_ratio_kg_kgda < 0.0 {
        return Err(Error::Property(
            "nonphysical local air humidity ratio".into(),
        ));
    }
    if let Some(dew) = air.dew_point_k {
        if !dew.0.is_finite() || dew.0 <= 0.0 {
            return Err(Error::Property(
                "nonphysical dew point from the air provider".into(),
            ));
        }
        if surface_bound_k <= dew.0 + 0.05 {
            return Err(Error::Unsupported(
                "local dry-surface check reached the air dew point. A wet-coil model is required"
                    .into(),
            ));
        }
    } else if air.humidity_ratio_kg_kgda > 0.0 {
        return Err(Error::Unsupported(
            "the air provider could not determine a dew point for moist air".into(),
        ));
    }
    Ok(())
}

impl CellModel<'_> {
    fn refrigerant_ph(&self, name: &str, pressure: PressurePa, h: f64) -> Result<FluidState> {
        let mut state = self.fluid.flash(
            name,
            FluidInput::Ph {
                pressure_pa: pressure,
                enthalpy_j_kg: EnthalpyJKg(h),
            },
        )?;
        if state.pressure_pa != pressure
            || !state.enthalpy_j_kg.0.is_finite()
            || (state.enthalpy_j_kg.0 - h).abs() > 1e-7_f64.max(h.abs() * 1e-10)
        {
            return Err(Error::Property(format!(
                "{name} P–H flash did not preserve its input coordinates"
            )));
        }
        state.enthalpy_j_kg = EnthalpyJKg(h);
        Ok(state)
    }

    fn outlet_fluid(&self, p: f64, h: f64, phase: Phase) -> Result<FluidState> {
        if !p.is_finite() || p <= 0.0 {
            return Err(Error::Numerical(
                "calculated nonpositive absolute fluid pressure".into(),
            ));
        }
        let mut state = ensure_single_phase(
            self.fluid.flash(
                &self.project.fluid.name,
                FluidInput::Ph {
                    pressure_pa: PressurePa(p),
                    enthalpy_j_kg: EnthalpyJKg(h),
                },
            )?,
            phase,
        )?;
        if state.pressure_pa != PressurePa(p)
            || !state.enthalpy_j_kg.0.is_finite()
            || (state.enthalpy_j_kg.0 - h).abs() > 1e-7_f64.max(h.abs() * 1e-10)
        {
            return Err(Error::Property(
                "single-phase P–H flash did not preserve its input coordinates".into(),
            ));
        }
        positive("local fluid temperature", state.temperature_k.0)?;
        state.enthalpy_j_kg = EnthalpyJKg(h);
        Ok(state)
    }

    /// Nusselt number and Darcy factor of single-phase flow in a plain or
    /// inner-grooved round tube, on the inside diameter and the inside area.
    fn round_tube_flow(&self, reynolds: f64, prandtl: f64) -> Result<(f64, f64)> {
        let envelope = self.envelope();
        if let Some(bore) = &self.grooves {
            let flow = bore.single_phase_in(reynolds, prandtl, envelope)?;
            return Ok((flow.nusselt, flow.darcy));
        }
        Ok((
            round_tube_nusselt_in(reynolds, prandtl, envelope)?,
            churchill_darcy_in(
                reynolds,
                self.project.geometry.roughness_m.0 / self.diameter,
                envelope,
            )?,
        ))
    }

    fn single_phase_film(&self, fluid: FluidState) -> Result<SinglePhaseFilm> {
        let transport = fluid
            .transport
            .ok_or_else(|| Error::Property("missing single-phase transport properties".into()))?;
        positive("fluid specific heat", transport.cp_j_kgk)?;
        let reynolds = self.mass_flux * self.diameter / transport.viscosity_pa_s;
        let prandtl = transport.prandtl();
        let (nusselt, darcy) = if let Some(rectangular) = self.rectangular {
            rectangular.evaluate(reynolds, prandtl, transport.conductivity_w_mk)?
        } else {
            self.round_tube_flow(reynolds, prandtl)?
        };
        let coefficient = nusselt * transport.conductivity_w_mk / self.diameter;
        positive("tube-side film coefficient", coefficient)?;
        Ok(SinglePhaseFilm {
            coefficient,
            cp: transport.cp_j_kgk,
            reynolds,
            prandtl,
            nusselt,
            darcy,
        })
    }

    fn rate_cell(&self, fluid_in: FluidState, air_in: AirState, bend: bool) -> Result<CellRating> {
        let k = if bend { self.bend_k } else { 0.0 };
        self.rate_cell_with_connector(fluid_in, air_in, k, DRY_SERIAL_PRESSURE_ABS_TOL_PA)
    }

    fn rate_cell_with_connector(
        &self,
        fluid_in: FluidState,
        air_in: AirState,
        connector_k: f64,
        pressure_tolerance: f64,
    ) -> Result<CellRating> {
        let setup = &self.project.setup;
        let mass = self.fluid_mass;
        let pin = fluid_in.pressure_pa.0;
        let hin = fluid_in.enthalpy_j_kg.0;
        let p_air = air_in.pressure_pa;
        let w = air_in.humidity_ratio_kg_kgda;
        let bend_loss = connector_k * self.mass_flux.powi(2) / (2.0 * fluid_in.density_kg_m3);
        let mut q = 0.0;
        let mut dp = bend_loss;
        for iteration in 1..=setup.iteration_limit {
            let fluid_out = self.outlet_fluid(pin - dp, hin - q / mass, fluid_in.phase)?;
            // The bend is upstream of the straight segment. Its loss is applied at the inlet.
            let fluid_mid = self.outlet_fluid(
                midpoint(pin - bend_loss, pin - dp),
                hin - q / (2.0 * mass),
                fluid_in.phase,
            )?;
            // Iterates need only the bulk thermal properties. Check the
            // accepted outlet and surface before admitting a dry cell.
            let air_mid = self.air.thermal_at_enthalpy(
                p_air,
                air_in.enthalpy_j_kgda + q / (2.0 * self.air_mass),
                w,
            )?;
            let film = self.single_phase_film(fluid_mid)?;
            positive("air specific heat", air_mid.cp_j_kgda_k)?;
            let air_resistance = self.air_conductance.recip();
            let ua = (air_resistance
                + self.tube_resistance
                + (film.coefficient * self.internal_area).recip())
            .recip();
            let fluid_capacity = mass * film.cp;
            let air_capacity = self.air_mass * air_mid.cp_j_kgda_k;
            let c_min = fluid_capacity.min(air_capacity);
            let c_max = fluid_capacity.max(air_capacity);
            let proposed_heat = crossflow_effectiveness(ua / c_min, c_min / c_max)
                * c_min
                * (fluid_in.temperature_k.0 - air_in.temperature_k.0);
            let pressure = PressureLoss {
                friction_pa: film.darcy * self.cell_dx / self.diameter * self.mass_flux.powi(2)
                    / (2.0 * fluid_mid.density_kg_m3),
                bends_pa: bend_loss,
                acceleration_pa: self.mass_flux.powi(2)
                    * specific_volume_change(fluid_in.density_kg_m3, fluid_out.density_kg_m3),
            };
            let momentum_residual = dp - pressure.total();
            let thermal_residual = q - proposed_heat;
            if !momentum_residual.is_finite() || !thermal_residual.is_finite() {
                return Err(Error::Numerical("non-finite cell residual".into()));
            }
            if close(momentum_residual, dp, pressure_tolerance)
                && close(thermal_residual, q, Q_ABS_TOL_W)
            {
                let air_out =
                    self.air
                        .at_enthalpy(p_air, air_in.enthalpy_j_kgda + q / self.air_mass, w)?;
                // The coldest end values form a conservative film-network bound for a dry rating.
                let cold_air = air_in.temperature_k.0.min(air_out.temperature_k.0);
                let cold_fluid = fluid_in
                    .temperature_k
                    .0
                    .min(fluid_out.temperature_k.0)
                    .min(fluid_mid.temperature_k.0);
                let air_resistance_fraction = ua * air_resistance;
                let lower_surface_bound =
                    tube_surface_temperature(cold_air, cold_fluid, air_resistance_fraction);
                verify_dry_surface(air_in, lower_surface_bound)?;
                return Ok(CellRating {
                    fluid_out,
                    air_out,
                    q,
                    ua,
                    pressure,
                    h_i: film.coefficient,
                    reynolds: film.reynolds,
                    prandtl: film.prandtl,
                    nusselt: film.nusselt,
                    friction: Some(film.darcy),
                    tube_surface_k: tube_surface_temperature(
                        air_mid.temperature_k.0,
                        fluid_mid.temperature_k.0,
                        air_resistance_fraction,
                    ),
                    inventory: fluid_mid.density_kg_m3 * self.volume,
                    iteration,
                    momentum_residual,
                    thermal_residual,
                    airside_condensation: None,
                });
            }
            // Local properties are usually weak functions of q and dp. Damping reduces overshoot
            // for stronger feedback and the residual gate makes a failed iteration explicit.
            let relaxation = if iteration <= 4 { 0.85 } else { 0.60 };
            q -= relaxation * thermal_residual;
            dp -= relaxation * momentum_residual;
        }
        Err(Error::Numerical(format!(
            "cell did not converge within {} iterations",
            setup.iteration_limit
        )))
    }
}

struct RatedSpan {
    pub cell: CellRating,
    pub fraction: f64,
    pub zone: Option<CondenserZone>,
    pub boundary: Option<CondenserBoundary>,
    pub evaporator_zone: Option<EvaporatorZone>,
    pub vapor_boundary: bool,
}

struct SinglePhaseFilm {
    coefficient: f64,
    cp: f64,
    reynolds: f64,
    prandtl: f64,
    nusselt: f64,
    darcy: f64,
}

struct CellRating {
    fluid_out: FluidState,
    air_out: AirState,
    q: f64,
    ua: f64,
    pressure: PressureLoss,
    h_i: f64,
    reynolds: f64,
    prandtl: f64,
    nusselt: f64,
    friction: Option<f64>,
    tube_surface_k: f64,
    inventory: f64,
    iteration: u32,
    momentum_residual: f64,
    thermal_residual: f64,
    airside_condensation: Option<AirsideCondensation>,
}

fn allocate<T>(count: usize) -> Result<Vec<T>> {
    let mut values = Vec::new();
    values
        .try_reserve_exact(count)
        .map_err(|error| Error::Numerical(format!("cannot allocate mesh storage: {error}")))?;
    Ok(values)
}

fn mesh_storage(
    project: &Project,
    derived: RoundDerived,
    segments: u32,
) -> Result<(usize, usize, usize)> {
    let columns = (project.geometry.tubes_per_row as usize)
        .checked_mul(segments as usize)
        .ok_or_else(|| Error::Input("mesh size exceeds the addressable range".into()))?;
    let count = zones::cell_count(project, derived, segments)?;
    let legs = usize::try_from(derived.tube_legs)
        .map_err(|_| Error::Input("mesh size exceeds the addressable range".into()))?;
    let maximum_segments = max_segments(project, count)?;
    let fin_bytes = if (project.setup.model == RatingModel::WetChilledWater
        || project.setup.dehumidifying)
        && project.geometry.fin.is_some()
    {
        size_of::<PlateFin>()
    } else {
        0
    };
    let bytes = maximum_segments
        .checked_mul(size_of::<Segment>())
        .and_then(|b| b.checked_add(columns.checked_mul(size_of::<AirState>())?))
        .and_then(|bytes| bytes.checked_add(fin_bytes))
        .and_then(|bytes| bytes.checked_add(network::storage_bytes(project, columns, legs)?))
        .ok_or_else(|| Error::Input("mesh storage estimate overflow".into()))?;
    if bytes as u64 > mesh_budget(project) {
        return Err(Error::Input(format!(
            "mesh requires approximately {:.1} MiB, over the {} MiB result budget",
            bytes as f64 / 1_048_576.0,
            project.setup.result_budget_mb
        )));
    }
    Ok((count, columns, bytes))
}

fn max_segments(project: &Project, nominal: usize) -> Result<usize> {
    nominal
        .checked_add(
            if project.setup.model == RatingModel::DryR134aStratifiedCondenser {
                1
            } else if project.setup.model.condenser_fluid().is_some() {
                MAX_BOUNDARIES
            } else if project.setup.model == RatingModel::DryR134aEvaporator
                && project.geometry.grooves.is_none()
            {
                1
            } else if project.setup.model.evaporator_fluid().is_some() {
                2
            } else {
                0
            },
        )
        .ok_or_else(|| Error::Input("rating mesh storage estimate overflow".into()))
}

fn mesh_budget(project: &Project) -> u64 {
    u64::from(project.setup.result_budget_mb) * 1024 * 1024
}

fn mesh_batch_size(budget: u64, largest_mesh: usize, workers: usize) -> usize {
    (budget / largest_mesh as u64).min(workers as u64) as usize
}

/// Result storage of one rating (bytes). A coil of two segments keeps the
/// cells of both, so `geometry` then stands for segment 1 only and each
/// segment is counted with its own core.
fn rating_storage(project: &Project, geometry: RatedGeometry, mesh: u32) -> Result<usize> {
    if project.second_segment.is_some() {
        let mut total = 0_usize;
        for index in 0..2 {
            let part = project.segment_project(index)?;
            let geometry = part.validate_run()?;
            total = total
                .checked_add(rating_storage(&part, geometry, mesh)?)
                .ok_or_else(|| Error::Input("mesh size exceeds the addressable range".into()))?;
        }
        return Ok(total);
    }
    match geometry {
        RatedGeometry::Round(d) => Ok(mesh_storage(project, d, mesh)?.2),
        RatedGeometry::Microchannel(d) => Ok(microchannel::storage(project, d, mesh)?.2),
    }
}

/// Rates a coil. A condenser of smooth tubes that is refused for too little
/// refrigerant flow is rated again at higher flows, so that the refusal names
/// one at which it rates.
pub fn rate(
    project: &Project,
    fluid: &dyn FluidProperties,
    air: &dyn AirProperties,
    control: Option<Control<'_>>,
) -> Result<Rating> {
    rate_line(project, fluid, air, control, true)
}

/// [`rate`] for one of many designs or test points. A refusal for too little
/// refrigerant flow names the path that needs more, without rating the coil
/// again.
pub(crate) fn rate_once(
    project: &Project,
    fluid: &dyn FluidProperties,
    air: &dyn AirProperties,
    control: Option<Control<'_>>,
) -> Result<Rating> {
    rate_line(project, fluid, air, control, false)
}

fn rate_line(
    project: &Project,
    fluid: &dyn FluidProperties,
    air: &dyn AirProperties,
    control: Option<Control<'_>>,
    find_flow: bool,
) -> Result<Rating> {
    // A slow, serialized humid-air provider is tabulated along the inlet line
    // of constant pressure and humidity ratio, which every dry cell follows.
    let line;
    let air: &dyn AirProperties = match (air.provider_id(), project.air.backend) {
        (AirBackend::CoolProp, AirBackend::CoolProp) => match air.at_temperature(
            project.air.pressure_pa,
            project.air.dry_bulb_k,
            project.air.humidity,
        ) {
            Ok(inlet) => {
                line = air_line::AirLine::new(air, inlet.pressure_pa, inlet.humidity_ratio_kg_kgda);
                &line
            }
            Err(_) => air,
        },
        _ => air,
    };
    // An entered inlet volume flow governs the airflow at the inlet state, and
    // entered row lengths the finned length.
    let volume_governs = project.air.volume_flow_m3_s.is_some() && project.fan_system.is_none();
    if volume_governs || project.has_row_lengths() {
        let mut resolved = project.clone();
        resolved.resolve_row_lengths()?;
        if volume_governs {
            resolved.resolve_air_flow(air)?;
        }
        return rate_resolved(&resolved, fluid, air, control, find_flow);
    }
    rate_resolved(project, fluid, air, control, find_flow)
}

fn rate_resolved(
    project: &Project,
    fluid: &dyn FluidProperties,
    air: &dyn AirProperties,
    control: Option<Control<'_>>,
    find_flow: bool,
) -> Result<Rating> {
    let rated = |project: &Project| match (&project.cabinet, &project.second_segment) {
        (Some(cabinet), _) => cabinet::rate(project, cabinet, fluid, air, control, find_flow),
        (None, Some(_)) => segments::rate(project, fluid, air, control),
        (None, None) => rate_selected(project, fluid, air, control),
    };
    let at_flow = |flow: f64| {
        let mut project = project.clone();
        project.fluid.mass_flow_kg_s = MassFlowKgS(flow);
        rated(&project)
    };
    // A cabinet has looked for the flow itself, without solving its air again.
    let find_flow = find_flow && project.cabinet.is_none();
    let mut rating = flow_need::check(
        rated(project),
        project.fluid.mass_flow_kg_s.0,
        find_flow.then_some(&at_flow),
    )?;
    condensing_temperatures(&mut rating, fluid);
    Ok(rating)
}

/// Records the condenser dew temperatures at the inlet and outlet pressures
/// and notes a pressure drop that uses up most of the condensing temperature
/// difference to the inlet air.
fn condensing_temperatures(rating: &mut Rating, fluid: &dyn FluidProperties) {
    let Some(kind) = rating.inputs.setup.model.condenser_fluid() else {
        return;
    };
    let dew = |pressure: PressurePa| {
        condenser::saturation_in(fluid, kind, pressure, Envelope::QUIET)
            .ok()
            .map(|saturation| saturation.dew_temperature_k.0)
    };
    let (Some(inlet), Some(outlet)) = (
        dew(rating.fluid_in.pressure_pa),
        dew(rating.fluid_out.pressure_pa),
    ) else {
        return;
    };
    let difference = inlet - rating.air_in.temperature_k.0;
    if !(difference > 0.0 && outlet.is_finite()) {
        return;
    }
    let share = (inlet - outlet) / difference;
    rating.condensing = Some(CondensingTemperatures {
        inlet_dew_temperature_k: inlet,
        outlet_dew_temperature_k: outlet,
        inlet_temperature_difference_k: difference,
        pressure_drop_share: share,
    });
    if share >= 1.0 {
        rating.warnings.push(CONDENSING_COLLAPSE_WARNING);
    } else if share > CONDENSING_DROP_NOTE_SHARE {
        rating.warnings.push(CONDENSING_DROP_WARNING);
    }
}

fn rate_selected(
    project: &Project,
    fluid: &dyn FluidProperties,
    air: &dyn AirProperties,
    control: Option<Control<'_>>,
) -> Result<Rating> {
    rate_selected_from(project, fluid, air, control, None)
}

/// `rate_selected` from where an earlier rating of the same coil ended, kept
/// in `start` and replaced by where this one ends.
fn rate_selected_from(
    project: &Project,
    fluid: &dyn FluidProperties,
    air: &dyn AirProperties,
    control: Option<Control<'_>>,
    start: Option<&RefCell<network::CoilStart>>,
) -> Result<Rating> {
    let geometry = project.validate_run()?;
    if fluid.provider_id() != project.fluid.backend || air.provider_id() != project.air.backend {
        return Err(Error::Input(
            "evaluated property providers must match the project selections".into(),
        ));
    }
    if let (Some(system), RatedGeometry::Round(round)) = (&project.fan_system, geometry) {
        return fan::rate(system, project, round, fluid, air, control);
    }
    // Bend air flow factors alone rate through the face-lane solution with a
    // uniform face, which the bends then weight. Row zones weight their own
    // air with them.
    let mapped;
    let uniform_face =
        project.air_face_map.is_none() && project.nonuniform_air() && !project.rows_differ();
    let project = if uniform_face {
        let mut uniform = project.clone();
        uniform.air_face_map = Some(thermocoil_core::circuit::AirFaceMap {
            x_tiles: 1,
            y_tiles: 1,
            tiles: vec![thermocoil_core::circuit::FaceTile {
                mass_flux_weight: 1.0,
                dry_bulb_k: None,
                humidity: None,
            }],
        });
        mapped = uniform;
        &mapped
    } else {
        project
    };
    let mut rating = match geometry {
        RatedGeometry::Round(round)
            if project.setup.airside_model == AirsideModel::PirompugdPartlyWet =>
        {
            partly_wet::rate(project, round, fluid, air, control)?
        }
        _ => rate_fixed(project, geometry, fluid, air, control, start)?,
    };
    if uniform_face {
        rating.inputs.air_face_map = None;
    }
    Ok(rating)
}

fn rate_fixed(
    project: &Project,
    geometry: RatedGeometry,
    fluid: &dyn FluidProperties,
    air: &dyn AirProperties,
    control: Option<Control<'_>>,
    start: Option<&RefCell<network::CoilStart>>,
) -> Result<Rating> {
    let d = match geometry {
        RatedGeometry::Round(d) => d,
        RatedGeometry::Microchannel(d) => {
            return microchannel::rate(project, d, fluid, air, control.as_ref());
        }
    };
    rate_round(project, d, fluid, air, control, None, start)
}

/// A dry airside correlation on a surface that may condense. Its film is
/// applied as the sensible film, as in the Threlkeld and AHRI 410 wet-coil
/// methods. [`Project::predicts_air_pressure_loss`] is false for it.
fn dry_film_on_wet_surface(project: &Project) -> bool {
    let setup = &project.setup;
    (setup.dehumidifying || setup.model == RatingModel::WetChilledWater)
        && !setup.airside_model.is_prescribed()
        && !setup.airside_model.requires_wet_rating()
}

/// The first note of a round-tube rating whose air film follows a correlation
/// with a collar Reynolds number. `zones` tells that the air of such a coil
/// divides among stretches with different tube rows.
fn correlation_note(project: &Project, zones: bool) -> &'static str {
    let lanes = project.air_face_map.is_some();
    if zones && !lanes {
        let [predicted, wet, fouled] = zones::ZONE_FILM_NOTES;
        return if dry_film_on_wet_surface(project) {
            wet
        } else if project.predicts_air_pressure_loss() {
            predicted
        } else {
            fouled
        };
    }
    if dry_film_on_wet_surface(project) {
        if lanes {
            "Each face lane uses the dry airside correlation at its own inlet state and face mass flux. The film is applied as the sensible film on wet surfaces, as in the Threlkeld and AHRI 410 methods. Air pressure loss is not predicted."
        } else {
            "The dry airside correlation at the air inlet sets the sensible film on wet surfaces, as in the Threlkeld and AHRI 410 methods. Air pressure loss is not predicted."
        }
    } else if airside::one_louvered_row(project) {
        if lanes {
            "Each face lane uses the louvered-fin film at its own inlet state and face mass flux. Air pressure loss is unavailable, because one louvered row has no implemented friction equation."
        } else {
            "The louvered-fin film is evaluated at the air inlet. Air pressure loss is unavailable, because one louvered row has no implemented friction equation."
        }
    } else if project.predicts_air_pressure_loss() {
        if lanes {
            "Each face lane uses the airside correlation at its own inlet state and face mass flux. The core pressure change is the flow-weighted mean of the lane predictions. Thermal cells use inlet air pressure and equal transverse pitch bands."
        } else {
            "Airside prediction uses a bank-average film evaluated at the air inlet and estimates the core face pressure change. Thermal cells use inlet air pressure and equal transverse pitch bands."
        }
    } else if lanes {
        "Each face lane uses the airside correlation of clean fins at its own inlet state and face mass flux, in series with the entered air fouling. Air pressure loss is not predicted for fouled fins."
    } else {
        "The airside correlation of clean fins at the air inlet sets the film, in series with the entered air fouling. Air pressure loss is not predicted for fouled fins."
    }
}

/// The air film and the terms that depend on it, for one face lane.
#[derive(Clone)]
struct LaneAirside {
    film: f64,
    conductance: f64,
    fin_efficiency: f64,
    plate_fin: Option<PlateFin>,
    performance: Option<AirsidePerformance>,
    channel: Option<ChannelPerformance>,
}

impl CellModel<'_> {
    /// Evaluates the calculated air film of one face lane at its own inlet
    /// state and at `bank_mass`, the bank flow with the lane's face mass flux.
    /// The lane crosses the rows of `bank`, the coil or one of its row zones.
    fn lane_airside(
        &self,
        d: RoundDerived,
        bank: Option<&zones::ZoneBank>,
        inlet: AirState,
        bank_mass: f64,
        coolant: TemperatureK,
        envelope: Envelope<'_>,
    ) -> Result<LaneAirside> {
        let (project, bank) = bank.map_or((self.project, d), |zone| (&zone.project, zone.derived));
        let air = self.air;
        let (bank_mass, envelope) =
            airside::lane_film_flow(project, bank, air, inlet, bank_mass, envelope)?;
        let (mut performance, mut channel) = (None, None);
        let film = if airside::one_louvered_row(project) {
            airside::louver_film(project, bank, air, inlet, bank_mass, envelope)?.film_w_m2k
        } else if project.setup.airside_model == AirsideModel::FinChannel {
            let lane = airside::channel_at(project, bank, air, inlet, bank_mass, envelope)?;
            channel = Some(lane);
            lane.film_w_m2k
        } else {
            performance =
                airside::predict_at(project, bank, air, inlet, bank_mass, coolant, envelope)?;
            performance.map_or(self.air_film, |lane| lane.film_w_m2k)
        };
        let fouled = (film.recip() + project.setup.air_fouling_m2k_w).recip();
        let fin_efficiency = dry_fin::efficiency(&project.geometry, bank, fouled);
        Ok(LaneAirside {
            film,
            conductance: fouled * (d.primary_area_m2 + fin_efficiency * d.secondary_area_m2)
                / self.cell_count as f64,
            fin_efficiency,
            plate_fin: self
                .plate_fin
                .as_ref()
                .map(|fin| fin.with_film(film))
                .transpose()?,
            performance,
            channel,
        })
    }

    /// `lane_airside` of a lane at an axial cell, with the rows it crosses.
    fn zone_airside(
        &self,
        d: RoundDerived,
        axial: usize,
        inlet: AirState,
        bank_mass: f64,
        coolant: TemperatureK,
        envelope: Envelope<'_>,
    ) -> Result<LaneAirside> {
        let zone = self.rows.zone_at(axial);
        self.lane_airside(d, zone, inlet, bank_mass, coolant, envelope)
            .map_err(|error| match zone {
                Some(zone) => zone.located(error),
                None => error,
            })
    }

    /// The rating note of a bent coil.
    fn bend_note(&self) -> Option<&'static str> {
        self.project.coil_shape.as_ref()?;
        Some(if self.rows.own_lengths() {
            zones::BENT_ROWS_WARNING
        } else {
            BENT_COIL_WARNING
        })
    }

    /// The partly wet sensible and mass films of one face lane.
    fn partly_wet_lane(&self, d: RoundDerived, films: partly_wet::Films) -> Result<LaneAirside> {
        let project = self.project;
        let film = films.sensible_w_m2k;
        let fouled = (film.recip() + project.setup.air_fouling_m2k_w).recip();
        let fin_efficiency = dry_fin::efficiency(&project.geometry, d, fouled);
        let plate_fin = self
            .plate_fin
            .as_ref()
            .map(|fin| {
                let mut lane = fin.with_film(film)?;
                lane.set_mass_film(films.mass_kg_m2s);
                Ok::<_, Error>(lane)
            })
            .transpose()?;
        Ok(LaneAirside {
            film,
            conductance: fouled * (d.primary_area_m2 + fin_efficiency * d.secondary_area_m2)
                / self.cell_count as f64,
            fin_efficiency,
            plate_fin,
            performance: None,
            channel: None,
        })
    }

    fn use_lane_airside(&mut self, lane: &LaneAirside) {
        self.air_film = lane.film;
        self.air_conductance = lane.conductance;
        self.nominal.air_conductance = lane.conductance;
        self.fin_efficiency = lane.fin_efficiency;
        if let Some(fin) = &lane.plate_fin {
            self.plate_fin = Some(fin.clone());
        }
    }
}

fn rate_round(
    project: &Project,
    d: RoundDerived,
    fluid: &dyn FluidProperties,
    air: &dyn AirProperties,
    control: Option<Control<'_>>,
    partly_wet: Option<&partly_wet::Applied>,
    start: Option<&RefCell<network::CoilStart>>,
) -> Result<Rating> {
    let g = &project.geometry;
    let setup = &project.setup;
    let (count, columns, _) = mesh_storage(project, d, setup.segments_per_leg)?;
    let mut rows = RowGrid::new(project)?;
    let cancellation_check = || {
        if control
            .as_ref()
            .is_some_and(|c| c.cancelled.load(Ordering::Relaxed))
        {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    };
    cancellation_check()?;
    let condensing = setup.model == RatingModel::DryR134aCondensation;
    let condenser_kind = setup.model.condenser_fluid();
    let condenser = condenser_kind.is_some();
    let boiling_kind = setup.model.boiling_fluid();
    let evaporating = boiling_kind.is_some();
    let evaporator_kind = setup.model.evaporator_fluid();
    let evaporator = evaporator_kind.is_some();
    let wet = setup.model == RatingModel::WetChilledWater;
    let dehumidifying = wet || setup.dehumidifying;
    let mass_flux = project.fluid.mass_flow_kg_s.0 / d.flow_area_m2;
    let partly_wet_film = partly_wet.map(|applied| applied.bank);
    let partly_wet_lanes = partly_wet.map_or(&[][..], |applied| &applied.lanes[..]);
    let kind = PathKind::of(project, partly_wet_film.is_some());
    let excursions = RefCell::new(ExcursionLog::default());
    let envelope = match setup.applicability {
        Applicability::Published => Envelope::STRICT,
        Applicability::Extended => Envelope::recording(&excursions),
    };
    // Parallel circuits check each branch at its own mass flux.
    if project.circuit_layout.is_none() {
        kind.check_tube_envelope(g, mass_flux, envelope)?;
    }
    if let Some(kind) = condenser_kind {
        condensation_possible(
            fluid,
            kind,
            selection::inlet_pressure(project.fluid.state),
            project,
        )?;
    }
    let fluid_in = if let Some(kind) = evaporator_kind {
        evaporator::inlet_in(
            fluid,
            kind,
            project.geometry.grooves.is_some(),
            project.fluid.state,
            envelope,
        )?
    } else if let Some(refrigerant) = boiling_kind {
        evaporation::inlet(fluid, refrigerant, project.fluid.state, envelope)?
    } else if condensing {
        let FluidInput::Pq {
            pressure_pa,
            molar_quality,
        } = project.fluid.state
        else {
            return Err(Error::Input(
                "condensation requires a pressure–quality inlet".into(),
            ));
        };
        condensation::saturation_at(fluid, pressure_pa)?.at_quality(molar_quality)?
    } else if let Some(kind) = condenser_kind {
        condenser::inlet_in(fluid, kind, project.fluid.state, envelope)?
    } else {
        let state = fluid.flash(&project.fluid.name, project.fluid.state)?;
        ensure_single_phase(state, state.phase)?
    };
    let air_in = air.at_temperature(
        project.air.pressure_pa,
        project.air.dry_bulb_k,
        project.air.humidity,
    )?;
    if wet {
        wet::validate_coolant(fluid_in)?;
    }
    // A bank with a face map or with row zones rates each lane with its own
    // film. The bank-level evaluation at the nominal inlet only seeds the
    // shared terms.
    let face_lanes = project.air_face_map.is_some() || rows.differs();
    let bank_envelope = if face_lanes {
        Envelope::QUIET
    } else {
        envelope
    };
    // The correlations see rows of their own length as a bank of equal rows.
    let (bank, bank_d) = rows
        .whole()
        .map_or((project, d), |zone| (&zone.project, zone.derived));
    let mut airside_performance = airside::predict(
        bank,
        bank_d,
        air,
        air_in,
        fluid_in.temperature_k,
        bank_envelope,
    )?;
    let channel_airside = (setup.airside_model == AirsideModel::FinChannel)
        .then(|| airside::channel(bank, bank_d, air, air_in, bank_envelope))
        .transpose()?;
    let air_film = if let Some(films) = partly_wet_film {
        films.sensible_w_m2k
    } else if let Some(channel) = channel_airside {
        channel.film_w_m2k
    } else if airside::one_louvered_row(project) {
        let mass = project.air.dry_air_mass_flow_kg_s.0;
        airside::louver_film(bank, bank_d, air, air_in, mass, bank_envelope)?.film_w_m2k
    } else {
        airside_performance.map_or(setup.air_film_w_m2k, |result| result.film_w_m2k)
    };
    let length = g.finned_length_m.0;
    let dx = length / f64::from(setup.segments_per_leg);
    let id = g.inside_diameter_m.0;
    let od = g.outside_diameter_m.0;
    let fouled_film = (air_film.recip() + setup.air_fouling_m2k_w).recip();
    let fin_efficiency = dry_fin::efficiency(g, d, fouled_film);
    let characterized_wet_mass_conductance = g
        .fin
        .as_ref()
        .and_then(|fin| fin.enhanced.as_ref())
        .and_then(|fin| fin.wet_mass_film_kg_m2s)
        .filter(|_| dehumidifying)
        .map(|coefficient| coefficient * (d.primary_area_m2 + d.secondary_area_m2) / count as f64);
    let mut plate_fin = if dehumidifying && characterized_wet_mass_conductance.is_none() {
        PlateFin::from_geometry(g, d, count, air_film, air, project.air.pressure_pa)?
    } else {
        None
    };
    if let (Some(fin), Some(films)) = (plate_fin.as_mut(), partly_wet_film) {
        fin.set_mass_film(films.mass_kg_m2s);
    }
    let air_conductance =
        fouled_film * (d.primary_area_m2 + fin_efficiency * d.secondary_area_m2) / count as f64;
    let tube_resistance = round_wall_log(od, id)
        / (2.0 * std::f64::consts::PI * g.tube_material.conductivity_w_mk * dx);
    let nominal = CellNominal {
        dx,
        internal_area: if rows.own_lengths() {
            // The mean cell of rows of their own length is not `dx` long.
            d.internal_area_m2 / d.tube_volume_m3 * d.flow_area_m2 * dx
        } else {
            d.internal_area_m2 / count as f64
        },
        volume: d.flow_area_m2 * dx,
        tube_resistance,
        tube_area: d.primary_area_m2 / count as f64,
        fin_area: d.secondary_area_m2 / count as f64,
        perimeter: std::f64::consts::PI * d.airside_tube_diameter_m,
        air_conductance,
        wet_mass_conductance: characterized_wet_mass_conductance,
    };
    rows.fill(project, d, &nominal)?;
    let uneven = rows.uneven();
    let mut model = CellModel {
        project,
        fluid,
        air,
        cell_dx: dx,
        cell_count: count,
        diameter: id,
        grooves: GroovedBore::of(g)?,
        rectangular: None,
        mass_flux,
        fluid_mass: project.fluid.mass_flow_kg_s.0,
        air_mass: project.air.dry_air_mass_flow_kg_s.0 / columns as f64,
        internal_area: nominal.internal_area,
        volume: nominal.volume,
        air_conductance,
        air_film,
        tube_resistance,
        fin_efficiency,
        plate_fin,
        characterized_wet_mass_conductance,
        warnings: vec![
            if g.fin.as_ref().is_some_and(|fin| fin.enhanced.is_some()) {
                "Enhanced fins use supplied developed area, fin efficiency and air film. Airside pressure loss is unavailable."
            } else if airside_performance.is_some() || airside::one_louvered_row(project) {
                correlation_note(project, rows.differs())
            } else if g.fin.as_ref().is_some_and(|fin| fin.is_interrupted()) {
                "The specified air film applies to the louvered or slit fins, with a calculated fin efficiency. Airside pressure loss is unavailable."
            } else if !partly_wet_lanes.is_empty() {
                "Each face lane uses the partly wet heat and mass transfer correlation at its own inlet state, face mass flux and converged lane wet area, as a four-row bank of its own. Air pressure loss is unavailable."
            } else if partly_wet_film.is_some() {
                "Partly wet heat and mass transfer use the converged bank wet area. Air pressure loss is unavailable."
            } else if channel_airside.is_some() {
                FIN_CHANNEL_NOTES[usize::from(face_lanes)]
            } else {
                SUPPLIED_FILM_NOTES[0]
            },
            SERIAL_PATH_NOTE,
        ],
        bend_k: setup.bend_loss_k,
        excursions,
        seed: Cell::default(),
        path: None,
        flow_need: Cell::default(),
        channel_airside,
        rows: Arc::new(rows),
        nominal,
    };
    model.warnings.extend(model.bend_note());
    if project.circuit_layout.is_some() || face_lanes {
        return network::rate(
            model,
            kind,
            d,
            fluid_in,
            air_in,
            columns,
            airside_performance,
            partly_wet_lanes,
            control.as_ref(),
            start,
        );
    }
    let mut segments = allocate(max_segments(project, count)?)?;
    let mut air_lanes = allocate(columns)?;
    air_lanes.resize(columns, air_in);
    let mut fluid_state = fluid_in;
    let mut condensing_position = if condenser {
        let start = model.starting_position(fluid_in);
        Some(start.map_err(|error| model.flow_error(error))?)
    } else {
        None
    };
    let mut boundaries = Vec::new();
    let mut vapor_boundary = None;
    let mut condensate = AirsideCondensation {
        wet_contact_fraction: 0.0,
        condensate_kg_s: 0.0,
        condensate_enthalpy_w: 0.0,
        sensible_heat_to_air_w: 0.0,
        fin: model.plate_fin.as_ref().map(|_| FinPerformance::default()),
    };
    let mut complete: usize = 0;
    let mut travelled = 0.0;
    let mut laminar_entry = false;
    if let Some(c) = &control {
        (c.progress)(Progress {
            complete: 0,
            total: count,
            trial: 0,
        });
    }
    for row in 0..g.rows {
        for leg in 0..g.tubes_per_row {
            let position = if row.is_multiple_of(2) {
                leg
            } else {
                g.tubes_per_row - 1 - leg
            };
            let path_leg = u64::from(row) * u64::from(g.tubes_per_row) + u64::from(leg);
            for path_index in 0..setup.segments_per_leg {
                cancellation_check()?;
                let axial_index = if path_leg.is_multiple_of(2) {
                    path_index
                } else {
                    setup.segments_per_leg - 1 - path_index
                };
                let lane =
                    position as usize * setup.segments_per_leg as usize + axial_index as usize;
                let bend = path_leg > 0 && path_index == 0;
                if bend {
                    // Odd legs return at the far end through a hairpin bend;
                    // even legs leave at the header end through a U-joint.
                    model.bend_k = if path_leg.is_multiple_of(2) {
                        setup.u_joint_k()
                    } else {
                        setup.bend_loss_k
                    };
                }
                let cell_air_in = air_lanes[lane];
                let row_cell = model.set_row_cell(row, axial_index);
                let spans = model
                    .rate_spans(
                        kind,
                        fluid_state,
                        cell_air_in,
                        condensing_position.as_mut(),
                        bend,
                    )
                    .map_err(|error| match error {
                        Error::Numerical(reason) => Error::Numerical(format!(
                            "row {}, tube {}, cell {}: {reason}",
                            row + 1,
                            position + 1,
                            axial_index + 1
                        )),
                        Error::Unsupported(reason) => Error::Unsupported(format!(
                            "row {}, tube {}, cell {}: {reason}",
                            row + 1,
                            position + 1,
                            axial_index + 1
                        )),
                        Error::Property(reason) => Error::Property(format!(
                            "row {}, tube {}, cell {}: {reason}",
                            row + 1,
                            position + 1,
                            axial_index + 1
                        )),
                        other => other,
                    })
                    .map_err(|error| model.flow_error(error))?;
                let mut start_distance = if uneven {
                    travelled
                } else {
                    complete as f64 * dx
                };
                let mut heat = 0.0;
                let mut water_removed = 0.0;
                let mut split = false;
                for span in spans.into_iter().flatten() {
                    let cell = span.cell;
                    let length_m = model.cell_dx * span.fraction;
                    if let Some(transfer) = cell.airside_condensation {
                        water_removed += transfer.condensate_kg_s;
                        condensate.wet_contact_fraction +=
                            transfer.wet_contact_fraction * span.fraction * row_cell.weight;
                        condensate.condensate_kg_s += transfer.condensate_kg_s;
                        condensate.condensate_enthalpy_w += transfer.condensate_enthalpy_w;
                        condensate.sensible_heat_to_air_w += transfer.sensible_heat_to_air_w;
                        if let (Some(total), Some(fin)) = (condensate.fin.as_mut(), transfer.fin) {
                            let share = span.fraction * row_cell.fin_weight;
                            total.wet_area_fraction += fin.wet_area_fraction * share;
                            total.efficiency += fin.efficiency * share;
                        }
                    }
                    heat += cell.q;
                    split |= span.fraction != 1.0;
                    laminar_entry |= !condensing
                        && !evaporating
                        && !evaporator
                        && !span.zone.is_some_and(CondenserZone::is_condensing)
                        && cell.reynolds < 2300.0
                        && model.rows.row_length_m(row).unwrap_or(length) / id
                            < 0.05 * cell.reynolds * cell.prandtl.max(1.0);
                    segments.push(Segment {
                        row,
                        position,
                        axial_index,
                        circuit_index: None,
                        microchannel_pass: None,
                        coil_segment: 0,
                        second_inlet: false,
                        path_distance_m: start_distance + 0.5 * length_m,
                        length_m,
                        condenser_zone: span.zone,
                        evaporator_zone: span.evaporator_zone,
                        heat_to_air_w: cell.q,
                        fluid_out: cell.fluid_out,
                        air_out: cell.air_out,
                        fluid_film_w_m2k: cell.h_i,
                        air_film_w_m2k: model.air_film,
                        reynolds: cell.reynolds,
                        prandtl: cell.prandtl,
                        nusselt: cell.nusselt,
                        darcy_friction: cell.friction,
                        fin_efficiency: cell
                            .airside_condensation
                            .and_then(|wet| wet.fin)
                            .map_or(model.fin_efficiency, |fin| fin.efficiency),
                        tube_surface_k: cell.tube_surface_k,
                        ua_w_k: cell.ua,
                        pressure: cell.pressure,
                        fluid_inventory_kg: cell.inventory,
                        iterations: cell.iteration,
                        momentum_residual_pa: cell.momentum_residual,
                        thermal_residual_w: cell.thermal_residual,
                        airside_condensation: cell.airside_condensation,
                    });
                    air_lanes[lane] = cell.air_out;
                    fluid_state = cell.fluid_out;
                    start_distance += length_m;
                    if span.vapor_boundary {
                        vapor_boundary = Some(VaporBoundary {
                            path_distance_m: start_distance,
                            pressure_pa_absolute: fluid_state.pressure_pa,
                            specific_enthalpy_j_kg: fluid_state.enthalpy_j_kg,
                        });
                    }
                    if let Some(boundary) = span.boundary {
                        boundaries.push(BoundaryPoint {
                            boundary,
                            circuit_index: None,
                            path_distance_m: start_distance,
                            pressure_pa_absolute: fluid_state.pressure_pa,
                            specific_enthalpy_j_kg: fluid_state.enthalpy_j_kg,
                            vapor_quality: fluid_state.molar_quality.ok_or_else(|| {
                                Error::Numerical(
                                    "condenser boundary has no saturation quality".into(),
                                )
                            })?,
                        });
                    }
                }
                if split {
                    air_lanes[lane] = air.at_enthalpy(
                        cell_air_in.pressure_pa,
                        cell_air_in.enthalpy_j_kgda + heat / model.air_mass,
                        cell_air_in.humidity_ratio_kg_kgda - water_removed / model.air_mass,
                    )?;
                }
                travelled = start_distance;
                complete += 1;
                if let Some(c) = &control
                    && (complete.is_multiple_of(16) || complete == count)
                {
                    (c.progress)(Progress {
                        complete,
                        total: count,
                        trial: 0,
                    });
                }
            }
        }
    }
    cancellation_check()?;
    if uneven {
        // Report bank-level terms of the mean cell.
        model.apply_cell(nominal.cell());
    }
    let air_out_h = air_lanes.iter().map(|s| s.enthalpy_j_kgda).sum::<f64>() / columns as f64;
    let air_out_w = if dehumidifying {
        air_lanes
            .iter()
            .map(|s| s.humidity_ratio_kg_kgda)
            .sum::<f64>()
            / columns as f64
    } else {
        air_in.humidity_ratio_kg_kgda
    };
    let isobaric_air_out = air.at_enthalpy(project.air.pressure_pa, air_out_h, air_out_w)?;
    let (air_out, air_pressure_loss) = if let Some(prediction) = airside_performance
        .as_mut()
        .filter(|_| project.predicts_air_pressure_loss())
    {
        let (outlet, drop) = prediction.outlet(bank_d, air, air_in, isobaric_air_out)?;
        (outlet, Some(drop))
    } else {
        (isobaric_air_out, None)
    };
    let heat =
        (air_out.enthalpy_j_kgda - air_in.enthalpy_j_kgda) * project.air.dry_air_mass_flow_kg_s.0;
    let fluid_heat =
        (fluid_in.enthalpy_j_kg.0 - fluid_state.enthalpy_j_kg.0) * project.fluid.mass_flow_kg_s.0;
    let energy_residual = heat + condensate.condensate_enthalpy_w - fluid_heat;
    let airside_condensation = if dehumidifying {
        let lost_water = (air_in.humidity_ratio_kg_kgda - air_out.humidity_ratio_kg_kgda)
            * project.air.dry_air_mass_flow_kg_s.0;
        let residual = lost_water - condensate.condensate_kg_s;
        if !close(residual, lost_water, 1e-10) {
            return Err(Error::Numerical(format!(
                "whole-coil moisture residual {residual:.6e} kg/s exceeds tolerance"
            )));
        }
        condensate.wet_contact_fraction =
            (condensate.wet_contact_fraction / count as f64).clamp(0.0, 1.0);
        if let Some(fin) = condensate.fin.as_mut() {
            fin.wet_area_fraction = (fin.wet_area_fraction / count as f64).clamp(0.0, 1.0);
            fin.efficiency = (fin.efficiency / count as f64).clamp(0.0, 1.0);
        }
        Some(AirsideCondensationBalance {
            transfer: condensate,
            coolant_heat_gain_w: -fluid_heat,
            moisture_residual_kg_s: residual,
        })
    } else {
        None
    };
    let sensible_heat = if dehumidifying {
        condensate.sensible_heat_to_air_w
    } else {
        heat
    };
    let heat_scale = heat.abs().max(fluid_heat.abs());
    if energy_residual.abs() > 0.001_f64.max(0.001 * heat_scale) || !energy_residual.is_finite() {
        return Err(Error::Numerical(format!(
            "whole-coil energy residual {energy_residual:.6} W exceeds tolerance"
        )));
    }
    let pressure = segments.iter().fold(
        PressureLoss {
            friction_pa: 0.0,
            bends_pa: 0.0,
            acceleration_pa: 0.0,
        },
        |mut total, s| {
            total.friction_pa += s.pressure.friction_pa;
            total.bends_pa += s.pressure.bends_pa;
            total.acceleration_pa += s.pressure.acceleration_pa;
            total
        },
    );
    let total_pressure_loss = fluid_in.pressure_pa.0 - fluid_state.pressure_pa.0;
    let momentum_residual = total_pressure_loss - pressure.total();
    if !close(
        momentum_residual,
        total_pressure_loss,
        if setup.model == RatingModel::DrySinglePhase {
            DRY_SERIAL_PRESSURE_ABS_TOL_PA
        } else {
            PRESSURE_ABS_TOL_PA
        } * count as f64,
    ) {
        return Err(Error::Numerical(format!(
            "whole-coil momentum residual {momentum_residual:.6} Pa exceeds tolerance"
        )));
    }
    let dry_effective_air_film = model.dry_effective_air_film(d);
    let mut warnings = model.warnings.clone();
    kind.append_warnings(
        &mut warnings,
        &model,
        airside_performance.as_ref(),
        laminar_entry,
    );
    let outlet = kind.outlet(
        &model,
        fluid_in,
        fluid_state,
        project.fluid.mass_flow_kg_s.0,
    )?;
    Ok(Rating {
        model_version: kind.model_version(&model),
        software_version: env!("CARGO_PKG_VERSION"),
        fluid_provider_version: fluid.version().into(),
        air_provider_version: air.version().into(),
        inputs: project.clone(),
        geometry: RatedGeometry::Round(d),
        fluid_in,
        fluid_out: fluid_state,
        air_in,
        air_out,
        heat_to_air_w: heat,
        sensible_heat_to_air_w: sensible_heat,
        latent_heat_to_air_w: heat - sensible_heat,
        airside_condensation,
        straight_tube_inventory_kg: segments.iter().map(|s| s.fluid_inventory_kg).sum(),
        refrigerant_condensed_kg_s: outlet.condensed_kg_s,
        refrigerant_evaporated_kg_s: outlet.evaporated_kg_s,
        fluid_out_subcooling_k: outlet.subcooling_k,
        fluid_out_superheat_k: outlet.superheat_k,
        condenser_boundaries: boundaries,
        condensing: None,
        saturated_vapor_boundary: vapor_boundary,
        face_velocity_m_s: project.air.dry_air_mass_flow_kg_s.0 * air_in.volume_m3_kgda
            / d.frontal_area_m2,
        ua_w_k: segments.iter().map(|s| s.ua_w_k).sum(),
        pressure,
        total_fluid_pressure_loss_pa: total_pressure_loss,
        energy_residual_w: energy_residual,
        relative_energy_residual: (heat_scale > 0.001).then(|| energy_residual / heat_scale),
        momentum_residual_pa: momentum_residual,
        air_pressure_loss_pa: air_pressure_loss,
        dry_effective_air_film_w_m2k: Some(dry_effective_air_film),
        airside_performance,
        channel_airside_performance: model.channel_airside,
        louver_airside_performance: None,
        partly_wet_airside_performance: None,
        fan_operating_point: None,
        cabinet_airflow: None,
        circuits: None,
        microchannel: None,
        air_face_lanes: Vec::new(),
        row_zones: Vec::new(),
        warnings,
        extrapolations: model.extrapolations(),
        coil_segments: Vec::new(),
        segment_balance: None,
        segments,
        flow_need: model.flow_need.get(),
    })
}

#[derive(Debug, Serialize)]
pub struct MeshPoint {
    pub segments_per_leg: u32,
    pub heat_to_air_w: f64,
    pub energy_residual_w: f64,
    pub fluid_pressure_loss_pa: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub air_pressure_loss_pa: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fan_operating_point: Option<FanOperatingPoint>,
    pub relative_change: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub circuits: Option<CircuitRating>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub microchannel: Option<MicrochannelRating>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub airside_condensation: Option<AirsideCondensationBalance>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub condenser_boundaries: Vec<BoundaryPoint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saturated_vapor_boundary: Option<VaporBoundary>,
}

pub fn mesh_study(
    project: &Project,
    fluid: &dyn FluidProperties,
    air: &dyn AirProperties,
    meshes: &[u32],
) -> Result<Vec<MeshPoint>> {
    if meshes.is_empty() || meshes[0] == 0 || meshes.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err(Error::Input(
            "mesh counts must be positive and strictly increasing".into(),
        ));
    }
    let finest = meshes[meshes.len() - 1];
    let mut resolved = project.clone();
    resolved.resolve_row_lengths()?;
    let project = &resolved;
    let largest = rating_storage(project, project.validate_run()?, finest)?;
    let workers = mesh_batch_size(mesh_budget(project), largest, rayon::current_num_threads());
    let mut points = allocate(meshes.len())?;
    for batch in meshes.chunks(workers) {
        let rated: Result<Vec<_>> = batch
            .par_iter()
            .map(|&segments_per_leg| {
                let mut input = project.clone();
                input.setup.segments_per_leg = segments_per_leg;
                let r = rate(&input, fluid, air, None)?;
                Ok(MeshPoint {
                    segments_per_leg,
                    heat_to_air_w: r.heat_to_air_w,
                    energy_residual_w: r.energy_residual_w,
                    fluid_pressure_loss_pa: r.total_fluid_pressure_loss_pa,
                    air_pressure_loss_pa: r.air_pressure_loss_pa,
                    fan_operating_point: r.fan_operating_point,
                    relative_change: None,
                    circuits: r.circuits,
                    microchannel: r.microchannel,
                    airside_condensation: r.airside_condensation,
                    condenser_boundaries: r.condenser_boundaries,
                    saturated_vapor_boundary: r.saturated_vapor_boundary,
                })
            })
            .collect();
        points.extend(rated?);
    }
    for i in 1..points.len() {
        let current = points[i].heat_to_air_w;
        let previous = points[i - 1].heat_to_air_w;
        points[i].relative_change =
            (current.abs() > 1e-3).then(|| (current - previous).abs() / current.abs());
    }
    Ok(points)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytical_round_wall_conduction_retains_a_thin_annulus() {
        let outer = 0.010_f64;
        let inner = outer.next_down();
        let relative_wall = (outer - inner) / inner;
        assert!(round_wall_log(outer, inner) > 0.0);
        assert!((round_wall_log(outer, inner) / relative_wall - 1.0).abs() < 1e-15);
    }

    #[test]
    fn analytical_two_segments_store_the_cells_of_both() {
        use thermocoil_core::segments::SecondSegment;
        let single = Project::illustrative_condenser();
        let mut pair = single.clone();
        pair.second_segment = Some(SecondSegment::copy_for(&single));
        let geometry = single.validate_run().unwrap();
        let one = rating_storage(&single, geometry, 8).unwrap();
        assert!(one > 0);
        assert_eq!(rating_storage(&pair, geometry, 8).unwrap(), 2 * one);
    }

    #[test]
    fn analytical_resistance_divider_keeps_the_wall_between_local_bulk_states() {
        assert_eq!(tube_surface_temperature(300.0, 320.0, 0.75), 315.0);
        assert_eq!(tube_surface_temperature(320.0, 300.0, 0.75), 305.0);
    }

    #[test]
    fn analytical_dry_surface_screen_rejects_nonphysical_provider_inputs() {
        use thermocoil_core::units::TemperatureK;
        let mut air = AirState {
            temperature_k: TemperatureK(300.0),
            pressure_pa: PressurePa(101_325.0),
            humidity_ratio_kg_kgda: 0.005,
            enthalpy_j_kgda: 39_000.0,
            relative_humidity: 0.23,
            dew_point_k: Some(TemperatureK(277.0)),
            volume_m3_kgda: 0.85,
            cp_j_kgda_k: 1015.0,
        };
        assert!(verify_dry_surface(air, 290.0).is_ok());
        assert!(matches!(
            verify_dry_surface(air, f64::NAN),
            Err(Error::Numerical(_))
        ));
        air.dew_point_k = Some(TemperatureK(f64::NAN));
        assert!(matches!(
            verify_dry_surface(air, 290.0),
            Err(Error::Property(_))
        ));
        air.dew_point_k = None;
        assert!(matches!(
            verify_dry_surface(air, 290.0),
            Err(Error::Unsupported(_))
        ));
        air.humidity_ratio_kg_kgda = f64::NAN;
        assert!(matches!(
            verify_dry_surface(air, 290.0),
            Err(Error::Property(_))
        ));
    }

    #[test]
    fn analytical_mesh_batches_bound_concurrent_segment_and_air_storage() {
        assert_eq!(mesh_batch_size(128, 70, 12), 1);
        assert_eq!(mesh_batch_size(128, 30, 12), 4);
        assert_eq!(mesh_batch_size(128, 8, 12), 12);
    }
}
#[test]
fn analytical_specific_volume_change_retains_adjacent_density_difference() {
    let inlet = 1_000.0_f64;
    let outlet = inlet.next_up();
    let change = specific_volume_change(inlet, outlet);
    assert!(change < 0.0);
    assert!((change / (-(outlet - inlet) / 1_000_000.0) - 1.0).abs() < 3.0e-16);
    assert_eq!(specific_volume_change(inlet, inlet), 0.0);
}
