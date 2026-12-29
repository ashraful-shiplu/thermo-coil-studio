//! Round-tube coils whose tube rows have their own lengths.
//!
//! The ends of the rows divide the face into zones ([`thermocoil_core::rows`]).
//! Along one zone the air crosses the same rows, so the airside correlations
//! see a zone as a bank of its own: the fins, pitches and core height of the
//! coil, with as many rows as are there. The plate fins stand across the tubes
//! and keep the air of neighboring zones apart inside the core.
//!
//! With even approach air, the coil takes its air from one total pressure and
//! passes it on to one static pressure. All zones then have the same
//!
//! `X = Δp + ½ ρ_in V²`
//!
//! where `Δp` is the core static pressure change of the zone's own rows and
//! `V` its face velocity. [`Division`] finds the face velocities that give one
//! `X` and carry the airflow of the coil. An entered face map or a calculated
//! cabinet airflow sets the air over the face instead.

use std::{ops::Range, sync::Arc};

use serde::{Deserialize, Serialize};
use thermocoil_core::{
    Error, Result,
    correlation::Envelope,
    geometry::RoundDerived,
    model::{AirProperties, AirState, AirsideModel, Project},
    positive,
    rows::{RowMesh, RowPlan},
    units::{PressurePa, TemperatureK},
};

use super::{AirsidePerformance, CellNominal, Rating, airside, network::face, selection};

/// Rating note of rows that end at different places.
const ROW_ZONES_NOTE: &str = "The tube rows end at different places, so along part of the coil the air crosses fewer rows. Each stretch between two row ends is rated as a coil of the rows it has. The fins are taken to keep the air of neighboring stretches apart inside the coil, and the space beside a shorter row is taken as open to the air.";
/// Notes on how the air divides among the zones.
const OWN_LOSS_NOTE: &str = "The inlet air divides among these stretches so that each takes it from one total pressure ahead of the coil to one static pressure behind it. A stretch with fewer rows passes more air per face area.";
const DRY_LOSS_NOTE: &str = "The inlet air divides among these stretches at equal pressure loss, so a stretch with fewer rows passes more air per face area. This rating has no air pressure loss of its own, so the division uses the friction correlation of the same fins, dry and clean.";
const ROW_COUNT_NOTE: &str = "The inlet air divides among these stretches at equal pressure loss, so a stretch with fewer rows passes more air per face area. No friction correlation covers these fins, so the division takes the loss as proportional to the number of rows and to the face velocity to the power of 1.6. Enter an air face map if the air velocities are known.";
pub(super) const ONE_ROW_NOTE: &str = "The friction equation of these fins starts at two tube rows. A stretch with one row is taken to have half the friction of two rows.";
pub(super) const MAPPED_NOTE: &str = "The air face map sets the air over the whole coil, also along the stretches with fewer rows. The coil resists the air less there, so the map should show the higher air velocities.";
/// Rating note of a bent coil whose rows have their own lengths.
pub(super) const BENT_ROWS_WARNING: &str = "Bent coil: each tube row has the finned length entered for it, with its fins at the entered pitch along the row. A cell's air film is that of its face lane, without the radial change in face velocity across the depth of a bend.";
/// The first note of a rating whose air film follows a correlation in every
/// zone: with its air pressure loss, on wet surfaces, and on fouled fins.
pub(super) const ZONE_FILM_NOTES: [&str; 3] = [
    "Each stretch between two row ends uses the airside correlation at its own face velocity and number of rows. Thermal cells use inlet air pressure and equal transverse pitch bands.",
    "Each stretch between two row ends uses the dry airside correlation at its own face velocity and number of rows. The film is applied as the sensible film on wet surfaces, as in the Threlkeld and AHRI 410 methods. Air pressure loss is not predicted.",
    "Each stretch between two row ends uses the airside correlation of clean fins at its own face velocity and number of rows, in series with the entered air fouling. Air pressure loss is not predicted for fouled fins.",
];

/// Exponent of an unknown coil loss over velocity. Finned coils lie between
/// laminar 1 and turbulent 2.
pub(super) const LOSS_EXPONENT: f64 = 1.6;
/// Change of the zones' face velocities between two ratings, relative, at
/// which the division of the air has settled.
const DIVISION_TOLERANCE: f64 = 1e-6;
/// Ratings of the coil until the division settles. The heating of the air
/// changes the loss of a zone by a few percent only, so each rating brings the
/// division some thirty times closer.
const MAX_DIVISIONS: u32 = 20;
/// Relative agreement of the zone losses in one division.
const LOSS_TOLERANCE: f64 = 1e-9;
/// Part of the airflow range of a coil that is left out at both ends for a fan
/// search. The heated air divides a little differently from the inlet air, for
/// which the range is found.
const RANGE_MARGIN: f64 = 0.02;

