pub(crate) mod balance;
pub(crate) mod face;
pub(crate) mod headers;
mod mixing;
mod subcooling;

use std::{
    cell::RefCell,
    mem::size_of,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};

use serde::{Deserialize, Serialize};
use thermocoil_core::{
    FlowNeed,
    circuit::{Circuit, CircuitLayout, TubePass},
    correlation::{Envelope, churchill_darcy_in},
    model::RatingModel,
};

use super::{
    AirState, AirsideCondensation, AirsideCondensationBalance, AirsidePerformance, BoundaryPoint,
    CellModel, ChannelPerformance, CondenserZone, Control, Error, FinPerformance, FluidState,
    LaneAirside, PRESSURE_ABS_TOL_PA, PathKind, PressureLoss, PressurePa, Progress, Rating, Result,
    RoundDerived, Segment, airside, allocate, close,
    condenser::CondenserPosition,
    max_segments, positive,
    threads::rating_threads,
    zones::{self, RowGrid},
};

const CELL_PRESSURE_TOL_PA: f64 = 1e-6;
const BALANCE_PRESSURE_TOL_PA: f64 = 0.01;
/// Refrigerant and wet cells close momentum to 0.01 Pa per path. Their circuits
/// balance outlet pressure to 0.1 Pa, far below any rated pressure loss.
const PHASE_BALANCE_PRESSURE_TOL_PA: f64 = 0.1;
const AIR_COUPLING_TOL_J_KGDA: f64 = 1e-8;
const MAX_AIR_SWEEPS: u32 = 80;
/// Humidity ratio times this counts as enthalpy when sweeps are combined.
const LATENT_SCALE_J_KG: f64 = 2.5e6;
/// Air enthalpy resolution of the wet contact integration (J/kg dry air), with
/// and without the conduction field of a plate fin. A coolant trial that moves
/// by less than its heat tolerance can still change the integration steps.
const WET_FIN_RESOLUTION_J_KGDA: f64 = 1e-3;
const WET_WALL_RESOLUTION_J_KGDA: f64 = 1e-5;
/// Heat to which a phase boundary inside a cell is located (W).
const BOUNDARY_RESOLUTION_W: f64 = 5e-6;
/// Flow-balancing results kept per air-independent circuit group, beyond one
/// per circuit for a finite-difference Jacobian.
const GROUP_CACHE: usize = 4;
/// Rating note of circuits with sized headers.
const HEADERS_WARNING: &str = "Circuits branch from a sized inlet header and join a sized outlet header. Each header is an adiabatic pipe with constant properties: wall friction, the entered run loss at each junction and the change of dynamic head. A two-phase header is homogeneous, so every circuit draws the local mixture and phase separation is not modeled. Gravity and the branch tube losses beyond the circuit inlet loss coefficients are neglected. Headers and connectors have no heat transfer or inventory.";

/// Interface change accepted between air-row sweeps. Each cell closes its heat
/// balance only to its own tolerance, so its outlet air enthalpy is resolved to
/// `noise`, that tolerance divided by the lane's air flow. Successive sweeps
/// cannot agree more closely than a few such cells.
fn coupling_tolerance(noise_j_kgda: f64) -> f64 {
    AIR_COUPLING_TOL_J_KGDA + 4.0 * noise_j_kgda
}

/// Circuits that share no tube position, directly or through another circuit,
/// never see each other's air. Each such group is rated on its own, and its
/// result depends only on the flows of its own circuits.
struct GroupLayout {
    circuits: Vec<usize>,
    /// The inlet streams of the group's circuits.
    streams: Vec<usize>,
    /// Tube positions in ascending order. A position's slot is its index here.
    positions: Vec<u32>,
    /// The group's passes in schedule order.
    schedule: Vec<ScheduledPass>,
    /// Axial cells of all these passes.
    cells: usize,
    /// Whether the group has a tube in each row at each slot, by
    /// `row * positions.len() + slot`. A stage of a layout may leave a lane
    /// without a tube in some rows: its air crosses them unchanged.
    tube_rows: Vec<bool>,
}

impl GroupLayout {
    /// Whether the group has a tube of `row` at a slot and axial cell. A tube
    /// of a shorter row ends before the last cells.
    fn has_tube(&self, rows: &RowGrid, row: usize, slot: usize, axial: u32) -> bool {
        self.tube_rows[row * self.positions.len() + slot] && rows.reaches(row, axial)
    }
}

/// Splits the circuits into air-independent groups. Returns each group's
/// circuits and positions.
fn air_groups(layout: &CircuitLayout, positions: u32) -> Vec<(Vec<usize>, Vec<u32>)> {
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let circuits = layout.branches.len();
    let mut parent: Vec<usize> = (0..circuits).collect();
    let mut owner = vec![None; positions as usize];
    for (circuit, branch) in layout.branches.iter().enumerate() {
        for pass in branch.all_passes() {
            match owner[pass.position as usize] {
                None => owner[pass.position as usize] = Some(circuit),
                Some(other) => {
                    let (a, b) = (root(&mut parent, other), root(&mut parent, circuit));
                    parent[a] = b;
                }
            }
        }
    }
    let mut groups: Vec<(Vec<usize>, Vec<u32>)> = Vec::new();
    let mut index_of_root = vec![usize::MAX; circuits];
    let mut circuit_group = vec![0; circuits];
    for (circuit, group) in circuit_group.iter_mut().enumerate() {
        let r = root(&mut parent, circuit);
        if index_of_root[r] == usize::MAX {
            index_of_root[r] = groups.len();
            groups.push((Vec::new(), Vec::new()));
        }
        *group = index_of_root[r];
        groups[index_of_root[r]].0.push(circuit);
    }
    for (position, owner) in owner.iter().enumerate() {
        if let Some(circuit) = owner {
            groups[circuit_group[*circuit]].1.push(position as u32);
        }
    }
    groups
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct BranchRating {
    pub circuit_index: u32,
    pub tube_count: usize,
    pub mass_flow_kg_s: f64,
    pub fluid_out: FluidState,
    pub heat_to_air_w: f64,
    pub pressure: PressureLoss,
    pub momentum_residual_pa: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fluid_out_subcooling_k: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fluid_out_superheat_k: Option<f64>,
    /// Path distance at which an evaporator circuit reaches saturated vapor.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saturated_vapor_distance_m: Option<f64>,
    /// The tee of a circuit with two inlets.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tee: Option<TeeRating>,
    /// Fed from the liquid header.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub subcooling: bool,
}

/// Where a circuit's two inlet paths join. The inlet flows are balanced to
/// equal pressures at the tee, which mixes them adiabatically at their
/// mass-weighted pressure and enthalpy.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct TeeRating {
    pub first_inlet_mass_flow_kg_s: f64,
    pub second_inlet_mass_flow_kg_s: f64,
    /// Each inlet path's fluid as it reaches the tee.
    pub first_inlet_fluid: FluidState,
    pub second_inlet_fluid: FluidState,
    pub mixed_fluid: FluidState,
    pub second_inlet_heat_to_air_w: f64,
    /// Pressure change along the second inlet path, before the tee.
    pub second_inlet_pressure: PressureLoss,
}

impl TeeRating {
    /// Pressure of one inlet at the tee above the mixed pressure.
    fn excess_pa(&self, second: bool) -> f64 {
        let inlet = if second {
            self.second_inlet_fluid
        } else {
            self.first_inlet_fluid
        };
        inlet.pressure_pa.0 - self.mixed_fluid.pressure_pa.0
    }
}

/// One path from the supply header: a circuit's first inlet path, which
/// carries on through the shared passes, or its second inlet path.
#[derive(Clone, Copy)]
struct Stream {
    circuit: usize,
    second: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct CircuitRating {
    pub branches: Vec<BranchRating>,
    pub outlet_pressure_spread_pa: f64,
    pub tube_mass_residual_kg_s: f64,
    pub air_mass_residual_kg_s: f64,
    pub air_vapor_residual_kg_s: f64,
    pub balance_iterations: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub air_coupling: Option<AirCoupling>,
    /// Sized inlet and outlet headers. `None` for ideal junctions.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub headers: Option<headers::CircuitHeaderRating>,
    /// The liquid header that feeds the subcooling circuits, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub liquid_header: Option<LiquidHeaderRating>,
}

/// Where every circuit but the subcooling circuits leaves: an ideal header
/// that mixes their outlets and feeds the subcooling circuits.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct LiquidHeaderRating {
    /// The mixed refrigerant entering the subcooling circuits.
    pub fluid: FluidState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subcooling_k: Option<f64>,
    /// The air row of the subcooling circuits, counted from 0 at the air
    /// inlet.
    pub subcooling_row: u32,
    /// Ratings of the other circuits until the liquid header settled: 1 when
    /// the subcooling circuits are in the air outlet row.
    pub main_stage_ratings: u32,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct AirCoupling {
    pub sweeps: u32,
    pub maximum_interface_residual_j_kgda: f64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct AirFaceLane {
    pub position: u32,
    pub axial_index: u32,
    pub dry_air_mass_flow_kg_s: f64,
    pub air_in: AirState,
    pub air_out: AirState,
    /// The lane's own calculated air film, or the bank film.
    pub air_film_w_m2k: f64,
    /// The lane's predicted core static pressure change, when predicted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub air_pressure_loss_pa: Option<f64>,
    /// The lane's converged wet area, when a partly wet correlation sets it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wet_area_fraction: Option<f64>,
}

#[derive(Clone, Copy)]
struct ScheduledPass {
    circuit: usize,
    /// On the second inlet's own passes.
    second: bool,
    sequence: usize,
    tube: TubePass,
    connector_k: f64,
}

/// The marching state of one circuit.
#[derive(Clone, Copy)]
struct BranchPath {
    fluid: FluidState,
    condensing: Option<CondenserPosition>,
    distance: f64,
}

/// A second inlet path before its tee.
#[derive(Clone, Copy)]
struct SecondPath {
    path: BranchPath,
    heat_to_air_w: f64,
    pressure: PressureLoss,
}

/// What every circuit group reads while it is rated.
struct Shared<'b> {
    kind: PathKind,
    layout: &'b CircuitLayout,
    /// The coil's index of each circuit of `layout`, when the coil has others.
    circuits: Option<&'b [usize]>,
    geometry: RoundDerived,
    inlet: FluidState,
    inflow: Vec<face::Lane>,
    /// The calculated air film of each face lane. Empty when every lane
    /// shares the bank film.
    lane_airside: Vec<LaneAirside>,
    groups: Vec<GroupLayout>,
    /// Supply streams, circuit by circuit: each first path, then any second inlet.
    streams: Vec<Stream>,
    /// Stream of each circuit's first path and of its second inlet.
    circuit_streams: Vec<(usize, Option<usize>)>,
    /// Index of each circuit within its group.
    circuit_slot: Vec<usize>,
    /// Index of each tube position within its group.
    position_slot: Vec<usize>,
    /// Some circuit crosses the rows against the air.
    coupled: bool,
    /// Momentum closure of one cell.
    cell_pressure_tol: f64,
    cancelled: Option<&'b AtomicBool>,
    /// Sized inlet and outlet headers. `None` joins the circuits at ideal
    /// junctions.
    headers: Option<headers::Headers>,
    /// The inlet air is the mix of the face lanes rather than the coil inlet.
    mixed_inlet: bool,
}

/// The flows of one balancing trial: each stream's mass flow and the
/// absolute pressure at which it leaves the inlet header.
#[derive(Clone)]
struct Flows {
    masses: Vec<f64>,
    inlets: Vec<f64>,
}

impl Shared<'_> {
    fn flows(&self, fractions: &[f64], total_mass: f64) -> Result<Flows> {
        let masses: Vec<f64> = fractions.iter().map(|f| f * total_mass).collect();
        let inlet = self.inlet.pressure_pa.0;
        let inlets = match &self.headers {
            Some(headers) => headers
                .supply_paths(&masses)?
                .iter()
                .map(|path| inlet - path.total())
                .collect(),
            None => vec![inlet; masses.len()],
        };
        Ok(Flows { masses, inlets })
    }

