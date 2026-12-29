use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use thermocoil_core::{
    Error, Result,
    cabinet::FanPosition,
    circuit::{Circuit, CircuitLayout, MAX_LENGTH_RATIO, MIN_LENGTH_RATIO, YJoin},
    geometry::{Arrangement, RoundTube},
    model::{FluidInput, HumidityInput, Project},
    units::{LengthM, MassFlowKgS, PressurePa, TemperatureK},
};

pub const MAX_CASES: usize = 4096;
const MAX_AXES: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Level {
    Number(f64),
    Arrangement(Arrangement),
}

impl std::fmt::Display for Level {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Number(n) => n.fmt(f),
            Self::Arrangement(value) => write!(f, "{value:?}"),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Variable {
    LengthM,
    TransversePitchM,
    LongitudinalPitchM,
    RoundOuterDiameterM,
    RoundInnerDiameterM,
    FinPitchM,
    FinThicknessM,
    LouverHeightM,
    LouverPitchM,
    SlitHeightM,
    SlitWidthM,
    SlitsPerRow,
    Rows,
    TubesPerRow,
    Arrangement,
    ParallelCircuits,
    CircuitLengthRatio,
    InletHeaderDiameterM,
    OutletHeaderDiameterM,
    MicrochannelPasses,
    FluidMassFlowKgS,
    DryAirMassFlowKgS,
    AirVolumeFlowM3S,
    FluidInletTemperatureK,
    FluidInletPressurePa,
    AirInletTemperatureK,
    AirInletPressurePa,
    AirInletRelativeHumidity,
    CabinetDepthM,
    CabinetHeightM,
    FanDiameterM,
    FanCentreM,
    ShroudDepthM,
}

impl Variable {
    pub const ALL: [Self; 33] = [
        Self::LengthM,
        Self::Rows,
        Self::TubesPerRow,
        Self::ParallelCircuits,
        Self::CircuitLengthRatio,
        Self::InletHeaderDiameterM,
        Self::OutletHeaderDiameterM,
        Self::TransversePitchM,
        Self::LongitudinalPitchM,
        Self::Arrangement,
        Self::RoundOuterDiameterM,
        Self::RoundInnerDiameterM,
        Self::FinPitchM,
        Self::FinThicknessM,
        Self::LouverHeightM,
        Self::LouverPitchM,
        Self::SlitHeightM,
        Self::SlitWidthM,
        Self::SlitsPerRow,
        Self::MicrochannelPasses,
        Self::FluidMassFlowKgS,
        Self::FluidInletTemperatureK,
        Self::FluidInletPressurePa,
        Self::AirVolumeFlowM3S,
        Self::DryAirMassFlowKgS,
        Self::AirInletTemperatureK,
        Self::AirInletPressurePa,
        Self::AirInletRelativeHumidity,
        Self::CabinetDepthM,
        Self::CabinetHeightM,
        Self::FanDiameterM,
        Self::FanCentreM,
        Self::ShroudDepthM,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::LengthM => "Tube length (m)",
            Self::TransversePitchM => "Transverse pitch (m)",
            Self::LongitudinalPitchM => "Longitudinal pitch (m)",
            Self::RoundOuterDiameterM => "Round tube OD (m)",
            Self::RoundInnerDiameterM => "Round tube ID (m)",
            Self::FinPitchM => "Fin pitch (m)",
            Self::FinThicknessM => "Fin thickness (m)",
            Self::LouverHeightM => "Louver height (m)",
            Self::LouverPitchM => "Louver pitch (m)",
            Self::SlitHeightM => "Slit height (m)",
            Self::SlitWidthM => "Slit width (m)",
            Self::SlitsPerRow => "Slits per tube row",
            Self::Rows => "Rows",
            Self::TubesPerRow => "Tubes per row",
            Self::Arrangement => "Arrangement",
            Self::ParallelCircuits => "Parallel circuits",
            Self::CircuitLengthRatio => "Circuit length ratio, bottom to top",
            Self::InletHeaderDiameterM => "Inlet header inside diameter (m)",
            Self::OutletHeaderDiameterM => "Outlet header inside diameter (m)",
            Self::MicrochannelPasses => "Microchannel passes",
            Self::FluidMassFlowKgS => "Fluid mass flow (kg/s)",
            Self::DryAirMassFlowKgS => "Dry-air mass flow (kg/s)",
            Self::AirVolumeFlowM3S => "Air volume flow (m³/s)",
            Self::FluidInletTemperatureK => "Fluid inlet temperature (K)",
            Self::FluidInletPressurePa => "Fluid inlet pressure (Pa absolute)",
            Self::AirInletTemperatureK => "Air inlet temperature (K)",
            Self::AirInletPressurePa => "Air inlet pressure (Pa absolute)",
            Self::AirInletRelativeHumidity => "Air inlet RH (fraction)",
            Self::CabinetDepthM => "Cabinet depth (m)",
            Self::CabinetHeightM => "Cabinet height (m)",
            Self::FanDiameterM => "Fan opening diameter (m)",
            Self::FanCentreM => "Fan centre from the floor, or from the back on top (m)",
            Self::ShroudDepthM => "Shroud depth into the cabinet (m)",
        }
    }