/// The terms of one axial cell, where the cells of a coil differ.
#[derive(Clone, Copy)]
pub(super) struct RowCell {
    /// Tube length over that of the nominal cell.
    pub scale: f64,
    /// Bare outside tube area.
    pub tube_area: f64,
    pub fin_area: f64,
    /// Outside area over that of the mean cell, and the same for the fins.
    pub weight: f64,
    pub fin_weight: f64,
}

/// The coil as a bank with the rows of one zone.
pub(super) struct ZoneBank {
    /// The coil with only these rows, along the whole face and flat.
    pub project: Project,
    pub derived: RoundDerived,
    /// The rows, counted from 0 at the air inlet.
    pub rows: Vec<u32>,
    pub from_m: f64,
    pub to_m: f64,
    /// Its axial cells.
    pub cells: Range<usize>,
}

impl ZoneBank {
    fn length_m(&self) -> f64 {
        self.to_m - self.from_m
    }

    /// Names the zone in an error of its airside.
    pub fn located(&self, error: Error) -> Error {
        let located = |reason: String| {
            format!(
                "from {:.3} m to {:.3} m along the coil, with {} tube {}: {reason}",
                self.from_m,
                self.to_m,
                self.rows.len(),
                if self.rows.len() == 1 { "row" } else { "rows" }
            )
        };
        match error {
            Error::Unsupported(reason) => Error::Unsupported(located(reason)),
            Error::Property(reason) => Error::Property(located(reason)),
            Error::Numerical(reason) => Error::Numerical(located(reason)),
            other => other,
        }
    }
}

/// The rows of a coil in which each has its own length.
struct OwnRows {
    plan: RowPlan,
    mesh: RowMesh,
    zones: Vec<ZoneBank>,
}

/// The axial cells of a round-tube coil, row by row.
#[derive(Default)]
pub(super) struct RowGrid {
    segments: usize,
    /// At `row × segments + axial`. Empty when every cell is the nominal one.
    cells: Vec<RowCell>,
    own: Option<OwnRows>,
}

/// Whether the entered row lengths make a coil other than the one with its
/// finned length on every row.
fn has_own_lengths(project: &Project) -> bool {
    let finned = project.geometry.finned_length_m.0;
    project.own_row_lengths().is_some_and(|lengths| {
        project.coil_shape.is_some() || lengths.iter().any(|length| length.0 != finned)
    })
}

/// The coil with `rows` of its rows, flat and all as long as the face.
fn bank_of(project: &Project, rows: u32) -> Result<(Project, RoundDerived)> {
    let mut bank = project.clone();
    bank.circuit_layout = None;
    bank.air_face_map = None;
    bank.coil_shape = None;
    bank.fan_system = None;
    bank.cabinet = None;
    bank.second_segment = None;
    let g = &mut bank.geometry;
    // Row shares of what is entered for the whole depth.
    let share = f64::from(rows) / f64::from(g.rows);
    g.rows = rows;
    g.row_lengths_m = None;
    g.headers = None;
    if let Some(envelope) = g.envelope.as_mut() {
        envelope.depth_m.0 *= share;
    }
    if let Some(enhanced) = g.fin.as_mut().and_then(|fin| fin.enhanced.as_mut()) {
        enhanced.area_m2_per_fin *= share;
        enhanced.mass_kg_per_fin *= share;
    }
    let derived = bank.derive_geometry()?;
    Ok((bank, derived))
}

/// The banks that the airside correlations see: the coil itself or, where its
/// tube rows have their own lengths, the rows of each stretch between two row
/// ends. The one with every row comes first.
pub(super) fn banks(project: &Project) -> Result<Vec<Project>> {
    if !has_own_lengths(project) {
        return Ok(vec![project.clone()]);
    }
    project
        .row_plan()?
        .zones
        .iter()
        .map(|zone| Ok(bank_of(project, zone.rows.len() as u32)?.0))
        .collect()
}

/// Axial cells of all tubes with `segments` along the face.
pub(super) fn cell_count(project: &Project, d: RoundDerived, segments: u32) -> Result<usize> {
    let too_many = || Error::Input("mesh size exceeds the addressable range".into());
    if !has_own_lengths(project) {
        return usize::try_from(d.tube_legs)
            .ok()
            .and_then(|legs| legs.checked_mul(segments as usize))
            .ok_or_else(too_many);
    }
    let cells: u64 = project
        .row_plan()?
        .mesh(segments)?
        .row_cells
        .iter()
        .map(|&cells| u64::from(cells))
        .sum();
    cells
        .checked_mul(u64::from(project.geometry.tubes_per_row))
        .and_then(|count| usize::try_from(count).ok())
        .ok_or_else(too_many)
}