    /// The fluid entering a stream at its inlet header pressure: the coil
    /// inlet throttled adiabatically.
    fn stream_inlet(&self, model: &CellModel<'_>, pressure_pa: f64) -> Result<FluidState> {
        if pressure_pa == self.inlet.pressure_pa.0 {
            return Ok(self.inlet);
        }
        let mut state = model.mixed_outlet(
            self.kind,
            self.inlet.phase,
            pressure_pa,
            self.inlet.enthalpy_j_kg.0,
        )?;
        state.enthalpy_j_kg = self.inlet.enthalpy_j_kg;
        Ok(state)
    }

    /// Gives `model` the refrigerant flow of a circuit's path, or of its second
    /// path to the Y-joint.
    fn enter_path(&self, model: &mut CellModel<'_>, (circuit, second): (usize, bool), mass: f64) {
        model.fluid_mass = mass;
        model.mass_flux = mass / self.geometry.flow_area_m2;
        let one = self.circuits.is_none() && self.streams.len() == 1;
        model.path = (!one).then_some((self.coil_circuit(circuit) as u32, second));
    }

    /// The coil's index of a circuit of this stage, for messages.
    fn coil_circuit(&self, circuit: usize) -> usize {
        self.circuits.map_or(circuit, |all| all[circuit])
    }

    /// The pressure a circuit's momentum balance starts from: its stream inlet
    /// pressures weighted by stream flow.
    fn circuit_inlet_pa(&self, circuit: usize, flows: &Flows) -> f64 {
        let (first, second) = self.circuit_streams[circuit];
        match second {
            Some(s) => {
                let (a, b) = (flows.masses[first], flows.masses[s]);
                (a * flows.inlets[first] + b * flows.inlets[s]) / (a + b)
            }
            None => flows.inlets[first],
        }
    }

    fn blank_branch(&self, index: usize, masses: &[f64]) -> BranchRating {
        BranchRating {
            circuit_index: index as u32,
            tube_count: self.layout.branches[index].tube_count(),
            mass_flow_kg_s: self.circuit_mass(index, masses),
            fluid_out: self.inlet,
            heat_to_air_w: 0.0,
            pressure: PressureLoss::default(),
            momentum_residual_pa: 0.0,
            fluid_out_subcooling_k: None,
            fluid_out_superheat_k: None,
            saturated_vapor_distance_m: None,
            tee: None,
            subcooling: self.layout.branches[index].subcooling,
        }
    }

    /// A circuit's outlet flow from the stream flows `masses`.
    fn circuit_mass(&self, circuit: usize, masses: &[f64]) -> f64 {
        let (first, second) = self.circuit_streams[circuit];
        masses[first] + second.map_or(0.0, |s| masses[s])
    }

    fn flow_key(&self, group: usize, flows: &Flows) -> Vec<u64> {
        let streams = &self.groups[group].streams;
        streams
            .iter()
            .map(|&s| flows.masses[s].to_bits())
            .chain(streams.iter().map(|&s| flows.inlets[s].to_bits()))
            .collect()
    }
}

/// The marching state of one circuit group. Groups touch disjoint circuits
/// and air lanes, so each can be rated on its own thread.
#[derive(Clone)]
struct Worker<'a> {
    model: CellModel<'a>,
    /// Ratings of the group's circuits, in `GroupLayout::circuits` order.
    branches: Vec<BranchRating>,
    paths: Vec<BranchPath>,
    /// Each circuit's second inlet path until its tee.
    seconds: Vec<Option<SecondPath>>,
    /// Latest outlet air of each lane, at `slot × segments + axial`.
    air: Vec<AirState>,
    /// Coupled layouts: the outlet of each row that feeds another row, at
    /// `row × lanes + lane`. Sweeps update it in place.
    air_rows: Vec<AirState>,
    /// Coupled layouts: each cell's refrigerant heat loss and straight-tube
    /// pressure loss in the last sweep, in schedule order.
    seeds: Vec<Option<[f64; 2]>>,
    boundaries: Vec<BoundaryPoint>,
    condensate: AirsideCondensation,
}

struct GroupOutcome {
    laminar: bool,
    coupling: Option<AirCoupling>,
}

struct Network<'a, 'b> {
    model: CellModel<'a>,
    shared: Shared<'b>,
    control: Option<&'b Control<'b>>,
    total_mass: f64,
    /// Outlet air of every lane after the recorded rating.
    air: Vec<AirState>,
    air_coupling: Option<AirCoupling>,
    airside_performance: Option<AirsidePerformance>,
    branches: Vec<BranchRating>,
    boundaries: Vec<BoundaryPoint>,
    condensate: AirsideCondensation,
    balance_tol: f64,
    workers: Vec<Worker<'a>>,
    /// Recent results of each group: its circuit flow bits and branch ratings.
    caches: Vec<Vec<(Vec<u64>, Vec<BranchRating>)>>,
    /// Flow-balancing trials evaluated so far.
    trial: u32,
    /// The flow split to start the balance from. Empty for the predictor's.
    start: Vec<f64>,
}

pub(super) fn storage_bytes(
    project: &super::Project,
    columns: usize,
    legs: usize,
) -> Option<usize> {
    if project.circuit_layout.is_none() && project.air_face_map.is_none() && !project.rows_differ()
    {
        return Some(0);
    }
    let lanes = columns.checked_mul(size_of::<face::Lane>() + size_of::<AirFaceLane>())?;
    let layout = legs.checked_mul(size_of::<ScheduledPass>() + 2 * size_of::<TubePass>())?;
    let tiles = project
        .air_face_map
        .as_ref()
        .map_or(0, |map| map.tiles.len());
    let coupling = if project
        .circuit_layout
        .as_ref()
        .is_some_and(|layout| layout.branches.iter().any(Circuit::flows_against_air))
    {
        let interfaces = usize::try_from(project.geometry.rows.checked_sub(1)?).ok()?;
        interfaces
            .checked_mul(columns)?
            .checked_mul(3 * size_of::<AirState>() + mixing::STATE_BYTES)?
    } else {
        0
    };
    layout
        .checked_add(lanes)?
        .checked_add(coupling)?
        .checked_add(tiles.checked_mul(3 * size_of::<face::Lane>())?)?
        .checked_add(16 * 1024)
}

/// Runs `work` on every job, on up to `threads` threads. The calling thread
/// reports the jobs' combined progress, from per-job cell counts of `sizes`.
/// Returns each job's result in job order, whatever the thread schedule.
fn run_jobs<J: Send, T: Send>(
    jobs: &mut [J],
    sizes: &[usize],
    threads: usize,
    progress: Option<(&dyn Fn(Progress), u32)>,
    work: impl Fn(&mut J, &mut dyn FnMut(usize)) -> Result<T> + Sync,
) -> Vec<Result<T>> {
    let total = sizes.iter().sum::<usize>();
    let mut done = vec![0usize; jobs.len()];
    let mut publish = |job: usize, complete: usize| {
        done[job] = complete;
        if let Some((report, trial)) = progress {
            report(Progress {
                complete: done.iter().sum(),
                total,
                trial,
            });
        }
    };
    let threads = threads.min(jobs.len());
    if threads <= 1 {
        return jobs
            .iter_mut()
            .enumerate()
            .map(|(index, job)| work(job, &mut |complete| publish(index, complete)))
            .collect();
    }
    let count = jobs.len();
    let queue = Mutex::new(jobs.iter_mut().enumerate());
    let mut results: Vec<Option<Result<T>>> = (0..count).map(|_| None).collect();
    thread::scope(|scope| {
        let (sender, receiver) = mpsc::channel::<(usize, usize)>();
        let handles: Vec<_> = (0..threads)
            .map(|_| {
                let sender = sender.clone();
                let (queue, work) = (&queue, &work);
                scope.spawn(move || {
                    let mut finished = Vec::new();
                    loop {
                        let next = queue.lock().ok().and_then(|mut jobs| jobs.next());
                        let Some((index, job)) = next else {
                            break;
                        };
                        let result = work(job, &mut |complete| {
                            let _ = sender.send((index, complete));
                        });
                        finished.push((index, result));
                    }
                    finished
                })
            })
            .collect();
        drop(sender);
        for (index, complete) in receiver {
            publish(index, complete);
        }
        for handle in handles {
            match handle.join() {
                Ok(finished) => {
                    for (index, result) in finished {
                        results[index] = Some(result);
                    }
                }
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
    });
    results
        .into_iter()
        .map(|result| {
            result.unwrap_or_else(|| {
                Err(Error::Numerical(
                    "a circuit group was not rated because a worker stopped".into(),
                ))
            })
        })
        .collect()
}

fn add_condensate(total: &mut AirsideCondensation, part: &AirsideCondensation) {
    total.wet_contact_fraction += part.wet_contact_fraction;
    total.condensate_kg_s += part.condensate_kg_s;
    total.condensate_enthalpy_w += part.condensate_enthalpy_w;
    total.sensible_heat_to_air_w += part.sensible_heat_to_air_w;
    if let (Some(sum), Some(fin)) = (total.fin.as_mut(), part.fin) {
        sum.wet_area_fraction += fin.wet_area_fraction;
        sum.efficiency += fin.efficiency;
    }
}

fn no_condensate(model: &CellModel<'_>) -> AirsideCondensation {
    AirsideCondensation {
        wet_contact_fraction: 0.0,
        condensate_kg_s: 0.0,
        condensate_enthalpy_w: 0.0,
        sensible_heat_to_air_w: 0.0,
        fin: model.plate_fin.as_ref().map(|_| FinPerformance::default()),
    }
}

/// Rates parallel circuits joined by ideal supply and return junctions.
///
/// Every circuit receives the supply state. Circuit flows are adjusted until the
/// circuits deliver equal outlet pressures, and the return junction mixes the
/// circuit outlets adiabatically at their mass-weighted pressure and enthalpy.
#[allow(clippy::too_many_arguments)]
pub(super) fn rate(
    model: CellModel<'_>,
    kind: PathKind,
    geometry: RoundDerived,
    inlet: FluidState,
    air_in: AirState,
    columns: usize,
    airside_performance: Option<AirsidePerformance>,
    partly_wet_lanes: &[super::partly_wet::Films],
    control: Option<&Control<'_>>,
    start: Option<&RefCell<CoilStart>>,
) -> Result<Rating> {
    let (project, air, rows) = (model.project, model.air, model.rows.clone());
    let given = Given {
        kind,
        geometry,
        inlet,
        air_in,
        columns,
        airside_performance,
        partly_wet_lanes,
        control,
    };
    if project.air_face_map.is_some() || !rows.differs() {
        let inflow = face::remap(&model, air_in, columns, control)?;
        let mut rating = rate_lanes(model, &given, inflow, start)?;
        if rows.differs() {
            zones::report_mapped(air, &mut rating, &rows)?;
        }
        return Ok(rating);
    }
    let fresh = RefCell::default();
    let start = start.unwrap_or(&fresh);
    let coolant = inlet.temperature_k;
    let division = zones::Division::new(project, air, rows.clone(), air_in, coolant, columns)?;
    let mut outlets = std::mem::take(&mut start.borrow_mut().zone_outlets);
    let rating = division.rate(&mut outlets, |lanes| {
        rate_lanes(model.clone(), &given, lanes, Some(start))
    })?;
    start.borrow_mut().zone_outlets = outlets;
    // The lanes of a trial division are not held to the published ranges.
    if model.envelope().is_strict() {
        for lane in rating.air_face_lanes.iter().filter(|l| l.position == 0) {
            let bank_mass = rows.bank_flow(
                lane.axial_index as usize,
                lane.dry_air_mass_flow_kg_s,
                columns,
            );
            model.zone_airside(
                geometry,
                lane.axial_index as usize,
                lane.air_in,
                bank_mass,
                coolant,
                Envelope::STRICT,
            )?;
        }
    }
    Ok(rating)
}

/// What a rating of parallel circuits is given, whatever its face lanes.
struct Given<'c> {
    kind: PathKind,
    geometry: RoundDerived,
    inlet: FluidState,
    air_in: AirState,
    columns: usize,
    airside_performance: Option<AirsidePerformance>,
    partly_wet_lanes: &'c [super::partly_wet::Films],
    control: Option<&'c Control<'c>>,
}

/// Rates the circuits with the air of `inflow` reaching the coil.
fn rate_lanes(
    model: CellModel<'_>,
    given: &Given<'_>,
    inflow: Vec<face::Lane>,
    start: Option<&RefCell<CoilStart>>,
) -> Result<Rating> {
    let &Given {
        kind,
        geometry,
        inlet,
        air_in,
        columns,
        airside_performance,
        partly_wet_lanes,
        control,
    } = given;
    let mut from = start.map(|s| s.borrow().clone()).unwrap_or_default();
    let project = model.project;
    let generated;
    let layout = if let Some(layout) = &project.circuit_layout {
        layout
    } else {
        generated = CircuitLayout::serpentine(&project.geometry)?;
        &generated
    };
    let air_mass = inflow.iter().map(|lane| lane.mass).sum::<f64>();
    let requested_air_mass = project.air.dry_air_mass_flow_kg_s.0;
    let air_mass_residual = air_mass - requested_air_mass;
    if !close(air_mass_residual, requested_air_mass, 1e-12) {
        return Err(Error::Numerical(
            "air face remap did not conserve dry-air mass".into(),
        ));
    }
    let nx = project.setup.segments_per_leg as usize;
    let mut lane_airside = Vec::new();
    if !partly_wet_lanes.is_empty() {
        if partly_wet_lanes.len() != inflow.len() {
            return Err(Error::Numerical(
                "partly wet face-lane films do not match the face lanes".into(),
            ));
        }
        lane_airside = allocate(inflow.len())?;
        for (index, films) in partly_wet_lanes.iter().enumerate() {
            let evaluated = model
                .partly_wet_lane(geometry, *films)
                .map_err(|error| face::lane_error(error, index / nx, index % nx))?;
            lane_airside.push(evaluated);
        }
    } else if (project.air_face_map.is_some() || model.rows.differs())
        && (airside_performance.is_some()
            || model.channel_airside.is_some()
            || airside::one_louvered_row(project))
    {
        lane_airside = allocate(inflow.len())?;
        // Every tube position has the same lanes when the air divides among
        // row zones. A trial of that division may leave the published ranges.
        let divided = project.air_face_map.is_none();
        let envelope = if divided && model.envelope().is_strict() {
            Envelope::QUIET
        } else {
            model.envelope()
        };
        for (index, lane) in inflow.iter().enumerate() {
            if index.is_multiple_of(64)
                && control.is_some_and(|c| c.cancelled.load(Ordering::Relaxed))
            {
                return Err(Error::Cancelled);
            }
            if divided && index >= nx {
                lane_airside.push(lane_airside[index - nx].clone());
                continue;
            }
            // A lane's face mass flux is that of the whole bank carrying this
            // flow: `columns` times its own, where the lanes are equal.
            let bank_mass = model.rows.bank_flow(index % nx, lane.mass, columns);
            let evaluated = model
                .zone_airside(
                    geometry,
                    index % nx,
                    lane.inlet,
                    bank_mass,
                    inlet.temperature_k,
                    envelope,
                )
                .map_err(|error| {
                    if divided {
                        error
                    } else {
                        face::lane_error(error, index / nx, index % nx)
                    }
                })?;
            lane_airside.push(evaluated);
        }
    }
    // Inlet and airside evaluations that precede the flow balance, kept
    // when the balancing trials' records are cleared.
    let setup_excursions = model.extrapolations();
    let common = Common {
        kind,
        geometry,
        air_in,
        columns,
        lane_airside,
        airside_performance,
        setup_excursions,
        air_mass,
        air_mass_residual,
        control,
    };
    if layout.branches.iter().any(|circuit| circuit.subcooling) {
        let rating = subcooling::rate(model, &common, layout, inlet, inflow, &mut from)?;
        if let Some(start) = start {
            start.replace(from);
        }
        return Ok(rating);
    }
    let stage = Stage {
        layout,
        circuits: None,
        inlet,
        inflow,
        mixed_inlet: project.air_face_map.is_some(),
        headers: true,
        start: from.main.take(),
    };
    let rated = rate_stage(model, &common, stage)?;
    if let Some(start) = start {
        from.main = Some(rated.end);
        start.replace(from);
    }
    Ok(rated.rating)
}

/// What every stage of a rating shares: the coil, its inlet air and face
/// lanes, and the airside evaluated at the inlet.
struct Common<'c> {
    kind: PathKind,
    geometry: RoundDerived,
    air_in: AirState,
    columns: usize,
    lane_airside: Vec<LaneAirside>,
    airside_performance: Option<AirsidePerformance>,
    setup_excursions: Vec<thermocoil_core::correlation::Excursion>,
    air_mass: f64,
    air_mass_residual: f64,
    control: Option<&'c Control<'c>>,
}

