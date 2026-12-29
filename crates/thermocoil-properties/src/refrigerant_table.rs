use std::sync::LazyLock;

use thermocoil_core::{
    Error, Result,
    model::{
        CondenserFluid, CondenserSaturation, FluidBackend, FluidInput, FluidProperties, FluidState,
        Phase, R134aSaturation, SaturatedPhase, SaturationEndpoints, Transport,
    },
    units::{EnthalpyJKg, PressurePa, TemperatureK},
};

use crate::R134aSaturationTable;

const OFFSET_STEP: f64 = 2.0;
const LIQUID_NODES: usize = 15;
const VAPOR_NODES: usize = 30;
type Sample = [f64; 6];

struct Grid {
    p_start: f64,
    p_step: f64,
    pressure_nodes: usize,
    liquid_nodes: usize,
    samples: Vec<Sample>,
}

impl Grid {
    fn read(
        csv: &str,
        p_start: f64,
        p_step: f64,
        pressure_nodes: usize,
        liquid_nodes: usize,
    ) -> Self {
        let row_width = liquid_nodes + VAPOR_NODES;
        let samples: Vec<_> = csv
            .lines()
            .skip(1)
            .enumerate()
            .map(|(index, line)| {
                let mut row = line
                    .split(',')
                    .map(|field| field.parse::<f64>().expect("packaged refrigerant value"));
                let column = index % row_width;
                assert_eq!(
                    row.next(),
                    Some(p_start + (index / row_width) as f64 * p_step)
                );
                let offset = if column < liquid_nodes {
                    column as f64 - liquid_nodes as f64
                } else {
                    (column - liquid_nodes + 1) as f64
                };
                assert_eq!(row.next(), Some(offset * OFFSET_STEP));
                let sample =
                    std::array::from_fn(|_| row.next().expect("packaged refrigerant field"));
                assert!(row.next().is_none());
                sample
            })
            .collect();
        assert_eq!(samples.len(), pressure_nodes * row_width);
        Self {
            p_start,
            p_step,
            pressure_nodes,
            liquid_nodes,
            samples,
        }
    }

    fn saturation(&self, pressure: PressurePa) -> Result<R134aSaturation> {
        let end = self.p_start + (self.pressure_nodes - 1) as f64 * self.p_step;
        if !(self.p_start..=end).contains(&pressure.0) {
            return Err(Error::Property(format!(
                "R134a phase-resolved table requires {:.0}–{:.0} kPa absolute, received {:.4} kPa",
                self.p_start / 1000.0,
                end / 1000.0,
                pressure.kpa_absolute()
            )));
        }
        R134aSaturationTable.r134a_saturation(pressure)
    }
}

static CONDENSER: LazyLock<Grid> = LazyLock::new(|| {
    Grid::read(
        include_str!("../../../databases/r134a_single_phase_heos.csv"),
        600_000.0,
        20_000.0,
        41,
        LIQUID_NODES,
    )
});
static EVAPORATOR: LazyLock<Grid> = LazyLock::new(|| {
    Grid::read(
        include_str!("../../../databases/r134a_evaporator_vapor_heos.csv"),
        350_000.0,
        10_000.0,
        26,
        0,
    )
});

pub struct R134aEvaporatorTable;
pub struct R134aCondenserTable;

struct ExtendedGrid {
    fluid: CondenserFluid,
    critical_pressure: PressurePa,
    phase_grid: Grid,
    saturation: Vec<[f64; 14]>,
}

impl ExtendedGrid {
    const SATURATION_STEP: f64 = 5_000.0;

    fn read(fluid: CondenserFluid, critical: f64, phases: &str, saturation: &str) -> Self {
        let (start, end) = fluid.pressure_limits();
        let step = 20_000.0;
        let phase_grid = Grid::read(
            phases,
            start,
            step,
            ((end - start) / step) as usize + 1,
            LIQUID_NODES,
        );
        let rows: Vec<_> = saturation
            .lines()
            .skip(1)
            .enumerate()
            .map(|(index, line)| {
                let mut fields = line
                    .split(',')
                    .map(|value| value.parse::<f64>().expect("packaged saturation value"));
                assert_eq!(
                    fields.next(),
                    Some(start + index as f64 * Self::SATURATION_STEP)
                );
                let row =
                    std::array::from_fn(|_| fields.next().expect("packaged saturation endpoint"));
                assert!(fields.next().is_none());
                row
            })
            .collect();
        assert_eq!(
            rows.len(),
            ((end - start) / Self::SATURATION_STEP) as usize + 1
        );
        Self {
            fluid,
            critical_pressure: PressurePa(critical),
            phase_grid,
            saturation: rows,
        }
    }

