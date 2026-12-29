use std::cell::Cell;

use thermocoil_core::{
    Error, Result,
    model::{
        AirBackend, AirProperties, AirState, AirThermalState, AirTransport, HumidityInput,
        LiquidWaterInterface, finite, validate_humidity,
    },
    positive,
    units::{PressurePa, TemperatureK},
};

const MASS_RATIO: f64 = 0.621_945;
const DRY_CP: f64 = 1006.0;
const VAPOR_CP: f64 = 1860.0;
const ZERO_C_VAPOR_ENTHALPY: f64 = 2_501_000.0;
const LIQUID_WATER_CP: f64 = 4186.0;
const MIN_LIQUID_INTERFACE_K: f64 = 273.16;
const DRY_GAS_CONSTANT: f64 = 287.042;
const MIN_SATURATION_K: f64 = 173.15;
const MAX_AIR_K: f64 = 333.15;

type DewPoint = Option<TemperatureK>;
thread_local! {
    // Dry cells keep water partial pressure constant while changing dry-bulb temperature.
    static LAST_DEW_POINT: Cell<Option<(u64, DewPoint)>> = const { Cell::new(None) };
}

pub struct IdealMoistAir;

fn sat_pressure(t: f64) -> f64 {
    let log_pressure = if t <= 273.16 {
        -5674.5359 / t + 6.392_524_7 - 0.009_677_843 * t
            + 6.221_570_1e-7 * t.powi(2)
            + 2.074_782_5e-9 * t.powi(3)
            - 9.484_024e-13 * t.powi(4)
            + 4.163_501_9 * t.ln()
    } else {
        -5800.2206 / t + 1.391_499_3 - 0.048_640_239 * t + 4.176_476_8e-5 * t.powi(2)
            - 1.445_209_3e-8 * t.powi(3)
            + 6.545_967_3 * t.ln()
    };
    log_pressure.exp()
}

fn ratio(vapor_pressure: f64, pressure: f64) -> Result<f64> {
    if vapor_pressure >= pressure {
        return Err(Error::Input(
            "water vapor pressure must be below total pressure".into(),
        ));
    }
    Ok(MASS_RATIO * vapor_pressure / (pressure - vapor_pressure))
}

fn dew_point(vapor_pressure: f64) -> DewPoint {
    let key = vapor_pressure.to_bits();
    LAST_DEW_POINT.with(|cache| {
        if let Some((last_key, value)) = cache.get()
            && last_key == key
        {
            return value;
        }
        let value = solve_dew_point(vapor_pressure);
        cache.set(Some((key, value)));
        value
    })
}

fn solve_dew_point(vapor_pressure: f64) -> DewPoint {
    let mut lower = MIN_SATURATION_K;
    let mut upper = MAX_AIR_K;
    if vapor_pressure < sat_pressure(lower) {
        return None;
    }
    for _ in 0..46 {
        let midpoint = (lower + upper) * 0.5;
        if sat_pressure(midpoint) < vapor_pressure {
            lower = midpoint;
        } else {
            upper = midpoint;
        }
    }
    Some(TemperatureK((lower + upper) * 0.5))
}

fn thermal_at_enthalpy(enthalpy: f64, w: f64) -> Result<AirThermalState> {
    finite("air enthalpy", enthalpy)?;
    thermocoil_core::nonnegative("humidity ratio", w)?;
    let cp = DRY_CP + VAPOR_CP * w;
    let t = (enthalpy - ZERO_C_VAPOR_ENTHALPY * w) / cp;
    Ok(AirThermalState {
        temperature_k: TemperatureK::from_celsius(t),
        cp_j_kgda_k: cp,
    })
}

fn state(pressure: PressurePa, temperature: TemperatureK, w: f64) -> Result<AirState> {
    let p = pressure.0;
    let t = temperature.0;
    if !(243.15..=MAX_AIR_K).contains(&t) || !(60_000.0..=110_000.0).contains(&p) {
        return Err(Error::Unsupported(
            "ideal humid-air model range is −30 to 60 °C and 60 to 110 kPa absolute".into(),
        ));
    }
    let vapor_pressure = p * (w / (MASS_RATIO + w));
    let rh = vapor_pressure / sat_pressure(t);
    if !rh.is_finite() || rh > 1.0 + 1e-9 {
        return Err(Error::Unsupported(
            "humid-air state is supersaturated".into(),
        ));
    }
    let cp = DRY_CP + VAPOR_CP * w;
    Ok(AirState {
        temperature_k: temperature,
        pressure_pa: pressure,
        humidity_ratio_kg_kgda: w,
        relative_humidity: rh.min(1.0),
        dew_point_k: dew_point(vapor_pressure),
        enthalpy_j_kgda: cp * temperature.celsius() + ZERO_C_VAPOR_ENTHALPY * w,
        volume_m3_kgda: DRY_GAS_CONSTANT * t / (p - vapor_pressure),
        cp_j_kgda_k: cp,
    })
}

