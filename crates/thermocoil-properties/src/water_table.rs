use std::sync::LazyLock;
use thermocoil_core::{
    Error, Result,
    model::{FluidBackend, FluidInput, FluidProperties, FluidState, Phase, Transport},
    units::{EnthalpyJKg, PressurePa, TemperatureK},
};

const P_MIN: f64 = 100_000.0;
const P_STEP: f64 = 50_000.0;
const P_COUNT: usize = 9;
const T_MIN: f64 = 278.0;
const T_COUNT: usize = 86;
type Sample = [f64; 6];

static TABLE: LazyLock<Vec<Sample>> = LazyLock::new(|| {
    let table: Vec<_> = include_str!("../../../databases/water_heos.csv")
        .lines()
        .skip(1)
        .enumerate()
        .map(|(index, line)| {
            let mut fields = line
                .split(',')
                .map(|field| field.parse::<f64>().expect("packaged water table field"));
            assert_eq!(
                fields.next(),
                Some(P_MIN + P_STEP * (index / T_COUNT) as f64)
            );
            assert_eq!(fields.next(), Some(T_MIN + (index % T_COUNT) as f64));
            let row = std::array::from_fn(|_| fields.next().expect("packaged water table column"));
            assert!(fields.next().is_none());
            row
        })
        .collect();
    assert_eq!(table.len(), P_COUNT * T_COUNT);
    table
});

pub struct WaterTable;

fn coordinate(value: f64, count: usize, description: &str) -> Result<(usize, f64)> {
    if !(0.0..=(count - 1) as f64).contains(&value) {
        return Err(Error::Property(format!(
            "water table outside {description} domain (278–363 K, 100–500 kPa absolute)"
        )));
    }
    let index = (value as usize).min(count - 2);
    Ok((index, value - index as f64))
}

fn interpolate(a: f64, b: f64, weight: f64) -> f64 {
    a + weight * (b - a)
}

impl FluidProperties for WaterTable {
    fn provider_id(&self) -> FluidBackend {
        FluidBackend::WaterTable
    }
    fn version(&self) -> &str {
        "HEOS Water / CoolProp 8.0.0 / table 1"
    }

    fn flash(&self, fluid: &str, input: FluidInput) -> Result<FluidState> {
        input.validate()?;
        if !fluid.eq_ignore_ascii_case("Water") {
            return Err(Error::Unsupported(
                "the bundled liquid-water table accepts Water only".into(),
            ));
        }
        let pressure = match input {
            FluidInput::Pt { pressure_pa, .. }
            | FluidInput::Ph { pressure_pa, .. }
            | FluidInput::Ps { pressure_pa, .. }
            | FluidInput::Pq { pressure_pa, .. } => pressure_pa.0,
        };
        let (p, weight) = coordinate((pressure - P_MIN) / P_STEP, P_COUNT, "pressure")?;
        let at = |t: usize, property: usize| {
            interpolate(
                TABLE[p * T_COUNT + t][property],
                TABLE[(p + 1) * T_COUNT + t][property],
                weight,
            )
        };
        let inverse = |target, property| -> Result<f64> {
            let mut low = 0;
            let mut high = T_COUNT - 1;
            if !(at(low, property)..=at(high, property)).contains(&target) {
                return Err(Error::Property(
                    "flash target exceeds bundled liquid-water table".into(),
                ));
            }
            while high - low > 1 {
                let mid = (low + high) / 2;
                if at(mid, property) <= target {
                    low = mid;
                } else {
                    high = mid;
                }
            }
            let a = at(low, property);
            Ok(T_MIN + low as f64 + (target - a) / (at(high, property) - a))
        };
        let temperature = match input {
            FluidInput::Pt { temperature_k, .. } => temperature_k.0,
            FluidInput::Ph { enthalpy_j_kg, .. } => inverse(enthalpy_j_kg.0, 0)?,
            FluidInput::Ps { entropy_j_kgk, .. } => inverse(entropy_j_kgk, 1)?,
            FluidInput::Pq { .. } => {
                return Err(Error::Unsupported(
                    "water table covers only subcooled liquid".into(),
                ));
            }
        };
        let (t, weight) = coordinate(temperature - T_MIN, T_COUNT, "temperature")?;
        let [h, s, density, viscosity, conductivity, cp]: Sample =
            std::array::from_fn(|property| {
                interpolate(at(t, property), at(t + 1, property), weight)
            });
        Ok(FluidState {
            pressure_pa: PressurePa(pressure),
            temperature_k: TemperatureK(temperature),
            enthalpy_j_kg: EnthalpyJKg(h),
            entropy_j_kgk: s,
            phase: Phase::Liquid,
            molar_quality: None,
            density_kg_m3: density,
            transport: Some(Transport {
                viscosity_pa_s: viscosity,
                conductivity_w_mk: conductivity,
                cp_j_kgk: cp,
            }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytical_off_grid_round_trip_and_bounds() {
        let p = PressurePa(333_000.0);
        let state = WaterTable
            .flash(
                "Water",
                FluidInput::Pt {
                    pressure_pa: p,
                    temperature_k: TemperatureK(301.2),
                },
            )
            .unwrap();
        let inverse = WaterTable
            .flash(
                "Water",
                FluidInput::Ph {
                    pressure_pa: p,
                    enthalpy_j_kg: state.enthalpy_j_kg,
                },
            )
            .unwrap();
        assert!((inverse.temperature_k.0 - 301.2).abs() < 1e-10);
        assert!((state.density_kg_m3 - 996.3).abs() < 0.3);
        assert!(
            WaterTable
                .flash(
                    "Water",
                    FluidInput::Pt {
                        pressure_pa: p,
                        temperature_k: TemperatureK(370.0)
                    }
                )
                .is_err()
        );
    }
}
