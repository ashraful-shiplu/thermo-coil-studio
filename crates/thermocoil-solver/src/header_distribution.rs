use serde::{Deserialize, Serialize};
use thermocoil_core::{
    Error, Result,
    model::{CondenserFluid, FluidProperties},
    positive,
    units::{LengthM, MassFlowKgS, PressurePa},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct R410aHeaderInput {
    pub pressure_pa_absolute: PressurePa,
    pub vapor_mass_quality: f64,
    pub total_flow_kg_s: MassFlowKgS,
    pub inside_diameter_m: LengthM,
    pub minimum_open_area_m2: f64,
    pub liquid_reaches_all_outlets: bool,
    /// Measured or independently solved total flow, ordered bottom to top.
    pub outlet_flow_kg_s: Vec<MassFlowKgS>,
    /// Where the inputs come from, for the reader.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notes: String,
}

#[derive(Debug, Serialize)]
pub struct HeaderTakeoff {
    pub outlet: usize,
    pub upstream_vapor_reynolds: f64,
    pub liquid_takeoff_ratio: f64,
    pub liquid_mass_flow_kg_s: MassFlowKgS,
    pub vapor_mass_flow_kg_s: MassFlowKgS,
    pub outlet_vapor_mass_quality: f64,
}

#[derive(Debug, Serialize)]
pub struct R410aHeaderDistribution {
    pub correlation: &'static str,
    pub provider_version: String,
    pub inputs: R410aHeaderInput,
    pub takeoffs: Vec<HeaderTakeoff>,
    pub liquid_mass_residual_kg_s: f64,
    pub vapor_mass_residual_kg_s: f64,
}

/// Adiabatic upward distributing section of the 15.44 mm, half-inserted
/// circular test header. Zou and Hrnjak (2013), Eqs. (12)–(14).
pub fn r410a_header_distribution(
    input: R410aHeaderInput,
    properties: &dyn FluidProperties,
) -> Result<R410aHeaderDistribution> {
    use std::f64::consts::PI;

    let diameter = input.inside_diameter_m.0;
    let area = PI * diameter.powi(2) / 4.0;
    let total = input.total_flow_kg_s.0;
    let min_area = input.minimum_open_area_m2;
    let x_in = input.vapor_mass_quality;
    let outlets = &input.outlet_flow_kg_s;
    if (diameter - 0.01544).abs() > 1e-8
        || !diameter.is_finite()
        || !matches!(outlets.len(), 5 | 10)
        || !input.liquid_reaches_all_outlets
    {
        return Err(Error::Unsupported("The R410A take-off correlation requires the 15.44 mm half-inserted vertical header with five or ten outlets below the measured liquid reach.".into()));
    }
    positive("header inlet mass flow", total)?;
    positive("header minimum open area", min_area)?;
    if min_area >= area
        || !(21.80..=127.3).contains(&(total / min_area))
        || !(0.2..=0.95).contains(&x_in)
    {
        return Err(Error::Unsupported("Header inlet quality must be 0.20–0.95, minimum-area mass flux 21.80–127.3 kg/(m²·s), and the open throat smaller than the nominal bore.".into()));
    }
    for flow in outlets {
        positive("header outlet mass flow", flow.0)?;
    }
    let flow_error = outlets.iter().map(|flow| flow.0).sum::<f64>() - total;
    if flow_error.abs() > 1e-10 * total {
        return Err(Error::Input(format!(
            "Specified outlet mass flows must sum to the inlet flow. Residual is {flow_error:.4e} kg/s."
        )));
    }

    let sat = crate::evaporator::path_saturation(
        properties,
        CondenserFluid::R410a,
        input.pressure_pa_absolute,
    )?;
    let vapor_viscosity = sat.endpoints.vapor.transport.viscosity_pa_s;
    if !(4.0..=6.0).contains(&sat.endpoints.temperature_k.celsius()) {
        return Err(Error::Unsupported("The R410A header diagnostic requires a bubble temperature of 4–6 °C around the source's 5 °C condition.".into()));
    }
    let liquid_in = total * (1.0 - x_in);
    let vapor_in = total * x_in;
    let (mut liquid, mut vapor) = (liquid_in, vapor_in);
    let mut takeoffs = Vec::with_capacity(outlets.len());
    for (index, flow) in outlets.iter().enumerate() {
        let outlet = index + 1;
        let re = vapor * diameter / (area * vapor_viscosity);
        let terminal = outlet == outlets.len();
        let ratio = if terminal {
            1.0
        } else {
            421_989.0 * x_in.powf(1.248) * re.powf(-1.447)
        };
        if !(0.0 < ratio && ratio <= 1.0 && liquid > 0.0 && vapor > 0.0) {
            return Err(Error::Unsupported(format!(
                "R410A header outlet {outlet} leaves the physical take-off range of the fitted correlation."
            )));
        }
        let liquid_out = ratio * liquid;
        let vapor_out = if terminal { vapor } else { flow.0 - liquid_out };
        if !terminal && (vapor_out <= 0.0 || vapor_out >= vapor || liquid_out >= liquid) {
            return Err(Error::Unsupported(format!(
                "The take-off at header outlet {outlet} is inconsistent with the prescribed total flow and the liquid and vapor remaining upstream."
            )));
        }
        takeoffs.push(HeaderTakeoff {
            outlet,
            upstream_vapor_reynolds: re,
            liquid_takeoff_ratio: ratio,
            liquid_mass_flow_kg_s: MassFlowKgS(liquid_out),
            vapor_mass_flow_kg_s: MassFlowKgS(vapor_out),
            outlet_vapor_mass_quality: vapor_out / (vapor_out + liquid_out),
        });
        liquid -= liquid_out;
        vapor -= vapor_out;
    }
    let liquid_mass_residual_kg_s = liquid_in
        - takeoffs
            .iter()
            .map(|t| t.liquid_mass_flow_kg_s.0)
            .sum::<f64>();
    let vapor_mass_residual_kg_s = vapor_in
        - takeoffs
            .iter()
            .map(|t| t.vapor_mass_flow_kg_s.0)
            .sum::<f64>();
    Ok(R410aHeaderDistribution {
        correlation: "zou-hrnjak-2013-r410a-liquid-takeoff/1",
        provider_version: properties.version().into(),
        inputs: input,
        takeoffs,
        liquid_mass_residual_kg_s,
        vapor_mass_residual_kg_s,
    })
}