impl RowGrid {
    /// The cells of `project`, without their terms: see [`Self::fill`].
    pub fn new(project: &Project) -> Result<Self> {
        let segments = project.setup.segments_per_leg;
        let mut grid = Self {
            segments: segments as usize,
            ..Self::default()
        };
        if !has_own_lengths(project) {
            return Ok(grid);
        }
        let plan = project.row_plan()?;
        let mesh = plan.mesh(segments)?;
        let mut zones = Vec::with_capacity(plan.zones.len());
        for (index, zone) in plan.zones.iter().enumerate() {
            let (bank, derived) = bank_of(project, zone.rows.len() as u32)?;
            zones.push(ZoneBank {
                project: bank,
                derived,
                rows: zone.rows.clone(),
                from_m: zone.from_m,
                to_m: zone.to_m,
                cells: mesh.zone_starts[index] as usize..mesh.zone_starts[index + 1] as usize,
            });
        }
        grid.own = Some(OwnRows { plan, mesh, zones });
        Ok(grid)
    }

    /// Finds the terms of every cell from those of the nominal one, where the
    /// cells differ.
    ///
    /// Without row lengths, a bend stretches the tube of a row by
    /// `1 + e θ_cell / Δx` between the same fins, where `e` is the row's radial
    /// offset from mid-depth and `θ_cell` the angle turned within the cell. A
    /// row of its own length has its tube and fin area evenly along it.
    pub fn fill(&mut self, project: &Project, d: RoundDerived, n: &CellNominal) -> Result<()> {
        let g = &project.geometry;
        let shape = project.coil_shape.as_ref();
        let Some(own) = &self.own else {
            let Some(shape) = shape else {
                return Ok(());
            };
            self.cells = super::allocate(g.rows as usize * self.segments)?;
            for row in 0..g.rows {
                let offset = shape.offset_m(d.depth_m, g.tube_center_yz(row, 0)[1]);
                for axial in 0..self.segments {
                    let from = axial as f64 * n.dx;
                    let turned = shape.turned_rad(d.depth_m, from, from + n.dx);
                    let scale = 1.0 + offset * turned / n.dx;
                    positive("bent row cell length", scale)?;
                    self.cells.push(RowCell {
                        scale,
                        tube_area: n.tube_area + n.perimeter * n.dx * (scale - 1.0),
                        ..n.cell()
                    });
                }
            }
            return Ok(());
        };
        let tubes = f64::from(g.tubes_per_row);
        let mut cells = super::allocate(g.rows as usize * self.segments)?;
        for (row, part) in project.row_parts()?.iter().enumerate() {
            for length in own.plan.cell_lengths_m(row, &own.mesh, shape, d.depth_m) {
                positive("row cell length", length)?;
                let share = length / part.length_m / tubes;
                let tube_area = part.primary_area_m2 * share;
                let fin_area = part.secondary_area_m2 * share;
                cells.push(RowCell {
                    scale: length / n.dx,
                    tube_area,
                    fin_area,
                    weight: (tube_area + fin_area) / (n.tube_area + n.fin_area),
                    fin_weight: if n.fin_area > 0.0 {
                        fin_area / n.fin_area
                    } else {
                        1.0
                    },
                });
            }
            // The row has no tube beyond its end.
            let nothing = RowCell {
                scale: 0.0,
                tube_area: 0.0,
                fin_area: 0.0,
                weight: 0.0,
                fin_weight: 0.0,
            };
            cells.resize((row + 1) * self.segments, nothing);
        }
        self.cells = cells;
        Ok(())
    }

    /// Whether the cells of the coil differ: it is bent, or its rows have their
    /// own lengths.
    pub fn uneven(&self) -> bool {
        !self.cells.is_empty()
    }

    /// Whether each row has its own length.
    pub fn own_lengths(&self) -> bool {
        self.own.is_some()
    }

    /// Whether some rows end before others.
    pub fn differs(&self) -> bool {
        self.zones().len() > 1
    }

    pub fn zones(&self) -> &[ZoneBank] {
        self.own.as_ref().map_or(&[], |own| &own.zones)
    }

    /// The bank with every row, which stands for a coil of own row lengths
    /// where one bank does.
    pub fn whole(&self) -> Option<&ZoneBank> {
        self.zones().first()
    }

    /// The zone of an axial cell, where some rows end before others.
    pub fn zone_index(&self, axial: usize) -> Option<usize> {
        self.own
            .as_ref()
            .filter(|_| self.differs())
            .map(|own| own.mesh.zone_of(axial as u32))
    }

    pub fn zone_at(&self, axial: usize) -> Option<&ZoneBank> {
        self.zone_index(axial).map(|zone| &self.zones()[zone])
    }

    pub fn cell(&self, row: u32, axial: u32) -> Option<RowCell> {
        self.cells
            .get(row as usize * self.segments + axial as usize)
            .copied()
    }

    /// Axial cells of a row, from the header end.
    pub fn axial_cells(&self, row: u32) -> u32 {
        self.own
            .as_ref()
            .map_or(self.segments as u32, |own| own.mesh.row_cells[row as usize])
    }

    /// Whether a row has a tube at an axial cell.
    pub fn reaches(&self, row: usize, axial: u32) -> bool {
        axial < self.axial_cells(row as u32)
    }

    /// The finned length of a row that has its own.
    pub fn row_length_m(&self, row: u32) -> Option<f64> {
        self.own
            .as_ref()
            .map(|own| own.plan.rows[row as usize].length_m)
    }

