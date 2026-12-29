//! Humid air tabulated along the inlet line of constant pressure and
//! humidity ratio.
//!
//! A dry cell keeps the inlet humidity ratio, and thermal cells use the inlet
//! air pressure, so every dry outlet state lies on one line of constant `p`
//! and `W`. A provider whose humid-air calls are slow and serialized, such as
//! CoolProp's `HAPropsSI`, which is not reentrant and runs under one process
//! lock, is sampled on that line at fixed temperature nodes, on demand, and
//! interpolated between them:
//!
//! - enthalpy by cubic Hermite interpolation, with the provider's own
//!   `c_p = (∂h/∂T)_{p,W}` as the node slopes, and `c_p` as its derivative;
//! - specific volume and the logarithm of relative humidity by Catmull–Rom
//!   cubics; the dew point is a constant of the line.
//!
//! Every node is an exact provider state, and any state off the line, or near
//! a node the provider rejects, goes to the provider itself.

use std::{
    collections::BTreeMap,
    sync::{
        Mutex, RwLock,
        atomic::{AtomicI64, Ordering},
    },
};

use thermocoil_core::{
    Error, Result,
    model::{
        AirBackend, AirProperties, AirState, AirThermalState, AirTransport, HumidityInput,
        LiquidWaterInterface,
    },
    units::{PressurePa, TemperatureK},
};

/// Temperature spacing of the nodes (K).
pub(crate) const STEP_K: f64 = 0.125;

/// Nodes a single lookup may walk before it leaves the state to the provider.
const MAX_WALK: i64 = 4096;

pub(crate) struct AirLine<'a> {
    inner: &'a dyn AirProperties,
    pressure: PressurePa,
    humidity_ratio: f64,
    nodes: RwLock<BTreeMap<i64, AirState>>,
    last: AtomicI64,
    /// Transport of the latest state asked for. Face lanes ask for the coil
    /// inlet one after another.
    transport: Mutex<Option<(AirState, AirTransport)>>,
}

/// Cubic Hermite basis on `u ∈ [0, 1]`: value and derivative with respect to `u`.
fn hermite(a: f64, b: f64, slope_a: f64, slope_b: f64, u: f64) -> (f64, f64) {
    let u2 = u * u;
    let u3 = u2 * u;
    let value = (2.0 * u3 - 3.0 * u2 + 1.0) * a
        + (u3 - 2.0 * u2 + u) * slope_a
        + (-2.0 * u3 + 3.0 * u2) * b
        + (u3 - u2) * slope_b;
    let derivative = (6.0 * u2 - 6.0 * u) * a
        + (3.0 * u2 - 4.0 * u + 1.0) * slope_a
        + (-6.0 * u2 + 6.0 * u) * b
        + (3.0 * u2 - 2.0 * u) * slope_b;
    (value, derivative)
}

/// Catmull–Rom cubic through `p1` and `p2`, with outer points where known.
fn catmull(p0: Option<f64>, p1: f64, p2: f64, p3: Option<f64>, u: f64) -> f64 {
    let slope1 = p0.map_or(p2 - p1, |p0| 0.5 * (p2 - p0));
    let slope2 = p3.map_or(p2 - p1, |p3| 0.5 * (p3 - p1));
    hermite(p1, p2, slope1, slope2, u).0
}

impl<'a> AirLine<'a> {
    pub(crate) fn new(
        inner: &'a dyn AirProperties,
        pressure: PressurePa,
        humidity_ratio: f64,
    ) -> Self {
        Self {
            inner,
            pressure,
            humidity_ratio,
            nodes: RwLock::new(BTreeMap::new()),
            last: AtomicI64::new(i64::MIN),
            transport: Mutex::new(None),
        }
    }

    fn on_line(&self, pressure: PressurePa, humidity_ratio: f64) -> bool {
        pressure.0.to_bits() == self.pressure.0.to_bits()
            && humidity_ratio.to_bits() == self.humidity_ratio.to_bits()
    }

    fn node(&self, k: i64) -> Result<AirState> {
        if let Some(state) = self
            .nodes
            .read()
            .map_err(|_| Error::Property("air line lock is poisoned".into()))?
            .get(&k)
        {
            return Ok(*state);
        }
        // Evaluate outside the lock. Two threads may both evaluate one node:
        // the provider returns the same state, so either copy serves.
        let state = self.inner.at_temperature(
            self.pressure,
            TemperatureK(k as f64 * STEP_K),
            HumidityInput::HumidityRatio(self.humidity_ratio),
        )?;
        self.nodes
            .write()
            .map_err(|_| Error::Property("air line lock is poisoned".into()))?
            .insert(k, state);
        Ok(state)
    }