/// One set of parallel circuits between a supply and a return junction.
struct Stage<'l> {
    layout: &'l CircuitLayout,
    /// The coil's index of each circuit of `layout`, when the coil has others.
    circuits: Option<&'l [usize]>,
    inlet: FluidState,
    /// Each face lane's flow and the air reaching the stage's tubes.
    inflow: Vec<face::Lane>,
    /// The stage's inlet air is the mix of its lanes, not the coil inlet:
    /// with a face map, or after another stage.
    mixed_inlet: bool,
    /// The sized headers of the geometry, if any, join this stage.
    headers: bool,
    /// Where an earlier rating of the same circuits ended.
    start: Option<StageStart>,
}

/// The flow split and air-row states a stage settled at. A rating of the same
/// circuits at nearly the same inlet starts from them; it meets the same
/// tolerances from any start.
#[derive(Clone)]
pub(crate) struct StageStart {
    fractions: Vec<f64>,
    /// Row interfaces and cell seeds of each circuit group.
    groups: Vec<GroupStart>,
}

#[derive(Clone)]
struct GroupStart {
    air_rows: Vec<AirState>,
    seeds: Vec<Option<[f64; 2]>>,
}

/// Where a coil's earlier rating ended, for a nearby rating of the same coil:
/// another airflow pass, or another trial of a segment split.
#[derive(Clone, Default)]
pub(crate) struct CoilStart {
    main: Option<StageStart>,
    subcooling: Option<StageStart>,
    /// Outlet air of each row zone, when the rows end at different places.
    zone_outlets: Vec<AirState>,
}

/// A rated stage: its rating, the outlet air of every face lane, and the
/// state to start a nearby rating from.
struct Staged {
    rating: Rating,
    air: Vec<AirState>,
    end: StageStart,
}

/// Rates one stage of parallel circuits. A given start that cannot be rated
/// falls back to the usual one.
fn rate_stage(model: CellModel<'_>, common: &Common<'_>, mut stage: Stage<'_>) -> Result<Staged> {
    if let Some(start) = stage.start.take() {
        let from_start = Stage {
            inflow: stage.inflow.clone(),
            start: Some(start),
            ..stage
        };
        match rate_stage_from(model.clone(), common, from_start) {
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(_) => {}
            rated => return rated,
        }
    }
    rate_stage_from(model, common, stage)
}

fn rate_stage_from(model: CellModel<'_>, common: &Common<'_>, stage: Stage<'_>) -> Result<Staged> {
    let project = model.project;
    let Stage {
        layout,
        circuits,
        inlet,
        inflow,
        mixed_inlet,
        headers: with_headers,
        start,
    } = stage;
    let start = start.unwrap_or_else(|| StageStart {
        fractions: Vec::new(),
        groups: Vec::new(),
    });
    let (kind, geometry, air_in, columns, control) = (
        common.kind,
        common.geometry,
        common.air_in,
        common.columns,
        common.control,
    );
    let (air_mass, air_mass_residual) = (common.air_mass, common.air_mass_residual);
    let lane_airside = common.lane_airside.clone();
    let airside_performance = common.airside_performance;
    let setup_excursions = &common.setup_excursions;
    let nx = project.setup.segments_per_leg as usize;
    let mut schedule = allocate(geometry.tube_legs as usize)?;
    let coupled = layout.branches.iter().any(Circuit::flows_against_air);
    let scheduled_pass =
        |circuit: usize, second: bool, sequence: usize, tube: TubePass| ScheduledPass {
            circuit,
            second,
            sequence,
            tube,
            connector_k: layout.branches[circuit].connector_k(&project.setup, second, sequence),
        };
    if coupled {
        // A second inlet reaches its tee before the first path passes it.
        for (circuit, branch) in layout.branches.iter().enumerate() {
            if let Some(inlet) = &branch.second_inlet {
                schedule.extend(
                    inlet
                        .passes
                        .iter()
                        .enumerate()
                        .map(|(sequence, &tube)| scheduled_pass(circuit, true, sequence, tube)),
                );
            }
            schedule.extend(
                branch
                    .passes
                    .iter()
                    .enumerate()
                    .map(|(sequence, &tube)| scheduled_pass(circuit, false, sequence, tube)),
            );
        }
    } else {
        // Advancing in air-row order resolves both fluid dependencies in one
        // pass. A second inlet crosses no row after its tee's, and within a
        // row it is scheduled first, so it reaches its tee in time. A joint at
        // the outlet waits for both paths, whatever rows they are in.
        let mut next = vec![0; layout.branches.len()];
        let mut next_second = vec![0; layout.branches.len()];
        for row in 0..project.geometry.rows {
            for (circuit, branch) in layout.branches.iter().enumerate() {
                if let Some(inlet) = &branch.second_inlet {
                    let sequence = &mut next_second[circuit];
                    while let Some(&tube) =
                        inlet.passes.get(*sequence).filter(|tube| tube.row == row)
                    {
                        schedule.push(scheduled_pass(circuit, true, *sequence, tube));
                        *sequence += 1;
                    }
                }
                let sequence = &mut next[circuit];
                while let Some(&tube) = branch.passes.get(*sequence).filter(|tube| tube.row == row)
                {
                    schedule.push(scheduled_pass(circuit, false, *sequence, tube));
                    *sequence += 1;
                }
            }
        }
    }
    let mut air = allocate(columns)?;
    // A lane that crosses none of the stage's tubes leaves as it entered.
    air.extend(inflow.iter().map(|lane| lane.inlet));
    air.resize(columns, air_in);
    let mut streams = Vec::new();
    let mut circuit_streams = Vec::with_capacity(layout.branches.len());
    for (circuit, branch) in layout.branches.iter().enumerate() {
        streams.push(Stream {
            circuit,
            second: false,
        });
        let second = branch.second_inlet.as_ref().map(|_| {
            streams.push(Stream {
                circuit,
                second: true,
            });
            streams.len() - 1
        });
        circuit_streams.push((streams.len() - 1 - usize::from(second.is_some()), second));
    }
    let sets = air_groups(layout, project.geometry.tubes_per_row);
    let mut circuit_slot = vec![0; layout.branches.len()];
    let mut position_slot = vec![usize::MAX; project.geometry.tubes_per_row as usize];
    let mut groups = Vec::with_capacity(sets.len());
    let mut workers = Vec::with_capacity(sets.len());
    for (circuits, positions) in sets {
        for (slot, &circuit) in circuits.iter().enumerate() {
            circuit_slot[circuit] = slot;
        }
        for (slot, &position) in positions.iter().enumerate() {
            position_slot[position as usize] = slot;
        }
        let lanes = positions.len() * nx;
        let mut lane_air = allocate(lanes)?;
        for &position in &positions {
            let first = position as usize * nx;
            lane_air.extend(inflow[first..first + nx].iter().map(|lane| lane.inlet));
        }
        // Each sweep starts from the previous interface states; the first from the inlet face.
        let mut air_rows = Vec::new();
        if coupled {
            let interfaces = project.geometry.rows as usize - 1;
            air_rows = allocate(interfaces * lanes)?;
            for _ in 0..interfaces {
                air_rows.extend_from_slice(&lane_air);
            }
        }
        let mut seeds = Vec::new();
        if let Some(group) = start.groups.get(workers.len())
            && group.air_rows.len() == air_rows.len()
        {
            air_rows.clone_from(&group.air_rows);
            seeds.clone_from(&group.seeds);
        }
        workers.push(Worker {
            model: model.clone(),
            branches: allocate(circuits.len())?,
            paths: allocate(circuits.len())?,
            seconds: allocate(circuits.len())?,
            air: lane_air,
            air_rows,
            seeds,
            boundaries: Vec::new(),
            condensate: no_condensate(&model),
        });
        let group_schedule: Vec<ScheduledPass> = schedule
            .iter()
            .filter(|pass| circuits.contains(&pass.circuit))
            .copied()
            .collect();
        let mut tube_rows = vec![false; project.geometry.rows as usize * positions.len()];
        for pass in &group_schedule {
            if let Ok(slot) = positions.binary_search(&pass.tube.position) {
                tube_rows[pass.tube.row as usize * positions.len() + slot] = true;
            }
        }
        groups.push(GroupLayout {
            cells: group_schedule
                .iter()
                .map(|pass| model.rows.axial_cells(pass.tube.row) as usize)
                .sum(),
            schedule: group_schedule,
            tube_rows,
            streams: circuits
                .iter()
                .flat_map(|&c| {
                    let (first, second) = circuit_streams[c];
                    std::iter::once(first).chain(second)
                })
                .collect(),
            circuits,
            positions,
        });
    }
    let dry_water = project.setup.model == RatingModel::DrySinglePhase;
    let headers = if with_headers {
        headers::Headers::new(&model, kind, &project.geometry, layout, &streams, inlet)?
    } else {
        None
    };
    let caches = groups.iter().map(|_| Vec::new()).collect();
    let mut network = Network {
        total_mass: project.fluid.mass_flow_kg_s.0,
        shared: Shared {
            kind,
            layout,
            circuits,
            geometry,
            inlet,
            inflow,
            lane_airside,
            groups,
            streams,
            circuit_streams,
            circuit_slot,
            position_slot,
            coupled,
            cell_pressure_tol: if dry_water {
                CELL_PRESSURE_TOL_PA
            } else {
                PRESSURE_ABS_TOL_PA
            },
            cancelled: control.map(|c| c.cancelled),
            headers,
            mixed_inlet,
        },
        condensate: no_condensate(&model),
        model,
        control,
        air,
        air_coupling: None,
        airside_performance,
        branches: allocate(layout.branches.len())?,
        boundaries: Vec::new(),
        balance_tol: if dry_water {
            BALANCE_PRESSURE_TOL_PA
        } else {
            PHASE_BALANCE_PRESSURE_TOL_PA
        },
        workers,
        caches,
        trial: 0,
        start: start.fractions,
    };
    network.progress(0);
    let (fractions, iterations) = balance::solve(&mut network)?;
    // Report the correlation ranges of the accepted flow split only.
    {
        let mut log = network.model.excursions.borrow_mut();
        log.clear();
        log.merge(setup_excursions);
    }
    for worker in &network.workers {
        worker.model.excursions.borrow_mut().clear();
    }
    let mut segments = allocate(max_segments(project, network.model.cell_count)?)?;
    let laminar_entry = network.evaluate(&fractions, Some(&mut segments))?;
    let flows = network.shared.flows(&fractions, network.total_mass)?;
    let groups = network
        .workers
        .iter()
        .map(|worker| GroupStart {
            air_rows: worker.air_rows.clone(),
            seeds: worker.seeds.clone(),
        })
        .collect();
    segments.sort_by(|a, b| {
        a.circuit_index
            .cmp(&b.circuit_index)
            .then(a.second_inlet.cmp(&b.second_inlet))
            .then(a.path_distance_m.total_cmp(&b.path_distance_m))
    });
    let (rating, air) = network.finish(
        segments,
        &flows,
        air_in,
        air_mass,
        air_mass_residual,
        iterations,
        laminar_entry,
    )?;
    Ok(Staged {
        rating,
        air,
        end: StageStart { fractions, groups },
    })
}