    /// Edges of the axial cells along the face, where they are not even.
    pub fn edges_m(&self) -> Option<&[f64]> {
        self.own
            .as_ref()
            .filter(|_| self.differs())
            .map(|own| &own.mesh.edges_m[..])
    }

    /// Each zone's share of the face.
    pub fn face_shares(&self) -> Vec<f64> {
        let lengths = || self.zones().iter().map(ZoneBank::length_m);
        let face: f64 = lengths().sum();
        lengths().map(|length| length / face).collect()
    }

    /// Each zone's air mass flux over the mean, with a loss in proportion to
    /// its rows and to the flux to the power [`LOSS_EXPONENT`]. The zones hold
    /// `shares` of the face.
    pub fn fluxes_by_rows(&self, shares: &[f64]) -> Vec<f64> {
        let zones = self.zones().iter();
        let flux = |zone: &ZoneBank| (zone.rows.len() as f64).powf(-LOSS_EXPONENT.recip());
        carrying(zones.map(flux).collect(), shares)
    }

    /// The flow at which the whole face has the mass flux of one of its
    /// `columns` lanes, which carries `lane_mass` at an axial cell.
    pub fn bank_flow(&self, axial: usize, lane_mass: f64, columns: usize) -> f64 {
        let even = lane_mass * columns as f64;
        self.edges_m().map_or(even, |edges| {
            let face = edges[self.segments];
            even * (face / self.segments as f64) / (edges[axial + 1] - edges[axial])
        })
    }
}

/// Fluxes in the same proportion with which zones that hold `shares` of the
/// face carry the flow of the coil.
fn carrying(mut fluxes: Vec<f64>, shares: &[f64]) -> Vec<f64> {
    let carried: f64 = fluxes.iter().zip(shares).map(|(f, w)| f * w).sum();
    fluxes.iter_mut().for_each(|flux| *flux /= carried);
    fluxes
}

/// Whether `model` has a friction equation for round-tube coils.
pub(super) fn has_friction(model: AirsideModel) -> bool {
    matches!(
        model,
        AirsideModel::WangDry
            | AirsideModel::WangHerringboneDry
            | AirsideModel::WangLouverDry
            | AirsideModel::NasutaSlitDry
            | AirsideModel::WangSlitDry
            | AirsideModel::WangWet
    )
}

/// The bank whose friction gives the air pressure loss of a coil or a zone.
pub(super) struct LossBank {
    project: Project,
    pub derived: RoundDerived,
    /// The part of its friction that counts.
    share: f64,
}

impl LossBank {
    /// A coil that is one bank.
    pub fn whole(project: &Project, model: AirsideModel) -> Result<Self> {
        let mut project = project.clone();
        project.setup.airside_model = model;
        Ok(Self {
            derived: project.derive_geometry()?,
            project,
            share: 1.0,
        })
    }

    /// The zone itself. One row of fins whose friction equation starts at two
    /// rows takes half the friction of two.
    pub fn of(zone: &ZoneBank, model: AirsideModel) -> Result<Self> {
        let from_two = matches!(
            model,
            AirsideModel::WangLouverDry | AirsideModel::WangHerringboneDry
        );
        if from_two && zone.rows.len() == 1 {
            let two = bank_of(&zone.project, 2)?.0;
            return Ok(Self {
                share: 0.5,
                ..Self::whole(&two, model)?
            });
        }
        Self::whole(&zone.project, model)
    }

    /// Whether it stands for one row by half the friction of two.
    pub fn is_half(&self) -> bool {
        self.share != 1.0
    }

    /// The airside with `mass` of dry air through the whole face.
    pub fn performance(
        &self,
        air: &dyn AirProperties,
        inlet: AirState,
        mass: f64,
        coolant: TemperatureK,
        envelope: Envelope<'_>,
    ) -> Result<AirsidePerformance> {
        let mut performance = airside::predict_at(
            &self.project,
            self.derived,
            air,
            inlet,
            mass,
            coolant,
            envelope,
        )?
        .ok_or_else(|| Error::Numerical("no airside friction".into()))?;
        performance.surface_friction_factor *= self.share;
        Ok(performance)
    }

    /// The airside with `mass` of dry air through the whole face, and its
    /// static pressure change when the air leaves at `outlet`, given at the
    /// inlet pressure.
    pub fn drop(
        &self,
        air: &dyn AirProperties,
        inlet: AirState,
        outlet: AirState,
        mass: f64,
        coolant: TemperatureK,
    ) -> Result<(AirsidePerformance, f64)> {
        let mut performance = self.performance(air, inlet, mass, coolant, Envelope::QUIET)?;
        let drop = performance.drop(self.derived, air, inlet, outlet)?;
        Ok((performance, drop))
    }

