use std::sync::LazyLock;

use thermocoil_core::{
    Error, Result,
    model::{
        FluidBackend, FluidInput, FluidProperties, FluidState, R134aSaturation, SaturatedPhase,
        Transport,
    },
    units::{EnthalpyJKg, PressurePa, TemperatureK},
};

const MIN_PA: f64 = 600_000.0;
const MAX_PA: f64 = 1_400_000.0;
const STEP_PA: f64 = 5_000.0;
const POINTS: usize = 161;
const CRITICAL_PA: f64 = 4_059_276.373_79;
type Sample = [f64; 13];

const LOW_MIN_PA: f64 = 350_000.0;
static LOW_TABLE: LazyLock<Vec<Sample>> = LazyLock::new(|| {
    read_grid(
        include_str!("../../../databases/r134a_evaporation_heos.csv"),
        LOW_MIN_PA,
        51,
    )
});
static TABLE: LazyLock<Vec<Sample>> = LazyLock::new(|| {
    read_grid(
        include_str!("../../../databases/r134a_saturation_heos.csv"),
        MIN_PA,
        POINTS,
    )
});

fn read_grid(csv: &str, start: f64, points: usize) -> Vec<Sample> {
    let table: Vec<_> = csv
        .lines()
        .skip(1)
        .enumerate()
        .map(|(index, line)| {
            let mut values = line
                .split(',')
                .map(|value| value.parse::<f64>().expect("packaged R134a table value"));
            assert_eq!(values.next(), Some(start + STEP_PA * index as f64));
            let sample =
                std::array::from_fn(|_| values.next().expect("packaged R134a table column"));
            assert!(values.next().is_none());
            sample
        })
        .collect();
    assert_eq!(table.len(), points);
    table
}

pub struct R134aSaturationTable;

impl FluidProperties for R134aSaturationTable {
    fn provider_id(&self) -> FluidBackend {
        FluidBackend::R134aSaturationTable
    }

    fn version(&self) -> &str {
        "HEOS R134a / CoolProp 8.0.0 / saturation table 2"
    }

    fn flash(&self, fluid: &str, input: FluidInput) -> Result<FluidState> {
        input.validate()?;
        if !fluid.eq_ignore_ascii_case("R134a") {
            return Err(Error::Unsupported(
                "the R134a saturation table accepts pure R134a only".into(),
            ));
        }
        match input {
            FluidInput::Pq { pressure_pa, molar_quality } => self.r134a_saturation(pressure_pa)?.at_quality(molar_quality),
            FluidInput::Ph { pressure_pa, enthalpy_j_kg } => {
                let sat = self.r134a_saturation(pressure_pa)?;
                let quality = sat.quality_at_enthalpy(enthalpy_j_kg);
                if !(0.0..=1.0).contains(&quality) {
                    return Err(Error::Unsupported("R134a saturation table excludes single-phase enthalpies".into()));
                }
                let mut state = sat.at_quality(quality)?;
                state.enthalpy_j_kg = enthalpy_j_kg;
                Ok(state)
            }
            _ => Err(Error::Unsupported("the R134a saturation table supports pressure–quality and in-dome pressure–enthalpy flashes".into())),
        }
    }

    fn r134a_saturation(&self, pressure: PressurePa) -> Result<R134aSaturation> {
        if !(LOW_MIN_PA..=MAX_PA).contains(&pressure.0) {
            return Err(Error::Property(format!(
                "R134a saturation table requires 350–1400 kPa absolute, received {:.4} kPa",
                pressure.kpa_absolute()
            )));
        }
        let (start, table) = if pressure.0 < MIN_PA {
            (LOW_MIN_PA, &*LOW_TABLE)
        } else {
            (MIN_PA, &*TABLE)
        };
        let coordinate = (pressure.0 - start) / STEP_PA;
        let index = (coordinate as usize).min(table.len() - 2);
        let weight = coordinate - index as f64;
        let low = &table[index];
        let high = &table[index + 1];
        let at = |k: usize| low[k] + weight * (high[k] - low[k]);
        let phase = |k| SaturatedPhase {
            enthalpy_j_kg: EnthalpyJKg(at(k)),
            entropy_j_kgk: at(k + 1),
            density_kg_m3: at(k + 2),
            transport: Transport {
                viscosity_pa_s: at(k + 3),
                conductivity_w_mk: at(k + 4),
                cp_j_kgk: at(k + 5),
            },
        };
        Ok(R134aSaturation {
            pressure_pa: pressure,
            temperature_k: TemperatureK(at(0)),
            critical_pressure_pa: PressurePa(CRITICAL_PA),
            liquid: phase(1),
            vapor: phase(7),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytical_low_pressure_midpoint_matches_direct_heos_and_keeps_condenser_range() {
        let p = PressurePa(352_500.0);
        let sat = R134aSaturationTable.r134a_saturation(p).unwrap();
        assert!((sat.temperature_k.0 - 278.383_006_649_815).abs() < 0.0006);
        assert!((sat.liquid.enthalpy_j_kg.0 - 207_068.542_063_926).abs() < 0.7);
        assert!((sat.vapor.density_kg_m3 - 17.266_037_781).abs() < 0.000_02);
        assert!(crate::R134aCondenserTable.r134a_saturation(p).is_err());
        let lower = R134aSaturationTable
            .r134a_saturation(PressurePa(599_999.99))
            .unwrap();
        let seam = R134aSaturationTable
            .r134a_saturation(PressurePa(600_000.0))
            .unwrap();
        assert!((lower.temperature_k.0 - seam.temperature_k.0).abs() < 1e-6);
    }

    #[test]
    fn analytical_lever_rule_round_trip_and_domain_rejection() {
        let pressure_pa = PressurePa(1_022_500.0);
        let sat = R134aSaturationTable.r134a_saturation(pressure_pa).unwrap();
        assert!((313.0..314.0).contains(&sat.temperature_k.0));
        let mixed = sat.at_quality(0.4).unwrap();
        let expected_volume = 0.6 / sat.liquid.density_kg_m3 + 0.4 / sat.vapor.density_kg_m3;
        assert!((mixed.density_kg_m3.recip() - expected_volume).abs() < 1e-13);
        assert!(mixed.transport.is_none());
        let inverted = R134aSaturationTable
            .flash(
                "R134a",
                FluidInput::Ph {
                    pressure_pa,
                    enthalpy_j_kg: mixed.enthalpy_j_kg,
                },
            )
            .unwrap();
        assert!((inverted.molar_quality.unwrap() - 0.4).abs() < 1e-13);
        assert!(
            R134aSaturationTable
                .r134a_saturation(PressurePa(349_999.0))
                .is_err()
        );
        assert!(
            R134aSaturationTable
                .r134a_saturation(PressurePa(1_400_000.0))
                .is_ok()
        );
    }
}