impl Network<'_, '_> {
    fn progress(&self, complete: usize) {
        if let Some(c) = self.control {
            (c.progress)(Progress {
                complete,
                total: self.model.cell_count,
                trial: 0,
            });
        }
    }

    fn initial_fractions(&self) -> Result<Vec<f64>> {
        if self.start.len() == self.shared.streams.len() {
            return Ok(self.start.clone());
        }
        let layout = self.shared.layout;
        let roughness = self.model.project.geometry.roughness_m.0 / self.model.diameter;
        // A two-phase supply has no single viscosity. Its predictor uses a
        // constant friction factor, and the balance then uses the full solution.
        let viscosity = self.shared.inlet.transport.map(|t| t.viscosity_pa_s);
        if let Some(viscosity) = viscosity {
            positive("inlet fluid viscosity", viscosity)?;
        }
        let setup = &self.model.project.setup;
        let streams = self.shared.streams.len();
        let mut fractions = vec![1.0 / streams as f64; streams];
        // Resistance (velocity heads) of passes `range` of one path at flow
        // fraction `f`: straight-tube friction plus every fitting ahead of them.
        let resistance = |branch: &Circuit,
                          second: bool,
                          range: std::ops::Range<usize>,
                          f: f64|
         -> Result<f64> {
            let darcy = match viscosity {
                Some(viscosity) => {
                    let re = f * self.total_mass / self.shared.geometry.flow_area_m2
                        * self.model.diameter
                        / viscosity;
                    churchill_darcy_in(re, roughness, Envelope::QUIET)?
                }
                None => 0.02,
            };
            let legs = range.len() as f64;
            let rows = &self.model.rows;
            let friction = if rows.own_lengths() {
                let passes = match (&branch.second_inlet, second) {
                    (Some(inlet), true) => &inlet.passes,
                    _ => &branch.passes,
                };
                let length: f64 = passes[range.clone()]
                    .iter()
                    .filter_map(|tube| rows.row_length_m(tube.row))
                    .sum();
                darcy * length / self.model.diameter
            } else {
                darcy * self.model.project.geometry.finned_length_m.0 * legs / self.model.diameter
            };
            let r = if setup.u_joint_loss_k.is_none() && range == (0..branch.passes.len()) {
                // One coefficient for every return: the single-inlet sum.
                friction + (legs - 1.0) * setup.bend_loss_k + branch.connector_k(setup, second, 0)
            } else {
                friction
                    + range
                        .map(|sequence| branch.connector_k(setup, second, sequence))
                        .sum::<f64>()
            };
            positive("circuit resistance predictor", r)?;
            Ok(r)
        };
        // Adiabatic inlet-property predictor. The final balance uses the complete
        // thermal solution and signed acceleration on each path.
        for _ in 0..4 {
            let mut next = fractions.clone();
            for (branch, &(first, second)) in
                layout.branches.iter().zip(&self.shared.circuit_streams)
            {
                let (Some(inlet), Some(second)) = (&branch.second_inlet, second) else {
                    let r = resistance(branch, false, 0..branch.passes.len(), fractions[first])?;
                    next[first] = r.sqrt().recip();
                    continue;
                };
                // Quadratic losses: parallel inlets, then the shared passes.
                let tee = inlet.joins_at_pass;
                let a = resistance(branch, false, 0..tee, fractions[first])?;
                let b = resistance(branch, true, 0..inlet.passes.len(), fractions[second])?;
                // A Y-joint at the outlet leaves only its own loss.
                let shared = if branch.joins_at_outlet() {
                    setup.y_joint_k()
                } else {
                    resistance(
                        branch,
                        false,
                        tee..branch.passes.len(),
                        fractions[first] + fractions[second],
                    )?
                };
                let (ga, gb) = (a.sqrt().recip(), b.sqrt().recip());
                let total = ((ga + gb).powi(-2) + shared).sqrt().recip();
                next[first] = total * ga / (ga + gb);
                next[second] = total * gb / (ga + gb);
            }
            let sum = next.iter().sum::<f64>();
            for (f, value) in fractions.iter_mut().zip(next) {
                *f = value / sum;
            }
        }
        Ok(fractions)
    }

    /// The outlet header at the current circuit outlets, if sized.
    fn collector(&self) -> Result<Option<headers::Collector>> {
        self.shared
            .headers
            .as_ref()
            .map(|h| {
                h.collector(
                    &self.model,
                    self.shared.kind,
                    self.shared.inlet,
                    &self.branches,
                )
            })
            .transpose()
    }

    /// Outlet pressure of each stream's circuit, less its outlet header loss
    /// to the connection, raised by the stream's excess at its tee. All are
    /// equal only when every circuit discharges at one pressure and both
    /// inlets of every tee arrive at one pressure.
    fn stream_pressures(&self, pressures: &mut [f64]) -> Result<()> {
        let collector = self.collector()?;
        for (value, stream) in pressures.iter_mut().zip(&self.shared.streams) {
            let branch = &self.branches[stream.circuit];
            *value = branch.fluid_out.pressure_pa.0
                - collector
                    .as_ref()
                    .map_or(0.0, |c| c.paths[stream.circuit].total())
                + branch.tee.map_or(0.0, |tee| tee.excess_pa(stream.second));
        }
        Ok(())
    }

    fn cache(&mut self, group: usize, key: Vec<u64>, branches: Vec<BranchRating>) {
        let limit = self.shared.streams.len() + GROUP_CACHE;
        let cache = &mut self.caches[group];
        cache.retain(|(k, _)| *k != key);
        cache.insert(0, (key, branches));
        cache.truncate(limit);
    }

    /// The flows of a Jacobian column: those of `fractions`, entering at the
    /// header pressures of `base`. One stream's flow shifts the pressure at
    /// every take-off of a sized header, so a circuit whose own flow is
    /// unchanged would otherwise be rated again for each column.
    fn column_flows(&self, base: &[f64], fractions: &[f64]) -> Result<Flows> {
        let mut flows = self.shared.flows(base, self.total_mass)?;
        for (mass, fraction) in flows.masses.iter_mut().zip(fractions) {
            *mass = fraction * self.total_mass;
        }
        Ok(flows)
    }

    /// Stream pressures of a Jacobian column. The inlet header pressures stay
    /// at `base` while the circuits are rated, and each stream's own shift is
    /// carried to its outlet afterwards: over so small a step the loss along a
    /// path does not depend on its inlet pressure.
    fn column_pressures(
        &mut self,
        base: &[f64],
        fractions: &[f64],
        pressures: &mut [f64],
    ) -> Result<()> {
        let column = self.column_flows(base, fractions)?;
        let shifted = self.shared.flows(fractions, self.total_mass)?;
        self.evaluate_flows(&column, None)?;
        self.stream_pressures(pressures)?;
        for ((pressure, to), from) in pressures
            .iter_mut()
            .zip(&shifted.inlets)
            .zip(&column.inlets)
        {
            *pressure += to - from;
        }
        Ok(())
    }

    /// Rates, all at once, every group flow of `columns` that is not cached yet,
    /// so the balancing trials that follow find their results ready. Each job
    /// starts from a copy of its group's state and leaves the group unchanged.
    /// A job that fails is left to the trial that needs it, which reports it.
    /// The jobs and their starting states do not depend on the thread count,
    /// so neither does the rating.
    fn prefetch(&mut self, base: &[f64], columns: &[Vec<f64>]) {
        let mut jobs: Vec<(usize, Vec<u64>, Flows, Worker)> = Vec::new();
        for column in columns {
            // A column whose header cannot be rated is left to its evaluation.
            let Ok(flows) = self.column_flows(base, column) else {
                continue;
            };
            for group in 0..self.shared.groups.len() {
                let key = self.shared.flow_key(group, &flows);
                let known = self.caches[group].iter().any(|(k, _)| *k == key)
                    || jobs.iter().any(|(g, k, ..)| *g == group && *k == key);
                if !known {
                    jobs.push((group, key, flows.clone(), self.workers[group].clone()));
                }
            }
        }
        if jobs.len() < 2 {
            return;
        }
        self.trial += 1;
        let shared = &self.shared;
        let sizes: Vec<usize> = jobs
            .iter()
            .map(|(group, ..)| shared.groups[*group].cells)
            .collect();
        let progress = self.control.map(|c| (c.progress, self.trial));
        let results = run_jobs(
            &mut jobs,
            &sizes,
            rating_threads(),
            progress,
            |(group, _, flows, worker), report| {
                worker.rate(shared, &shared.groups[*group], flows, None, report)?;
                Ok(worker.branches.clone())
            },
        );
        for ((group, key, ..), result) in jobs.into_iter().zip(results) {
            if let Ok(branches) = result {
                self.cache(group, key, branches);
            }
        }
    }

    /// Rates the circuits at `fractions` of the supply flow. A balancing trial
    /// (no `records`) re-rates only the air-independent groups whose circuit
    /// flows it has not already rated; the recorded rating covers every group.
    /// Groups that need rating run in parallel.
    fn evaluate(&mut self, fractions: &[f64], records: Option<&mut Vec<Segment>>) -> Result<bool> {
        let flows = self.shared.flows(fractions, self.total_mass)?;
        self.evaluate_flows(&flows, records)
    }

