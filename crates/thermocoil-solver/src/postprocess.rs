use std::collections::HashMap;

use thermocoil_core::scene::TubeId;

use crate::{PressureLoss, Rating};

#[derive(Debug, Default, Clone, Copy)]
pub struct TubeTotals {
    pub length_m: f64,
    pub heat_to_air_w: f64,
    pub pressure: PressureLoss,
    pub inventory_kg: f64,
    pub length_weighted_surface_k_m: f64,
    pub segments: usize,
    pub fluid_outlet_k: f64,
    pub fluid_outlet_pa_absolute: f64,
}

impl TubeTotals {
    pub fn mean_surface_k(self) -> f64 {
        self.length_weighted_surface_k_m / self.length_m
    }
}

/// Group accepted pieces by physical tube. A split cell contributes each piece
/// once. Result order is already the flow order within each physical tube.
/// A two-segment coil gives the tubes of segment 1, whose core the drawings
/// and the 3D view show; [`segment_tube_totals`] gives either segment.
pub fn tube_totals(rating: &Rating) -> HashMap<TubeId, TubeTotals> {
    segment_tube_totals(rating, 0)
}

/// [`tube_totals`] of coil segment `segment`: 0, or 1 for the second segment.
pub fn segment_tube_totals(rating: &Rating, segment: u32) -> HashMap<TubeId, TubeTotals> {
    let mut totals = HashMap::<_, TubeTotals>::new();
    for s in rating.segments.iter().filter(|s| s.coil_segment == segment) {
        let t = totals
            .entry(TubeId {
                row: s.row,
                position: s.position,
            })
            .or_default();
        t.length_m += s.length_m;
        t.heat_to_air_w += s.heat_to_air_w;
        t.pressure.friction_pa += s.pressure.friction_pa;
        t.pressure.bends_pa += s.pressure.bends_pa;
        t.pressure.acceleration_pa += s.pressure.acceleration_pa;
        t.inventory_kg += s.fluid_inventory_kg;
        t.length_weighted_surface_k_m += s.length_m * s.tube_surface_k;
        t.segments += 1;
        t.fluid_outlet_k = s.fluid_out.temperature_k.0;
        t.fluid_outlet_pa_absolute = s.fluid_out.pressure_pa.0;
    }
    totals
}