    /// Whether the variable belongs to the coil core. Such a variable also
    /// changes a second segment that has a core of its own.
    pub fn on_core(self) -> bool {
        matches!(
            self,
            Self::LengthM
                | Self::TransversePitchM
                | Self::LongitudinalPitchM
                | Self::RoundOuterDiameterM
                | Self::RoundInnerDiameterM
                | Self::FinPitchM
                | Self::FinThicknessM
                | Self::LouverHeightM
                | Self::LouverPitchM
                | Self::SlitHeightM
                | Self::SlitWidthM
                | Self::SlitsPerRow
                | Self::Rows
                | Self::TubesPerRow
                | Self::Arrangement
                | Self::ParallelCircuits
                | Self::CircuitLengthRatio
                | Self::InletHeaderDiameterM
                | Self::OutletHeaderDiameterM
                | Self::MicrochannelPasses
        )
    }

    /// Whether the variable is a count.
    pub fn integer(self) -> bool {
        matches!(
            self,
            Self::Rows
                | Self::TubesPerRow
                | Self::ParallelCircuits
                | Self::MicrochannelPasses
                | Self::SlitsPerRow
        )
    }

    fn validate_level(self, level: Level) -> Result<()> {
        let valid = match level {
            Level::Number(n) if self == Self::AirInletRelativeHumidity => (0.0..=1.0).contains(&n),
            Level::Number(n) if self == Self::ShroudDepthM => n.is_finite() && n >= 0.0,
            Level::Number(n) if self == Self::CircuitLengthRatio => {
                (MIN_LENGTH_RATIO..=MAX_LENGTH_RATIO).contains(&n)
            }
            Level::Number(n) if self.integer() => {
                n.fract() == 0.0 && (1.0..=f64::from(u32::MAX)).contains(&n)
            }
            Level::Number(n) => self != Self::Arrangement && n.is_finite() && n > 0.0,
            Level::Arrangement(_) => self == Self::Arrangement,
        };
        if !valid {
            return Err(Error::Input(format!(
                "invalid design level {level} for {}",
                self.label()
            )));
        }
        Ok(())
    }