    /// The loss of total pressure for the same air.
    pub fn total_drop(
        &self,
        air: &dyn AirProperties,
        inlet: AirState,
        outlet: AirState,
        mass: f64,
        coolant: TemperatureK,
    ) -> Result<f64> {
        let mut performance = self.performance(air, inlet, mass, coolant, Envelope::QUIET)?;
        let (end, _) = performance.outlet(self.derived, air, inlet, outlet)?;
        Ok(performance.core_total_drop(self.derived, inlet, end))
    }
}

/// Where the zone losses come from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Basis {
    /// The airside model of the rating, which also gives the coil's loss.
    Own,
    /// The friction correlation of the same fins, dry and clean.
    DryFins,
    /// In proportion to the rows, without a correlation.
    RowCount,
}

/// How even approach air divides among the zones of a coil.
pub(super) struct Division<'a> {
    air: &'a dyn AirProperties,
    inlet: AirState,
    coolant: TemperatureK,
    /// Dry-air flow of the coil.
    mass: f64,
    columns: usize,
    rows: Arc<RowGrid>,
    /// Each axial cell's share of the face times the air flow factor of the
    /// bends in it, and the sums over each zone.
    cell_weights: Vec<f64>,
    zone_weights: Vec<f64>,
    losses: Vec<LossBank>,
    basis: Basis,
}

/// One division of the air.
struct Split {
    /// Each zone's face mass flux on its straight faces, over the mean flux of
    /// the coil.
    fluxes: Vec<f64>,
    /// The common loss from the total pressure ahead of the coil to the static
    /// pressure behind it. `None` without a friction correlation.
    head_pa: Option<f64>,
}

impl Split {
    /// The largest relative change of a face mass flux from `self` to `next`.
    fn change(&self, next: &Self) -> f64 {
        self.fluxes
            .iter()
            .zip(&next.fluxes)
            .map(|(a, b)| (b / a - 1.0).abs())
            .fold(0.0, f64::max)
    }
}

/// Velocity pressure of a dry-air flow `mass` over a face, at an air state.
fn velocity_pressure(mass: f64, area: f64, state: AirState) -> f64 {
    0.5 * (1.0 + state.humidity_ratio_kg_kgda) * state.volume_m3_kgda * (mass / area).powi(2)
}

impl<'a> Division<'a> {
    pub fn new(
        project: &Project,
        air: &'a dyn AirProperties,
        rows: Arc<RowGrid>,
        inlet: AirState,
        coolant: TemperatureK,
        columns: usize,
    ) -> Result<Self> {
        let edges = rows
            .edges_m()
            .ok_or_else(|| Error::Numerical("the coil has no row zones".into()))?;
        let face = edges[edges.len() - 1];
        let depth = project.geometry.envelope_dimensions().1;
        let shape = project.coil_shape.as_ref();
        let cell_weights: Vec<f64> = edges
            .windows(2)
            .map(|edge| {
                let factor = shape.map_or(1.0, |s| s.air_weight(depth, edge[0], edge[1]));
                (edge[1] - edge[0]) / face * factor
            })
            .collect();
        let zones = rows.zones();
        let zone_weights = zones
            .iter()
            .map(|zone| cell_weights[zone.cells.clone()].iter().sum())
            .collect();
        let own = project.setup.airside_model;
        let friction = if has_friction(own) {
            Some(own)
        } else {
            selection::dry_fin_model(project, air, inlet).filter(|model| has_friction(*model))
        };
        let (losses, basis) = match friction {
            Some(friction) => (
                zones
                    .iter()
                    .map(|zone| LossBank::of(zone, friction))
                    .collect::<Result<Vec<_>>>()?,
                if project.predicts_air_pressure_loss() {
                    Basis::Own
                } else {
                    Basis::DryFins
                },
            ),
            None => (Vec::new(), Basis::RowCount),
        };
        Ok(Self {
            air,
            inlet,
            coolant,
            mass: project.air.dry_air_mass_flow_kg_s.0,
            columns,
            cell_weights,
            zone_weights,
            losses,
            basis,
            rows,
        })
    }

    /// Total pressure ahead of the coil less the static pressure behind it, for
    /// a zone whose straight faces have `flux` times the mean flux and whose
    /// air leaves at `outlet`, given at the inlet pressure.
    fn head(&self, zone: usize, flux: f64, outlet: AirState) -> Result<f64> {
        let bank = &self.losses[zone];
        let mass = flux * self.mass;
        let head = || {
            let floor =
                airside::flow_at_floor(&bank.project, bank.derived, self.air, self.inlet, mass)?;
            // Below the range of the louvered and slit equations the loss
            // falls in proportion to the air, as in laminar flow.
            let (at, part) = floor.map_or((mass, 1.0), |(_, floor)| (floor, mass / floor));
            let (_, drop) = bank.drop(self.air, self.inlet, outlet, at, self.coolant)?;
            let ahead = velocity_pressure(at, bank.derived.frontal_area_m2, self.inlet);
            let head = part * (drop + ahead);
            positive("air pressure loss", head)?;
            Ok(head)
        };
        head().map_err(|error| self.rows.zones()[zone].located(error))
    }

