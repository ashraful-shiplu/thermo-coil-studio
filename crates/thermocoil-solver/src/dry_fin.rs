//! Dry conduction in the plate fins of a round-tube coil.

use thermocoil_core::geometry::{Arrangement, RoundDerived, RoundTube};

/// Rating note of a calculated plate-fin efficiency.
pub(super) const PLATE_FIN_NOTE: &str = "Fin efficiency uses Schmidt's equivalent disc for a plate fin with a uniform film. On common tube pitches it is within about −4 to +2% of exact conduction.";

/// Efficiency of a plate fin with a uniform film on both faces, or the
/// characterized efficiency of an enhanced fin. Louvered and slit sheets
/// conduct like uncut ones.
///
/// Schmidt (1949) replaces the sheet around each tube by a disc. Nasuta (2017)
/// reduced the slit-fin films with this formula and names it as Wang's
/// recommendation, so film and efficiency together return the measured
/// conductance.
pub(super) fn efficiency(g: &RoundTube, d: RoundDerived, film_w_m2k: f64) -> f64 {
    let Some(fin) = &g.fin else {
        return 1.0;
    };
    if let Some(characterization) = &fin.enhanced {
        return characterization.efficiency;
    }
    let radius = 0.5 * d.airside_tube_diameter_m;
    let ratio = equivalent_radius(g) / radius;
    let phi = (ratio - 1.0) * (1.0 + 0.35 * ratio.ln());
    let m = (2.0 * film_w_m2k / (fin.material.conductivity_w_mk * fin.thickness_m.0)).sqrt();
    let x = m * radius * phi;
    if x < 1e-8 { 1.0 } else { x.tanh() / x }
}

