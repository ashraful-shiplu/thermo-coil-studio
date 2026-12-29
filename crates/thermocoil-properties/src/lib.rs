mod coolprop;
mod ideal_air;
mod r134a_table;
mod refrigerant_table;
mod saturation_curve;
mod water_table;

pub use coolprop::{CoolProp, heos_fluid_reference};
pub use ideal_air::IdealMoistAir;
pub use r134a_table::R134aSaturationTable;
pub use refrigerant_table::{ExtendedCondenserTable, R134aCondenserTable, R134aEvaporatorTable};
pub use water_table::WaterTable;

use std::path::Path;

use thermocoil_core::{
    Error, Result,
    model::{AirBackend, AirProperties, FluidBackend, FluidProperties, Project},
};

pub fn providers_for(project: &Project, library: Option<&Path>) -> Result<Providers> {
    let native = if project.fluid.backend == FluidBackend::CoolProp
        || project.air.backend == AirBackend::CoolProp
    {
        let path = library.ok_or_else(|| Error::Property(
            "CoolProp selected. Supply the absolute shared-library path or set THERMOCOIL_COOLPROP.".into()
        ))?;
        Some(CoolProp::open(path)?)
    } else {
        None
    };
    let fluid: Box<dyn FluidProperties> = match project.fluid.backend {
        FluidBackend::CoolProp => Box::new(native.as_ref().expect("loaded above").clone()),
        FluidBackend::WaterTable => Box::new(WaterTable),
        FluidBackend::R134aSaturationTable => Box::new(R134aSaturationTable),
        FluidBackend::R134aCondenserTable => Box::new(R134aCondenserTable),
        FluidBackend::R134aEvaporatorTable => Box::new(R134aEvaporatorTable),
        FluidBackend::R32CondenserTable => Box::new(refrigerant_table::ExtendedCondenserTable::R32),
        FluidBackend::R410aCondenserTable => {
            Box::new(refrigerant_table::ExtendedCondenserTable::R410A)
        }
    };
    let air: Box<dyn AirProperties> = match project.air.backend {
        AirBackend::CoolProp => Box::new(native.expect("loaded above")),
        AirBackend::IdealMoistAir => Box::new(IdealMoistAir),
    };
    Ok(Providers { fluid, air })
}

pub struct Providers {
    pub fluid: Box<dyn FluidProperties>,
    pub air: Box<dyn AirProperties>,
}