    /// `evaluate` at given stream flows and header pressures.
    fn evaluate_flows(
        &mut self,
        flows: &Flows,
        records: Option<&mut Vec<Segment>>,
    ) -> Result<bool> {
        let recording = records.is_some();
        let circuits = self.shared.layout.branches.len();
        if self.branches.len() != circuits {
            let blank: Vec<_> = (0..circuits)
                .map(|i| self.shared.blank_branch(i, &flows.masses))
                .collect();
            self.branches = blank;
        }
        let groups = self.shared.groups.len();
        let mut active = vec![true; groups];
        if !recording {
            self.trial += 1;
            for (index, group) in self.shared.groups.iter().enumerate() {
                let key = self.shared.flow_key(index, flows);
                if let Some((_, cached)) = self.caches[index].iter().find(|(k, _)| *k == key) {
                    for (&circuit, branch) in group.circuits.iter().zip(cached) {
                        self.branches[circuit] = *branch;
                    }
                    active[index] = false;
                }
            }
            if !active.contains(&true) {
                return Ok(false);
            }
        }
        let shared = &self.shared;
        let nx = self.model.project.setup.segments_per_leg as usize;
        let mut jobs: Vec<(usize, &mut Worker)> = self
            .workers
            .iter_mut()
            .enumerate()
            .filter(|(index, _)| active[*index])
            .collect();
        let sizes: Vec<usize> = jobs
            .iter()
            .map(|(group, _)| shared.groups[*group].cells)
            .collect();
        let trial = if recording { 0 } else { self.trial };
        let progress = self.control.map(|c| (c.progress, trial));
        let sink = records.map(Mutex::new);
        let results = run_jobs(
            &mut jobs,
            &sizes,
            rating_threads(),
            progress,
            |(group, worker), report| {
                worker
                    .rate(shared, &shared.groups[*group], flows, sink.as_ref(), report)
                    .map_err(|error| worker.model.flow_error(error))
            },
        );
        let indices: Vec<usize> = jobs.iter().map(|(group, _)| *group).collect();
        let mut outcomes = Vec::with_capacity(results.len());
        for (group, result) in indices.into_iter().zip(results) {
            outcomes.push((group, result?));
        }
        let mut laminar = false;
        if recording {
            self.boundaries.clear();
            self.condensate = no_condensate(&self.model);
            self.air_coupling = None;
            self.model.flow_need.set(None);
        }
        for (index, outcome) in outcomes {
            let group = &self.shared.groups[index];
            let worker = &self.workers[index];
            for (&circuit, branch) in group.circuits.iter().zip(&worker.branches) {
                self.branches[circuit] = *branch;
            }
            if !recording {
                let key = self.shared.flow_key(index, flows);
                let branches = worker.branches.clone();
                self.cache(index, key, branches);
                continue;
            }
            laminar |= outcome.laminar;
            if let Some(coupling) = outcome.coupling {
                self.air_coupling = Some(match self.air_coupling.take() {
                    None => coupling,
                    Some(total) => AirCoupling {
                        sweeps: total.sweeps.max(coupling.sweeps),
                        maximum_interface_residual_j_kgda: total
                            .maximum_interface_residual_j_kgda
                            .max(coupling.maximum_interface_residual_j_kgda),
                    },
                });
            }
            self.boundaries.extend_from_slice(&worker.boundaries);
            let needs = [&self.model, &worker.model].map(|model| model.flow_need.get());
            self.model
                .flow_need
                .set(FlowNeed::larger(needs[0], needs[1]));
            add_condensate(&mut self.condensate, &worker.condensate);
            self.model
                .excursions
                .borrow_mut()
                .merge(worker.model.excursions.borrow().entries());
            for (slot, &position) in group.positions.iter().enumerate() {
                let first = position as usize * nx;
                self.air[first..first + nx]
                    .copy_from_slice(&worker.air[slot * nx..(slot + 1) * nx]);
            }
        }
        Ok(laminar)
    }
}