    /// The division at which every zone has the same loss, with the zones'
    /// outlet air at `outlets`. `from` is a division nearby.
    fn split(&self, outlets: &[AirState], from: Option<&Split>) -> Result<Split> {
        let by_rows = || self.rows.fluxes_by_rows(&self.zone_weights);
        if self.losses.is_empty() {
            return Ok(Split {
                fluxes: by_rows(),
                head_pa: None,
            });
        }
        let heads = |fluxes: &[f64]| -> Result<Vec<f64>> {
            fluxes
                .iter()
                .zip(outlets)
                .enumerate()
                .map(|(zone, (&flux, &outlet))| self.head(zone, flux, outlet))
                .collect()
        };
        let mut fluxes = from.map_or_else(by_rows, |split| split.fluxes.clone());
        let mut head = heads(&fluxes)?;
        let mut exponents = vec![LOSS_EXPONENT; fluxes.len()];
        // The loss of a zone follows a power of its flux closely. Each step
        // solves the division for these powers and then finds the losses there.
        for _ in 0..60 {
            let common = common_head(&fluxes, &head, &exponents, &self.zone_weights);
            let apart = |h: &f64| (h / common - 1.0).abs();
            if head.iter().all(|h| apart(h) <= LOSS_TOLERANCE) {
                return Ok(Split {
                    fluxes,
                    head_pa: Some(common),
                });
            }
            let next = carrying(
                fluxes
                    .iter()
                    .zip(&head)
                    .zip(&exponents)
                    .map(|((flux, h), n)| flux * (common / h).powf(n.recip()))
                    .collect(),
                &self.zone_weights,
            );
            let next_head = heads(&next)?;
            for zone in 0..next.len() {
                let step = (next[zone] / fluxes[zone]).ln();
                let fitted = (next_head[zone] / head[zone]).ln() / step;
                // Rounding governs the ratio of two very small steps.
                if step.abs() > 1e-6 && fitted.is_finite() {
                    exponents[zone] = fitted.clamp(0.7, 3.0);
                }
            }
            (fluxes, head) = (next, next_head);
        }
        Err(Error::Numerical(
            "the inlet air could not be divided at equal pressure loss among the stretches of the coil with different tube rows".into(),
        ))
    }

    /// The face lanes of a division: every tube position alike.
    fn lanes(&self, split: &Split) -> Result<Vec<face::Lane>> {
        let nx = self.cell_weights.len();
        let tubes = (self.columns / nx) as f64;
        let mut lanes = super::allocate(self.columns)?;
        for (zone, flux) in self.rows.zones().iter().zip(&split.fluxes) {
            for weight in &self.cell_weights[zone.cells.clone()] {
                let mass = self.mass / tubes * weight * flux;
                positive("face lane dry-air mass flow", mass)?;
                lanes.push(face::Lane {
                    inlet: self.inlet,
                    mass,
                });
            }
        }
        for _ in 1..self.columns / nx {
            lanes.extend_from_within(..nx);
        }
        Ok(lanes)
    }

    /// Rates the coil with the air divided at equal pressure loss. `rate` rates
    /// it with given face lanes. The outlet air of the zones changes their
    /// losses, so the two take turns until the division settles. `outlets`
    /// holds the zones' outlet air of an earlier rating nearby, or nothing.
    pub fn rate(
        &self,
        outlets: &mut Vec<AirState>,
        mut rate: impl FnMut(Vec<face::Lane>) -> Result<Rating>,
    ) -> Result<Rating> {
        let zones = self.rows.zones();
        if outlets.len() != zones.len() {
            // As if the coil did not heat or cool the air.
            *outlets = vec![self.inlet; zones.len()];
        }
        let mut split = self.split(outlets, None)?;
        for _ in 0..MAX_DIVISIONS {
            let mut rating = rate(self.lanes(&split)?)?;
            *outlets = zones
                .iter()
                .map(|zone| zone_outlet(self.air, &rating, zone))
                .collect::<Result<_>>()?;
            let next = self.split(outlets, Some(&split))?;
            if split.change(&next) <= DIVISION_TOLERANCE {
                self.report(&mut rating, &next, outlets)?;
                return Ok(rating);
            }
            split = next;
        }
        Err(Error::Numerical(format!(
            "the division of the inlet air among the stretches of the coil with different tube rows did not settle in {MAX_DIVISIONS} ratings"
        )))
    }