    /// The project's own value, or an error when the project has none.
    pub fn get(self, p: &Project) -> Result<Level> {
        let g = &p.geometry;
        let flat = (p.setup.model.is_microchannel())
            .then_some(p.microchannel.as_ref())
            .flatten();
        if flat.is_some()
            && matches!(
                self,
                Self::LongitudinalPitchM
                    | Self::RoundOuterDiameterM
                    | Self::RoundInnerDiameterM
                    | Self::FinPitchM
                    | Self::FinThicknessM
                    | Self::LouverHeightM
                    | Self::LouverPitchM
                    | Self::SlitHeightM
                    | Self::SlitWidthM
                    | Self::SlitsPerRow
                    | Self::Rows
                    | Self::TubesPerRow
                    | Self::Arrangement
                    | Self::ParallelCircuits
                    | Self::CircuitLengthRatio
                    | Self::InletHeaderDiameterM
                    | Self::OutletHeaderDiameterM
            )
        {
            return Err(Error::Input(format!(
                "{} is a round-tube study variable",
                self.label()
            )));
        }
        let unknown = || {
            Error::Input(format!(
                "{} is unavailable for the baseline project",
                self.label()
            ))
        };
        let fin = || g.fin.as_ref().ok_or_else(unknown);
        let cabinet = || p.cabinet.as_ref().ok_or_else(unknown);
        let headers = || g.headers.ok_or_else(unknown);
        let n = match self {
            Self::LengthM => match flat {
                Some(m) => m.tube.length_m.0,
                None if p.own_row_lengths().is_some() => p.row_plan()?.length_m(),
                None => g.finned_length_m.0,
            },
            Self::TransversePitchM => {
                flat.map_or(g.transverse_pitch_m.0, |m| m.transverse_pitch_m.0)
            }
            Self::LongitudinalPitchM => g.longitudinal_pitch_m.0,
            Self::RoundOuterDiameterM => g.outside_diameter_m.0,
            Self::RoundInnerDiameterM => g.inside_diameter_m.0,
            Self::FinPitchM => fin()?.pitch_m.0,
            Self::FinThicknessM => fin()?.thickness_m.0,
            Self::LouverHeightM => fin()?.louver.ok_or_else(unknown)?.height_m.0,
            Self::LouverPitchM => fin()?.louver.ok_or_else(unknown)?.pitch_m.0,
            Self::SlitHeightM => fin()?.slit.ok_or_else(unknown)?.height_m.0,
            Self::SlitWidthM => {
                fin()?
                    .slit
                    .and_then(|slit| slit.width_m)
                    .ok_or_else(unknown)?
                    .0
            }
            Self::SlitsPerRow => f64::from(fin()?.slit.ok_or_else(unknown)?.count_per_row),
            Self::Rows if p.own_row_lengths().is_some() => {
                return Err(Error::Input(
                    "a study cannot change the number of tube rows when each row has its own length"
                        .into(),
                ));
            }
            Self::Rows => f64::from(g.rows),
            Self::TubesPerRow => f64::from(g.tubes_per_row),
            Self::Arrangement => return Ok(Level::Arrangement(g.arrangement)),
            Self::ParallelCircuits => p
                .circuit_layout
                .as_ref()
                .map_or(1, |l| l.branches.iter().filter(|b| !b.subcooling).count())
                as f64,
            // Generated circuits of equal length.
            Self::CircuitLengthRatio => 1.0,
            Self::InletHeaderDiameterM => headers()?.inlet.inside_diameter_m.0,
            Self::OutletHeaderDiameterM => headers()?.outlet.inside_diameter_m.0,
            Self::MicrochannelPasses => flat.ok_or_else(unknown)?.passes.len() as f64,
            Self::FluidMassFlowKgS => p.fluid.mass_flow_kg_s.0,
            Self::DryAirMassFlowKgS if p.fan_system.is_none() => p.air.dry_air_mass_flow_kg_s.0,
            Self::DryAirMassFlowKgS => return Err(unknown()),
            Self::AirVolumeFlowM3S => p
                .air
                .volume_flow_m3_s
                .filter(|_| p.fan_system.is_none())
                .ok_or_else(unknown)?,
            Self::FluidInletTemperatureK => {
                let FluidInput::Pt { temperature_k, .. } = p.fluid.state else {
                    return Err(unknown());
                };
                temperature_k.0
            }
            Self::FluidInletPressurePa => match p.fluid.state {
                FluidInput::Pt { pressure_pa, .. }
                | FluidInput::Ph { pressure_pa, .. }
                | FluidInput::Ps { pressure_pa, .. }
                | FluidInput::Pq { pressure_pa, .. } => pressure_pa.0,
            },
            Self::AirInletTemperatureK => p.air.dry_bulb_k.0,
            Self::AirInletPressurePa => p.air.pressure_pa.0,
            Self::AirInletRelativeHumidity => {
                let HumidityInput::RelativeHumidity(rh) = p.air.humidity else {
                    return Err(unknown());
                };
                rh
            }
            Self::CabinetDepthM => {
                let cabinet = cabinet()?;
                // The bends of a G coil set its depth.
                if cabinet.fixed_size(p.coil_size()?)?[1].is_some() {
                    return Err(unknown());
                }
                cabinet.depth_m.0
            }
            Self::CabinetHeightM => cabinet()?.height_m.0,
            Self::FanDiameterM => cabinet()?.shroud.opening_diameter_m.0,
            Self::FanCentreM => cabinet()?.fans.first().ok_or_else(unknown)?.across_m.0,
            Self::ShroudDepthM => cabinet()?.shroud.depth_inside_m.0,
        };
        Ok(Level::Number(n))
    }