impl Worker<'_> {
    /// Rates one circuit group at `masses` (kg/s, by circuit). Coupled layouts
    /// sweep from the current interface states until they settle; a recorded
    /// rating then sweeps once more and checks the interface tolerance again.
    fn rate(
        &mut self,
        shared: &Shared<'_>,
        group: &GroupLayout,
        flows: &Flows,
        records: Option<&Mutex<&mut Vec<Segment>>>,
        report: &mut dyn FnMut(usize),
    ) -> Result<GroupOutcome> {
        if !shared.coupled {
            let nx = self.model.project.setup.segments_per_leg as usize;
            for (slot, &position) in group.positions.iter().enumerate() {
                let first = position as usize * nx;
                for (air, lane) in self.air[slot * nx..(slot + 1) * nx]
                    .iter_mut()
                    .zip(&shared.inflow[first..first + nx])
                {
                    *air = lane.inlet;
                }
            }
            let (laminar, _, _) = self.sweep(shared, group, flows, records, report)?;
            return Ok(GroupOutcome {
                laminar,
                coupling: None,
            });
        }
        let mut sweeps = 0;
        let mut residual = f64::INFINITY;
        let mut mixing = mixing::Mixing::default();
        // The plain result to return to if a combined start cannot be rated.
        let mut fallback: Option<Vec<AirState>> = None;
        loop {
            sweeps += 1;
            let start = self.interface_state();
            let outcome = self.sweep(shared, group, flows, None, report);
            let (change, noise) = match (outcome, fallback.take()) {
                (Ok((_, change, noise)), _) => (change, noise),
                (Err(Error::Cancelled), _) => return Err(Error::Cancelled),
                (Err(_), Some(plain)) if sweeps < MAX_AIR_SWEEPS => {
                    self.air_rows = plain;
                    mixing.clear();
                    continue;
                }
                (Err(error), _) => return Err(error),
            };
            if change <= coupling_tolerance(noise) {
                residual = change;
                break;
            }
            if sweeps == MAX_AIR_SWEEPS {
                return Err(Error::Numerical(format!(
                    "air row coupling did not converge in {MAX_AIR_SWEEPS} sweeps. Maximum interface change {change:.3e} J/kg dry air"
                )));
            }
            if change > 2.0 * residual {
                mixing.clear();
            }
            residual = change;
            if let Some(next) = mixing.next(&start, &self.interface_state()) {
                fallback = self.start_from(&next);
            }
        }
        let mut laminar = false;
        if records.is_some() {
            let (entry, change, noise) = self.sweep(shared, group, flows, records, report)?;
            if change > coupling_tolerance(noise) {
                return Err(Error::Numerical(format!(
                    "final air row interface residual {change:.3e} J/kg dry air exceeds tolerance"
                )));
            }
            sweeps += 1;
            residual = change;
            laminar = entry;
        }
        Ok(GroupOutcome {
            laminar,
            coupling: Some(AirCoupling {
                sweeps,
                maximum_interface_residual_j_kgda: residual,
            }),
        })
    }

    /// Enthalpy and scaled humidity of every row interface.
    fn interface_state(&self) -> Vec<f64> {
        self.air_rows
            .iter()
            .flat_map(|air| {
                [
                    air.enthalpy_j_kgda,
                    LATENT_SCALE_J_KG * air.humidity_ratio_kg_kgda,
                ]
            })
            .collect()
    }

    /// Replaces the row interfaces by a combined state and returns the earlier
    /// ones. Keeps them if any combined state is not moist air.
    fn start_from(&mut self, state: &[f64]) -> Option<Vec<AirState>> {
        let rows = self
            .air_rows
            .iter()
            .zip(state.as_chunks::<2>().0)
            .map(|(air, s)| {
                let humidity = if s[1] == LATENT_SCALE_J_KG * air.humidity_ratio_kg_kgda {
                    air.humidity_ratio_kg_kgda
                } else {
                    s[1] / LATENT_SCALE_J_KG
                };
                self.model
                    .air
                    .at_enthalpy(air.pressure_pa, s[0], humidity)
                    .ok()
                    .filter(|air| air.relative_humidity <= 1.0)
            })
            .collect::<Option<Vec<_>>>()?;
        Some(std::mem::replace(&mut self.air_rows, rows))
    }

    /// Marches the group's circuits once. Returns whether a laminar entrance
    /// was found, the largest air-row interface change, and the air enthalpy
    /// resolution of the cells (J/kg dry air).
    fn sweep(
        &mut self,
        shared: &Shared<'_>,
        group: &GroupLayout,
        flows: &Flows,
        records: Option<&Mutex<&mut Vec<Segment>>>,
        report: &mut dyn FnMut(usize),
    ) -> Result<(bool, f64, f64)> {
        let masses = &flows.masses[..];
        let project = self.model.project;
        let nx = project.setup.segments_per_leg;
        let dx = self.model.cell_dx;
        let kind = shared.kind;
        let lanes = group.positions.len() * nx as usize;
        self.branches.clear();
        self.paths.clear();
        self.seconds.clear();
        self.model.flow_need.set(None);
        for &circuit in &group.circuits {
            let branch = shared.blank_branch(circuit, masses);
            let (first, second) = shared.circuit_streams[circuit];
            // Each inlet path and, after a tee, the joined flow.
            let paths = [Some(masses[first]), second.map(|s| masses[s])];
            for mass in paths.into_iter().flatten().chain([branch.mass_flow_kg_s]) {
                kind.check_tube_envelope(
                    &project.geometry,
                    mass / shared.geometry.flow_area_m2,
                    self.model.envelope(),
                )
                .map_err(|error| circuit_error(error, shared.coil_circuit(circuit)))?;
            }
            self.branches.push(branch);
            let mut start = |stream: usize| -> Result<BranchPath> {
                let second = shared.streams[stream].second;
                shared.enter_path(&mut self.model, (circuit, second), masses[stream]);
                let fluid = shared.stream_inlet(&self.model, flows.inlets[stream])?;
                let condensing = if kind.condenser.is_some() {
                    Some(self.model.starting_position(fluid)?)
                } else {
                    None
                };
                Ok(BranchPath {
                    fluid,
                    condensing,
                    distance: 0.0,
                })
            };
            let path =
                start(first).map_err(|error| circuit_error(error, shared.coil_circuit(circuit)))?;
            self.paths.push(path);
            let second_path = second
                .map(|s| {
                    start(s).map_err(|error| circuit_error(error, shared.coil_circuit(circuit)))
                })
                .transpose()?;
            self.seconds.push(second_path.map(|path| SecondPath {
                path,
                heat_to_air_w: 0.0,
                pressure: PressureLoss::default(),
            }));
        }
        self.boundaries.clear();
        self.condensate = no_condensate(&self.model);

        let total = group.cells;
        if shared.coupled && self.seeds.len() != total {
            self.seeds = vec![None; total];
        }
        let mut complete = 0usize;
        let mut laminar_entry = false;
        let mut residual: f64 = 0.0;
        let mut noise: f64 = 0.0;
        let wet =
            project.setup.model == RatingModel::WetChilledWater || project.setup.dehumidifying;
        let wet_resolution = match (wet, self.model.plate_fin.is_some()) {
            (false, _) => 0.0,
            (true, true) => WET_FIN_RESOLUTION_J_KGDA,
            (true, false) => WET_WALL_RESOLUTION_J_KGDA,
        };
        let rows = self.model.rows.clone();
        let uneven = rows.uneven();
        let length = project.geometry.finned_length_m.0;
        for pass in &group.schedule {
            let local = shared.circuit_slot[pass.circuit];
            let branch = &mut self.branches[local];
            let (first, second) = shared.circuit_streams[pass.circuit];
            let tee = shared.layout.branches[pass.circuit].tee();
            let mass = match (pass.second, second, tee) {
                (true, Some(s), _) => masses[s],
                (false, _, Some(t)) if pass.sequence < t => masses[first],
                _ => branch.mass_flow_kg_s,
            };
            shared.enter_path(&mut self.model, (pass.circuit, pass.second), mass);
            self.model.bend_k = pass.connector_k;
            if !pass.second && tee == Some(pass.sequence) {
                let inlet = self.seconds[local].take().ok_or_else(|| {
                    Error::Numerical("a second inlet was not rated before its tee".into())
                })?;
                let second_mass = second.map_or(0.0, |s| masses[s]);
                join_at_tee(
                    &self.model,
                    shared,
                    branch,
                    &mut self.paths[local],
                    inlet,
                    (masses[first], second_mass),
                    [
                        flows.inlets[first],
                        second.map_or(flows.inlets[first], |s| flows.inlets[s]),
                    ],
                )
                .map_err(|error| circuit_error(error, shared.coil_circuit(pass.circuit)))?;
            }
            let (path, heat_sink, pressure_sink) = if pass.second {
                let inlet = self.seconds[local].as_mut().ok_or_else(|| {
                    Error::Numerical("a second inlet was rated after its tee".into())
                })?;
                (
                    &mut inlet.path,
                    &mut inlet.heat_to_air_w,
                    &mut inlet.pressure,
                )
            } else {
                (
                    &mut self.paths[local],
                    &mut branch.heat_to_air_w,
                    &mut branch.pressure,
                )
            };
            let slot = shared.position_slot[pass.tube.position as usize];
            let cells = rows.axial_cells(pass.tube.row);
            for step in 0..cells {
                if shared
                    .cancelled
                    .is_some_and(|cancelled| cancelled.load(Ordering::Relaxed))
                {
                    return Err(Error::Cancelled);
                }
                let axial = if pass.tube.reverse_axial {
                    cells - 1 - step
                } else {
                    step
                };
                let lane = pass.tube.position as usize * nx as usize + axial as usize;
                let local_lane = slot * nx as usize + axial as usize;
                self.model.air_mass = shared.inflow[lane].mass;
                if let Some(airside) = shared.lane_airside.get(lane) {
                    self.model.use_lane_airside(airside);
                }
                let row_cell = self.model.set_row_cell(pass.tube.row, axial);
                let row = pass.tube.row as usize;
                let air_in = if !shared.coupled {
                    self.air[local_lane]
                } else {
                    // The air after the lane's nearest earlier tube.
                    match (0..row)
                        .rev()
                        .find(|&r| group.has_tube(&rows, r, slot, axial))
                    {
                        Some(r) => self.air_rows[r * lanes + local_lane],
                        None => shared.inflow[lane].inlet,
                    }
                };
                let (heat_tol, _) = self.model.cell_tolerances(
                    self.model.fluid_mass * path.fluid.enthalpy_j_kg.0,
                    path.fluid.pressure_pa.0,
                );
                let before = path.fluid.enthalpy_j_kg.0;
                let condensing = path.condensing;
                let seed = self.seeds.get(complete).copied().flatten();
                self.model.seed.set(seed);
                let mut spans = self.model.rate_spans(
                    kind,
                    path.fluid,
                    air_in,
                    path.condensing.as_mut(),
                    step == 0,
                );
                if spans.is_err() && seed.is_some() {
                    self.model.seed.set(None);
                    path.condensing = condensing;
                    spans = self.model.rate_spans(
                        kind,
                        path.fluid,
                        air_in,
                        path.condensing.as_mut(),
                        step == 0,
                    );
                }
                let spans = spans.map_err(|error| {
                    cell_error(error, shared.coil_circuit(pass.circuit), pass.tube, axial)
                })?;
                let cell_start = pass.sequence as f64 * f64::from(nx) + f64::from(step);
                let mut start = if uneven {
                    path.distance
                } else {
                    cell_start * dx
                };
                let mut air_out = air_in;
                let (mut heat, mut water_removed, mut split) = (0.0, 0.0, false);
                let mut straight_loss = 0.0;
                for span in spans.into_iter().flatten() {
                    let cell = span.cell;
                    let length_m = self.model.cell_dx * span.fraction;
                    if let Some(transfer) = cell.airside_condensation {
                        let total = &mut self.condensate;
                        water_removed += transfer.condensate_kg_s;
                        total.wet_contact_fraction +=
                            transfer.wet_contact_fraction * span.fraction * row_cell.weight;
                        total.condensate_kg_s += transfer.condensate_kg_s;
                        total.condensate_enthalpy_w += transfer.condensate_enthalpy_w;
                        total.sensible_heat_to_air_w += transfer.sensible_heat_to_air_w;
                        if let (Some(sum), Some(fin)) = (total.fin.as_mut(), transfer.fin) {
                            let share = span.fraction * row_cell.fin_weight;
                            sum.wet_area_fraction += fin.wet_area_fraction * share;
                            sum.efficiency += fin.efficiency * share;
                        }
                    }
                    heat += cell.q;
                    split |= span.fraction != 1.0;
                    *heat_sink += cell.q;
                    add_pressure(pressure_sink, cell.pressure, 1.0);
                    straight_loss += cell.pressure.friction_pa + cell.pressure.acceleration_pa;
                    path.fluid = cell.fluid_out;
                    air_out = cell.air_out;
                    let midpoint_m = if span.fraction == 1.0 && !uneven {
                        (cell_start + 0.5) * dx
                    } else {
                        start + 0.5 * length_m
                    };
                    start += length_m;
                    path.distance = start;
                    if span.vapor_boundary && !pass.second {
                        branch.saturated_vapor_distance_m = Some(start);
                    }
                    let Some(sink) = records else {
                        continue;
                    };
                    laminar_entry |= !kind.condensing
                        && kind.boiling.is_none()
                        && kind.evaporator.is_none()
                        && !span.zone.is_some_and(CondenserZone::is_condensing)
                        && cell.reynolds < 2300.0
                        && rows.row_length_m(pass.tube.row).unwrap_or(length) / self.model.diameter
                            < 0.05 * cell.reynolds * cell.prandtl.max(1.0);
                    if let Some(boundary) = span.boundary {
                        self.boundaries.push(BoundaryPoint {
                            boundary,
                            circuit_index: Some(pass.circuit as u32),
                            path_distance_m: start,
                            pressure_pa_absolute: path.fluid.pressure_pa,
                            specific_enthalpy_j_kg: path.fluid.enthalpy_j_kg,
                            vapor_quality: path.fluid.molar_quality.ok_or_else(|| {
                                Error::Numerical(
                                    "condenser boundary has no saturation quality".into(),
                                )
                            })?,
                        });
                    }
                    let segment = Segment {
                        row: pass.tube.row,
                        position: pass.tube.position,
                        axial_index: axial,
                        circuit_index: Some(pass.circuit as u32),
                        microchannel_pass: None,
                        coil_segment: 0,
                        second_inlet: pass.second,
                        path_distance_m: midpoint_m,
                        length_m,
                        condenser_zone: span.zone,
                        evaporator_zone: span.evaporator_zone,
                        heat_to_air_w: cell.q,
                        fluid_out: cell.fluid_out,
                        air_out: cell.air_out,
                        fluid_film_w_m2k: cell.h_i,
                        air_film_w_m2k: self.model.air_film,
                        reynolds: cell.reynolds,
                        prandtl: cell.prandtl,
                        nusselt: cell.nusselt,
                        darcy_friction: cell.friction,
                        fin_efficiency: cell
                            .airside_condensation
                            .and_then(|wet| wet.fin)
                            .map_or(self.model.fin_efficiency, |fin| fin.efficiency),
                        tube_surface_k: cell.tube_surface_k,
                        ua_w_k: cell.ua,
                        pressure: cell.pressure,
                        fluid_inventory_kg: cell.inventory,
                        iterations: cell.iteration,
                        momentum_residual_pa: cell.momentum_residual,
                        thermal_residual_w: cell.thermal_residual,
                        airside_condensation: cell.airside_condensation,
                    };
                    sink.lock()
                        .map_err(|_| Error::Numerical("segment record lock is poisoned".into()))?
                        .push(segment);
                }
                if let Some(seed) = self.seeds.get_mut(complete) {
                    let cooling = mass * (before - path.fluid.enthalpy_j_kg.0);
                    *seed = (!split).then_some([cooling, straight_loss]);
                }
                if split {
                    air_out = self.model.air.at_enthalpy(
                        air_in.pressure_pa,
                        air_in.enthalpy_j_kgda + heat / self.model.air_mass,
                        air_in.humidity_ratio_kg_kgda - water_removed / self.model.air_mass,
                    )?;
                }
                if !pass.second {
                    branch.fluid_out = path.fluid;
                }
                let boundary = if split { BOUNDARY_RESOLUTION_W } else { 0.0 };
                noise = noise.max(
                    wet_resolution
                        + (heat_tol + boundary + super::REL_TOL * heat.abs()) / self.model.air_mass,
                );
                let depth = project.geometry.rows as usize;
                if shared.coupled && pass.tube.row + 1 < project.geometry.rows {
                    let previous = &mut self.air_rows[row * lanes + local_lane];
                    residual =
                        residual.max((air_out.enthalpy_j_kgda - previous.enthalpy_j_kgda).abs());
                    *previous = air_out;
                }
                // The lane leaves after its last tube.
                if !shared.coupled
                    || !(row + 1..depth).any(|r| group.has_tube(&rows, r, slot, axial))
                {
                    self.air[local_lane] = air_out;
                }
                complete += 1;
                if complete.is_multiple_of(16) || complete == total {
                    report(complete);
                }
            }
        }
        // Y-joints at the outlet join both paths after their last passes.
        for &circuit in &group.circuits {
            if !shared.layout.branches[circuit].joins_at_outlet() {
                continue;
            }
            let local = shared.circuit_slot[circuit];
            let (first, second) = shared.circuit_streams[circuit];
            let inlet = self.seconds[local].take().ok_or_else(|| {
                Error::Numerical("a second path was not rated before its Y-joint".into())
            })?;
            let second_mass = second.map_or(0.0, |s| masses[s]);
            let branch = &mut self.branches[local];
            let path = &mut self.paths[local];
            join_at_tee(
                &self.model,
                shared,
                branch,
                path,
                inlet,
                (masses[first], second_mass),
                [
                    flows.inlets[first],
                    second.map_or(flows.inlets[first], |s| flows.inlets[s]),
                ],
            )
            .and_then(|()| outlet_y_joint(&self.model, shared, branch, path))
            .map_err(|error| circuit_error(error, shared.coil_circuit(circuit)))?;
            branch.fluid_out = path.fluid;
        }
        for branch in &mut self.branches {
            let inlet = shared.circuit_inlet_pa(branch.circuit_index as usize, flows);
            let drop = inlet - branch.fluid_out.pressure_pa.0;
            branch.momentum_residual_pa = drop - branch.pressure.total();
            if !close(
                branch.momentum_residual_pa,
                drop,
                shared.cell_pressure_tol * branch.tube_count as f64 * f64::from(nx),
            ) {
                return Err(Error::Numerical(format!(
                    "momentum residual exceeds tolerance in circuit {}",
                    shared.coil_circuit(branch.circuit_index as usize) + 1
                )));
            }
        }
        Ok((laminar_entry, residual, noise))
    }
}

/// Joins a circuit's second inlet to its first path at their tee: an ideal
/// adiabatic mix at the mass-weighted pressure and enthalpy. The circuit's
/// pressure loss so far becomes the mass-weighted loss of its two inlets, so
/// its momentum balance stays exact through the tee.
fn join_at_tee(
    model: &CellModel<'_>,
    shared: &Shared<'_>,
    branch: &mut BranchRating,
    path: &mut BranchPath,
    second: SecondPath,
    (first_mass, second_mass): (f64, f64),
    inlets: [f64; 2],
) -> Result<()> {
    let nx = f64::from(model.project.setup.segments_per_leg);
    let circuit = &shared.layout.branches[branch.circuit_index as usize];
    let legs = [
        circuit.tee().unwrap_or_default(),
        circuit.second_inlet.as_ref().map_or(0, |s| s.passes.len()),
    ];
    for (((fluid, pressure), legs), inlet) in [
        (path.fluid, branch.pressure),
        (second.path.fluid, second.pressure),
    ]
    .into_iter()
    .zip(legs)
    .zip(inlets)
    {
        let drop = inlet - fluid.pressure_pa.0;
        if !close(
            drop - pressure.total(),
            drop,
            shared.cell_pressure_tol * legs as f64 * nx,
        ) {
            return Err(Error::Numerical(
                "momentum residual exceeds tolerance on an inlet path before its tee".into(),
            ));
        }
    }
    let mass = first_mass + second_mass;
    let (a, b) = (first_mass / mass, second_mass / mass);
    let (first, other) = (path.fluid, second.path.fluid);
    let mixed = model.mixed_outlet(
        shared.kind,
        shared.inlet.phase,
        a * first.pressure_pa.0 + b * other.pressure_pa.0,
        a * first.enthalpy_j_kg.0 + b * other.enthalpy_j_kg.0,
    )?;
    let mut pressure = PressureLoss::default();
    add_pressure(&mut pressure, branch.pressure, a);
    add_pressure(&mut pressure, second.pressure, b);
    branch.pressure = pressure;
    branch.heat_to_air_w += second.heat_to_air_w;
    branch.tee = Some(TeeRating {
        first_inlet_mass_flow_kg_s: first_mass,
        second_inlet_mass_flow_kg_s: second_mass,
        first_inlet_fluid: first,
        second_inlet_fluid: other,
        mixed_fluid: mixed,
        second_inlet_heat_to_air_w: second.heat_to_air_w,
        second_inlet_pressure: second.pressure,
    });
    path.fluid = mixed;
    // No tube follows a joint at the outlet.
    if path.condensing.is_some() && !circuit.joins_at_outlet() {
        path.condensing = Some(model.starting_position(mixed)?);
    }
    Ok(())
}