/// Outer radius of the disc, Nasuta (2017), Eqs. (10) and (11): the sheet
/// around a tube is a hexagon in a staggered bank, and a rectangle in an inline
/// bank or a single row.
fn equivalent_radius(g: &RoundTube) -> f64 {
    let wave = g.fin.as_ref().and_then(|fin| fin.herringbone);
    let pt = g.transverse_pitch_m.0;
    // A corrugated sheet conducts along its unfolded length.
    let pl = g.longitudinal_pitch_m.0 * wave.map_or(1.0, |wave| wave.developed_area_ratio());
    let radius = if g.arrangement == Arrangement::Staggered && g.rows > 1 {
        let (m, l) = (0.5 * pt, 0.5 * pl.hypot(0.5 * pt));
        1.27 * m * (l / m - 0.3).sqrt()
    } else {
        let (m, l) = (0.5 * pt.min(pl), 0.5 * pt.max(pl));
        1.28 * m * (l / m - 0.2).sqrt()
    };
    // A measured fin pack shares its extra sheet evenly among the tubes.
    let nominal_area = g.transverse_pitch_m.0 * g.longitudinal_pitch_m.0;
    radius * (g.gross_fin_area_per_tube_m2() / nominal_area).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;
    use thermocoil_core::{
        geometry::{EnhancedFinProfile, EnhancedPlateFin, Herringbone, RoundEnvelope},
        units::LengthM,
    };

    /// A bank with full fin collars. Lengths in mm.
    fn bank(arrangement: Arrangement, rows: u32, [pt, pl, collar, sheet]: [f64; 4]) -> RoundTube {
        let mut g = RoundTube::illustrative();
        (g.arrangement, g.rows) = (arrangement, rows);
        g.transverse_pitch_m = LengthM(pt / 1000.0);
        g.longitudinal_pitch_m = LengthM(pl / 1000.0);
        g.outside_diameter_m = LengthM((collar - 2.0 * sheet) / 1000.0);
        g.inside_diameter_m = LengthM((collar - 2.0 * sheet - 0.6) / 1000.0);
        g.fin.as_mut().unwrap().thickness_m = LengthM(sheet / 1000.0);
        g
    }

    fn at(g: &RoundTube, film: f64) -> f64 {
        let mut d = g.derive().unwrap();
        d.airside_tube_diameter_m += 2.0 * g.fin.as_ref().unwrap().thickness_m.0;
        efficiency(g, d, film)
    }

    /// Finite-element values from tools/verify-plate-fin-efficiency.py.
    #[test]
    fn analytical_plate_fins_follow_two_dimensional_conduction() {
        use Arrangement::{Inline, Staggered};
        for (arrangement, cell, film, exact) in [
            (Staggered, [25.4, 22.0, 9.76, 0.12], 45.0, 0.86842),
            (Staggered, [25.4, 22.0, 9.76, 0.12], 90.0, 0.77027),
            (Staggered, [21.0, 18.2, 7.20, 0.10], 60.0, 0.83543),
            (Staggered, [21.0, 18.2, 7.20, 0.10], 120.0, 0.72119),
            (Staggered, [21.0, 12.7, 7.20, 0.10], 60.0, 0.90392),
            (Inline, [25.4, 22.0, 9.76, 0.12], 45.0, 0.86388),
            (Inline, [25.4, 22.0, 9.76, 0.12], 90.0, 0.76391),
            (Inline, [21.0, 12.7, 7.20, 0.10], 60.0, 0.88482),
        ] {
            let error = at(&bank(arrangement, 2, cell), film) / exact - 1.0;
            assert!(
                (-0.034..-0.008).contains(&error),
                "{arrangement:?} {cell:?} at {film}: {error:+.4}"
            );
        }
    }

    #[test]
    fn analytical_one_row_is_a_rectangle_however_it_is_arranged() {
        let cell = [21.0, 18.2, 7.20, 0.10];
        let inline = at(&bank(Arrangement::Inline, 2, cell), 60.0);
        assert_eq!(at(&bank(Arrangement::Inline, 1, cell), 60.0), inline);
        assert_eq!(at(&bank(Arrangement::Staggered, 1, cell), 60.0), inline);
        assert!(at(&bank(Arrangement::Staggered, 2, cell), 60.0) > inline);
    }

    #[test]
    fn analytical_more_sheet_per_tube_lowers_the_efficiency() {
        let flat = bank(Arrangement::Staggered, 2, [25.4, 22.0, 9.76, 0.12]);
        let value = at(&flat, 60.0);
        // The nominal pack size changes nothing; a larger one adds sheet.
        let (height, depth) = flat.envelope_dimensions();
        let pack = |scale: f64| {
            let mut g = flat.clone();
            g.envelope = Some(RoundEnvelope {
                height_m: LengthM(height * scale),
                depth_m: LengthM(depth * scale),
            });
            at(&g, 60.0)
        };
        assert!((pack(1.0) / value - 1.0).abs() < 1e-14);
        assert!(pack(1.05) < value);
        // Unfolding a corrugated sheet lengthens it along the airflow.
        let mut wavy = flat.clone();
        wavy.fin.as_mut().unwrap().herringbone = Some(Herringbone::illustrative());
        let mut unfolded = flat.clone();
        unfolded.longitudinal_pitch_m.0 *= Herringbone::illustrative().developed_area_ratio();
        assert!((at(&wavy, 60.0) / at(&unfolded, 60.0) - 1.0).abs() < 1e-14);
        assert!(at(&wavy, 60.0) < value);
    }

    #[test]
    fn analytical_limits_of_the_fin_efficiency() {
        let mut g = bank(Arrangement::Staggered, 2, [25.4, 22.0, 9.76, 0.12]);
        assert_eq!(at(&g, 0.0), 1.0);
        assert!(at(&g, 1e-6) > 1.0 - 1e-6);
        assert!(at(&g, 1e5) < 0.03);
        g.fin.as_mut().unwrap().enhanced = Some(EnhancedPlateFin {
            profile: EnhancedFinProfile::Louvered,
            area_m2_per_fin: 0.05,
            mass_kg_per_fin: 0.008,
            efficiency: 0.8,
            wet_mass_film_kg_m2s: None,
            source: "analytical limit".into(),
        });
        assert_eq!(at(&g, 60.0), 0.8);
        g.fin = None;
        assert_eq!(efficiency(&g, g.derive().unwrap(), 60.0), 1.0);
    }
}
