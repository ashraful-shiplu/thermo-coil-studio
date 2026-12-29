use serde::Serialize;
use thermocoil_core::{
    Error, Result,
    correlation::condensing_port::{
        CondensingPortGeometry, JigeFriction, JigeKoyamaFilm, JigeKoyamaPort, KimMudawarPort,
        PORT_FILM_ID, PORT_FRICTION_ID, PortTransport, PortWallBoundary, check_vapor_quality,
    },
    model::{CondenserFluid, FluidBackend, FluidProperties},
    positive,
    units::PressurePa,
};

use crate::condenser::saturation_at;

mod section;
pub(crate) use section::{
    MAX_PORT_SECTION_CELLS, SECTION_ACCELERATION, SECTION_MODEL, SectionMode,
    rectangular_port_flow_area, solve_section, zivi_momentum,
};
pub use section::{
    PortSectionInput, PortSectionResult, PortSectionSegment, PortSectionState, port_section,
};

#[derive(Debug, Clone, Copy, Serialize)]
pub struct PortCondensationInput {
    pub fluid: CondenserFluid,
    pub pressure_pa_absolute: PressurePa,
    pub vapor_mass_quality: f64,
    pub mass_flux_kg_m2s: f64,
    pub hydraulic_diameter_m: f64,
    /// Short-to-long side ratio of a rectangular port.
    pub aspect_ratio: f64,
    pub roughness_m: f64,
}

#[derive(Debug, Serialize)]
pub struct PortCondensationResult {
    pub inputs: PortCondensationInput,
    pub friction_correlation: &'static str,
    pub film_correlation: &'static str,
    pub provider_version: String,
    pub bubble_temperature_k: f64,
    pub dew_temperature_k: f64,
    pub surface_tension_n_m: f64,
    pub transport: PortTransport,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jige_koyama_film: Option<JigeKoyamaFilm>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jige_friction: Option<JigeFriction>,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct PortCondensationOptions {
    pub wall_boundary: Option<PortWallBoundary>,
    pub compare_jige_friction: bool,
}

/// Local saturated comparison for a straight horizontal rectangular port.
pub fn port_condensation(
    input: PortCondensationInput,
    provider: &dyn FluidProperties,
) -> Result<PortCondensationResult> {
    port_condensation_with_options(input, provider, PortCondensationOptions::default())
}

/// Compare the wall-dependent rectangular-port film at the same saturated state.
pub fn port_condensation_with_wall(
    input: PortCondensationInput,
    provider: &dyn FluidProperties,
    boundary: PortWallBoundary,
) -> Result<PortCondensationResult> {
    port_condensation_with_options(
        input,
        provider,
        PortCondensationOptions {
            wall_boundary: Some(boundary),
            ..PortCondensationOptions::default()
        },
    )
}

/// Evaluate the requested comparisons with one common saturation lookup.
pub fn port_condensation_with_options(
    input: PortCondensationInput,
    provider: &dyn FluidProperties,
    options: PortCondensationOptions,
) -> Result<PortCondensationResult> {
    let geometry = validate_port_input(input, provider)?;
    if let Some(boundary) = options.wall_boundary {
        JigeKoyamaPort::check_geometry(geometry)?;
        boundary.validate()?;
    }
    if options.compare_jige_friction {
        JigeFriction::check_geometry(geometry)?;
    }
    let saturation = saturation_at(provider, input.fluid, input.pressure_pa_absolute)?;
    let bubble_k = saturation.endpoints.temperature_k.0;
    let surface_tension = surface_tension(input.fluid, bubble_k);
    let transport = KimMudawarPort::for_geometry(saturation.endpoints, geometry, surface_tension)?
        .evaluate(input.vapor_mass_quality)?;
    let jige_koyama_film = options
        .wall_boundary
        .map(|boundary| {
            JigeKoyamaPort::new(
                saturation.endpoints,
                geometry,
                surface_tension,
                input.vapor_mass_quality,
            )?
            .evaluate(boundary)
        })
        .transpose()?;
    let jige_friction = options
        .compare_jige_friction
        .then(|| JigeFriction::evaluate(saturation.endpoints, geometry, input.vapor_mass_quality))
        .transpose()?;
    Ok(PortCondensationResult {
        inputs: input,
        friction_correlation: PORT_FRICTION_ID,
        film_correlation: PORT_FILM_ID,
        provider_version: provider.version().into(),
        bubble_temperature_k: bubble_k,
        dew_temperature_k: saturation.dew_temperature_k.0,
        surface_tension_n_m: surface_tension,
        transport,
        jige_koyama_film,
        jige_friction,
    })
}

fn surface_tension(fluid: CondenserFluid, bubble_k: f64) -> f64 {
    let (scale, critical_temperature_k) = match fluid {
        // CoolProp 8.0.0 ancillaries, sourced to Mulero et al. and Okada et al.
        CondenserFluid::R32 => (0.07147, 351.255),
        CondenserFluid::R410a => (0.06238, 344.56),
        CondenserFluid::R134a => unreachable!("port input already restricts the refrigerant"),
    };
    scale * (1.0 - bubble_k / critical_temperature_k).powf(1.246)
}

fn validate_port_input(
    input: PortCondensationInput,
    provider: &dyn FluidProperties,
) -> Result<CondensingPortGeometry> {
    if input.fluid == CondenserFluid::R134a {
        return Err(Error::Unsupported(
            "condensing port diagnostic currently covers R32 and R410A".into(),
        ));
    }
    positive("port hydraulic diameter", input.hydraulic_diameter_m)?;
    let relative_roughness = input.roughness_m / input.hydraulic_diameter_m;
    if !(0.0..=0.001).contains(&relative_roughness) {
        return Err(Error::Unsupported(
            "smooth condensing port diagnostic requires relative roughness in [0, 0.001]".into(),
        ));
    }
    let geometry = CondensingPortGeometry::new(
        input.hydraulic_diameter_m,
        input.aspect_ratio,
        input.mass_flux_kg_m2s,
    )?;
    check_vapor_quality(input.vapor_mass_quality)?;
    let backend = provider.provider_id();
    if backend != FluidBackend::CoolProp && backend != input.fluid.table_backend() {
        return Err(Error::Input(
            "select the phase-resolved table for this refrigerant or native CoolProp".into(),
        ));
    }
    Ok(geometry)
}