    /// The interval `k` with `h_k ≤ h < h_{k+1}`, and its two nodes.
    fn bracket(&self, enthalpy: f64) -> Option<(i64, AirState, AirState)> {
        let mut k = self.last.load(Ordering::Relaxed);
        if k == i64::MIN {
            let exact = self
                .inner
                .thermal_at_enthalpy(self.pressure, enthalpy, self.humidity_ratio)
                .ok()?;
            k = (exact.temperature_k.0 / STEP_K).floor() as i64;
        }
        let mut a = self.node(k).ok()?;
        // Jump by the local slope, then walk to the bracketing interval.
        let jump = ((enthalpy - a.enthalpy_j_kgda) / (a.cp_j_kgda_k * STEP_K)).floor();
        if jump.is_finite() && jump.abs() >= 2.0 && jump.abs() < MAX_WALK as f64 {
            k += jump as i64;
            a = self.node(k).ok()?;
        }
        for _ in 0..MAX_WALK {
            if enthalpy < a.enthalpy_j_kgda {
                k -= 1;
                a = self.node(k).ok()?;
                continue;
            }
            let b = self.node(k + 1).ok()?;
            if enthalpy >= b.enthalpy_j_kgda {
                k += 1;
                a = b;
                continue;
            }
            self.last.store(k, Ordering::Relaxed);
            return Some((k, a, b));
        }
        None
    }

    /// Temperature, `c_p` and node data at enthalpy `h` on the line.
    fn solve(&self, enthalpy: f64) -> Option<(i64, f64, AirState, AirState, f64, f64)> {
        let (k, a, b) = self.bracket(enthalpy)?;
        let (slope_a, slope_b) = (a.cp_j_kgda_k * STEP_K, b.cp_j_kgda_k * STEP_K);
        let span = b.enthalpy_j_kgda - a.enthalpy_j_kgda;
        let mut u = ((enthalpy - a.enthalpy_j_kgda) / span).clamp(0.0, 1.0);
        for _ in 0..8 {
            let (value, derivative) =
                hermite(a.enthalpy_j_kgda, b.enthalpy_j_kgda, slope_a, slope_b, u);
            if derivative <= 0.0 {
                return None;
            }
            let step = (value - enthalpy) / derivative;
            u = (u - step).clamp(0.0, 1.0);
            if step.abs() <= 1e-15 {
                break;
            }
        }
        let (_, derivative) = hermite(a.enthalpy_j_kgda, b.enthalpy_j_kgda, slope_a, slope_b, u);
        let temperature = (k as f64 + u) * STEP_K;
        Some((k, u, a, b, temperature, derivative / STEP_K))
    }
}