/// The loss of a Y-joint at the outlet, `K G² / (2 ρ)` on the joined flow at
/// the mixed outlet density, as every other fitting. The enthalpy is kept.
fn outlet_y_joint(
    model: &CellModel<'_>,
    shared: &Shared<'_>,
    branch: &mut BranchRating,
    path: &mut BranchPath,
) -> Result<()> {
    let k = model.project.setup.y_joint_k();
    if k == 0.0 {
        return Ok(());
    }
    let flux = branch.mass_flow_kg_s / shared.geometry.flow_area_m2;
    let loss = k * flux * flux / (2.0 * path.fluid.density_kg_m3);
    let fluid = model.mixed_outlet(
        shared.kind,
        shared.inlet.phase,
        path.fluid.pressure_pa.0 - loss,
        path.fluid.enthalpy_j_kg.0,
    )?;
    branch.pressure.bends_pa += loss;
    path.fluid = fluid;
    Ok(())
}

impl Network<'_, '_> {
    #[allow(clippy::too_many_arguments)]
    fn finish(
        mut self,
        segments: Vec<Segment>,
        flows: &Flows,
        reference_air: AirState,
        air_mass: f64,
        air_mass_residual: f64,
        iterations: u32,
        laminar_entry: bool,
    ) -> Result<(Rating, Vec<AirState>)> {
        let project = self.model.project;
        let kind = self.shared.kind;
        let nx = project.setup.segments_per_leg as usize;
        let rows = self.model.rows.clone();
        // The division of the air among row zones finds the air pressure loss.
        let divided = rows.differs() && project.air_face_map.is_none();
        let dry_water = project.setup.model == RatingModel::DrySinglePhase;
        let collector = self.collector()?;
        // Each circuit's prediction of the pressure at the outlet connection.
        let discharge = |circuit: usize, branch: &BranchRating| {
            branch.fluid_out.pressure_pa.0
                - collector.as_ref().map_or(0.0, |c| c.paths[circuit].total())
        };
        let pressure_spread = if collector.is_some() {
            balance::span(
                self.branches
                    .iter()
                    .enumerate()
                    .map(|(c, b)| discharge(c, b)),
            )
        } else {
            balance::pressure_spread(&self.branches)
        };
        let mut pressure = PressureLoss::default();
        let (mut outlet_p, mut outlet_h, mut branch_mass) = (0.0, 0.0, 0.0);
        for (circuit, branch) in self.branches.iter().enumerate() {
            let fraction = branch.mass_flow_kg_s / self.total_mass;
            outlet_p += fraction * discharge(circuit, branch);
            outlet_h += fraction * branch.fluid_out.enthalpy_j_kg.0;
            branch_mass += branch.mass_flow_kg_s;
            add_pressure(&mut pressure, branch.pressure, fraction);
        }
        let inlet_p = self.shared.inlet.pressure_pa.0;
        let header_rating = match (&self.shared.headers, &collector) {
            (Some(headers), Some(collector)) => {
                let supply = headers.supply_paths(&flows.masses)?;
                let mut inlet_header = PressureLoss::default();
                for (path, mass) in supply.iter().zip(&flows.masses) {
                    add_pressure(&mut inlet_header, *path, mass / self.total_mass);
                }
                let mut outlet_header = PressureLoss::default();
                for (path, branch) in collector.paths.iter().zip(&self.branches) {
                    add_pressure(
                        &mut outlet_header,
                        *path,
                        branch.mass_flow_kg_s / self.total_mass,
                    );
                }
                add_pressure(&mut pressure, inlet_header, 1.0);
                add_pressure(&mut pressure, outlet_header, 1.0);
                let largest = supply
                    .iter()
                    .chain(&collector.paths)
                    .map(|path| path.total().abs())
                    .fold(0.0, f64::max);
                if largest > headers::MAX_RELATIVE_LOSS * outlet_p.min(inlet_p) {
                    return Err(Error::Unsupported(format!(
                        "a header loses {:.1} kPa, more than {:.0}% of the absolute pressure. The constant-property header model does not apply: enlarge the header",
                        largest / 1000.0,
                        100.0 * headers::MAX_RELATIVE_LOSS
                    )));
                }
                let branches = self
                    .shared
                    .circuit_streams
                    .iter()
                    .enumerate()
                    .map(|(circuit, &(first, second))| headers::HeaderBranchRating {
                        circuit_index: circuit as u32,
                        inlet_header_pa: flows.inlets[first],
                        second_inlet_header_pa: second.map(|s| flows.inlets[s]),
                        outlet_header_pa: outlet_p + collector.paths[circuit].total(),
                    })
                    .collect();
                Some(headers::CircuitHeaderRating {
                    headers: headers.pipes(),
                    inlet_fluid: headers.supply_fluid(),
                    outlet_fluid: collector.fluid,
                    inlet_header_pressure: inlet_header,
                    outlet_header_pressure: outlet_header,
                    branches,
                })
            }
            _ => None,
        };
        let mass_residual = branch_mass - self.total_mass;
        if !close(mass_residual, self.total_mass, 1e-12) {
            return Err(Error::Numerical(
                "parallel circuit inlet mass balance failed".into(),
            ));
        }
        let fluid_out =
            self.model
                .mixed_outlet(kind, self.shared.inlet.phase, outlet_p, outlet_h)?;
        let air_in = if self.shared.mixed_inlet {
            face::mix(
                self.model.air,
                reference_air.pressure_pa,
                self.shared
                    .inflow
                    .iter()
                    .map(|lane| (lane.mass, lane.inlet)),
                air_mass,
            )?
        } else {
            reference_air
        };
        let isobaric_air_out = face::mix(
            self.model.air,
            air_in.pressure_pa,
            self.shared
                .inflow
                .iter()
                .zip(&self.air)
                .map(|(lane, state)| (lane.mass, *state)),
            air_mass,
        )?;
        let pressure_predicted = project.predicts_air_pressure_loss();
        let mut lane_losses = Vec::new();
        let mut channel_airside = self.model.channel_airside;
        if !self.shared.lane_airside.is_empty() {
            // Report the dry-air-mass-weighted mean of the lane evaluations.
            let weights: Vec<f64> = self
                .shared
                .inflow
                .iter()
                .map(|lane| lane.mass / air_mass)
                .collect();
            let lanes = &self.shared.lane_airside;
            // One louvered row has a film without the other terms.
            let described = if lanes.iter().all(|lane| lane.performance.is_some()) {
                1.0
            } else {
                let lanes = lanes.iter().zip(&weights);
                lanes
                    .filter(|(lane, _)| lane.performance.is_some())
                    .map(|(_, w)| w)
                    .sum()
            };
            if let Some(bank) = self.airside_performance.as_mut() {
                let mean = |field: fn(&AirsidePerformance) -> f64| {
                    let sum = lanes
                        .iter()
                        .zip(&weights)
                        .filter_map(|(lane, w)| lane.performance.as_ref().map(|p| w * field(p)))
                        .sum::<f64>();
                    sum / described
                };
                bank.inlet_moist_air_mass_flux_kg_m2s =
                    mean(|p| p.inlet_moist_air_mass_flux_kg_m2s);
                bank.reynolds_collar = mean(|p| p.reynolds_collar);
                bank.prandtl = mean(|p| p.prandtl);
                bank.colburn_j = mean(|p| p.colburn_j);
                bank.surface_friction_factor = mean(|p| p.surface_friction_factor);
                bank.film_w_m2k = mean(|p| p.film_w_m2k);
                bank.friction_loss_pa = 0.0;
                bank.acceleration_pa = 0.0;
            }
            if let Some(bank) = channel_airside.as_mut() {
                let mean = |field: fn(&ChannelPerformance) -> f64| {
                    lanes
                        .iter()
                        .zip(&weights)
                        .filter_map(|(lane, w)| lane.channel.as_ref().map(|c| w * field(c)))
                        .sum::<f64>()
                };
                bank.face_velocity_m_s = mean(|c| c.face_velocity_m_s);
                bank.channel_velocity_m_s = mean(|c| c.channel_velocity_m_s);
                bank.reynolds_hydraulic = mean(|c| c.reynolds_hydraulic);
                bank.prandtl = mean(|c| c.prandtl);
                bank.axial_coordinate = mean(|c| c.axial_coordinate);
                bank.nusselt = mean(|c| c.nusselt);
                bank.film_w_m2k = mean(|c| c.film_w_m2k);
            }
            if pressure_predicted && !divided && self.airside_performance.is_some() {
                lane_losses = allocate(lanes.len())?;
                let (mut friction, mut acceleration) = (0.0, 0.0);
                // The banks that stand for zones with one louvered row.
                let doubled = rows
                    .zones()
                    .iter()
                    .map(|zone| {
                        airside::one_louvered_row(&zone.project)
                            .then(|| zones::LossBank::of(zone, project.setup.airside_model))
                            .transpose()
                    })
                    .collect::<Result<Vec<_>>>()?;
                for (index, ((lane, outlet), w)) in
                    lanes.iter().zip(&self.air).zip(&weights).enumerate()
                {
                    let air = self.model.air;
                    let inflow = self.shared.inflow[index];
                    let zone = rows.zone_index(index % nx);
                    let rated = match (lane.performance, zone.and_then(|z| doubled[z].as_ref())) {
                        (Some(mut prediction), _) => {
                            let bank = zone
                                .map_or(self.shared.geometry, |zone| rows.zones()[zone].derived);
                            prediction
                                .drop(bank, air, inflow.inlet, *outlet)
                                .map(|drop| (prediction, drop))
                        }
                        (None, Some(bank)) => {
                            let mass = rows.bank_flow(index % nx, inflow.mass, weights.len());
                            let coolant = self.shared.inlet.temperature_k;
                            bank.drop(air, inflow.inlet, *outlet, mass, coolant)
                        }
                        (None, None) => {
                            lane_losses.push(0.0);
                            continue;
                        }
                    };
                    let (prediction, drop) =
                        rated.map_err(|error| face::lane_error(error, index / nx, index % nx))?;
                    friction += w * prediction.friction_loss_pa;
                    acceleration += w * prediction.acceleration_pa;
                    lane_losses.push(drop);
                }
                if let Some(bank) = self.airside_performance.as_mut() {
                    bank.friction_loss_pa = friction;
                    bank.acceleration_pa = acceleration;
                }
            }
        }
        let (air_out, air_pressure_loss_pa) = match self.airside_performance.as_mut() {
            Some(_) if divided || !pressure_predicted => (isobaric_air_out, None),
            Some(_) if !lane_losses.is_empty() => {
                // Lanes leave at their own static pressures. The mixed outlet
                // is reported at the flow-weighted mean pressure change.
                let drop = lane_losses
                    .iter()
                    .zip(&self.shared.inflow)
                    .map(|(loss, lane)| loss * lane.mass)
                    .sum::<f64>()
                    / air_mass;
                let outlet = self.model.air.at_enthalpy(
                    PressurePa(air_in.pressure_pa.0 - drop),
                    isobaric_air_out.enthalpy_j_kgda,
                    isobaric_air_out.humidity_ratio_kg_kgda,
                )?;
                (outlet, Some(drop))
            }
            Some(prediction) => {
                let (outlet, drop) = prediction.outlet(
                    self.shared.geometry,
                    self.model.air,
                    air_in,
                    isobaric_air_out,
                )?;
                (outlet, Some(drop))
            }
            None => (isobaric_air_out, None),
        };
        let heat = air_mass * (air_out.enthalpy_j_kgda - air_in.enthalpy_j_kgda);
        let tube_heat = self.total_mass * (self.shared.inlet.enthalpy_j_kg.0 - outlet_h);
        let condensate = self.condensate;
        let residual = heat + condensate.condensate_enthalpy_w - tube_heat;
        let lost_water =
            air_mass * (air_in.humidity_ratio_kg_kgda - air_out.humidity_ratio_kg_kgda);
        let vapor_residual = if kind.dehumidifying {
            lost_water - condensate.condensate_kg_s
        } else {
            air_mass * (air_out.humidity_ratio_kg_kgda - air_in.humidity_ratio_kg_kgda)
        };
        let heat_scale = heat.abs().max(tube_heat.abs());
        let energy_closed = if dry_water {
            close(residual, heat, 1e-6 * segments.len() as f64)
        } else {
            residual.is_finite() && residual.abs() <= 0.001_f64.max(0.001 * heat_scale)
        };
        let vapor_closed = if kind.dehumidifying {
            close(vapor_residual, lost_water, 1e-10)
        } else {
            close(vapor_residual, 0.0, 1e-12)
        };
        if !energy_closed || !vapor_closed {
            return Err(Error::Numerical(
                "whole-coil air, water or energy balance failed".into(),
            ));
        }
        let count = self.model.cell_count as f64;
        let airside_condensation = kind.dehumidifying.then(|| {
            let mut transfer = condensate;
            transfer.wet_contact_fraction = (transfer.wet_contact_fraction / count).clamp(0.0, 1.0);
            if let Some(fin) = transfer.fin.as_mut() {
                fin.wet_area_fraction = (fin.wet_area_fraction / count).clamp(0.0, 1.0);
                fin.efficiency = (fin.efficiency / count).clamp(0.0, 1.0);
            }
            AirsideCondensationBalance {
                transfer,
                coolant_heat_gain_w: -tube_heat,
                moisture_residual_kg_s: vapor_residual,
            }
        });
        let sensible_heat = if kind.dehumidifying {
            condensate.sensible_heat_to_air_w
        } else {
            heat
        };
        let mut air_face_lanes = Vec::new();
        if project.air_face_map.is_some() || divided {
            air_face_lanes = allocate(self.air.len())?;
            let lanes = &self.shared.lane_airside;
            air_face_lanes.extend(self.shared.inflow.iter().zip(&self.air).enumerate().map(
                |(index, (lane, outlet))| AirFaceLane {
                    position: (index / nx) as u32,
                    axial_index: (index % nx) as u32,
                    dry_air_mass_flow_kg_s: lane.mass,
                    air_in: lane.inlet,
                    air_out: *outlet,
                    air_film_w_m2k: lanes.get(index).map_or(self.model.air_film, |l| l.film),
                    air_pressure_loss_pa: lane_losses.get(index).copied(),
                    wet_area_fraction: None,
                },
            ));
        }
        let one_path = project.circuit_layout.is_none() && self.model.rows.own_lengths();
        let mut warnings = vec![if header_rating.is_some() {
            HEADERS_WARNING
        } else if one_path {
            super::SERIAL_PATH_NOTE
        } else {
            "Circuits share ideal inlet and outlet junctions. Headers and connectors have no heat transfer or inventory."
        }];
        if project.air_face_map.is_some()
            && project.geometry.arrangement == thermocoil_core::geometry::Arrangement::Staggered
        {
            warnings.push("Staggered rows share equal transverse-pitch face lanes. The half-pitch row offset and lateral air mixing between lanes are neglected, so face-map tiles should span several tube pitches.");
        }
        warnings.extend(self.model.bend_note());
        if project
            .coil_shape
            .as_ref()
            .is_some_and(|shape| !shape.uniform_air())
        {
            warnings.push(super::BEND_AIR_WARNING);
        }
        let plate_fin_note = project
            .geometry
            .fin
            .as_ref()
            .is_some_and(|fin| fin.enhanced.is_none());
        let performance = self.airside_performance.as_ref();
        if dry_water && !self.shared.lane_airside.is_empty() {
            warnings.push(self.model.warnings[0]);
            if plate_fin_note {
                warnings.push(super::dry_fin::PLATE_FIN_NOTE);
            }
            super::path::append_cut_fin_warnings(&mut warnings, project, performance);
            if laminar_entry {
                warnings.push(
                    "Laminar thermal or hydraulic entrance length may exceed the straight leg length.",
                );
            }
            if !self.model.excursions.borrow().is_empty() {
                warnings.push(super::EXTRAPOLATION_WARNING);
            }
        } else if dry_water {
            warnings.push(if pressure_predicted {
                "Airside prediction uses a bank-average film at the inlet and estimates the core face pressure change. Thermal cells use inlet air pressure and equal transverse pitch bands."
            } else if project.setup.airside_model.is_prescribed() {
                super::SUPPLIED_FILM_NOTES[1]
            } else {
                self.model.warnings[0]
            });
            if plate_fin_note {
                warnings.push(super::dry_fin::PLATE_FIN_NOTE);
            }
            super::path::append_cut_fin_warnings(&mut warnings, project, performance);
            if laminar_entry {
                warnings.push(
                    "Laminar thermal or hydraulic entrance length may exceed the straight leg length.",
                );
            }
            if !self.model.excursions.borrow().is_empty() {
                warnings.push(super::EXTRAPOLATION_WARNING);
            }
        } else {
            if kind.refrigerant().is_some() && header_rating.is_none() && !one_path {
                warnings.push("The supply junction gives every circuit the same refrigerant state. Phase separation in the distributor and return header is not modeled.");
            }
            warnings.push(self.model.warnings[0]);
            kind.append_warnings(&mut warnings, &self.model, performance, laminar_entry);
        }
        let drop = self.shared.inlet.pressure_pa.0 - outlet_p;
        if pressure_spread > self.balance_tol + 1e-8 * drop.abs() {
            return Err(Error::Numerical(format!(
                "accepted circuit outlet pressures differ by {pressure_spread:.3} Pa"
            )));
        }
        let tees = self.branches.iter().filter_map(|b| b.tee);
        let tee_spread = tees
            .clone()
            .map(|tee| (tee.excess_pa(false) - tee.excess_pa(true)).abs())
            .fold(0.0, f64::max);
        if tee_spread > self.balance_tol + 1e-8 * drop.abs() {
            return Err(Error::Numerical(format!(
                "accepted inlet pressures at a tee differ by {tee_spread:.3} Pa"
            )));
        }
        if tees.count() > 0 {
            warnings.push("Circuits joined at Y-joints: the two flows balance to one pressure at the joint and mix adiabatically. The Y-joint has the entered Y-joint loss coefficient on the joined flow, and no heat transfer or inventory.");
        }
        let outlet = kind.outlet(&self.model, self.shared.inlet, fluid_out, self.total_mass)?;
        for branch in &mut self.branches {
            let conditions = kind.outlet(
                &self.model,
                self.shared.inlet,
                branch.fluid_out,
                branch.mass_flow_kg_s,
            )?;
            branch.fluid_out_subcooling_k = conditions.subcooling_k;
            branch.fluid_out_superheat_k = conditions.superheat_k;
        }
        let face_velocity = self
            .shared
            .inflow
            .iter()
            .map(|lane| lane.mass * lane.inlet.volume_m3_kgda)
            .sum::<f64>()
            / self.shared.geometry.frontal_area_m2;
        let dry_effective_film = if rows.own_lengths() {
            let mut lane_model = self.model.clone();
            let mut conductance = 0.0;
            for index in 0..self.shared.inflow.len() {
                if let Some(airside) = self.shared.lane_airside.get(index) {
                    lane_model.use_lane_airside(airside);
                }
                let axial = (index % nx) as u32;
                for row in (0..project.geometry.rows).filter(|&r| axial < rows.axial_cells(r)) {
                    let cell = lane_model.set_row_cell(row, axial);
                    conductance += lane_model.dry_conductance(cell.tube_area);
                }
            }
            let geometry = self.shared.geometry;
            conductance / (geometry.primary_area_m2 + geometry.secondary_area_m2)
        } else if self.shared.lane_airside.is_empty() {
            self.model.dry_effective_air_film(self.shared.geometry)
        } else {
            let mut lane_model = self.model.clone();
            let mut sum = 0.0;
            for (lane, airside) in self.shared.inflow.iter().zip(&self.shared.lane_airside) {
                lane_model.use_lane_airside(airside);
                sum += lane.mass * lane_model.dry_effective_air_film(self.shared.geometry);
            }
            sum / air_mass
        };
        let lane_air = std::mem::take(&mut self.air);
        let mut boundaries = self.boundaries;
        boundaries.sort_by(|a, b| {
            a.circuit_index
                .cmp(&b.circuit_index)
                .then(a.path_distance_m.total_cmp(&b.path_distance_m))
        });
        let rating = Rating {
            model_version: if !dry_water {
                kind.model_version(&self.model)
            } else if self.air_coupling.is_some() {
                "dry-water-cross-counterflow-circuits/2"
            } else {
                "dry-water-parallel-circuits/2"
            },
            software_version: env!("CARGO_PKG_VERSION"),
            fluid_provider_version: self.model.fluid.version().into(),
            air_provider_version: self.model.air.version().into(),
            inputs: project.clone(),
            geometry: super::RatedGeometry::Round(self.shared.geometry),
            fluid_in: self.shared.inlet,
            fluid_out,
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
            saturated_vapor_boundary: None,
            face_velocity_m_s: face_velocity,
            ua_w_k: segments.iter().map(|s| s.ua_w_k).sum(),
            pressure,
            total_fluid_pressure_loss_pa: drop,
            energy_residual_w: residual,
            relative_energy_residual: if dry_water {
                (heat.abs() > 0.001).then(|| residual / heat.abs())
            } else {
                (heat_scale > 0.001).then(|| residual / heat_scale)
            },
            momentum_residual_pa: drop - pressure.total(),
            air_pressure_loss_pa,
            dry_effective_air_film_w_m2k: Some(dry_effective_film),
            airside_performance: self.airside_performance,
            channel_airside_performance: channel_airside,
            louver_airside_performance: None,
            partly_wet_airside_performance: None,
            fan_operating_point: None,
            cabinet_airflow: None,
            circuits: Some(CircuitRating {
                branches: self.branches,
                outlet_pressure_spread_pa: pressure_spread,
                tube_mass_residual_kg_s: mass_residual,
                air_mass_residual_kg_s: air_mass_residual,
                air_vapor_residual_kg_s: vapor_residual,
                balance_iterations: iterations,
                air_coupling: self.air_coupling,
                headers: header_rating,
                liquid_header: None,
            }),
            microchannel: None,
            air_face_lanes,
            row_zones: Vec::new(),
            warnings,
            extrapolations: self.model.extrapolations(),
            coil_segments: Vec::new(),
            segment_balance: None,
            segments,
            flow_need: self.model.flow_need.get(),
        };
        Ok((rating, lane_air))
    }
}

pub(crate) fn add_pressure(target: &mut PressureLoss, pressure: PressureLoss, scale: f64) {
    target.friction_pa += scale * pressure.friction_pa;
    target.bends_pa += scale * pressure.bends_pa;
    target.acceleration_pa += scale * pressure.acceleration_pa;
}

fn circuit_error(error: Error, circuit: usize) -> Error {
    let location = |reason: String| format!("circuit {}: {reason}", circuit + 1);
    match error {
        Error::Unsupported(reason) => Error::Unsupported(location(reason)),
        Error::Property(reason) => Error::Property(location(reason)),
        Error::Numerical(reason) => Error::Numerical(location(reason)),
        other => other,
    }
}

fn cell_error(error: Error, circuit: usize, tube: TubePass, axial: u32) -> Error {
    let location = |reason: String| {
        format!(
            "circuit {}, row {}, tube {}, axial cell {}: {reason}",
            circuit + 1,
            tube.row + 1,
            tube.position + 1,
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