    fn saturation(&self, pressure: PressurePa) -> Result<CondenserSaturation> {
        let (start, end) = self.fluid.pressure_limits();
        if !(start..=end).contains(&pressure.0) {
            return Err(Error::Property(format!(
                "{} table requires {:.0}–{:.0} kPa absolute, received {:.4} kPa",
                self.fluid.name(),
                start / 1000.0,
                end / 1000.0,
                pressure.kpa_absolute()
            )));
        }
        let coordinate = (pressure.0 - start) / Self::SATURATION_STEP;
        let index = (coordinate as usize).min(self.saturation.len() - 2);
        let weight = coordinate - index as f64;
        let sample = |column| {
            lerp(
                self.saturation[index][column],
                self.saturation[index + 1][column],
                weight,
            )
        };
        let phase = |offset: usize| SaturatedPhase {
            enthalpy_j_kg: EnthalpyJKg(sample(offset + 1)),
            entropy_j_kgk: sample(offset + 2),
            density_kg_m3: sample(offset + 3),
            transport: Transport {
                viscosity_pa_s: sample(offset + 4),
                conductivity_w_mk: sample(offset + 5),
                cp_j_kgk: sample(offset + 6),
            },
        };
        Ok(CondenserSaturation {
            endpoints: SaturationEndpoints {
                pressure_pa: pressure,
                temperature_k: TemperatureK(sample(0)),
                critical_pressure_pa: self.critical_pressure,
                liquid: phase(0),
                vapor: phase(7),
            },
            dew_temperature_k: TemperatureK(sample(7)),
        })
    }
}

static R32_CONDENSER: LazyLock<ExtendedGrid> = LazyLock::new(|| {
    ExtendedGrid::read(
        CondenserFluid::R32,
        5_782_645.093_949_692,
        include_str!("../../../databases/r32_single_phase_heos.csv"),
        include_str!("../../../databases/r32_saturation_heos.csv"),
    )
});

static R410A_CONDENSER: LazyLock<ExtendedGrid> = LazyLock::new(|| {
    ExtendedGrid::read(
        CondenserFluid::R410a,
        4_901_200.0,
        include_str!("../../../databases/r410a_single_phase_heos.csv"),
        include_str!("../../../databases/r410a_saturation_heos.csv"),
    )
});

