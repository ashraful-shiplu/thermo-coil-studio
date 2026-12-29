use std::{f64::consts::PI, path::Path};

use thermocoil_core::{
    Error,
    model::{CondenserFluid, FluidProperties},
};
use thermocoil_properties::CoolProp;
use thermocoil_solver::header_distribution::{R410aHeaderInput, r410a_header_distribution};

#[test]
#[ignore = "requires native CoolProp set in THERMOCOIL_COOLPROP"]
fn analytical_r410a_takeoffs_conserve_each_phase() {
    let library = std::env::var_os("THERMOCOIL_COOLPROP").unwrap();
    let provider = CoolProp::open(Path::new(&library)).unwrap();
    let mut input: R410aHeaderInput = serde_json::from_str(include_str!(
        "../../../examples/r410a-vertical-header-distribution.json"
    ))
    .unwrap();
    let inlet = provider
        .condenser_saturation(CondenserFluid::R410a, input.pressure_pa_absolute)
        .unwrap();
    let vapor_in = input.total_flow_kg_s.0 * input.vapor_mass_quality;
    let liquid_in = input.total_flow_kg_s.0 - vapor_in;
    let report = r410a_header_distribution(input.clone(), &provider).unwrap();
    let re = 4.0 * vapor_in
        / (PI * input.inside_diameter_m.0 * inlet.endpoints.vapor.transport.viscosity_pa_s);
    let first =
        (421_989.0_f64.ln() + 1.248 * input.vapor_mass_quality.ln() - 1.447 * re.ln()).exp();
    assert!((first * liquid_in - report.takeoffs[0].liquid_mass_flow_kg_s.0).abs() < 1e-16);
    assert!(report.liquid_mass_residual_kg_s.abs() < 1e-16);
    assert!(report.vapor_mass_residual_kg_s.abs() < 1e-16);
    for (result, prescribed) in report.takeoffs.iter().zip(&input.outlet_flow_kg_s) {
        assert!(
            (result.liquid_mass_flow_kg_s.0 + result.vapor_mass_flow_kg_s.0 - prescribed.0).abs()
                < 1e-16
        );
    }
    input.outlet_flow_kg_s[0].0 *= 0.5;
    assert!(matches!(
        r410a_header_distribution(input.clone(), &provider),
        Err(Error::Input(_))
    ));
    input.liquid_reaches_all_outlets = false;
    assert!(matches!(
        r410a_header_distribution(input, &provider),
        Err(Error::Unsupported(_))
    ));
}