impl AirProperties for IdealMoistAir {
    fn provider_id(&self) -> AirBackend {
        AirBackend::IdealMoistAir
    }
    fn version(&self) -> &str {
        "ASHRAE-ideal/1"
    }

    fn at_temperature(
        &self,
        pressure: PressurePa,
        temperature: TemperatureK,
        humidity: HumidityInput,
    ) -> Result<AirState> {
        positive("air absolute pressure", pressure.0)?;
        positive("air dry bulb", temperature.0)?;
        validate_humidity(temperature, humidity)?;
        let w = match humidity {
            HumidityInput::RelativeHumidity(rh) => {
                ratio(rh * sat_pressure(temperature.0), pressure.0)?
            }
            HumidityInput::HumidityRatio(w) => w,
            HumidityInput::DewPointK(t) => {
                if t.0 < MIN_SATURATION_K {
                    return Err(Error::Unsupported("dew point below −100 °C".into()));
                }
                ratio(sat_pressure(t.0), pressure.0)?
            }
            HumidityInput::WetBulbK(bulb) => {
                if !(MIN_LIQUID_INTERFACE_K..=MAX_AIR_K).contains(&bulb.0) {
                    return Err(Error::Unsupported(
                        "Ideal humid-air wet-bulb input requires liquid water at 0.01–60 °C."
                            .into(),
                    ));
                }
                let saturated = ratio(sat_pressure(bulb.0), pressure.0)?;
                let liquid_h = LIQUID_WATER_CP * bulb.celsius();
                let vapor_h = |t: TemperatureK| ZERO_C_VAPOR_ENTHALPY + VAPOR_CP * t.celsius();
                // Adiabatic saturation with water supplied at the wet-bulb temperature.
                let dry_delta = DRY_CP * (temperature.0 - bulb.0);
                let w = (saturated * (vapor_h(bulb) - liquid_h) - dry_delta)
                    / (vapor_h(temperature) - liquid_h);
                thermocoil_core::nonnegative("humidity ratio from wet bulb", w)?;
                w
            }
        };
        state(pressure, temperature, w)
    }

    fn at_enthalpy(&self, pressure: PressurePa, enthalpy: f64, w: f64) -> Result<AirState> {
        let thermal = thermal_at_enthalpy(enthalpy, w)?;
        state(pressure, thermal.temperature_k, w)
    }

    fn transport(&self, state: AirState) -> Result<AirTransport> {
        // ASHRAE Fundamentals (2025), Psychrometrics, Table 5 at 101.325 kPa.
        // Dry/saturated viscosity (µPa·s) and dry/saturated conductivity (W/(m·K)).
        const TABLE: [[f64; 4]; 7] = [
            [17.22, 17.18, 0.02436, 0.02433],
            [17.72, 17.65, 0.02512, 0.02507],
            [18.21, 18.09, 0.02587, 0.02582],
            [18.69, 18.53, 0.02662, 0.02661],
            [19.17, 18.98, 0.02735, 0.02751],
            [19.64, 19.38, 0.02808, 0.02844],
            [20.10, 19.44, 0.02880, 0.02903],
        ];
        let celsius = state.temperature_k.celsius();
        let w = state.humidity_ratio_kg_kgda;
        if !(0.0..=60.0).contains(&celsius)
            || !(98_000.0..=103_000.0).contains(&state.pressure_pa.0)
            || !(0.0..=1.0).contains(&state.relative_humidity)
            || !w.is_finite()
            || w < 0.0
        {
            return Err(Error::Unsupported(
                "tabulated air transport requires 0–60 °C and 98–103 kPa absolute".into(),
            ));
        }
        let index = ((celsius / 10.0) as usize).min(TABLE.len() - 2);
        let fraction = celsius / 10.0 - index as f64;
        let linear = |a: f64, b: f64, fraction: f64| a + fraction * (b - a);
        let [mu_dry, mu_sat, k_dry, k_sat] = std::array::from_fn(|column| {
            linear(TABLE[index][column], TABLE[index + 1][column], fraction)
        });
        // At fixed temperature and pressure, RH is the fraction of the saturated vapor mole fraction.
        let water_fraction = (state.relative_humidity * 101_325.0 / state.pressure_pa.0).min(1.0);
        Ok(AirTransport {
            viscosity_pa_s: linear(mu_dry, mu_sat, water_fraction) * 1e-6,
            conductivity_w_mk: linear(k_dry, k_sat, water_fraction),
        })
    }