pub struct ExtendedCondenserTable(&'static LazyLock<ExtendedGrid>);

impl ExtendedCondenserTable {
    pub const R32: Self = Self(&R32_CONDENSER);
    pub const R410A: Self = Self(&R410A_CONDENSER);
}

impl FluidProperties for ExtendedCondenserTable {
    fn provider_id(&self) -> FluidBackend {
        self.0.fluid.table_backend()
    }

    fn version(&self) -> &str {
        match self.0.fluid {
            CondenserFluid::R32 => "HEOS R32 / CoolProp 8.0.0 / phase-resolved table 1",
            CondenserFluid::R410a => {
                "HEOS pseudo-pure R410A / CoolProp 8.0.0 / phase-resolved table 1"
            }
            CondenserFluid::R134a => unreachable!("R134a has its own property grid"),
        }
    }

    fn flash(&self, fluid: &str, input: FluidInput) -> Result<FluidState> {
        if !fluid.eq_ignore_ascii_case(self.0.fluid.name()) {
            return Err(Error::Unsupported(format!(
                "this phase-resolved table accepts {}",
                self.0.fluid.name()
            )));
        }
        flash(&self.0.phase_grid, input, |pressure| {
            self.0.saturation(pressure)
        })
    }

    fn condenser_saturation(
        &self,
        fluid: CondenserFluid,
        pressure: PressurePa,
    ) -> Result<CondenserSaturation> {
        if fluid != self.0.fluid {
            return Err(Error::Unsupported(format!(
                "this phase-resolved table accepts {}",
                self.0.fluid.name()
            )));
        }
        self.0.saturation(pressure)
    }
}

fn phase_sample(phase: SaturatedPhase) -> Sample {
    [
        phase.enthalpy_j_kg.0,
        phase.entropy_j_kgk,
        phase.density_kg_m3,
        phase.transport.viscosity_pa_s,
        phase.transport.conductivity_w_mk,
        phase.transport.cp_j_kgk,
    ]
}

fn lerp(a: f64, b: f64, fraction: f64) -> f64 {
    a + fraction * (b - a)
}

struct Slice {
    grid: &'static Grid,
    saturation: CondenserSaturation,
    pressure_index: usize,
    pressure_weight: f64,
    vapor: bool,
}

impl Slice {
    fn new(grid: &'static Grid, saturation: CondenserSaturation, vapor: bool) -> Result<Self> {
        if !vapor && grid.liquid_nodes == 0 {
            return Err(Error::Unsupported(
                "the low-pressure R134a table excludes subcooled liquid".into(),
            ));
        }
        let coordinate = (saturation.endpoints.pressure_pa.0 - grid.p_start) / grid.p_step;
        let pressure_index = (coordinate as usize).min(grid.pressure_nodes - 2);
        Ok(Self {
            grid,
            saturation,
            pressure_index,
            pressure_weight: coordinate - pressure_index as f64,
            vapor,
        })
    }

    fn nodes(&self) -> usize {
        if self.vapor {
            VAPOR_NODES
        } else {
            self.grid.liquid_nodes
        }
    }

    fn node(&self, index: usize) -> Sample {
        if index == 0 {
            // Use the same saturation surface as the two-phase flash at zero offset.
            return phase_sample(if self.vapor {
                self.saturation.endpoints.vapor
            } else {
                self.saturation.endpoints.liquid
            });
        }
        let column = if self.vapor {
            self.grid.liquid_nodes + index - 1
        } else {
            self.grid.liquid_nodes - index
        };
        let row_width = self.grid.liquid_nodes + VAPOR_NODES;
        let low = self.grid.samples[self.pressure_index * row_width + column];
        let high = self.grid.samples[(self.pressure_index + 1) * row_width + column];
        std::array::from_fn(|i| lerp(low[i], high[i], self.pressure_weight))
    }

    fn state(&self, index: usize, weight: f64) -> FluidState {
        let a = self.node(index);
        let b = self.node(index + 1);
        let [h, s, rho, mu, k, cp] = std::array::from_fn(|i| lerp(a[i], b[i], weight));
        let offset = (index as f64 + weight) * OFFSET_STEP * if self.vapor { 1.0 } else { -1.0 };
        let endpoint = if self.vapor {
            self.saturation.dew_temperature_k
        } else {
            self.saturation.endpoints.temperature_k
        };
        FluidState {
            pressure_pa: self.saturation.endpoints.pressure_pa,
            temperature_k: TemperatureK(endpoint.0 + offset),
            enthalpy_j_kg: EnthalpyJKg(h),
            entropy_j_kgk: s,
            density_kg_m3: rho,
            phase: if self.vapor {
                Phase::Gas
            } else {
                Phase::Liquid
            },
            molar_quality: None,
            transport: Some(Transport {
                viscosity_pa_s: mu,
                conductivity_w_mk: k,
                cp_j_kgk: cp,
            }),
        }
    }

    fn temperature(&self, offset: f64) -> Result<FluidState> {
        let coordinate = offset.abs() / OFFSET_STEP;
        if coordinate > self.nodes() as f64 {
            return Err(Error::Unsupported(
                "state lies beyond the table's temperature offset".into(),
            ));
        }
        let index = (coordinate as usize).min(self.nodes() - 1);
        Ok(self.state(index, coordinate - index as f64))
    }

    fn enthalpy(&self, h: EnthalpyJKg) -> Result<FluidState> {
        let farther = |value: f64| if self.vapor { h.0 > value } else { h.0 < value };
        let mut high = self.nodes();
        if farther(self.node(high)[0]) {
            return Err(Error::Unsupported(
                "enthalpy lies beyond the table's single-phase temperature offset".into(),
            ));
        }
        let mut low = 0;
        while high - low > 1 {
            let middle = (low + high) / 2;
            if farther(self.node(middle)[0]) {
                low = middle;
            } else {
                high = middle;
            }
        }
        let h_low = self.node(low)[0];
        let h_high = self.node(high)[0];
        let mut state = self.state(low, (h.0 - h_low) / (h_high - h_low));
        state.enthalpy_j_kg = h;
        Ok(state)
    }
}

impl FluidProperties for R134aCondenserTable {
    fn provider_id(&self) -> FluidBackend {
        FluidBackend::R134aCondenserTable
    }

    fn version(&self) -> &str {
        "HEOS R134a / CoolProp 8.0.0 / phase-resolved table 1"
    }

    fn r134a_saturation(&self, pressure: PressurePa) -> Result<R134aSaturation> {
        CONDENSER.saturation(pressure)
    }

    fn flash(&self, fluid: &str, input: FluidInput) -> Result<FluidState> {
        flash_r134a(&CONDENSER, fluid, input)
    }
}

impl FluidProperties for R134aEvaporatorTable {
    fn provider_id(&self) -> FluidBackend {
        FluidBackend::R134aEvaporatorTable
    }

    fn version(&self) -> &str {
        "HEOS R134a / CoolProp 8.0.0 / lower-pressure vapor table 1"
    }

    fn r134a_saturation(&self, pressure: PressurePa) -> Result<R134aSaturation> {
        EVAPORATOR.saturation(pressure)
    }

    fn flash(&self, fluid: &str, input: FluidInput) -> Result<FluidState> {
        flash_r134a(&EVAPORATOR, fluid, input)
    }
}

fn flash_r134a(grid: &'static Grid, fluid: &str, input: FluidInput) -> Result<FluidState> {
    if !fluid.eq_ignore_ascii_case("R134a") {
        return Err(Error::Unsupported(
            "the R134a phase-resolved table accepts pure R134a only".into(),
        ));
    }
    flash(grid, input, |pressure| {
        grid.saturation(pressure).map(Into::into)
    })
}

fn flash(
    grid: &'static Grid,
    input: FluidInput,
    saturation: impl FnOnce(PressurePa) -> Result<CondenserSaturation>,
) -> Result<FluidState> {
    input.validate()?;
    match input {
        FluidInput::Pt {
            pressure_pa,
            temperature_k,
        } => {
            let sat = saturation(pressure_pa)?;
            let bubble_offset = temperature_k.0 - sat.endpoints.temperature_k.0;
            let dew_offset = temperature_k.0 - sat.dew_temperature_k.0;
            if bubble_offset >= -1e-9 && dew_offset <= 1e-9 {
                return Err(Error::Input(
                    "P–T at saturation is ambiguous. Specify pressure and quality or enthalpy"
                        .into(),
                ));
            }
            let vapor = dew_offset > 0.0;
            Slice::new(grid, sat, vapor)?.temperature(if vapor {
                dew_offset
            } else {
                bubble_offset
            })
        }
        FluidInput::Ph {
            pressure_pa,
            enthalpy_j_kg,
        } => {
            let sat = saturation(pressure_pa)?;
            let quality = sat.endpoints.quality_at_enthalpy(enthalpy_j_kg);
            if (0.0..=1.0).contains(&quality) {
                let mut state = sat.at_quality(quality)?;
                state.enthalpy_j_kg = enthalpy_j_kg;
                Ok(state)
            } else {
                Slice::new(grid, sat, quality > 1.0)?.enthalpy(enthalpy_j_kg)
            }
        }
        FluidInput::Pq {
            pressure_pa,
            molar_quality,
        } => saturation(pressure_pa)?.at_quality(molar_quality),
        FluidInput::Ps { .. } => Err(Error::Unsupported(
            "the phase-resolved table supports P–T, P–H and P–quality flashes".into(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytical_extended_tables_match_direct_heos_between_nodes() {
        let pressure_pa = PressurePa(2_452_500.0);
        // Reference states from direct HEOS 8.0.0 P–quality calls.
        for (provider, fluid, temperature, enthalpy, density) in [
            (
                ExtendedCondenserTable::R32,
                CondenserFluid::R32,
                312.721_149_873,
                369_980.445_609,
                161.330_606_006,
            ),
            (
                ExtendedCondenserTable::R410A,
                CondenserFluid::R410a,
                313.652_390_118,
                330_433.191_470,
                226.023_391_837,
            ),
        ] {
            let sat = provider
                .condenser_saturation(fluid, pressure_pa)
                .unwrap()
                .validate(fluid, pressure_pa)
                .unwrap();
            let state = sat.at_quality(0.4).unwrap();
            assert!((state.temperature_k.0 - temperature).abs() < 1e-4);
            assert!((state.enthalpy_j_kg.0 - enthalpy).abs() < 0.1);
            assert!((state.density_kg_m3 - density).abs() < 0.002);
            assert_eq!(state.molar_quality, Some(0.4));
            assert!(state.transport.is_none());
            assert!(
                provider
                    .flash(
                        fluid.name(),
                        FluidInput::Pt {
                            pressure_pa,
                            temperature_k: state.temperature_k
                        }
                    )
                    .is_err()
            );

            let temperature_k = TemperatureK(sat.dew_temperature_k.0 + 11.0);
            let gas = provider
                .flash(
                    fluid.name(),
                    FluidInput::Pt {
                        pressure_pa,
                        temperature_k,
                    },
                )
                .unwrap();
            let recovered = provider
                .flash(
                    fluid.name(),
                    FluidInput::Ph {
                        pressure_pa,
                        enthalpy_j_kg: gas.enthalpy_j_kg,
                    },
                )
                .unwrap();
            assert_eq!(recovered.phase, Phase::Gas);
            assert!((recovered.temperature_k.0 - temperature_k.0).abs() < 1e-10);
        }
    }

    #[test]
    fn analytical_low_pressure_vapor_midpoint_and_enthalpy_inverse_match_direct_heos() {
        let provider = R134aEvaporatorTable;
        let pressure_pa = PressurePa(455_000.0);
        let temperature_k = TemperatureK(302.964_608_455_313);
        let v = provider
            .flash(
                "R134a",
                FluidInput::Pt {
                    pressure_pa,
                    temperature_k,
                },
            )
            .unwrap();
        assert_eq!(v.phase, Phase::Gas);
        assert!((v.enthalpy_j_kg.0 - 421_926.837_933_642).abs() < 2.8);
        assert!((v.density_kg_m3 - 20.312_253_333_65).abs() < 0.002);
        let inverse = provider
            .flash(
                "R134a",
                FluidInput::Ph {
                    pressure_pa,
                    enthalpy_j_kg: v.enthalpy_j_kg,
                },
            )
            .unwrap();
        assert!((inverse.temperature_k.0 - temperature_k.0).abs() < 1e-10);
        assert!(
            provider
                .flash(
                    "R134a",
                    FluidInput::Pt {
                        pressure_pa,
                        temperature_k: TemperatureK(275.0)
                    }
                )
                .is_err()
        );
        assert!(provider.r134a_saturation(PressurePa(600_001.0)).is_err());
    }

    #[test]
    fn analytical_pressure_enthalpy_inverse_preserves_phases_and_saturation_limits() {
        let provider = R134aCondenserTable;
        let pressure_pa = PressurePa(1_012_345.0);
        let sat = provider.r134a_saturation(pressure_pa).unwrap();
        assert!(sat.validate(pressure_pa).is_ok());
        let mut invalid = sat;
        invalid.vapor.transport.cp_j_kgk = f64::NAN;
        assert!(matches!(
            invalid.validate(pressure_pa),
            Err(Error::Property(_))
        ));

        for (offset, expected) in [
            (-18.2, Phase::Liquid),
            (-0.01, Phase::Liquid),
            (0.01, Phase::Gas),
            (17.3, Phase::Gas),
        ] {
            let temperature_k = TemperatureK(sat.temperature_k.0 + offset);
            let pt = provider
                .flash(
                    "R134a",
                    FluidInput::Pt {
                        pressure_pa,
                        temperature_k,
                    },
                )
                .unwrap();
            let ph = provider
                .flash(
                    "R134a",
                    FluidInput::Ph {
                        pressure_pa,
                        enthalpy_j_kg: pt.enthalpy_j_kg,
                    },
                )
                .unwrap();
            assert_eq!(pt.phase, expected);
            assert_eq!(ph.phase, expected);
            assert!((ph.temperature_k.0 - temperature_k.0).abs() < 1e-9);
        }
        for (quality, phase) in [(0.0, sat.liquid), (1.0, sat.vapor)] {
            let boundary = provider
                .flash(
                    "R134a",
                    FluidInput::Ph {
                        pressure_pa,
                        enthalpy_j_kg: phase.enthalpy_j_kg,
                    },
                )
                .unwrap();
            assert_eq!(boundary.molar_quality, Some(quality));
            assert_eq!(boundary.temperature_k, sat.temperature_k);
        }
        assert!(
            provider
                .flash(
                    "R134a",
                    FluidInput::Pt {
                        pressure_pa,
                        temperature_k: sat.temperature_k
                    }
                )
                .is_err()
        );
        assert!(
            provider
                .flash(
                    "R134a",
                    FluidInput::Pt {
                        pressure_pa,
                        temperature_k: TemperatureK(sat.temperature_k.0 + 60.1)
                    }
                )
                .is_err()
        );
    }
}