    /// Writes the zones and the loss of the coil: from the total pressure of
    /// the even approach air to the static pressure behind the coil, less the
    /// velocity pressure of the mean face velocity.
    ///
    /// The friction in the result is what the loss leaves after the
    /// acceleration of the mean flow, so the total pressure loss that a fan
    /// overcomes follows from it as for a coil of equal rows.
    fn report(&self, rating: &mut Rating, split: &Split, outlets: &[AirState]) -> Result<()> {
        let inlet = self.inlet;
        let common = split.head_pa.filter(|_| self.basis == Basis::Own);
        let zones = self.rows.zones();
        if let Some(head) = common {
            for lane in &mut rating.air_face_lanes {
                lane.air_pressure_loss_pa = zones
                    .iter()
                    .zip(&split.fluxes)
                    .find(|(zone, _)| zone.cells.contains(&(lane.axial_index as usize)))
                    .map(|(zone, flux)| {
                        let area = zone.derived.frontal_area_m2;
                        head - velocity_pressure(flux * self.mass, area, inlet)
                    });
            }
        }
        write_zones(rating, zones, outlets)?;
        rating.warnings.push(match self.basis {
            Basis::Own => OWN_LOSS_NOTE,
            Basis::DryFins => DRY_LOSS_NOTE,
            Basis::RowCount => ROW_COUNT_NOTE,
        });
        if self.losses.iter().any(LossBank::is_half) {
            rating.warnings.push(ONE_ROW_NOTE);
        }
        let Some(head) = common else {
            return Ok(());
        };
        let area = rating.frontal_area_m2();
        let drop = head - velocity_pressure(self.mass, area, inlet);
        positive("air pressure loss of the coil", drop)?;
        let outlet = self.air.at_enthalpy(
            PressurePa(inlet.pressure_pa.0 - drop),
            rating.air_out.enthalpy_j_kgda,
            rating.air_out.humidity_ratio_kg_kgda,
        )?;
        rating.air_out = outlet;
        rating.air_pressure_loss_pa = Some(drop);
        let Some(bank) = rating.airside_performance.as_mut() else {
            return Ok(());
        };
        let length: f64 = zones.iter().map(ZoneBank::length_m).sum();
        let mut free = 0.0;
        for zone in zones {
            let open = airside::minimum_area(&zone.project, zone.derived)?;
            free += open * zone.length_m() / length;
        }
        let moist = 1.0 + inlet.humidity_ratio_kg_kgda;
        let drained = outlet.humidity_ratio_kg_kgda - inlet.humidity_ratio_kg_kgda;
        let mean_flux = self.mass * moist / free * (1.0 + 0.5 * drained / moist);
        let specific = |air: AirState| air.volume_m3_kgda / (1.0 + air.humidity_ratio_kg_kgda);
        bank.minimum_free_flow_area_m2 = free;
        bank.inlet_moist_air_mass_flux_kg_m2s = self.mass * moist / free;
        bank.acceleration_pa = 0.5
            * mean_flux.powi(2)
            * (1.0 + (free / area).powi(2))
            * (specific(outlet) - specific(inlet));
        bank.friction_loss_pa = drop - bank.acceleration_pa;
        Ok(())
    }
}

/// The loss at which the zones together carry the flow, when the loss of each
/// is `head` at its flux and follows the given power of it.
fn common_head(fluxes: &[f64], head: &[f64], exponents: &[f64], weights: &[f64]) -> f64 {
    let carried = |ln_head: f64| -> f64 {
        fluxes
            .iter()
            .zip(head)
            .zip(exponents)
            .zip(weights)
            .map(|(((flux, h), n), w)| w * flux * ((ln_head - h.ln()) / n).exp())
            .sum()
    };
    let target: f64 = fluxes.iter().zip(weights).map(|(f, w)| f * w).sum();
    let least = head.iter().copied().fold(f64::INFINITY, f64::min);
    let most = head.iter().copied().fold(0.0, f64::max);
    let (mut low, mut high) = (least.ln(), most.ln());
    while low < low.midpoint(high) && low.midpoint(high) < high {
        let middle = low.midpoint(high);
        if carried(middle) < target {
            low = middle;
        } else {
            high = middle;
        }
    }
    low.midpoint(high).exp()
}

/// The volume flows at the inlet state between which every zone of the coil
/// lies in the airflow range of its correlation.
pub(super) fn volume_limits(
    project: &Project,
    d: RoundDerived,
    air: &dyn AirProperties,
    inlet: AirState,
) -> Result<[f64; 2]> {
    let rows = Arc::new(RowGrid::new(project)?);
    if !rows.differs() {
        return airside::volume_limits(project, d, air, inlet);
    }
    let limits = rows
        .zones()
        .iter()
        .map(|zone| airside::volume_limits(&zone.project, zone.derived, air, inlet))
        .collect::<Result<Vec<_>>>()?;
    let columns = project.setup.segments_per_leg as usize;
    // The film's coolant range does not change the loss.
    let coolant = inlet.temperature_k;
    let mut division = Division::new(project, air, rows, inlet, coolant, columns)?;
    let outlets = vec![inlet; limits.len()];
    let mut ends = [limits[0][0], limits[0][1]];
    for (end, volume) in ends.iter_mut().enumerate() {
        // The fluxes over their mean hardly change with the airflow.
        for _ in 0..12 {
            division.mass = *volume / inlet.volume_m3_kgda;
            let split = division.split(&outlets, None)?;
            let reached = split.fluxes.iter().zip(&limits).map(|(f, l)| l[end] / f);
            let next = if end == 0 {
                reached.fold(0.0, f64::max)
            } else {
                reached.fold(f64::INFINITY, f64::min)
            };
            let step = (next / *volume - 1.0).abs();
            *volume = next;
            if step < 1e-4 {
                break;
            }
        }
    }
    Ok([
        ends[0] * (1.0 + RANGE_MARGIN),
        ends[1] * (1.0 - RANGE_MARGIN),
    ])
}