    fn thermal_at_enthalpy(
        &self,
        pressure: PressurePa,
        enthalpy: f64,
        w: f64,
    ) -> Result<AirThermalState> {
        let thermal = thermal_at_enthalpy(enthalpy, w)?;
        if !(243.15..=MAX_AIR_K).contains(&thermal.temperature_k.0)
            || !(60_000.0..=110_000.0).contains(&pressure.0)
        {
            return Err(Error::Unsupported(
                "wet contact trial lies outside the ideal humid-air temperature or pressure range"
                    .into(),
            ));
        }
        Ok(thermal)
    }

    fn liquid_water_interface(
        &self,
        pressure: PressurePa,
        temperature: TemperatureK,
    ) -> Result<LiquidWaterInterface> {
        if !(MIN_LIQUID_INTERFACE_K..=MAX_AIR_K).contains(&temperature.0)
            || !(60_000.0..=110_000.0).contains(&pressure.0)
        {
            return Err(Error::Unsupported(
                "liquid-water interface requires 0.01–60 °C and 60–110 kPa absolute".into(),
            ));
        }
        let t = temperature.0;
        let w = ratio(sat_pressure(t), pressure.0)?;
        // Differentiate the ASHRAE log saturation-pressure equation over liquid water.
        let log_pressure_slope = 5800.2206 / t.powi(2) - 0.048_640_239 + 8.352_953_6e-5 * t
            - 4.335_628e-8 * t.powi(2)
            + 6.545_967_3 / t;
        Ok(LiquidWaterInterface {
            saturation_humidity_ratio: w,
            saturation_slope_per_k: w * (1.0 + w / MASS_RATIO) * log_pressure_slope,
            latent_enthalpy_slope_j_kgk: VAPOR_CP - LIQUID_WATER_CP,
            vapor_enthalpy_j_kg: ZERO_C_VAPOR_ENTHALPY + VAPOR_CP * temperature.celsius(),
            liquid_enthalpy_j_kg: LIQUID_WATER_CP * temperature.celsius(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Analytical: the values are ASHRAE Handbook tabulated reference
    /// properties, not measurements made for this project.
    #[test]
    fn analytical_air_transport_reproduces_ashrae_endpoints_and_intermediate_temperature() {
        let p = PressurePa(101_325.0);
        for (t, rh, published_mu, published_k, relative_tolerance) in [
            (20.0, 0.0, 18.21e-6, 0.02587, 1e-12),
            (30.0, 1.0, 18.53e-6, 0.02661, 1e-12),
            (25.0, 1.0, 18.31e-6, 0.02621, 0.001),
            (55.0, 1.0, 19.48e-6, 0.02882, 0.004),
        ] {
            let air = IdealMoistAir
                .at_temperature(
                    p,
                    TemperatureK::from_celsius(t),
                    HumidityInput::RelativeHumidity(rh),
                )
                .unwrap();
            let transport = IdealMoistAir.transport(air).unwrap();
            assert!((transport.viscosity_pa_s / published_mu - 1.0).abs() <= relative_tolerance);
            assert!((transport.conductivity_w_mk / published_k - 1.0).abs() <= relative_tolerance);
        }
    }

    /// Analytical: a tabulated standard psychrometric state and its inverse.
    #[test]
    fn analytical_standard_psychrometric_point_and_round_trip() {
        let p = PressurePa(101_325.0);
        let t = TemperatureK::from_celsius(25.0);
        let air = IdealMoistAir
            .at_temperature(p, t, HumidityInput::RelativeHumidity(0.5))
            .unwrap();
        assert!((air.humidity_ratio_kg_kgda - 0.009881).abs() < 1e-6);
        assert!((air.enthalpy_j_kgda - 50_322.0).abs() < 8.0);
        assert!((air.dew_point_k.unwrap().celsius() - 13.86).abs() < 0.03);
        let inverse = IdealMoistAir
            .at_enthalpy(p, air.enthalpy_j_kgda, air.humidity_ratio_kg_kgda)
            .unwrap();
        assert!((inverse.temperature_k.0 - t.0).abs() < 1e-10);
        assert_eq!(inverse.dew_point_k, air.dew_point_k);
        let warmer = IdealMoistAir
            .at_enthalpy(p, air.enthalpy_j_kgda + 706.0, air.humidity_ratio_kg_kgda)
            .unwrap();
        assert_eq!(warmer.dew_point_k, air.dew_point_k);
        assert!(warmer.relative_humidity < air.relative_humidity);
    }
}