    fn write(self, p: &mut Project, level: Level) {
        let Level::Number(n) = level else {
            let Level::Arrangement(value) = level else {
                unreachable!()
            };
            p.geometry.arrangement = value;
            return;
        };
        let flat = p
            .microchannel
            .as_mut()
            .filter(|_| p.setup.model.is_microchannel());
        match self {
            Self::LengthM => {
                if let Some(c) = flat {
                    c.tube.length_m = LengthM(n)
                } else {
                    p.set_finned_length(LengthM(n))
                }
            }
            Self::TransversePitchM => {
                if let Some(c) = flat {
                    c.transverse_pitch_m = LengthM(n)
                } else {
                    p.geometry.transverse_pitch_m = LengthM(n)
                }
            }
            Self::LongitudinalPitchM => p.geometry.longitudinal_pitch_m = LengthM(n),
            Self::RoundOuterDiameterM => p.geometry.outside_diameter_m = LengthM(n),
            Self::RoundInnerDiameterM => p.geometry.inside_diameter_m = LengthM(n),
            Self::FinPitchM => p.geometry.fin.as_mut().expect("prepared fin").pitch_m = LengthM(n),
            Self::FinThicknessM => {
                p.geometry.fin.as_mut().expect("prepared fin").thickness_m = LengthM(n)
            }
            Self::LouverHeightM
            | Self::LouverPitchM
            | Self::SlitHeightM
            | Self::SlitWidthM
            | Self::SlitsPerRow => {
                let fin = p.geometry.fin.as_mut().expect("prepared fin");
                match (self, &mut fin.louver, &mut fin.slit) {
                    (Self::LouverHeightM, Some(louver), _) => louver.height_m = LengthM(n),
                    (Self::LouverPitchM, Some(louver), _) => louver.pitch_m = LengthM(n),
                    (Self::SlitHeightM, _, Some(slit)) => slit.height_m = LengthM(n),
                    (Self::SlitWidthM, _, Some(slit)) => slit.width_m = Some(LengthM(n)),
                    (Self::SlitsPerRow, _, Some(slit)) => slit.count_per_row = n as u32,
                    _ => unreachable!("prepared fin profile"),
                }
            }
            Self::Rows => p.geometry.rows = n as u32,
            Self::TubesPerRow => p.geometry.tubes_per_row = n as u32,
            Self::InletHeaderDiameterM | Self::OutletHeaderDiameterM => {
                let headers = p.geometry.headers.as_mut().expect("prepared headers");
                let header = if self == Self::InletHeaderDiameterM {
                    &mut headers.inlet
                } else {
                    &mut headers.outlet
                };
                header.inside_diameter_m = LengthM(n);
            }
            Self::FluidMassFlowKgS => p.fluid.mass_flow_kg_s = MassFlowKgS(n),
            Self::DryAirMassFlowKgS => {
                p.air.dry_air_mass_flow_kg_s = MassFlowKgS(n);
                p.air.volume_flow_m3_s = None;
            }
            Self::AirVolumeFlowM3S => p.air.volume_flow_m3_s = Some(n),
            Self::AirInletTemperatureK => p.air.dry_bulb_k = TemperatureK(n),
            Self::AirInletPressurePa => p.air.pressure_pa = PressurePa(n),
            Self::AirInletRelativeHumidity => p.air.humidity = HumidityInput::RelativeHumidity(n),
            Self::FluidInletTemperatureK => {
                if let FluidInput::Pt { temperature_k, .. } = &mut p.fluid.state {
                    *temperature_k = TemperatureK(n);
                }
            }
            Self::FluidInletPressurePa => match &mut p.fluid.state {
                FluidInput::Pt { pressure_pa, .. }
                | FluidInput::Ph { pressure_pa, .. }
                | FluidInput::Ps { pressure_pa, .. }
                | FluidInput::Pq { pressure_pa, .. } => *pressure_pa = PressurePa(n),
            },
            Self::CabinetDepthM
            | Self::CabinetHeightM
            | Self::FanDiameterM
            | Self::FanCentreM
            | Self::ShroudDepthM => {
                let cabinet = p.cabinet.as_mut().expect("prepared cabinet");
                match self {
                    Self::CabinetDepthM => {
                        // Fans on top keep their place relative to the depth.
                        if cabinet.fan_position == FanPosition::Top {
                            for fan in &mut cabinet.fans {
                                fan.across_m.0 *= n / cabinet.depth_m.0;
                            }
                        }
                        cabinet.depth_m = LengthM(n);
                    }
                    Self::CabinetHeightM => cabinet.height_m = LengthM(n),
                    Self::FanDiameterM => {
                        let hub = cabinet.shroud.hub_diameter_m.0;
                        cabinet.shroud.hub_diameter_m =
                            LengthM(hub * n / cabinet.shroud.opening_diameter_m.0);
                        cabinet.shroud.opening_diameter_m = LengthM(n);
                    }
                    Self::FanCentreM => {
                        for fan in &mut cabinet.fans {
                            fan.across_m = LengthM(n);
                        }
                    }
                    _ => cabinet.shroud.depth_inside_m = LengthM(n),
                }
            }
            // Topology is generated after all dimensions are applied.
            Self::ParallelCircuits | Self::CircuitLengthRatio | Self::MicrochannelPasses => {}
            Self::Arrangement => unreachable!("validated categorical variable"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Axis {
    pub variable: Variable,
    pub domain: Domain,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Domain {
    Levels { values: Vec<Level> },
    Continuous { min: f64, max: f64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Sampling {
    Factorial,
    LatinHypercube {
        cases: usize,
        seed: u64,
    },
    Random {
        cases: usize,
        seed: u64,
    },
    LocalSensitivity,
    /// The genetic search NSGA-II of Deb et al. (2002): `generations`
    /// generations of `population` designs, the first a Latin hypercube.
    Nsga2 {
        population: usize,
        generations: usize,
        seed: u64,
    },
}

/// Population limits of the genetic search.
pub const POPULATION: (usize, usize) = (4, 200);

pub(super) fn build(p: &Project, axes: &[Axis], sampling: Sampling) -> Result<Vec<Vec<Level>>> {
    if !(1..=MAX_AXES).contains(&axes.len()) {
        return Err(Error::Input(format!(
            "use 1–{MAX_AXES} distinct study variables"
        )));
    }
    let mut seen = HashSet::new();
    let mut baseline = Vec::new();
    for a in axes {
        if !seen.insert(a.variable) {
            return Err(Error::Input(format!(
                "duplicate study variable {}",
                a.variable.label()
            )));
        }
        baseline.push(a.variable.get(p)?);
        match &a.domain {
            Domain::Levels { values } => {
                if !(1..=MAX_CASES).contains(&values.len()) {
                    return Err(Error::Input("axis must supply 1–4096 levels".into()));
                }
                for (i, level) in values.iter().enumerate() {
                    a.variable.validate_level(*level)?;
                    if values[..i].contains(level) {
                        return Err(Error::Input("each axis level must be distinct".into()));
                    }
                }
            }
            Domain::Continuous { min, max } => {
                if a.variable.integer()
                    || a.variable == Variable::Arrangement
                    || !matches!(
                        sampling,
                        Sampling::LatinHypercube { .. }
                            | Sampling::Random { .. }
                            | Sampling::Nsga2 { .. }
                    )
                    || min >= max
                {
                    return Err(Error::Input(
                        "continuous bounds require a continuous variable and a sampled study"
                            .into(),
                    ));
                }
                a.variable.validate_level(Level::Number(*min))?;
                a.variable.validate_level(Level::Number(*max))?;
            }
        }
    }
    if seen.contains(&Variable::DryAirMassFlowKgS) && seen.contains(&Variable::AirVolumeFlowM3S) {
        return Err(Error::Input(
            "vary either the air volume flow or the dry-air mass flow".into(),
        ));
    }
    check_circuits(p, axes, &seen)?;
    // A second segment with its own core takes every core variable too.
    if let Some(core) = own_core(p) {
        let named = |error: Error| match error {
            Error::Input(text) => Error::Input(format!("second segment: {text}")),
            other => other,
        };
        for a in axes.iter().filter(|a| a.variable.on_core()) {
            a.variable.get(&core).map_err(named)?;
        }
        check_circuits(&core, axes, &seen).map_err(named)?;
    }
    match sampling {
        Sampling::Factorial => {
            let mut points = vec![Vec::new()];
            for a in axes {
                let Domain::Levels { values } = &a.domain else {
                    unreachable!()
                };
                if points.len() * values.len() > MAX_CASES {
                    return Err(Error::Input(format!(
                        "factorial design exceeds {MAX_CASES} cases"
                    )));
                }
                points = points
                    .iter()
                    .flat_map(|point| {
                        values.iter().map(move |&level| {
                            let mut row = point.clone();
                            row.push(level);
                            row
                        })
                    })
                    .collect();
            }
            Ok(points)
        }
        Sampling::LocalSensitivity => {
            let mut points = vec![baseline.clone()];
            for (i, axis) in axes.iter().enumerate() {
                let Domain::Levels { values } = &axis.domain else {
                    unreachable!()
                };
                if axis.variable.integer()
                    || !matches!(values.as_slice(), [Level::Number(lo), Level::Number(hi)]
                    if matches!(baseline[i], Level::Number(b) if *lo < b && b < *hi)
                    && (hi - lo).is_finite())
                {
                    return Err(Error::Input("sensitivity axes require lower and upper continuous levels that bracket the baseline".into()));
                }
                for &level in values {
                    let mut row = baseline.clone();
                    row[i] = level;
                    points.push(row);
                }
            }
            Ok(points)
        }
        Sampling::Nsga2 {
            population,
            generations,
            seed,
        } => {
            if !(POPULATION.0..=POPULATION.1).contains(&population) || population % 2 != 0 {
                return Err(Error::Input(format!(
                    "a genetic search needs an even number of {}–{} designs per generation",
                    POPULATION.0, POPULATION.1
                )));
            }
            if generations < 2 || population.saturating_mul(generations) > MAX_CASES {
                return Err(Error::Input(format!(
                    "a genetic search needs at least 2 generations and at most {MAX_CASES} designs in all"
                )));
            }
            // The first generation spreads over the whole range.
            build(
                p,
                axes,
                Sampling::LatinHypercube {
                    cases: population,
                    seed,
                },
            )
        }
        Sampling::Random { cases, seed } | Sampling::LatinHypercube { cases, seed } => {
            if !(1..=MAX_CASES).contains(&cases) {
                return Err(Error::Input(format!("sample count must be 1–{MAX_CASES}")));
            }
            let latin = matches!(sampling, Sampling::LatinHypercube { .. });
            let mut rnd = SplitMix64(seed);
            let mut rows = vec![Vec::with_capacity(axes.len()); cases];
            for a in axes {
                let mut order: Vec<_> = (0..cases).collect();
                if latin {
                    for i in (1..cases).rev() {
                        let j = rnd.index(i + 1);
                        order.swap(i, j);
                    }
                }
                for (row, stratum) in rows.iter_mut().zip(order) {
                    let x = if latin {
                        (stratum as f64 + rnd.uniform()) / cases as f64
                    } else {
                        rnd.uniform()
                    };
                    row.push(match &a.domain {
                        Domain::Levels { values } => {
                            values[((x * values.len() as f64) as usize).min(values.len() - 1)]
                        }
                        Domain::Continuous { min, max } => {
                            (max - min).mul_add(x, *min).min(*max).into()
                        }
                    });
                }
            }
            Ok(rows)
        }
    }
}

impl From<f64> for Level {
    fn from(n: f64) -> Self {
        Self::Number(n)
    }
}

/// Variables whose candidates cannot keep the saved tube assignments.
fn regenerates_circuits(variable: Variable) -> bool {
    matches!(
        variable,
        Variable::ParallelCircuits
            | Variable::CircuitLengthRatio
            | Variable::Rows
            | Variable::TubesPerRow
    )
}

/// Where the Y-joints of a layout of neighbouring pairs join: every circuit
/// but an odd last one joined at the same place. With subcooling circuits,
/// which may take the hairpins a pair would join in, a pair may join at the
/// outlet instead. `None` without Y-joints or for any other arrangement.
fn y_pairing(layout: &CircuitLayout) -> Option<YJoin> {
    let join = |circuit: &Circuit| -> Option<YJoin> {
        let at = circuit.tee()?;
        Some(if circuit.joins_at_outlet() {
            YJoin::Outlet
        } else {
            YJoin::AfterRow(circuit.passes.get(at.checked_sub(1)?)?.row)
        })
    };
    let main: Vec<&Circuit> = layout.branches.iter().filter(|b| !b.subcooling).collect();
    let fallback = main.len() < layout.branches.len();
    let joins: Vec<YJoin> = main.iter().filter_map(|&c| join(c)).collect();
    let at = joins
        .iter()
        .copied()
        .find(|&at| at != YJoin::Outlet)
        .or_else(|| joins.first().copied())?;
    let count = main.len();
    main.iter()
        .enumerate()
        .all(|(i, &circuit)| match join(circuit) {
            Some(own) => own == at || (fallback && own == YJoin::Outlet),
            None => i + 1 == count,
        })
        .then_some(at)
}

/// Inlet paths of a layout: one per circuit, two per Y-joint. Subcooling
/// circuits are not counted.
fn inlet_paths(layout: &CircuitLayout) -> usize {
    layout
        .branches
        .iter()
        .filter(|b| !b.subcooling)
        .map(|b| 1 + usize::from(b.second_inlet.is_some()))
        .sum()
}

/// Checks that the circuits of `p` can be generated as the study needs.
fn check_circuits(p: &Project, axes: &[Axis], seen: &HashSet<Variable>) -> Result<()> {
    if axes.iter().any(|a| regenerates_circuits(a.variable))
        && p.circuit_layout.as_ref().is_some_and(|c| {
            c.branches.iter().any(|b| b.inlet_loss_k != 0.0)
                || (c.branches.iter().any(|b| b.second_inlet.is_some()) && y_pairing(c).is_none())
                || (c.branches.iter().any(|b| b.subcooling) && c.subcooling(&p.geometry).is_none())
        })
    {
        return Err(Error::Input(
            "changing rows, tubes per row or circuits generates new circuits. That needs zero custom branch-entry coefficients, Y-joints only between neighbouring circuits in pairs, all at the same place, and subcooling circuits of one hairpin each, side by side at one end of row 1 or the last row".into(),
        ));
    }
    if seen.contains(&Variable::CircuitLengthRatio)
        && !seen.contains(&Variable::ParallelCircuits)
        && p.circuit_layout
            .as_ref()
            .is_none_or(|layout| layout.branches.len() < 2)
    {
        return Err(Error::Input(
            "the circuit length ratio needs parallel circuits: generate them, or vary the number of circuits too".into(),
        ));
    }
    Ok(())
}

/// The baseline with the second segment's own core in place of the first
/// segment's, or `None` when the second segment copies the first.
fn own_core(p: &Project) -> Option<Project> {
    let own = p.second_segment.as_ref()?.own.as_ref()?;
    let mut core = p.clone();
    core.second_segment = None;
    core.geometry = own.geometry.clone();
    core.circuit_layout = own.circuit_layout.clone();
    core.microchannel = own.microchannel.clone();
    Some(core)
}

pub(super) fn apply(p: &Project, axes: &[Axis], row: &[Level]) -> Result<Project> {
    let mut next = p.clone();
    // A fan centre comes after the cabinet depth, which moves the fans on top.
    // The tube length comes after the pitches, which move the ends of rows with
    // their own lengths on a bent coil.
    let late = |a: &Axis| matches!(a.variable, Variable::FanCentreM | Variable::LengthM);
    let ordered = |last: bool| axes.iter().zip(row).filter(move |(a, _)| late(a) == last);
    for (a, x) in ordered(false).chain(ordered(true)) {
        a.variable.write(&mut next, *x);
    }
    finish_core(p, &mut next, axes, row)?;
    // A second segment with its own core takes the same core variables. Its
    // tube length keeps its ratio to the first segment's.
    if let Some(base) = own_core(p) {
        let scale = match (Variable::LengthM.get(&base)?, Variable::LengthM.get(p)?) {
            (Level::Number(own), Level::Number(first)) => own / first,
            _ => 1.0,
        };
        let mut core = base.clone();
        let values = ordered(false).chain(ordered(true));
        for (a, x) in values.filter(|(a, _)| a.variable.on_core()) {
            let x = match (a.variable, *x) {
                (Variable::LengthM, Level::Number(n)) => Level::Number(n * scale),
                (_, x) => x,
            };
            a.variable.write(&mut core, x);
        }
        finish_core(&base, &mut core, axes, row)?;
        let own = next
            .second_segment
            .as_mut()
            .and_then(|s| s.own.as_mut())
            .expect("an own second core");
        own.geometry = core.geometry;
        own.circuit_layout = core.circuit_layout;
        own.microchannel = core.microchannel;
    }
    Ok(next)
}

/// Completes the core of `next`, whose dimensions are written, from the
/// baseline core `p`: the fin pack, the circuits and the passes.
fn finish_core(p: &Project, next: &mut Project, axes: &[Axis], row: &[Level]) -> Result<()> {
    // A measured fin pack keeps its margins around the tube bank.
    let bank = |g: &RoundTube| {
        [
            f64::from(g.tubes_per_row) * g.transverse_pitch_m.0,
            f64::from(g.rows) * g.longitudinal_pitch_m.0,
        ]
    };
    let (old, new) = (bank(&p.geometry), bank(&next.geometry));
    if let Some(envelope) = next.geometry.envelope.as_mut().filter(|_| old != new) {
        envelope.height_m.0 += new[0] - old[0];
        envelope.depth_m.0 += new[1] - old[1];
    }
    next.resolve_row_lengths()?;
    // Every candidate of such a study is generated alike, including those with
    // the saved counts. Circuits keep the baseline direction to the air.
    if axes.iter().any(|a| regenerates_circuits(a.variable)) {
        let number = |variable| {
            axes.iter().zip(row).find_map(|(a, x)| match x {
                Level::Number(n) if a.variable == variable => Some(*n),
                _ => None,
            })
        };
        // With Y-joined pairs the count is of inlet paths, joined in pairs.
        let pairs = p.circuit_layout.as_ref().and_then(y_pairing);
        let subcooling = p
            .circuit_layout
            .as_ref()
            .and_then(|l| l.subcooling(&p.geometry));
        // One circuit alone needs no layout. Before subcooling circuits it
        // does.
        let circuits = number(Variable::ParallelCircuits).map(|n| n as usize);
        let count = circuits
            .filter(|&n| n > 1 || subcooling.is_some())
            .or_else(|| {
                circuits
                    .is_none()
                    .then(|| p.circuit_layout.as_ref().map(inlet_paths))
                    .flatten()
            });
        next.circuit_layout = count
            .map(|count| {
                let ratio = number(Variable::CircuitLengthRatio).unwrap_or(1.0);
                let mut layout = CircuitLayout::tapered(&next.geometry, count, ratio)?;
                if let Some(spec) = subcooling {
                    layout.reserve_subcooling(&next.geometry, spec)?;
                }
                if p.circuit_layout
                    .as_ref()
                    .is_some_and(CircuitLayout::flows_against_air)
                {
                    layout.reverse_flow();
                }
                if let Some(at) = pairs {
                    layout.join_pairs_or_at_outlet(&next.geometry, at)?;
                }
                Ok::<_, Error>(layout)
            })
            .transpose()?;
        // A single circuit has no headers to feed.
        if next.circuit_layout.is_none() || circuits == Some(1) {
            next.geometry.headers = None;
        }
    }
    for (a, x) in axes.iter().zip(row) {
        let Level::Number(n) = x else {
            continue;
        };
        let count = *n as usize;
        if a.variable == Variable::MicrochannelPasses {
            let c = next.microchannel.as_mut().expect("validated flat baseline");
            if c.passes.len() != count {
                let previous: HashMap<_, _> = c
                    .passes
                    .iter()
                    .flat_map(|p| &p.tubes)
                    .map(|t| (t.position, t.entry_loss_k))
                    .collect();
                c.generate_passes(c.tube_count, count)?;
                for tube in c.passes.iter_mut().flat_map(|p| &mut p.tubes) {
                    tube.entry_loss_k = previous[&tube.position];
                }
            }
        }
    }
    Ok(())
}

pub(super) struct SplitMix64(pub(super) u64);
impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        z ^ (z >> 31)
    }

    pub(super) fn uniform(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1_u64 << 53) as f64
    }

    pub(super) fn index(&mut self, upper: usize) -> usize {
        let m = upper as u64;
        let threshold = m.wrapping_neg() % m;
        loop {
            let draw = self.next();
            if draw >= threshold {
                return (draw % m) as usize;
            }
        }
    }
}
