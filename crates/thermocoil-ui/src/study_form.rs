//! The design-study form: what the engineer enters, in engineering units, and
//! its conversion to and from the SI study definition of the solver.

use thermocoil_core::{
    application::{Application, Duty},
    fabrication::{ChargeBasis, CostModel, Manufacturing, MaterialPrice},
    geometry::Arrangement,
    model::{Project, RatingModel},
};
use thermocoil_solver::study::{
    Axis, Constraint, Domain, Goal, Level, Metric, Objective, Sampling, StudySpec, Variable,
    Verification,
};

/// Recorded when no source is entered for a price.
const ENTERED: &str = "Entered in the study form";
pub const MAX_VALUES: usize = 50;

/// A quantity's name and unit in the form. `shown = SI × scale + offset`.
#[derive(Clone, Copy, Debug)]
pub struct Quantity {
    pub name: &'static str,
    pub unit: &'static str,
    scale: f64,
    offset: f64,
    pub speed: f64,
}

impl Quantity {
    const fn new(name: &'static str, unit: &'static str, scale: f64, speed: f64) -> Self {
        Self {
            name,
            unit,
            scale,
            offset: 0.0,
            speed,
        }
    }

    const fn celsius(name: &'static str) -> Self {
        Self {
            name,
            unit: "°C",
            scale: 1.0,
            offset: -273.15,
            speed: 0.1,
        }
    }

    pub fn shown(self, si: f64) -> f64 {
        clean(si * self.scale + self.offset)
    }

    pub fn si(self, shown: f64) -> f64 {
        clean((shown - self.offset) / self.scale)
    }

    /// An SI slope of this quantity against `across`, in shown units.
    pub fn slope(self, across: Self, derivative: f64) -> f64 {
        derivative * self.scale / across.scale
    }

    /// Name and unit for a heading, such as `Fin pitch (mm)`.
    pub fn heading(self) -> String {
        if self.unit.is_empty() {
            self.name.to_owned()
        } else {
            format!("{} ({})", self.name, self.unit)
        }
    }

    /// An SI value with its unit, such as `1.5 mm`.
    pub fn text(self, si: f64) -> String {
        let value = figures(self.shown(si));
        match self.unit {
            "" => value,
            "%" => format!("{value}%"),
            unit => format!("{value} {unit}"),
        }
    }
}

/// Removes the rounding residue of a unit conversion.
fn clean(value: f64) -> f64 {
    format!("{value:.12e}").parse().unwrap_or(value)
}

/// Up to five significant figures without trailing zeros.
pub fn figures(value: f64) -> String {
    if value == 0.0 || !value.is_finite() {
        return if value == 0.0 {
            "0".into()
        } else {
            "–".into()
        };
    }
    let before = value.abs().log10().floor() as i32 + 1;
    let text = format!("{value:.*}", (5 - before).clamp(0, 8) as usize);
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        text
    }
}