impl AirProperties for AirLine<'_> {
    fn provider_id(&self) -> AirBackend {
        self.inner.provider_id()
    }

    fn version(&self) -> &str {
        self.inner.version()
    }

    fn at_temperature(
        &self,
        pressure: PressurePa,
        temperature: TemperatureK,
        humidity: HumidityInput,
    ) -> Result<AirState> {
        self.inner.at_temperature(pressure, temperature, humidity)
    }

    fn at_enthalpy(
        &self,
        pressure: PressurePa,
        enthalpy_j_kgda: f64,
        humidity_ratio: f64,
    ) -> Result<AirState> {
        if self.on_line(pressure, humidity_ratio)
            && let Some((k, u, a, b, temperature, cp)) = self.solve(enthalpy_j_kgda)
        {
            let outer = |n: i64| self.node(n).ok();
            let (before, after) = (outer(k - 1), outer(k + 2));
            let volume = catmull(
                before.map(|s| s.volume_m3_kgda),
                a.volume_m3_kgda,
                b.volume_m3_kgda,
                after.map(|s| s.volume_m3_kgda),
                u,
            );
            let relative_humidity = if a.relative_humidity > 0.0 && b.relative_humidity > 0.0 {
                let ln = |s: Option<AirState>| {
                    s.filter(|s| s.relative_humidity > 0.0)
                        .map(|s| s.relative_humidity.ln())
                };
                catmull(
                    ln(before),
                    a.relative_humidity.ln(),
                    b.relative_humidity.ln(),
                    ln(after),
                    u,
                )
                .exp()
            } else {
                a.relative_humidity + u * (b.relative_humidity - a.relative_humidity)
            };
            return Ok(AirState {
                temperature_k: TemperatureK(temperature),
                pressure_pa: pressure,
                humidity_ratio_kg_kgda: humidity_ratio,
                enthalpy_j_kgda,
                relative_humidity,
                dew_point_k: a.dew_point_k,
                volume_m3_kgda: volume,
                cp_j_kgda_k: cp,
            });
        }
        self.inner
            .at_enthalpy(pressure, enthalpy_j_kgda, humidity_ratio)
    }

    fn thermal_at_enthalpy(
        &self,
        pressure: PressurePa,
        enthalpy: f64,
        humidity_ratio: f64,
    ) -> Result<AirThermalState> {
        if self.on_line(pressure, humidity_ratio)
            && let Some((_, _, _, _, temperature, cp)) = self.solve(enthalpy)
        {
            return Ok(AirThermalState {
                temperature_k: TemperatureK(temperature),
                cp_j_kgda_k: cp,
            });
        }
        self.inner
            .thermal_at_enthalpy(pressure, enthalpy, humidity_ratio)
    }

    fn transport(&self, state: AirState) -> Result<AirTransport> {
        if let Ok(latest) = self.transport.lock()
            && let Some((known, transport)) = *latest
            && known == state
        {
            return Ok(transport);
        }
        let transport = self.inner.transport(state)?;
        if let Ok(mut latest) = self.transport.lock() {
            *latest = Some((state, transport));
        }
        Ok(transport)
    }

    fn liquid_water_interface(
        &self,
        pressure: PressurePa,
        temperature: TemperatureK,
    ) -> Result<LiquidWaterInterface> {
        self.inner.liquid_water_interface(pressure, temperature)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An analytical provider with a curved enthalpy, for checking the
    /// interpolation without a native library.
    struct Curved;

    impl Curved {
        fn h(t: f64) -> f64 {
            1006.0 * (t - 273.15) + 0.05 * (t - 300.0).powi(2) + 2.0e4
        }
        fn cp(t: f64) -> f64 {
            1006.0 + 0.1 * (t - 300.0)
        }
        fn state(p: PressurePa, t: f64, w: f64) -> AirState {
            AirState {
                temperature_k: TemperatureK(t),
                pressure_pa: p,
                humidity_ratio_kg_kgda: w,
                enthalpy_j_kgda: Self::h(t),
                relative_humidity: (-0.06 * (t - 300.0)).exp() * 0.4,
                dew_point_k: Some(TemperatureK(285.0)),
                volume_m3_kgda: 287.0 * t / p.0,
                cp_j_kgda_k: Self::cp(t),
            }
        }
    }

    impl AirProperties for Curved {
        fn provider_id(&self) -> AirBackend {
            AirBackend::CoolProp
        }
        fn version(&self) -> &str {
            "curved"
        }
        fn at_temperature(
            &self,
            p: PressurePa,
            t: TemperatureK,
            humidity: HumidityInput,
        ) -> Result<AirState> {
            let HumidityInput::HumidityRatio(w) = humidity else {
                unreachable!()
            };
            Ok(Self::state(p, t.0, w))
        }
        fn at_enthalpy(&self, p: PressurePa, h: f64, w: f64) -> Result<AirState> {
            let mut t = 300.0;
            for _ in 0..60 {
                t -= (Self::h(t) - h) / Self::cp(t);
            }
            Ok(Self::state(p, t, w))
        }
    }

    #[test]
    fn analytical_line_reproduces_a_curved_provider() {
        let p = PressurePa(101_325.0);
        let line = AirLine::new(&Curved, p, 0.008);
        for k in 0..400 {
            let t = 295.0 + 0.0731 * f64::from(k);
            let exact = Curved::state(p, t, 0.008);
            let h = exact.enthalpy_j_kgda;
            let state = line.at_enthalpy(p, h, 0.008).unwrap();
            assert!((state.temperature_k.0 - t).abs() < 1e-9, "{t}");
            assert!((state.cp_j_kgda_k / exact.cp_j_kgda_k - 1.0).abs() < 1e-12);
            assert!((state.volume_m3_kgda / exact.volume_m3_kgda - 1.0).abs() < 1e-12);
            assert!((state.relative_humidity / exact.relative_humidity - 1.0).abs() < 1e-8);
            assert_eq!(state.enthalpy_j_kgda, h);
        }
        // Off the line, the provider answers.
        let off = line.at_enthalpy(p, 3.0e4, 0.009).unwrap();
        assert_eq!(off.humidity_ratio_kg_kgda, 0.009);
    }

    #[test]
    #[ignore = "requires native CoolProp set in THERMOCOIL_COOLPROP"]
    fn analytical_native_line_matches_coolprop_humid_air() {
        let path = std::env::var_os("THERMOCOIL_COOLPROP").expect("native CoolProp path");
        let native = thermocoil_properties::CoolProp::open(std::path::Path::new(&path)).unwrap();
        let p = PressurePa(101_325.0);
        let inlet = native
            .at_temperature(
                p,
                TemperatureK(308.15),
                HumidityInput::RelativeHumidity(0.45),
            )
            .unwrap();
        let w = inlet.humidity_ratio_kg_kgda;
        let line = AirLine::new(&native, p, w);
        let mut worst = [0.0_f64; 4];
        for k in 0..160 {
            let t = 300.0 + 0.4321 * f64::from(k);
            let exact = native
                .at_temperature(p, TemperatureK(t), HumidityInput::HumidityRatio(w))
                .unwrap();
            let state = line.at_enthalpy(p, exact.enthalpy_j_kgda, w).unwrap();
            let errors = [
                (state.temperature_k.0 - t).abs(),
                (state.cp_j_kgda_k / exact.cp_j_kgda_k - 1.0).abs(),
                (state.volume_m3_kgda / exact.volume_m3_kgda - 1.0).abs(),
                (state.relative_humidity / exact.relative_humidity - 1.0).abs(),
            ];
            for (worst, error) in worst.iter_mut().zip(errors) {
                *worst = worst.max(error);
            }
            assert_eq!(state.dew_point_k, exact.dew_point_k);
        }
        println!("worst |ΔT| K, cp, v, RH relative: {worst:?}");
        assert!(worst[0] < 1e-6 && worst[1] < 1e-5 && worst[2] < 1e-9 && worst[3] < 1e-7);
    }
}
