//! Interpolated saturation curves of one refrigerant.
//!
//! A rating asks for saturation properties at hundreds of thousands of
//! pressures, and each native equilibrium solve takes about 0.1 ms. Every
//! property is smooth in the logarithm of pressure, so a Chebyshev polynomial
//! through a few exact solves reproduces it to the resolution of the solver.

use std::sync::OnceLock;

use thermocoil_core::{
    Result,
    model::{CondenserSaturation, SaturatedPhase, SaturationEndpoints, Transport},
    units::{EnthalpyJKg, PressurePa, TemperatureK},
};

/// Interpolation nodes in one panel, both ends included.
const NODES: usize = 14;
const PANELS: usize = 16;
/// Width of a panel in the natural logarithm of pressure.
const WIDTH: f64 = 0.25;
const LOW_PA: f64 = 100_000.0;
/// Highest interpolated reduced pressure. The curves are singular at 1.
const MAX_REDUCED_PRESSURE: f64 = 0.92;
const PROPERTIES: usize = 14;

type Row = [f64; PROPERTIES];

struct Panel {
    critical_pressure_pa: PressurePa,
    rows: [Row; NODES],
}

/// Saturation properties from 100 kPa absolute to 92 % of the critical
/// pressure. Panels are solved when first used.
#[derive(Default)]
pub(crate) struct SaturationCurve {
    panels: [OnceLock<Option<Panel>>; PANELS],
}

/// Chebyshev point `i` of the second kind on [0, 1], ascending.
fn node(i: usize) -> f64 {
    0.5 - 0.5 * (std::f64::consts::PI * i as f64 / (NODES - 1) as f64).cos()
}

fn pack(s: CondenserSaturation) -> Row {
    let (l, v) = (s.endpoints.liquid, s.endpoints.vapor);
    [
        s.endpoints.temperature_k.0,
        s.dew_temperature_k.0,
        l.enthalpy_j_kg.0,
        l.entropy_j_kgk,
        l.density_kg_m3,
        l.transport.viscosity_pa_s,
        l.transport.conductivity_w_mk,
        l.transport.cp_j_kgk,
        v.enthalpy_j_kg.0,
        v.entropy_j_kgk,
        v.density_kg_m3,
        v.transport.viscosity_pa_s,
        v.transport.conductivity_w_mk,
        v.transport.cp_j_kgk,
    ]
}

fn unpack(
    row: &Row,
    pressure_pa: PressurePa,
    critical_pressure_pa: PressurePa,
) -> CondenserSaturation {
    let phase = |at: usize| SaturatedPhase {
        enthalpy_j_kg: EnthalpyJKg(row[at]),
        entropy_j_kgk: row[at + 1],
        density_kg_m3: row[at + 2],
        transport: Transport {
            viscosity_pa_s: row[at + 3],
            conductivity_w_mk: row[at + 4],
            cp_j_kgk: row[at + 5],
        },
    };
    CondenserSaturation {
        endpoints: SaturationEndpoints {
            pressure_pa,
            temperature_k: TemperatureK(row[0]),
            critical_pressure_pa,
            liquid: phase(2),
            vapor: phase(8),
        },
        dew_temperature_k: TemperatureK(row[1]),
    }
}

impl Panel {
    fn solve(
        index: usize,
        exact: &impl Fn(PressurePa) -> Result<CondenserSaturation>,
    ) -> Option<Self> {
        let at = |x: f64| PressurePa(LOW_PA * (WIDTH * (index as f64 + x)).exp());
        let critical_pressure_pa = exact(at(0.0)).ok()?.endpoints.critical_pressure_pa;
        if at(1.0).0 > MAX_REDUCED_PRESSURE * critical_pressure_pa.0 {
            return None;
        }
        let mut rows = [[0.0; PROPERTIES]; NODES];
        for (i, row) in rows.iter_mut().enumerate() {
            *row = pack(exact(at(node(i))).ok()?);
        }
        Some(Self {
            critical_pressure_pa,
            rows,
        })
    }

    /// Barycentric interpolation at `x` in [0, 1].
    fn row(&self, x: f64) -> Row {
        let mut sum = [0.0; PROPERTIES];
        let mut total = 0.0;
        for (i, row) in self.rows.iter().enumerate() {
            let offset = x - node_at(i);
            if offset == 0.0 {
                return *row;
            }
            let end = i == 0 || i == NODES - 1;
            let sign = if i % 2 == 0 { 1.0 } else { -1.0 };
            let weight = if end { 0.5 * sign } else { sign } / offset;
            total += weight;
            for (s, value) in sum.iter_mut().zip(row) {
                *s += weight * value;
            }
        }
        sum.map(|s| s / total)
    }
}

/// The nodes, computed once.
fn node_at(i: usize) -> f64 {
    static TABLE: OnceLock<[f64; NODES]> = OnceLock::new();
    TABLE.get_or_init(|| std::array::from_fn(node))[i]
}

impl SaturationCurve {
    /// Saturation at `pressure`, interpolated where the curve is smooth and
    /// taken from `exact` elsewhere.
    pub(crate) fn at(
        &self,
        pressure: PressurePa,
        exact: impl Fn(PressurePa) -> Result<CondenserSaturation>,
    ) -> Result<CondenserSaturation> {
        let position = (pressure.0 / LOW_PA).ln() / WIDTH;
        if (0.0..PANELS as f64).contains(&position) {
            let index = position as usize;
            let panel = self.panels[index].get_or_init(|| Panel::solve(index, &exact));
            if let Some(panel) = panel {
                let row = panel.row(position - index as f64);
                return Ok(unpack(&row, pressure, panel.critical_pressure_pa));
            }
        }
        exact(pressure)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn smooth(p: PressurePa) -> Result<CondenserSaturation> {
        // An analytical stand-in with the shape of a saturation curve.
        let t = 1.0 / (0.004_8 - 0.000_45 * (p.0 / 1e5).ln());
        let row: Row = std::array::from_fn(|i| t * (1.0 + 0.1 * i as f64) + (p.0 / 1e6).powf(0.9));
        Ok(unpack(&row, p, PressurePa(5e6)))
    }

    #[test]
    fn analytical_curve_is_exact_to_solver_resolution_and_continuous() {
        let curve = SaturationCurve::default();
        let mut p = 101_000.0;
        while p < 4.9e6 {
            let a = pack(curve.at(PressurePa(p), smooth).unwrap());
            let b = pack(smooth(PressurePa(p)).unwrap());
            for (a, b) in a.iter().zip(b) {
                assert!((a / b - 1.0).abs() < 1e-12, "{a} {b} at {p}");
            }
            p *= 1.003;
        }
        // Below the range and near the critical point the solve is direct.
        for p in [60_000.0, 4.95e6] {
            let direct = pack(smooth(PressurePa(p)).unwrap());
            assert_eq!(pack(curve.at(PressurePa(p), smooth).unwrap()), direct);
        }
    }
}