pub fn variable(v: Variable) -> Quantity {
    use Quantity as Q;
    match v {
        Variable::LengthM => Q::new("Finned tube length", "mm", 1e3, 1.0),
        Variable::TransversePitchM => Q::new("Transverse tube pitch", "mm", 1e3, 0.05),
        Variable::LongitudinalPitchM => Q::new("Longitudinal tube pitch", "mm", 1e3, 0.05),
        Variable::RoundOuterDiameterM => Q::new("Tube outside diameter", "mm", 1e3, 0.05),
        Variable::RoundInnerDiameterM => Q::new("Tube inside diameter", "mm", 1e3, 0.05),
        Variable::FinPitchM => Q::new("Fin pitch", "mm", 1e3, 0.01),
        Variable::FinThicknessM => Q::new("Fin thickness", "mm", 1e3, 0.001),
        Variable::LouverHeightM => Q::new("Louver height", "mm", 1e3, 0.01),
        Variable::LouverPitchM => Q::new("Louver pitch", "mm", 1e3, 0.01),
        Variable::SlitHeightM => Q::new("Slit height", "mm", 1e3, 0.01),
        Variable::SlitWidthM => Q::new("Slit width", "mm", 1e3, 0.01),
        Variable::SlitsPerRow => Q::new("Slits per tube row", "", 1.0, 0.05),
        Variable::Rows => Q::new("Tube rows", "", 1.0, 0.05),
        Variable::TubesPerRow => Q::new("Tubes per row", "", 1.0, 0.05),
        Variable::Arrangement => Q::new("Tube arrangement", "", 1.0, 1.0),
        Variable::ParallelCircuits => Q::new("Parallel circuits", "", 1.0, 0.05),
        Variable::CircuitLengthRatio => {
            Q::new("Circuit length ratio, bottom to top", "", 1.0, 0.01)
        }
        Variable::InletHeaderDiameterM => Q::new("Inlet header inside diameter", "mm", 1e3, 0.05),
        Variable::OutletHeaderDiameterM => Q::new("Outlet header inside diameter", "mm", 1e3, 0.05),
        Variable::MicrochannelPasses => Q::new("Microchannel passes", "", 1.0, 0.05),
        Variable::FluidMassFlowKgS => Q::new("Fluid mass flow", "kg/s", 1.0, 0.001),
        Variable::DryAirMassFlowKgS => Q::new("Dry-air mass flow", "kg/s", 1.0, 0.01),
        Variable::AirVolumeFlowM3S => Q::new("Air volume flow", "m³/s", 1.0, 0.01),
        Variable::FluidInletTemperatureK => Q::celsius("Fluid inlet temperature"),
        Variable::FluidInletPressurePa => Q::new("Fluid inlet pressure", "kPa abs", 1e-3, 1.0),
        Variable::AirInletTemperatureK => Q::celsius("Air inlet temperature"),
        Variable::AirInletPressurePa => Q::new("Air inlet pressure", "kPa abs", 1e-3, 0.1),
        Variable::AirInletRelativeHumidity => Q::new("Air relative humidity", "%", 100.0, 0.5),
        Variable::CabinetDepthM => Q::new("Cabinet depth", "mm", 1e3, 1.0),
        Variable::CabinetHeightM => Q::new("Cabinet height", "mm", 1e3, 1.0),
        Variable::FanDiameterM => Q::new("Fan opening diameter", "mm", 1e3, 1.0),
        Variable::FanCentreM => Q::new("Fan centre from floor or back", "mm", 1e3, 1.0),
        Variable::ShroudDepthM => Q::new("Shroud depth into cabinet", "mm", 1e3, 1.0),
    }
}

pub fn metric(m: Metric) -> Quantity {
    use Quantity as Q;
    match m {
        Metric::HeatToAirW => Q::new("Heat to air", "kW", 1e-3, 0.05),
        Metric::CoolingDutyW => Q::new("Cooling capacity", "kW", 1e-3, 0.05),
        Metric::FluidPressureLossPa => Q::new("Tube pressure loss", "kPa", 1e-3, 0.5),
        Metric::AirPressureLossPa => Q::new("Air pressure loss", "Pa", 1.0, 0.5),
        Metric::InventoryKg => Q::new("Fluid charge in tubes", "kg", 1.0, 0.01),
        Metric::MetalMassKg => Q::new("Core metal mass", "kg", 1.0, 0.1),
        Metric::CoreVolumeM3 => Q::new("Core volume", "L", 1e3, 0.1),
        Metric::TotalCost => Q::new("Estimated cost", "", 1.0, 1.0),
        Metric::OutletSuperheatK => Q::new("Outlet superheat", "K", 1.0, 0.1),
        Metric::OutletSubcoolingK => Q::new("Outlet subcooling", "K", 1.0, 0.1),
        Metric::MaxPassFlowCv => Q::new("Uneven flow in a pass", "%", 100.0, 0.1),
        Metric::AirVolumeFlowM3S => Q::new("Air volume flow", "m³/s", 1.0, 0.01),
        Metric::FaceVelocityVariation => Q::new("Uneven air over the face", "%", 100.0, 0.1),
        Metric::LowestSegmentSuperheatK => Q::new("Lowest segment superheat", "K", 1.0, 0.1),
        Metric::LowestSegmentSubcoolingK => Q::new("Lowest segment subcooling", "K", 1.0, 0.1),
    }
}

pub fn level_text(v: Variable, level: Level) -> String {
    match level {
        Level::Number(n) => variable(v).text(n),
        Level::Arrangement(Arrangement::Inline) => "Inline".into(),
        Level::Arrangement(Arrangement::Staggered) => "Staggered".into(),
    }
}