/// One stretch of the coil between two row ends, where the air crosses the
/// same tube rows.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RowZoneRating {
    /// Both ends on the mid-depth line, from the header end.
    pub from_m: f64,
    pub to_m: f64,
    /// The tube rows, counted from 0 at the air inlet.
    pub rows: Vec<u32>,
    /// Axial cells of the rating along the stretch.
    pub axial_cells: u32,
    pub frontal_area_m2: f64,
    pub dry_air_mass_flow_kg_s: f64,
    /// Inlet air volume flow over the frontal area.
    pub face_velocity_m_s: f64,
    /// Mixed outlet air, at the inlet air pressure.
    pub air_out: AirState,
    pub heat_to_air_w: f64,
    /// Mean of the face lanes, weighted by their air.
    pub air_film_w_m2k: f64,
    /// Core static pressure change, when it is predicted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub air_pressure_loss_pa: Option<f64>,
}

/// The face lanes of a rating that lie in a zone.
fn zone_lanes<'r>(
    rating: &'r Rating,
    zone: &'r ZoneBank,
) -> impl Iterator<Item = &'r super::AirFaceLane> {
    let lanes = rating.air_face_lanes.iter();
    lanes.filter(|lane| zone.cells.contains(&(lane.axial_index as usize)))
}

/// The mixed outlet air of a zone, at the inlet air pressure.
fn zone_outlet(air: &dyn AirProperties, rating: &Rating, zone: &ZoneBank) -> Result<AirState> {
    let lanes = || zone_lanes(rating, zone).map(|lane| (lane.dry_air_mass_flow_kg_s, lane.air_out));
    let mass: f64 = lanes().map(|(mass, _)| mass).sum();
    positive("dry-air mass flow of a row zone", mass)?;
    face::mix(air, rating.air_in.pressure_pa, lanes(), mass)
}

/// Fills the row zones of a rating from its face lanes.
fn write_zones(rating: &mut Rating, zones: &[ZoneBank], outlets: &[AirState]) -> Result<()> {
    let face = rating.frontal_area_m2();
    let length: f64 = zones.iter().map(ZoneBank::length_m).sum();
    let mut rows = Vec::with_capacity(zones.len());
    for (zone, &air_out) in zones.iter().zip(outlets) {
        let sum = |value: &dyn Fn(&super::AirFaceLane) -> f64| -> f64 {
            zone_lanes(rating, zone)
                .map(|lane| lane.dry_air_mass_flow_kg_s * value(lane))
                .sum()
        };
        let mass = sum(&|_| 1.0);
        positive("dry-air mass flow of a row zone", mass)?;
        let area = face * zone.length_m() / length;
        rows.push(RowZoneRating {
            from_m: zone.from_m,
            to_m: zone.to_m,
            rows: zone.rows.clone(),
            axial_cells: zone.cells.len() as u32,
            frontal_area_m2: area,
            dry_air_mass_flow_kg_s: mass,
            face_velocity_m_s: sum(&|lane| lane.air_in.volume_m3_kgda) / area,
            air_out,
            heat_to_air_w: sum(&|lane| lane.air_out.enthalpy_j_kgda - lane.air_in.enthalpy_j_kgda),
            air_film_w_m2k: sum(&|lane| lane.air_film_w_m2k) / mass,
            air_pressure_loss_pa: zone_lanes(rating, zone)
                .all(|lane| lane.air_pressure_loss_pa.is_some())
                .then(|| sum(&|lane| lane.air_pressure_loss_pa.unwrap_or_default()) / mass),
        });
    }
    rating.row_zones = rows;
    rating.warnings.push(ROW_ZONES_NOTE);
    Ok(())
}

/// Fills the row zones of a rating in which a face map sets the air.
pub(super) fn report_mapped(
    air: &dyn AirProperties,
    rating: &mut Rating,
    grid: &RowGrid,
) -> Result<()> {
    let zones = grid.zones();
    let outlets = zones
        .iter()
        .map(|zone| zone_outlet(air, rating, zone))
        .collect::<Result<Vec<_>>>()?;
    write_zones(rating, zones, &outlets)?;
    rating.warnings.push(MAPPED_NOTE);
    let one_louvered_row = |zone: &ZoneBank| airside::one_louvered_row(&zone.project);
    if rating.air_pressure_loss_pa.is_some() && zones.iter().any(one_louvered_row) {
        rating.warnings.push(ONE_ROW_NOTE);
    }
    Ok(())
}