/// The variables that a project has a value for.
pub fn available(project: &Project) -> Vec<Variable> {
    Variable::ALL
        .into_iter()
        .filter(|v| match v.get(project) {
            Ok(Level::Number(n)) => {
                // The airflow that is not the input only repeats the other one.
                n > 0.0
                    && !(*v == Variable::DryAirMassFlowKgS
                        && project.air.volume_flow_m3_s.is_some())
            }
            Ok(Level::Arrangement(_)) => true,
            Err(_) => false,
        })
        .collect()
}

/// The results that a rating of this project can have.
pub fn results(project: &Project, priced: bool) -> Vec<Metric> {
    let model = project.setup.model;
    let duty = Application::of_model(model).duty;
    let cools = duty == Duty::Evaporator || model == RatingModel::WetChilledWater;
    Metric::ALL
        .into_iter()
        .filter(|m| match m {
            Metric::HeatToAirW => !cools,
            // A dry water coil heats or cools the air.
            Metric::CoolingDutyW => cools || duty == Duty::WaterCoil,
            Metric::OutletSubcoolingK => duty == Duty::Condenser,
            Metric::OutletSuperheatK => duty == Duty::Evaporator,
            // Each segment outlet, before the two streams mix.
            Metric::LowestSegmentSubcoolingK => {
                duty == Duty::Condenser && project.second_segment.is_some()
            }
            Metric::LowestSegmentSuperheatK => {
                duty == Duty::Evaporator && project.second_segment.is_some()
            }
            Metric::MaxPassFlowCv => model.is_microchannel(),
            Metric::AirVolumeFlowM3S => project.fan_system.is_some(),
            Metric::FaceVelocityVariation => project.cabinet.is_some(),
            Metric::TotalCost => priced,
            _ => true,
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Explore {
    Combinations,
    Spread,
    Random,
    Sensitivity,
    /// NSGA-II.
    Genetic,
}

/// One varied parameter, in shown units.
#[derive(Clone, Debug, PartialEq)]
pub struct Factor {
    pub variable: Variable,
    pub from: f64,
    pub to: f64,
    pub count: usize,
    /// Separate values typed as a list, instead of the range.
    pub list: Option<String>,
    pub inline: bool,
    pub staggered: bool,
}

impl Factor {
    /// A range around the project's own value.
    pub fn around(variable: Variable, project: &Project) -> Self {
        let q = self::variable(variable);
        let mut factor = Self {
            variable,
            from: 0.0,
            to: 0.0,
            count: 5,
            list: None,
            inline: true,
            staggered: true,
        };
        let Ok(Level::Number(si)) = variable.get(project) else {
            return factor;
        };
        let base = q.shown(si);
        let round = |x: f64| {
            let step = 10_f64.powf((0.01 * base.abs()).log10().ceil());
            clean((x / step).round() * step)
        };
        if variable == Variable::CircuitLengthRatio {
            // From longer circuits at the top to three times longer at the bottom.
            (factor.from, factor.to) = (0.5, 3.0);
            return factor;
        }
        let delta = match variable {
            Variable::FluidInletTemperatureK | Variable::AirInletTemperatureK => 5.0,
            v if v.integer() => (0.25 * base).round().max(1.0),
            _ => 0.2 * base,
        };
        (factor.from, factor.to) = if variable.integer() {
            factor.count = 3;
            ((base - delta).max(1.0), base + delta)
        } else {
            (round(base - delta), round(base + delta))
        };
        if variable == Variable::AirInletRelativeHumidity {
            factor.to = factor.to.min(100.0);
        }
        factor
    }

    /// The distinct values of the range or the list, in shown units.
    pub fn values(&self) -> Result<Vec<f64>, String> {
        let name = variable(self.variable).name;
        let mut values = if let Some(list) = &self.list {
            list.split([',', ';', ' '])
                .filter(|part| !part.is_empty())
                .map(|part| {
                    part.parse::<f64>()
                        .map_err(|_| format!("{name}: “{part}” is not a number."))
                })
                .collect::<Result<Vec<_>, _>>()?
        } else if self.count <= 1 {
            vec![self.from]
        } else {
            (0..self.count)
                .map(|i| {
                    let share = i as f64 / (self.count - 1) as f64;
                    clean(self.from + (self.to - self.from) * share)
                })
                .collect()
        };
        if self.variable.integer() && self.list.is_none() {
            values.iter_mut().for_each(|v| *v = v.round());
        }
        let mut distinct: Vec<f64> = Vec::new();
        for value in values {
            if !distinct.contains(&value) {
                distinct.push(value);
            }
        }
        if distinct.is_empty() {
            return Err(format!("{name}: enter at least one value."));
        }
        Ok(distinct)
    }

    fn axis(&self, explore: Explore) -> Result<Axis, String> {
        let q = variable(self.variable);
        let levels = |values: Vec<f64>| Domain::Levels {
            values: values.into_iter().map(|v| Level::Number(q.si(v))).collect(),
        };
        let ordered = || {
            if self.from < self.to {
                Ok(())
            } else {
                Err(format!("{}: “From” must be below “To”.", q.name))
            }
        };
        let domain = if self.variable == Variable::Arrangement {
            let values: Vec<Level> = [
                (self.inline, Arrangement::Inline),
                (self.staggered, Arrangement::Staggered),
            ]
            .into_iter()
            .filter_map(|(on, value)| on.then_some(Level::Arrangement(value)))
            .collect();
            if values.is_empty() {
                return Err("Choose at least one tube arrangement.".into());
            }
            Domain::Levels { values }
        } else if explore == Explore::Sensitivity {
            ordered()?;
            levels(vec![self.from, self.to])
        } else if explore != Explore::Combinations
            && self.list.is_none()
            && !self.variable.integer()
        {
            ordered()?;
            Domain::Continuous {
                min: q.si(self.from),
                max: q.si(self.to),
            }
        } else {
            levels(self.values()?)
        };
        Ok(Axis {
            variable: self.variable,
            domain,
        })
    }

    fn from_axis(axis: &Axis) -> Self {
        let q = variable(axis.variable);
        let mut factor = Self {
            variable: axis.variable,
            from: 0.0,
            to: 0.0,
            count: 5,
            list: None,
            inline: false,
            staggered: false,
        };
        match &axis.domain {
            Domain::Continuous { min, max } => {
                (factor.from, factor.to) = (q.shown(*min), q.shown(*max));
            }
            Domain::Levels { values } => {
                let numbers: Vec<f64> = values
                    .iter()
                    .filter_map(|level| match level {
                        Level::Number(n) => Some(q.shown(*n)),
                        Level::Arrangement(Arrangement::Inline) => {
                            factor.inline = true;
                            None
                        }
                        Level::Arrangement(Arrangement::Staggered) => {
                            factor.staggered = true;
                            None
                        }
                    })
                    .collect();
                if let (Some(&first), Some(&last)) = (numbers.first(), numbers.last()) {
                    (factor.from, factor.to) = (first, last);
                    factor.count = numbers.len();
                    let range = factor.values();
                    if numbers.len() > MAX_VALUES || range.as_ref() != Ok(&numbers) {
                        factor.list = Some(
                            numbers
                                .iter()
                                .map(f64::to_string)
                                .collect::<Vec<_>>()
                                .join(", "),
                        );
                        factor.count = factor.count.min(MAX_VALUES);
                    }
                }
            }
        }
        factor
    }
}

/// A result to improve or to keep within limits, in shown units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Outcome {
    pub metric: Metric,
    pub goal: Option<Goal>,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

impl Outcome {
    pub fn new(metric: Metric, goal: Option<Goal>) -> Self {
        Self {
            metric,
            goal,
            min: None,
            max: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Form {
    pub factors: Vec<Factor>,
    pub outcomes: Vec<Outcome>,
    pub explore: Explore,
    /// Designs of a sampled study, or of each generation of a genetic search.
    pub samples: usize,
    pub generations: usize,
    pub seed: u64,
    pub limits: Manufacturing,
    pub cost: Option<CostModel>,
    /// Best designs rated again on a finer mesh.
    pub confirmed: usize,
    /// Cells per tube leg of that mesh. `None` doubles the project's mesh.
    pub confirm_cells: Option<u32>,
    /// Every design keeps the air film of the open coil, also where automatic
    /// selection calculated it.
    pub keep_air_film: bool,
    /// The notes of a loaded study, kept when it is saved again.
    pub notes: String,
}

impl Form {
    /// A first study of a project: its fin pitch, or its length without fins.
    pub fn starter(project: &Project) -> Self {
        let available = available(project);
        let first = [Variable::FinPitchM, Variable::LengthM]
            .into_iter()
            .find(|v| available.contains(v));
        // Heat to air, or the cooling capacity of a coil that only cools.
        let heat = results(project, false)[0];
        Self {
            factors: first
                .map(|v| Factor::around(v, project))
                .into_iter()
                .collect(),
            outcomes: vec![
                Outcome::new(heat, Some(Goal::Maximize)),
                Outcome::new(Metric::MetalMassKg, Some(Goal::Minimize)),
            ],
            explore: Explore::Combinations,
            samples: 40,
            generations: 10,
            seed: 1,
            limits: Manufacturing::default(),
            cost: None,
            confirmed: 4,
            confirm_cells: None,
            keep_air_film: false,
            notes: String::new(),
        }
    }

    pub fn confirm_cells(&self, project: &Project) -> u32 {
        self.confirm_cells
            .unwrap_or_else(|| project.setup.segments_per_leg.saturating_mul(2))
    }

    /// The SI study definition, or what is missing from the form.
    pub fn spec(&self, project: &Project) -> Result<StudySpec, String> {
        if self.factors.is_empty() {
            return Err("Add at least one parameter to vary.".into());
        }
        let axes = self
            .factors
            .iter()
            .map(|f| f.axis(self.explore))
            .collect::<Result<Vec<_>, _>>()?;
        let objectives: Vec<Objective> = self
            .outcomes
            .iter()
            .filter_map(|o| {
                o.goal.map(|goal| Objective {
                    metric: o.metric,
                    goal,
                })
            })
            .collect();
        let constraints = self
            .outcomes
            .iter()
            .filter(|o| o.min.is_some() || o.max.is_some())
            .map(|o| Constraint {
                metric: o.metric,
                min: o.min.map(|x| metric(o.metric).si(x)),
                max: o.max.map(|x| metric(o.metric).si(x)),
            })
            .collect();
        let mut manufacturing = self.limits.clone();
        if let Some(stock) = &mut manufacturing.round_stock
            && stock.source.trim().is_empty()
        {
            stock.source = ENTERED.into();
        }
        let cost = self.cost.clone().map(|mut cost| {
            for charge in &mut cost.charges {
                if charge.name.trim().is_empty() {
                    charge.name = basis(charge.basis).into();
                }
            }
            let sources = cost
                .materials
                .iter_mut()
                .map(|m| &mut m.source)
                .chain(cost.charges.iter_mut().map(|c| &mut c.source));
            for source in sources.filter(|s| s.trim().is_empty()) {
                *source = ENTERED.into();
            }
            cost
        });
        if let Some(cost) = &cost {
            for (id, name) in materials(project) {
                if !cost
                    .materials
                    .iter()
                    .any(|m| m.material_id == id && m.price_per_kg > 0.0)
                {
                    return Err(format!("Enter a price for {name}."));
                }
            }
        }
        let verification = (!objectives.is_empty()).then(|| Verification {
            segments_per_leg: self.confirm_cells(project),
            shortlist: self.confirmed,
        });
        let (cases, seed) = (self.samples, self.seed);
        Ok(StudySpec {
            sampling: match self.explore {
                Explore::Combinations => Sampling::Factorial,
                Explore::Spread => Sampling::LatinHypercube { cases, seed },
                Explore::Random => Sampling::Random { cases, seed },
                Explore::Sensitivity => Sampling::LocalSensitivity,
                Explore::Genetic => Sampling::Nsga2 {
                    population: cases,
                    generations: self.generations,
                    seed,
                },
            },
            axes,
            objectives,
            constraints,
            manufacturing,
            cost,
            verification,
            keep_air_film: self.keep_air_film,
            notes: self.notes.clone(),
        })
    }

    pub fn from_spec(spec: &StudySpec) -> Self {
        let mut outcomes: Vec<Outcome> = spec
            .objectives
            .iter()
            .map(|o| Outcome::new(o.metric, Some(o.goal)))
            .collect();
        for limit in &spec.constraints {
            let q = metric(limit.metric);
            let index = outcomes
                .iter()
                .position(|o| o.metric == limit.metric && o.min.is_none() && o.max.is_none())
                .unwrap_or_else(|| {
                    outcomes.push(Outcome::new(limit.metric, None));
                    outcomes.len() - 1
                });
            outcomes[index].min = limit.min.map(|x| q.shown(x));
            outcomes[index].max = limit.max.map(|x| q.shown(x));
        }
        let mut generations = 10;
        let (explore, samples, seed) = match spec.sampling {
            Sampling::Factorial => (Explore::Combinations, 40, 1),
            Sampling::LatinHypercube { cases, seed } => (Explore::Spread, cases, seed),
            Sampling::Random { cases, seed } => (Explore::Random, cases, seed),
            Sampling::LocalSensitivity => (Explore::Sensitivity, 40, 1),
            Sampling::Nsga2 {
                population,
                generations: count,
                seed,
            } => {
                generations = count;
                (Explore::Genetic, population, seed)
            }
        };
        Self {
            factors: spec.axes.iter().map(Factor::from_axis).collect(),
            outcomes,
            explore,
            samples,
            generations,
            seed,
            limits: spec.manufacturing.clone(),
            cost: spec.cost.clone(),
            confirmed: spec.verification.map_or(4, |v| v.shortlist),
            confirm_cells: spec.verification.map(|v| v.segments_per_leg),
            keep_air_film: spec.keep_air_film,
            notes: spec.notes.clone(),
        }
    }
}

/// What a process charge is counted by.
pub fn basis(basis: ChargeBasis) -> &'static str {
    match basis {
        ChargeBasis::Coil => "Per coil",
        ChargeBasis::StraightTube => "Per tube",
        ChargeBasis::StraightTubeMeter => "Per metre of tube",
        ChargeBasis::Fin => "Per fin",
        ChargeBasis::RoundReturn => "Per return bend",
    }
}

/// Catalog ID and name of the materials that a cost estimate prices.
pub fn materials(project: &Project) -> Vec<(String, String)> {
    // The first core, and a second segment's own core.
    let own = project
        .second_segment
        .as_ref()
        .and_then(|s| s.own.as_ref())
        .map(|own| (&own.geometry, own.microchannel.as_ref()));
    let mut used = Vec::new();
    for (g, flat) in [(&project.geometry, project.microchannel.as_ref())]
        .into_iter()
        .chain(own)
    {
        if project.setup.model.is_microchannel() {
            if let Some(core) = flat {
                used.push(&core.tube.material);
                used.extend(core.louver_fin.as_ref().map(|f| &f.material));
            }
        } else {
            used.push(&g.tube_material);
            used.extend(g.fin.as_ref().map(|f| &f.material));
        }
    }
    let mut list: Vec<(String, String)> = Vec::new();
    for material in used {
        if !list.iter().any(|(id, _)| *id == material.id) {
            list.push((material.id.clone(), material.name.clone()));
        }
    }
    list
}

/// Adds an empty price for every material of the project that has none.
pub fn add_missing_prices(cost: &mut CostModel, project: &Project) {
    for (id, _) in materials(project) {
        if !cost.materials.iter().any(|m| m.material_id == id) {
            cost.materials.push(MaterialPrice {
                material_id: id,
                price_per_kg: 0.0,
                source: String::new(),
            });
        }
    }
}

/// A project name without the characters that Windows forbids in file names.
pub fn file_stem(name: &str) -> String {
    let name: String = name
        .chars()
        .map(|c| {
            if c.is_control() || r#"<>:"/\|?*"#.contains(c) {
                '-'
            } else {
                c
            }
        })
        .take(80)
        .collect();
    let name = name.trim_matches(|c: char| c.is_whitespace() || c == '.');
    if name.is_empty() { "coil" } else { name }.to_owned()
}

#[cfg(test)]
mod tests {
    use thermocoil_core::units::LengthM;

    use super::*;

    #[test]
    fn analytical_saved_studies_survive_the_form_unchanged() {
        let project = Project::illustrative();
        let round = StudySpec::illustrative();
        assert_eq!(Form::from_spec(&round).spec(&project).unwrap(), round);
        for (text, project) in [
            (
                include_str!("../../../examples/dry-water-design-study.json"),
                project,
            ),
            (
                include_str!("../../../examples/microchannel-pass-study.json"),
                Project::illustrative_microchannel(),
            ),
            (
                include_str!("../../../examples/dry-water-genetic-study.json"),
                Project::illustrative(),
            ),
            (
                include_str!("../../../examples/r134a-segment-study.json"),
                serde_json::from_str(include_str!(
                    "../../../examples/dry-r134a-condenser-v-pair.thermocoil.json"
                ))
                .unwrap(),
            ),
        ] {
            let spec: StudySpec = serde_json::from_str(text).unwrap();
            let form = Form::from_spec(&spec);
            assert_eq!(form.spec(&project).unwrap(), spec);
            assert!(form.factors.iter().all(|f| f.list.is_none()));
        }
        // Sampled bounds, uneven levels, arrangements and limits without a goal.
        let mut spec = round;
        spec.sampling = Sampling::LatinHypercube { cases: 12, seed: 7 };
        spec.axes = vec![
            Axis {
                variable: Variable::AirInletTemperatureK,
                domain: Domain::Continuous {
                    min: 293.15,
                    max: 308.15,
                },
            },
            Axis {
                variable: Variable::FinPitchM,
                domain: Domain::Levels {
                    values: [0.0014, 0.0015, 0.0018].map(Level::Number).to_vec(),
                },
            },
            Axis {
                variable: Variable::Arrangement,
                domain: Domain::Levels {
                    values: vec![Level::Arrangement(Arrangement::Staggered)],
                },
            },
        ];
        let form = Form::from_spec(&spec);
        assert_eq!(form.factors[1].list.as_deref(), Some("1.4, 1.5, 1.8"));
        assert_eq!(form.spec(&Project::illustrative()).unwrap(), spec);
        // A genetic search keeps its population, generations and seed.
        spec.sampling = Sampling::Nsga2 {
            population: 24,
            generations: 15,
            seed: 3,
        };
        let form = Form::from_spec(&spec);
        assert_eq!(
            (form.explore, form.samples, form.generations),
            (Explore::Genetic, 24, 15)
        );
        assert_eq!(form.spec(&Project::illustrative()).unwrap(), spec);
        spec.keep_air_film = true;
        let form = Form::from_spec(&spec);
        assert_eq!(form.spec(&Project::illustrative()).unwrap(), spec);
    }

    #[test]
    fn illustrative_the_first_study_of_a_project_is_ready_to_run() {
        for project in [
            Project::illustrative(),
            Project::illustrative_microchannel(),
        ] {
            let form = Form::starter(&project);
            let spec = form.spec(&project).unwrap();
            assert_eq!(spec.case_count(&project).unwrap(), 5);
            for v in available(&project) {
                let mut form = form.clone();
                form.factors = vec![Factor::around(v, &project)];
                if v == Variable::CircuitLengthRatio && project.circuit_layout.is_none() {
                    // Tapering needs parallel circuits.
                    let spec = form.spec(&project).unwrap();
                    assert!(spec.case_count(&project).is_err());
                    form.factors
                        .push(Factor::around(Variable::ParallelCircuits, &project));
                    form.factors[1].from = 2.0;
                }
                let spec = form.spec(&project).unwrap();
                assert!(spec.case_count(&project).unwrap() >= 2, "{v:?}");
            }
        }
    }

    /// The list of row lengths fits one number of rows, so a study varies
    /// everything but that.
    #[test]
    fn analytical_rows_of_their_own_length_keep_their_number_in_a_study() {
        let mut project = Project::illustrative();
        let every = available(&project);
        assert!(every.contains(&Variable::Rows));
        project.geometry.row_lengths_m = Some([0.6, 0.6, 0.4].map(LengthM).to_vec());
        project.resolve_row_lengths().unwrap();
        let offered = available(&project);
        let kept: Vec<_> = every.into_iter().filter(|v| *v != Variable::Rows).collect();
        assert_eq!(offered, kept);
        let factor = Factor::around(Variable::LengthM, &project);
        assert_eq!((factor.from, factor.to), (480.0, 720.0));
        let mut form = Form::starter(&project);
        form.factors = vec![factor];
        let spec = form.spec(&project).unwrap();
        assert_eq!(spec.case_count(&project).unwrap(), 5);
    }

    #[test]
    fn analytical_headers_and_segments_offer_their_variables_results_and_prices() {
        use thermocoil_core::{
            circuit::{CircuitHeaders, CircuitLayout},
            segments::SecondSegment,
        };
        let mut project = Project::illustrative();
        project.circuit_layout = Some(CircuitLayout::parallel(&project.geometry, 4).unwrap());
        project.geometry.headers = Some(CircuitHeaders::illustrative(0.012, 0.016));
        for v in [
            Variable::InletHeaderDiameterM,
            Variable::OutletHeaderDiameterM,
        ] {
            assert!(available(&project).contains(&v), "{v:?}");
            let mut form = Form::starter(&project);
            form.factors = vec![Factor::around(v, &project)];
            let spec = form.spec(&project).unwrap();
            assert!(spec.case_count(&project).unwrap() >= 2, "{v:?}");
        }
        let mut condenser = Project::illustrative_condenser();
        let lowest = Metric::LowestSegmentSubcoolingK;
        assert!(!results(&condenser, false).contains(&lowest));
        let mut own = SecondSegment::own_from(&condenser);
        own.geometry.tube_material.id = "second-tube".into();
        condenser.second_segment = Some(SecondSegment {
            own: Some(own),
            ..SecondSegment::copy_for(&condenser)
        });
        assert!(results(&condenser, false).contains(&lowest));
        assert!(!results(&condenser, false).contains(&Metric::LowestSegmentSuperheatK));
        let ids: Vec<String> = materials(&condenser)
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert!(ids.contains(&"second-tube".to_owned()), "{ids:?}");
        assert!(ids.contains(&condenser.geometry.tube_material.id));
    }

    #[test]
    fn analytical_entries_become_distinct_levels_or_a_clear_message() {
        let mut factor = Factor {
            variable: Variable::ParallelCircuits,
            from: 8.0,
            to: 12.0,
            count: 9,
            list: None,
            inline: false,
            staggered: false,
        };
        assert_eq!(factor.values().unwrap(), [8.0, 9.0, 10.0, 11.0, 12.0]);
        factor.list = Some("6, 8; 12 12".into());
        assert_eq!(factor.values().unwrap(), [6.0, 8.0, 12.0]);
        factor.list = Some("6, x".into());
        assert!(factor.values().unwrap_err().contains("“x”"));
        factor.list = Some(" ".into());
        assert!(factor.values().is_err());

        let project = Project::illustrative();
        let mut form = Form::starter(&project);
        form.explore = Explore::Spread;
        form.factors[0].to = form.factors[0].from;
        assert!(form.spec(&project).is_err());
        form.factors.clear();
        assert!(form.spec(&project).is_err());
    }

    #[test]
    fn illustrative_a_cost_estimate_needs_a_price_for_every_material() {
        let project = Project::illustrative();
        let mut form = Form::starter(&project);
        let mut cost = CostModel {
            currency: "USD".into(),
            scrap_fraction: 0.0,
            materials: vec![],
            charges: vec![],
        };
        add_missing_prices(&mut cost, &project);
        assert_eq!(cost.materials.len(), 2);
        form.cost = Some(cost.clone());
        assert!(form.spec(&project).unwrap_err().contains("price"));
        for price in &mut cost.materials {
            price.price_per_kg = 4.0;
        }
        form.cost = Some(cost);
        let spec = form.spec(&project).unwrap();
        assert!(spec.case_count(&project).is_ok());
        assert_eq!(spec.cost.unwrap().materials[0].source, ENTERED);
    }

    #[test]
    fn analytical_shown_values_keep_engineering_units() {
        assert_eq!(variable(Variable::FinPitchM).text(0.0015), "1.5 mm");
        assert_eq!(
            variable(Variable::FluidInletTemperatureK).text(353.15),
            "80 °C"
        );
        assert_eq!(metric(Metric::HeatToAirW).text(61_771.0), "61.771 kW");
        assert_eq!(metric(Metric::AirPressureLossPa).si(38.3), 38.3);
        // 1 kW per metre is 0.001 kW per millimetre.
        let slope = metric(Metric::HeatToAirW).slope(variable(Variable::LengthM), 1000.0);
        assert!((slope - 0.001).abs() < 1e-15);
        assert_eq!(figures(0.0), "0");
        assert_eq!(figures(123_456.7), "123457");
    }

    #[test]
    fn analytical_suggested_file_names_are_valid_on_windows() {
        assert_eq!(file_stem("Rooftop condenser"), "Rooftop condenser");
        assert_eq!(file_stem("R410A: 3/8\" <test>?"), "R410A- 3-8- -test--");
        assert_eq!(file_stem(" .. "), "coil");
    }
}
