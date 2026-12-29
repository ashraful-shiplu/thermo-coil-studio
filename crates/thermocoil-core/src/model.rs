use serde::{Deserialize, Serialize};

use crate::{
    Error, Result,
    cabinet::{Cabinet, CoilSize},
    circuit::{AirFaceMap, CircuitLayout, FaceTile},
    fan::{FanFlowWindow, FanPoint, FanPressure, FanSystem},
    geometry::{Arrangement, Herringbone, RoundDerived, RoundTube, RowPart},
    microchannel::{
        DistributedHeaders, HeaderLayout, LouverFin, MicrochannelCore, MicrochannelDerived,
    },
    nonnegative, positive,
    segments::SecondSegment,
    shape::CoilShape,
    units::{EnthalpyJKg, LengthM, MassFlowKgS, PressurePa, TemperatureK},
};

pub const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FluidBackend {
    CoolProp,
    WaterTable,
    R134aSaturationTable,
    R134aCondenserTable,
    R134aEvaporatorTable,
    R32CondenserTable,
    R410aCondenserTable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AirBackend {
    CoolProp,
    IdealMoistAir,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "pair", rename_all = "snake_case", deny_unknown_fields)]
pub enum FluidInput {
    Pt {
        pressure_pa: PressurePa,
        temperature_k: TemperatureK,
    },
    Ph {
        pressure_pa: PressurePa,
        enthalpy_j_kg: EnthalpyJKg,
    },
    Ps {
        pressure_pa: PressurePa,
        entropy_j_kgk: f64,
    },
    Pq {
        pressure_pa: PressurePa,
        molar_quality: f64,
    },
}

impl FluidInput {
    pub fn validate(self) -> Result<()> {
        match self {
            Self::Pt {
                pressure_pa,
                temperature_k,
            } => {
                positive("fluid absolute pressure", pressure_pa.0)?;
                positive("fluid temperature", temperature_k.0)
            }
            Self::Ph {
                pressure_pa,
                enthalpy_j_kg,
            } => {
                positive("fluid absolute pressure", pressure_pa.0)?;
                finite("fluid enthalpy", enthalpy_j_kg.0)
            }
            Self::Ps {
                pressure_pa,
                entropy_j_kgk,
            } => {
                positive("fluid absolute pressure", pressure_pa.0)?;
                finite("fluid entropy", entropy_j_kgk)
            }
            Self::Pq {
                pressure_pa,
                molar_quality,
            } => {
                positive("fluid absolute pressure", pressure_pa.0)?;
                fraction("molar vapor quality", molar_quality)
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Liquid,
    Gas,
    TwoPhase,
    Supercritical,
    SupercriticalLiquid,
    SupercriticalGas,
    CriticalPoint,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct FluidState {
    pub pressure_pa: PressurePa,
    pub temperature_k: TemperatureK,
    pub enthalpy_j_kg: EnthalpyJKg,
    pub entropy_j_kgk: f64,
    pub density_kg_m3: f64,
    pub phase: Phase,
    pub molar_quality: Option<f64>,
    pub transport: Option<Transport>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Transport {
    pub viscosity_pa_s: f64,
    pub conductivity_w_mk: f64,
    pub cp_j_kgk: f64,
}

impl Transport {
    pub fn prandtl(self) -> f64 {
        self.cp_j_kgk * self.viscosity_pa_s / self.conductivity_w_mk
    }
}

pub trait FluidProperties: Sync {
    fn provider_id(&self) -> FluidBackend;
    fn version(&self) -> &str;
    fn flash(&self, fluid: &str, input: FluidInput) -> Result<FluidState>;

    fn r134a_saturation(&self, _pressure: PressurePa) -> Result<R134aSaturation> {
        Err(Error::Unsupported(
            "selected provider has no R134a saturation data".into(),
        ))
    }

    fn condenser_saturation(
        &self,
        fluid: CondenserFluid,
        pressure: PressurePa,
    ) -> Result<CondenserSaturation> {
        match fluid {
            CondenserFluid::R134a => self.r134a_saturation(pressure).map(Into::into),
            _ => Err(Error::Unsupported(format!(
                "selected provider has no {} condenser saturation data",
                fluid.name()
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SaturatedPhase {
    pub enthalpy_j_kg: EnthalpyJKg,
    pub entropy_j_kgk: f64,
    pub density_kg_m3: f64,
    pub transport: Transport,
}

#[derive(Debug, Clone, Copy)]
pub struct SaturationEndpoints {
    pub pressure_pa: PressurePa,
    pub temperature_k: TemperatureK,
    pub critical_pressure_pa: PressurePa,
    pub liquid: SaturatedPhase,
    pub vapor: SaturatedPhase,
}

pub type R134aSaturation = SaturationEndpoints;

impl SaturationEndpoints {
    pub fn validate(self, requested: PressurePa) -> Result<Self> {
        let valid = |phase: SaturatedPhase| {
            phase.enthalpy_j_kg.0.is_finite()
                && phase.entropy_j_kgk.is_finite()
                && [
                    phase.density_kg_m3,
                    phase.transport.viscosity_pa_s,
                    phase.transport.conductivity_w_mk,
                    phase.transport.cp_j_kgk,
                ]
                .into_iter()
                .all(|value| value.is_finite() && value > 0.0)
        };
        if self.pressure_pa != requested
            || !requested.0.is_finite()
            || requested.0 <= 0.0
            || !self.temperature_k.0.is_finite()
            || self.temperature_k.0 <= 0.0
            || !self.critical_pressure_pa.0.is_finite()
            || self.critical_pressure_pa.0 <= requested.0
            || !valid(self.liquid)
            || !valid(self.vapor)
            || self.liquid.density_kg_m3 <= self.vapor.density_kg_m3
            || !finite_rise(self.liquid.enthalpy_j_kg.0, self.vapor.enthalpy_j_kg.0)
            || !finite_rise(self.liquid.entropy_j_kgk, self.vapor.entropy_j_kgk)
        {
            return Err(Error::Property(
                "invalid saturation endpoints or transport properties".into(),
            ));
        }
        Ok(self)
    }

    pub fn quality_at_enthalpy(self, enthalpy: EnthalpyJKg) -> f64 {
        (enthalpy.0 - self.liquid.enthalpy_j_kg.0)
            / (self.vapor.enthalpy_j_kg.0 - self.liquid.enthalpy_j_kg.0)
    }

    pub fn enthalpy_at_quality(self, quality: f64) -> Result<EnthalpyJKg> {
        fraction("vapor quality", quality)?;
        Ok(EnthalpyJKg(
            self.liquid.enthalpy_j_kg.0
                + quality * (self.vapor.enthalpy_j_kg.0 - self.liquid.enthalpy_j_kg.0),
        ))
    }

    pub fn at_quality(self, quality: f64) -> Result<FluidState> {
        let enthalpy = self.enthalpy_at_quality(quality)?;
        let mix = |liquid: f64, vapor: f64| liquid + quality * (vapor - liquid);
        Ok(FluidState {
            pressure_pa: self.pressure_pa,
            temperature_k: self.temperature_k,
            enthalpy_j_kg: enthalpy,
            entropy_j_kgk: mix(self.liquid.entropy_j_kgk, self.vapor.entropy_j_kgk),
            density_kg_m3: mix(
                self.liquid.density_kg_m3.recip(),
                self.vapor.density_kg_m3.recip(),
            )
            .recip(),
            phase: Phase::TwoPhase,
            // This interpolation uses one effective molecular mass for both phases.
            molar_quality: Some(quality),
            transport: None,
        })
    }
}

fn finite_rise(liquid: f64, vapor: f64) -> bool {
    let rise = vapor - liquid;
    rise.is_finite() && rise > 0.0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CondenserFluid {
    R134a,
    R32,
    R410a,
}

impl CondenserFluid {
    pub const fn name(self) -> &'static str {
        match self {
            Self::R134a => "R134a",
            Self::R32 => "R32",
            Self::R410a => "R410A",
        }
    }

    pub const fn table_backend(self) -> FluidBackend {
        match self {
            Self::R134a => FluidBackend::R134aCondenserTable,
            Self::R32 => FluidBackend::R32CondenserTable,
            Self::R410a => FluidBackend::R410aCondenserTable,
        }
    }

    pub const fn pressure_limits(self) -> (f64, f64) {
        match self {
            Self::R134a => (600_000.0, 1_400_000.0),
            Self::R32 | Self::R410a => (2_000_000.0, 3_000_000.0),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct CondenserSaturation {
    /// The temperature in the endpoints record is the bubble temperature.
    pub endpoints: SaturationEndpoints,
    pub dew_temperature_k: TemperatureK,
}

impl From<R134aSaturation> for CondenserSaturation {
    fn from(endpoints: R134aSaturation) -> Self {
        Self {
            dew_temperature_k: endpoints.temperature_k,
            endpoints,
        }
    }
}

impl CondenserSaturation {
    pub fn validate(self, fluid: CondenserFluid, requested: PressurePa) -> Result<Self> {
        self.endpoints.validate(requested)?;
        let glide = self.glide_k();
        let valid = if fluid == CondenserFluid::R410a {
            glide > 0.0 && glide <= 0.2
        } else {
            glide == 0.0
        };
        if !valid {
            return Err(Error::Property(format!(
                "{} condenser saturation returned an invalid temperature glide of {glide} K",
                fluid.name()
            )));
        }
        Ok(self)
    }

    pub fn glide_k(self) -> f64 {
        self.dew_temperature_k.0 - self.endpoints.temperature_k.0
    }

    pub fn at_quality(self, quality: f64) -> Result<FluidState> {
        let mut state = self.endpoints.at_quality(quality)?;
        state.temperature_k.0 += quality * self.glide_k();
        Ok(state)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum HumidityInput {
    RelativeHumidity(f64),
    HumidityRatio(f64),
    DewPointK(TemperatureK),
    WetBulbK(TemperatureK),
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct AirState {
    pub temperature_k: TemperatureK,
    pub pressure_pa: PressurePa,
    pub humidity_ratio_kg_kgda: f64,
    pub enthalpy_j_kgda: f64,
    pub relative_humidity: f64,
    pub dew_point_k: Option<TemperatureK>,
    pub volume_m3_kgda: f64,
    pub cp_j_kgda_k: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct AirThermalState {
    pub temperature_k: TemperatureK,
    pub cp_j_kgda_k: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct AirTransport {
    pub viscosity_pa_s: f64,
    pub conductivity_w_mk: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct LiquidWaterInterface {
    pub saturation_humidity_ratio: f64,
    pub saturation_slope_per_k: f64,
    pub latent_enthalpy_slope_j_kgk: f64,
    pub vapor_enthalpy_j_kg: f64,
    pub liquid_enthalpy_j_kg: f64,
}

pub trait AirProperties: Sync {
    fn provider_id(&self) -> AirBackend;
    fn version(&self) -> &str;
    fn at_temperature(
        &self,
        pressure: PressurePa,
        temperature: TemperatureK,
        humidity: HumidityInput,
    ) -> Result<AirState>;
    fn at_enthalpy(
        &self,
        pressure: PressurePa,
        enthalpy_j_kgda: f64,
        humidity_ratio: f64,
    ) -> Result<AirState>;

    fn transport(&self, _state: AirState) -> Result<AirTransport> {
        Err(Error::Unsupported(
            "the air provider has no viscosity and thermal conductivity model".into(),
        ))
    }

    /// Bulk coordinates for local integration. Providers may omit diagnostics
    /// such as dew point for trial states. Accepted air outlets use at_enthalpy.
    fn thermal_at_enthalpy(
        &self,
        pressure: PressurePa,
        enthalpy: f64,
        humidity_ratio: f64,
    ) -> Result<AirThermalState> {
        let state = self.at_enthalpy(pressure, enthalpy, humidity_ratio)?;
        Ok(AirThermalState {
            temperature_k: state.temperature_k,
            cp_j_kgda_k: state.cp_j_kgda_k,
        })
    }

    fn liquid_water_interface(
        &self,
        _pressure: PressurePa,
        _temperature: TemperatureK,
    ) -> Result<LiquidWaterInterface> {
        Err(Error::Unsupported(
            "the air provider has no liquid-water interface model".into(),
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FluidInlet {
    pub name: String,
    pub backend: FluidBackend,
    pub mass_flow_kg_s: MassFlowKgS,
    pub state: FluidInput,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AirInlet {
    pub backend: AirBackend,
    pub pressure_pa: PressurePa,
    pub dry_bulb_k: TemperatureK,
    pub humidity: HumidityInput,
    pub dry_air_mass_flow_kg_s: MassFlowKgS,
    /// Moist-air volume flow at the inlet dry bulb, humidity and absolute
    /// pressure, in m³/s. When present it governs the airflow, and the dry-air
    /// mass flow is derived as `V̇ / v`, with `v` the inlet volume per kilogram
    /// of dry air.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume_flow_m3_s: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Setup {
    #[serde(default)]
    pub model: RatingModel,
    #[serde(default, skip_serializing_if = "AirsideModel::is_prescribed")]
    pub airside_model: AirsideModel,
    pub segments_per_leg: u32,
    pub air_film_w_m2k: f64,
    pub air_fouling_m2k_w: f64,
    #[serde(default, skip_serializing_if = "is_false")]
    pub dehumidifying: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wet_mass_transfer: Option<WetMassTransfer>,
    /// Loss coefficient of a hairpin's return bend at the far end, and of
    /// every return bend when `u_joint_loss_k` is absent.
    pub bend_loss_k: f64,
    /// Loss coefficient of a header-end U-joint, and of a Y-joint when
    /// `y_joint_loss_k` is absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub u_joint_loss_k: Option<f64>,
    /// Loss coefficient of a Y-joint where two circuits join, on the joined
    /// flow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y_joint_loss_k: Option<f64>,
    pub iteration_limit: u32,
    pub result_budget_mb: u32,
    #[serde(default, skip_serializing_if = "Applicability::is_extended")]
    pub applicability: Applicability,
}

/// How a rating treats the published data ranges of its empirical correlations.
/// Property ranges, phase consistency, pinch and dry-surface checks always stop a
/// rating. Only correlation data envelopes depend on this setting.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Applicability {
    /// Evaluate correlations outside their data ranges and report every excursion.
    #[default]
    Extended,
    /// Stop when a correlation leaves the range of its source data.
    Published,
}

impl Applicability {
    pub fn is_extended(&self) -> bool {
        *self == Self::Extended
    }
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WetMassTransfer {
    /// Ratio of the sensible film to the mass film times dry-air-basis heat capacity.
    pub lewis_factor: f64,
    pub source: String,
}

impl Setup {
    pub fn wet_lewis_factor(&self) -> f64 {
        self.wet_mass_transfer
            .as_ref()
            .map_or(1.0, |input| input.lewis_factor)
    }

    /// Loss coefficient of a header-end U-joint.
    pub fn u_joint_k(&self) -> f64 {
        self.u_joint_loss_k.unwrap_or(self.bend_loss_k)
    }

    /// Loss coefficient of a Y-joint, on the joined flow.
    pub fn y_joint_k(&self) -> f64 {
        self.y_joint_loss_k.unwrap_or_else(|| self.u_joint_k())
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AirsideModel {
    #[default]
    Prescribed,
    WangDry,
    WangHerringboneDry,
    KimBullardLouverDry,
    KimBullardLouverWet,
    WangWet,
    PirompugdPartlyWet,
    /// Plain fins idealized as continuous parallel plates with simultaneously
    /// developing laminar flow (Stephan 1959). Film only, no air pressure loss.
    FinChannel,
    /// Dry louvered flat-tube film over a wide geometry range (Chang and Wang
    /// 1997). Film only, no air pressure loss.
    ChangWangLouverDry,
    /// Dry louvered round-tube plate fins (Wang, Lee, Chang and Lin 1999).
    /// Film and friction on 2–6 staggered rows, and the film only on one row.
    WangLouverDry,
    /// Dry slit (bridge) round-tube plate fins: the Wang plain-fin film with a
    /// gain measured on slit coils, and the slit friction of Nasuta (2017).
    NasutaSlitDry,
    /// Dry slit (bridge) round-tube plate fins on collars of 7.5–16.4 mm
    /// (Wang, Lee and Sheu 2001). Needs the slit width along the airflow.
    WangSlitDry,
}

impl AirsideModel {
    pub fn is_prescribed(&self) -> bool {
        *self == Self::Prescribed
    }

    /// A fully or partly wet airside model, which needs a wet coil rating.
    pub const fn requires_wet_rating(self) -> bool {
        matches!(
            self,
            Self::WangWet | Self::PirompugdPartlyWet | Self::KimBullardLouverWet
        )
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Prescribed => "Prescribed air film",
            Self::WangDry => "Wang et al. (2000) · dry plain fin",
            Self::WangHerringboneDry => "Wang et al. (1999) · dry herringbone fin",
            Self::KimBullardLouverDry => "Kim and Bullard (2002) · dry louvered flat tube",
            Self::KimBullardLouverWet => "Kim and Bullard (2002) · fully wet louvered flat tube",
            Self::WangWet => "Wang et al. (1997) · fully wet plain fin",
            Self::PirompugdPartlyWet => "Pirompugd et al. (2007) · partly wet plain fin",
            Self::FinChannel => "Stephan (1959) · plain-fin channel",
            Self::ChangWangLouverDry => "Chang and Wang (1997) · dry louvered flat tube",
            Self::WangLouverDry => "Wang et al. (1999) · dry louvered fin",
            Self::NasutaSlitDry => "Nasuta (2017) · dry slit fin",
            Self::WangSlitDry => "Wang et al. (2001) · dry slit fin",
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RatingModel {
    #[default]
    DrySinglePhase,
    DryR134aCondensation,
    DryR134aCondenser,
    DryR134aLowFlowCondenser,
    DryR134aStratifiedCondenser,
    DryR32Condenser,
    DryR410aCondenser,
    DryR32LowFlowCondenser,
    DryR410aLowFlowCondenser,
    DryR134aEvaporation,
    DryR32Evaporation,
    DryR410aEvaporation,
    DryR134aEvaporator,
    R32Evaporator,
    R410aEvaporator,
    WetChilledWater,
    DryMicrochannel,
    R32MicrochannelCondensingSection,
    R410aMicrochannelCondensingSection,
    R32MicrochannelCondenser,
    R410aMicrochannelCondenser,
    R32MicrochannelBoilingSection,
    R410aMicrochannelBoilingSection,
    R32MicrochannelPreDryoutEvaporator,
    R410aMicrochannelPreDryoutEvaporator,
}

impl RatingModel {
    pub const fn label(self) -> &'static str {
        match self {
            Self::DrySinglePhase => "Dry single phase",
            Self::DryR134aCondensation => "Dry R134a condensation",
            Self::DryR134aCondenser => "Dry R134a condenser",
            Self::DryR134aLowFlowCondenser => "Dry low-flow R134a condenser",
            Self::DryR134aStratifiedCondenser => "Dry stratified R134a condenser",
            Self::DryR32Condenser => "Dry R32 condenser",
            Self::DryR410aCondenser => "Dry R410A condenser",
            Self::DryR32LowFlowCondenser => "Dry low-flow R32 condenser",
            Self::DryR410aLowFlowCondenser => "Dry low-flow R410A condenser",
            Self::DryR134aEvaporation => "R134a saturated boiling section",
            Self::DryR32Evaporation => "R32 saturated boiling section",
            Self::DryR410aEvaporation => "R410A saturated boiling section",
            Self::DryR134aEvaporator => "Dry R134a evaporator",
            Self::R32Evaporator => "R32 evaporator · full path",
            Self::R410aEvaporator => "R410A evaporator · full path",
            Self::WetChilledWater => "Wet chilled-water coil",
            Self::DryMicrochannel => "Dry liquid microchannel",
            Self::R32MicrochannelCondensingSection => "R32 microchannel · condensing section",
            Self::R410aMicrochannelCondensingSection => "R410A microchannel · condensing section",
            Self::R32MicrochannelCondenser => "R32 microchannel condenser · full path",
            Self::R410aMicrochannelCondenser => "R410A microchannel condenser · full path",
            Self::R32MicrochannelBoilingSection => "R32 microchannel · boiling section",
            Self::R410aMicrochannelBoilingSection => "R410A microchannel · boiling section",
            Self::R32MicrochannelPreDryoutEvaporator => {
                "R32 microchannel evaporator · pre-dryout path"
            }
            Self::R410aMicrochannelPreDryoutEvaporator => {
                "R410A microchannel evaporator · pre-dryout path"
            }
        }
    }

    pub const fn condenser_fluid(self) -> Option<CondenserFluid> {
        match self {
            Self::DryR134aCondenser
            | Self::DryR134aLowFlowCondenser
            | Self::DryR134aStratifiedCondenser => Some(CondenserFluid::R134a),
            Self::DryR32Condenser | Self::DryR32LowFlowCondenser => Some(CondenserFluid::R32),
            Self::DryR410aCondenser | Self::DryR410aLowFlowCondenser => Some(CondenserFluid::R410a),
            _ => None,
        }
    }

    pub const fn is_low_flow_condenser(self) -> bool {
        matches!(
            self,
            Self::DryR134aLowFlowCondenser
                | Self::DryR32LowFlowCondenser
                | Self::DryR410aLowFlowCondenser
        )
    }

    pub const fn boiling_fluid(self) -> Option<CondenserFluid> {
        match self {
            Self::DryR134aEvaporation => Some(CondenserFluid::R134a),
            Self::DryR32Evaporation => Some(CondenserFluid::R32),
            Self::DryR410aEvaporation => Some(CondenserFluid::R410a),
            _ => None,
        }
    }

    pub const fn evaporator_fluid(self) -> Option<CondenserFluid> {
        match self {
            Self::DryR134aEvaporator => Some(CondenserFluid::R134a),
            Self::R32Evaporator => Some(CondenserFluid::R32),
            Self::R410aEvaporator => Some(CondenserFluid::R410a),
            _ => None,
        }
    }

    pub const fn supports_dehumidifying_refrigerant(self) -> bool {
        self.boiling_fluid().is_some()
            || matches!(
                self,
                Self::R32Evaporator
                    | Self::R410aEvaporator
                    | Self::R32MicrochannelBoilingSection
                    | Self::R410aMicrochannelBoilingSection
            )
    }

    pub const fn microchannel_condenser_fluid(self) -> Option<CondenserFluid> {
        match self {
            Self::R32MicrochannelCondensingSection | Self::R32MicrochannelCondenser => {
                Some(CondenserFluid::R32)
            }
            Self::R410aMicrochannelCondensingSection | Self::R410aMicrochannelCondenser => {
                Some(CondenserFluid::R410a)
            }
            _ => None,
        }
    }

    pub const fn is_full_microchannel_condenser(self) -> bool {
        matches!(
            self,
            Self::R32MicrochannelCondenser | Self::R410aMicrochannelCondenser
        )
    }

    pub const fn microchannel_evaporator_fluid(self) -> Option<CondenserFluid> {
        match self {
            Self::R32MicrochannelBoilingSection | Self::R32MicrochannelPreDryoutEvaporator => {
                Some(CondenserFluid::R32)
            }
            Self::R410aMicrochannelBoilingSection | Self::R410aMicrochannelPreDryoutEvaporator => {
                Some(CondenserFluid::R410a)
            }
            _ => None,
        }
    }

    pub const fn is_microchannel_pre_dryout_evaporator(self) -> bool {
        matches!(
            self,
            Self::R32MicrochannelPreDryoutEvaporator | Self::R410aMicrochannelPreDryoutEvaporator
        )
    }

    pub const fn resolves_microchannel_phase_interfaces(self) -> bool {
        self.is_full_microchannel_condenser() || self.is_microchannel_pre_dryout_evaporator()
    }

    pub fn microchannel_phase_fluid(self) -> Option<CondenserFluid> {
        self.microchannel_condenser_fluid()
            .or(self.microchannel_evaporator_fluid())
    }

    pub fn is_microchannel(self) -> bool {
        matches!(self, Self::DryMicrochannel) || self.microchannel_phase_fluid().is_some()
    }

    const fn is_standard_condenser(self) -> bool {
        matches!(
            self,
            Self::DryR134aCondenser | Self::DryR32Condenser | Self::DryR410aCondenser
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub schema_version: u32,
    pub name: String,
    pub notes: String,
    pub geometry: RoundTube,
    pub fluid: FluidInlet,
    pub air: AirInlet,
    pub setup: Setup,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub circuit_layout: Option<CircuitLayout>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub air_face_map: Option<AirFaceMap>,
    /// Bends of an L, U, G or wraparound coil. `None` is a flat coil.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coil_shape: Option<CoilShape>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fan_system: Option<FanSystem>,
    /// The cabinet whose calculated airflow sets the air over the face.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cabinet: Option<Cabinet>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub microchannel: Option<MicrochannelCore>,
    /// A second coil segment that shares the refrigerant mass flow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub second_segment: Option<SecondSegment>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RatedGeometry {
    Round(RoundDerived),
    Microchannel(MicrochannelDerived),
}

impl Project {
    /// Dry-air mass flow implied by an entered inlet volume flow:
    /// `ṁ_da = V̇ / v`, where `v` is the moist-air volume per kilogram of dry
    /// air at the inlet dry bulb, humidity and absolute pressure (ASHRAE
    /// Fundamentals, Psychrometrics). `None` when the mass flow is entered.
    pub fn air_mass_from_volume(&self, air: &dyn AirProperties) -> Result<Option<MassFlowKgS>> {
        let Some(volume) = self.air.volume_flow_m3_s else {
            return Ok(None);
        };
        positive("inlet air volume flow", volume)?;
        let inlet =
            air.at_temperature(self.air.pressure_pa, self.air.dry_bulb_k, self.air.humidity)?;
        positive("inlet volume per kilogram of dry air", inlet.volume_m3_kgda)?;
        Ok(Some(MassFlowKgS(volume / inlet.volume_m3_kgda)))
    }

    /// Whether the rating evaluates the air side lane by lane: with an entered
    /// face map, one calculated for the cabinet, or tube rows that end at
    /// different places.
    pub fn has_face_lanes(&self) -> bool {
        self.has_mapped_air() || self.rows_differ()
    }

    /// Whether a face map sets the inlet air, entered or calculated for the
    /// cabinet.
    pub fn has_mapped_air(&self) -> bool {
        self.air_face_map.is_some() || self.cabinet.is_some()
    }

    /// Whether the rating predicts the air pressure loss of the bank. Some air
    /// films come without a friction equation, and the friction of clean dry
    /// fins does not hold on a fouled or wet surface.
    pub fn predicts_air_pressure_loss(&self) -> bool {
        let model = self.setup.airside_model;
        let has_friction = match model {
            AirsideModel::Prescribed
            | AirsideModel::PirompugdPartlyWet
            | AirsideModel::FinChannel
            | AirsideModel::ChangWangLouverDry => false,
            AirsideModel::WangLouverDry => self.geometry.rows >= 2,
            AirsideModel::WangDry
            | AirsideModel::WangHerringboneDry
            | AirsideModel::KimBullardLouverDry
            | AirsideModel::KimBullardLouverWet
            | AirsideModel::WangWet
            | AirsideModel::NasutaSlitDry
            | AirsideModel::WangSlitDry => true,
        };
        let wet = self.setup.dehumidifying || self.setup.model == RatingModel::WetChilledWater;
        has_friction && self.setup.air_fouling_m2k_w == 0.0 && (!wet || model.requires_wet_rating())
    }

    /// The coil dimensions that place it in a cabinet.
    pub fn coil_size(&self) -> Result<CoilSize<'_>> {
        let (length_m, depth_m) = self.face_extent()?;
        let height_m = if self.setup.model.is_microchannel() {
            self.active_microchannel()?.derive()?.face_height_m
        } else {
            self.geometry.envelope_dimensions().0
        };
        Ok(CoilSize {
            length_m,
            height_m,
            depth_m,
            shape: self.coil_shape.as_ref(),
            pair: self
                .second_segment
                .as_ref()
                .and_then(|second| second.placement.cabinet_pair()),
        })
    }

    /// Whether the inlet air differs across the face: a face map or cabinet, or a
    /// bend that passes a different air mass flux from the straight faces.
    pub fn nonuniform_air(&self) -> bool {
        self.has_mapped_air()
            || self
                .coil_shape
                .as_ref()
                .is_some_and(|shape| !shape.uniform_air())
    }

    /// Developed finned length along the tubes and core depth in the airflow
    /// direction (m), which locate the bends of a bent coil.
    pub fn face_extent(&self) -> Result<(f64, f64)> {
        if self.setup.model.is_microchannel() {
            let tube = &self.active_microchannel()?.tube;
            Ok((tube.length_m.0, tube.width_m.0))
        } else {
            Ok((
                self.geometry.finned_length_m.0,
                self.geometry.envelope_dimensions().1,
            ))
        }
    }

    /// Writes the dry-air mass flow implied by an entered volume flow.
    pub fn resolve_air_flow(&mut self, air: &dyn AirProperties) -> Result<()> {
        if let Some(mass) = self.air_mass_from_volume(air)? {
            self.air.dry_air_mass_flow_kg_s = mass;
        }
        Ok(())
    }

    /// An editable project with solver controls and materials, awaiting dimensions and flow data.
    pub fn blank(microchannel: bool) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            name: "Untitled coil".into(),
            notes: String::new(),
            geometry: RoundTube {
                finned_length_m: LengthM(0.0),
                row_lengths_m: None,
                rows: 1,
                tubes_per_row: 1,
                transverse_pitch_m: LengthM(0.0),
                longitudinal_pitch_m: LengthM(0.0),
                outside_diameter_m: LengthM(0.0),
                inside_diameter_m: LengthM(0.0),
                grooves: None,
                roughness_m: LengthM(0.0),
                arrangement: crate::geometry::Arrangement::Inline,
                envelope: None,
                tube_material: crate::geometry::Material::copper(),
                fin: None,
                headers: None,
            },
            fluid: FluidInlet {
                name: "Water".into(),
                backend: FluidBackend::WaterTable,
                mass_flow_kg_s: MassFlowKgS(0.0),
                state: FluidInput::Pt {
                    pressure_pa: PressurePa(101_325.0),
                    temperature_k: TemperatureK(293.15),
                },
            },
            air: AirInlet {
                backend: AirBackend::IdealMoistAir,
                pressure_pa: PressurePa(101_325.0),
                dry_bulb_k: TemperatureK(293.15),
                humidity: HumidityInput::RelativeHumidity(0.5),
                dry_air_mass_flow_kg_s: MassFlowKgS(0.0),
                volume_flow_m3_s: Some(0.0),
            },
            setup: Setup {
                model: if microchannel {
                    RatingModel::DryMicrochannel
                } else {
                    RatingModel::DrySinglePhase
                },
                airside_model: AirsideModel::Prescribed,
                segments_per_leg: 16,
                air_film_w_m2k: 0.0,
                air_fouling_m2k_w: 0.0,
                dehumidifying: false,
                wet_mass_transfer: None,
                bend_loss_k: 0.0,
                u_joint_loss_k: None,
                y_joint_loss_k: None,
                iteration_limit: 70,
                result_budget_mb: 128,
                applicability: Applicability::Extended,
            },
            circuit_layout: None,
            air_face_map: None,
            coil_shape: None,
            fan_system: None,
            cabinet: None,
            microchannel: microchannel.then(MicrochannelCore::blank),
            second_segment: None,
        }
    }

    pub fn illustrative() -> Self {
        Self {
            schema_version: SCHEMA_VERSION, name: "Dry hot-water coil".into(),
            notes: "Illustrative operating conditions and film coefficient. No experimental measurements.".into(),
            geometry: RoundTube::illustrative(),
            fluid: FluidInlet {
                name: "Water".into(), backend: FluidBackend::WaterTable, mass_flow_kg_s: MassFlowKgS(0.10),
                state: FluidInput::Pt { pressure_pa: PressurePa(300_000.0), temperature_k: TemperatureK::from_celsius(60.0) },
            },
            air: AirInlet {
                backend: AirBackend::IdealMoistAir, pressure_pa: PressurePa(101_325.0),
                dry_bulb_k: TemperatureK::from_celsius(22.0), humidity: HumidityInput::RelativeHumidity(0.40),
                dry_air_mass_flow_kg_s: MassFlowKgS(0.24),
                volume_flow_m3_s: None,
            },
            setup: Setup { model: RatingModel::DrySinglePhase, airside_model: AirsideModel::Prescribed, segments_per_leg: 16, air_film_w_m2k: 42.0, air_fouling_m2k_w: 0.0, dehumidifying: false, wet_mass_transfer: None,
                bend_loss_k: 0.65, u_joint_loss_k: None, y_joint_loss_k: None, iteration_limit: 70, result_budget_mb: 128, applicability: Applicability::Extended },
            circuit_layout: None,
            air_face_map: None,
            coil_shape: None,
            fan_system: None,
            cabinet: None,
            microchannel: None,
            second_segment: None,
        }
    }

    pub fn illustrative_condensation() -> Self {
        let mut project = Self::illustrative();
        project.name = "Dry R134a condensing section".into();
        project.notes = "Illustrative condensing section and specified air film and bend losses. No experimental measurements.".into();
        project.geometry.finned_length_m.0 = 0.45;
        project.fluid = FluidInlet {
            name: "R134a".into(),
            backend: FluidBackend::R134aSaturationTable,
            mass_flow_kg_s: MassFlowKgS(0.020),
            state: FluidInput::Pq {
                pressure_pa: PressurePa(1_020_000.0),
                molar_quality: 0.90,
            },
        };
        project.setup.model = RatingModel::DryR134aCondensation;
        project
    }

    pub fn illustrative_condenser() -> Self {
        let mut project = Self::illustrative_condensation();
        project.name = "Dry R134a condenser".into();
        project.notes = "Illustrative three-zone path with prescribed air film and bend losses. No experimental measurements.".into();
        project.geometry.finned_length_m = LengthM(1.10);
        project.fluid.backend = FluidBackend::R134aCondenserTable;
        project.fluid.state = FluidInput::Pt {
            pressure_pa: PressurePa(1_020_000.0),
            temperature_k: TemperatureK::from_celsius(65.0),
        };
        project.air.dry_air_mass_flow_kg_s = MassFlowKgS(0.60);
        project.setup.model = RatingModel::DryR134aCondenser;
        project
    }

    pub fn illustrative_refrigerant_condenser(fluid: CondenserFluid) -> Self {
        let mut project = Self::illustrative_condenser();
        if fluid == CondenserFluid::R134a {
            return project;
        }
        project.setup.model = match fluid {
            CondenserFluid::R32 => RatingModel::DryR32Condenser,
            CondenserFluid::R410a => RatingModel::DryR410aCondenser,
            CondenserFluid::R134a => unreachable!(),
        };
        project.name = format!("Illustrative dry {} condenser", fluid.name());
        project.notes = "Illustrative phase-boundary rating with a prescribed air film and connector losses. No measured coil results.".into();
        project.fluid.name = fluid.name().into();
        project.fluid.backend = fluid.table_backend();
        project.fluid.state = FluidInput::Pt {
            pressure_pa: PressurePa(2_450_000.0),
            temperature_k: TemperatureK::from_celsius(60.0),
        };
        if fluid == CondenserFluid::R32 {
            project.geometry.finned_length_m = LengthM(1.6);
        }
        project.setup.bend_loss_k = 0.0;
        project
    }

    pub fn illustrative_predicted_condenser(fluid: CondenserFluid) -> Self {
        let mut project = Self::illustrative_refrigerant_condenser(fluid);
        project.name = format!(
            "Illustrative {} condenser with predicted airside performance",
            fluid.name()
        );
        project.notes = "Illustrative staggered plain-fin coil with the published dry Wang air film and core pressure closure.".into();
        project.geometry.arrangement = Arrangement::Staggered;
        if fluid == CondenserFluid::R410a {
            project.geometry.finned_length_m = LengthM(0.90);
        }
        project.setup.airside_model = AirsideModel::WangDry;
        project
    }

    pub fn illustrative_herringbone_airside(fluid: Option<CondenserFluid>) -> Self {
        let mut project =
            fluid.map_or_else(Self::illustrative, Self::illustrative_predicted_condenser);
        let fluid_name = fluid.map_or("hot water", CondenserFluid::name);
        project.name = format!("Illustrative dry herringbone {fluid_name} coil");
        project.notes = "Illustrative staggered herringbone-fin rating using published airside correlations. No measured coil results.".into();
        project.geometry.arrangement = Arrangement::Staggered;
        if matches!(fluid, Some(CondenserFluid::R134a | CondenserFluid::R410a)) {
            project.geometry.finned_length_m = LengthM(0.65);
        }
        project.geometry.longitudinal_pitch_m = LengthM(0.01905);
        project.geometry.outside_diameter_m = LengthM(0.00953);
        if let Some(fin) = &mut project.geometry.fin {
            fin.thickness_m = LengthM(0.000115);
            fin.herringbone = Some(Herringbone::illustrative());
        }
        project.setup.airside_model = AirsideModel::WangHerringboneDry;
        project
    }

    pub fn illustrative_condenser_fan(fluid: CondenserFluid, herringbone: bool) -> Self {
        let mut project = if herringbone {
            Self::illustrative_herringbone_airside(Some(fluid))
        } else {
            Self::illustrative_predicted_condenser(fluid)
        };
        let fins = if herringbone {
            "herringbone"
        } else {
            "plain fin"
        };
        project.name = format!("Illustrative {} condenser with fan · {fins}", fluid.name());
        project.notes = "Illustrative fixed-speed fan and dry condenser rating. The fan pressure inputs and external resistance are analytical verification loads.".into();
        let (low_flow_rise, high_flow_rise) = match (fluid, herringbone) {
            (CondenserFluid::R32, false) => (61.0, 8.0),
            (CondenserFluid::R32, true) => {
                project.geometry.finned_length_m = LengthM(1.52);
                (73.0, 11.0)
            }
            (CondenserFluid::R134a, false) => (82.0, 15.0),
            (CondenserFluid::R410a, false) => (94.0, 27.0),
            (CondenserFluid::R134a | CondenserFluid::R410a, true) => (172.0, 84.0),
        };
        project.fan_system = Some(FanSystem {
            source: "Illustrative piecewise-linear fan pressure input at fixed speed. No measured fan data.".into(),
            reference_air_density_kg_m3: 1.2,
            points: vec![
                FanPoint { volume_flow_m3_s: 0.40, pressure_rise_pa: low_flow_rise, shaft_power_w: None },
                FanPoint { volume_flow_m3_s: 0.62, pressure_rise_pa: high_flow_rise, shaft_power_w: None },
            ],
            pressure_basis: FanPressure::Total,
            speed_rpm: None,
            other_speeds: Vec::new(),
            external_resistance_pa_s2_m6: 70.0,
            flow_window: Some(FanFlowWindow { minimum_m3_s: 0.49, maximum_m3_s: 0.53 }),
        });
        project
    }

    pub fn illustrative_low_flow_condenser() -> Self {
        let mut project = Self::illustrative_condenser();
        project.name = "Illustrative dry low-flow R134a condenser".into();
        project.notes = "Illustrative small-tube low-flow path with a prescribed air film. No measured coil results.".into();
        project.geometry.rows = 1;
        project.geometry.tubes_per_row = 4;
        project.geometry.finned_length_m = LengthM(0.47);
        project.geometry.inside_diameter_m = LengthM(0.0058);
        project.geometry.outside_diameter_m = LengthM(0.00635);
        project.fluid.mass_flow_kg_s =
            MassFlowKgS(42.0 * std::f64::consts::PI * (0.0058_f64 / 2.0).powi(2));
        project.fluid.state = FluidInput::Pt {
            pressure_pa: PressurePa(1_016_600.0),
            temperature_k: TemperatureK::from_celsius(50.0),
        };
        project.air.dry_air_mass_flow_kg_s = MassFlowKgS(0.06);
        project.setup.model = RatingModel::DryR134aLowFlowCondenser;
        project.setup.bend_loss_k = 0.0;
        project
    }

    pub fn illustrative_stratified_condenser() -> Self {
        let mut project = Self::illustrative_low_flow_condenser();
        project.name = "Illustrative dry stratified R134a condenser".into();
        project.notes =
            "Illustrative in-dome crossing from Shah Regime II to III with a prescribed air film."
                .into();
        project.geometry.finned_length_m = LengthM(0.47);
        project.geometry.inside_diameter_m = LengthM(0.00838);
        project.geometry.outside_diameter_m = LengthM(0.00952);
        project.fluid.mass_flow_kg_s =
            MassFlowKgS(54.8 * std::f64::consts::PI * (0.00838_f64 / 2.0).powi(2));
        project.fluid.state = FluidInput::Pq {
            pressure_pa: PressurePa(1_016_600.0),
            molar_quality: 0.80,
        };
        project.air.dry_air_mass_flow_kg_s = MassFlowKgS(0.10);
        project.setup.model = RatingModel::DryR134aStratifiedCondenser;
        project
    }

    pub fn illustrative_evaporation() -> Self {
        let mut project = Self::illustrative_condensation();
        project.name = "Dry R134a evaporating section".into();
        project.notes = "Illustrative saturated boiling with specified air film and bend losses. No experimental measurements.".into();
        project.geometry.finned_length_m = LengthM(0.24);
        project.fluid.state = FluidInput::Pq {
            pressure_pa: PressurePa(455_000.0),
            molar_quality: 0.16,
        };
        project.air.dry_bulb_k = TemperatureK::from_celsius(31.0);
        project.air.humidity = HumidityInput::RelativeHumidity(0.20);
        project.setup.model = RatingModel::DryR134aEvaporation;
        project
    }

    /// An illustrative small-bore boiling section. In wet mode it uses plain fins
    /// with both dry and wet area at the chosen inlet humidity.
    pub fn illustrative_boiling(fluid: CondenserFluid, wet: bool) -> Self {
        let mut project = Self::illustrative_evaporation();
        if fluid == CondenserFluid::R134a {
            if wet {
                project.name = "R134a boiling with dehumidification".into();
                project.setup.dehumidifying = true;
                project.air.humidity = HumidityInput::RelativeHumidity(0.40);
            }
            return project;
        }
        project.name = if wet {
            format!("{} partly wet boiling section", fluid.name())
        } else {
            format!("{} dry boiling section", fluid.name())
        };
        project.notes = "Illustrative smooth round-tube section with a specified air film. No experimental measurements.".into();
        let bore = 0.006;
        project.geometry.inside_diameter_m = LengthM(bore);
        project.geometry.outside_diameter_m = LengthM(0.008);
        project.geometry.finned_length_m = LengthM(0.6);
        project.geometry.rows = 1;
        project.geometry.tubes_per_row = 1;
        if !wet {
            project.geometry.fin = None;
        }
        project.fluid.name = fluid.name().into();
        project.fluid.backend = FluidBackend::CoolProp;
        project.fluid.mass_flow_kg_s =
            MassFlowKgS(350.0 * std::f64::consts::PI * bore * bore / 4.0);
        project.fluid.state = FluidInput::Pq {
            pressure_pa: PressurePa(1_055_000.0),
            molar_quality: 0.20,
        };
        project.air.dry_bulb_k = TemperatureK::from_celsius(28.0);
        project.air.humidity = HumidityInput::RelativeHumidity(if wet { 0.40 } else { 0.15 });
        project.air.dry_air_mass_flow_kg_s = MassFlowKgS(0.08);
        project.setup.air_film_w_m2k = if wet { 35.0 } else { 250.0 };
        project.setup.dehumidifying = wet;
        project.setup.model = match fluid {
            CondenserFluid::R32 => RatingModel::DryR32Evaporation,
            CondenserFluid::R410a => RatingModel::DryR410aEvaporation,
            CondenserFluid::R134a => RatingModel::DryR134aEvaporation,
        };
        project
    }

    pub fn illustrative_evaporator() -> Self {
        let mut project = Self::illustrative_evaporation();
        project.name = "Dry R134a evaporator through superheat".into();
        project.notes = "Illustrative high-quality inlet, dryout, mist and superheat. No experimental measurements.".into();
        project.geometry.inside_diameter_m = LengthM(0.01384);
        project.geometry.outside_diameter_m = LengthM(0.01588);
        project.geometry.finned_length_m = LengthM(0.42);
        project.geometry.transverse_pitch_m = LengthM(0.032);
        project.geometry.longitudinal_pitch_m = LengthM(0.028);
        project.fluid.backend = FluidBackend::R134aEvaporatorTable;
        project.fluid.mass_flow_kg_s = MassFlowKgS(0.060);
        project.fluid.state = FluidInput::Pq {
            pressure_pa: PressurePa(590_000.0),
            molar_quality: 0.65,
        };
        project.air.dry_bulb_k = TemperatureK::from_celsius(44.0);
        project.air.humidity = HumidityInput::RelativeHumidity(0.13);
        project.air.dry_air_mass_flow_kg_s = MassFlowKgS(1.60);
        project.setup.air_film_w_m2k = 65.0;
        project.setup.model = RatingModel::DryR134aEvaporator;
        project
    }

    pub fn illustrative_full_evaporator(fluid: CondenserFluid) -> Self {
        if fluid == CondenserFluid::R134a {
            return Self::illustrative_evaporator();
        }
        let mut project = Self::illustrative_boiling(fluid, false);
        project.name = format!("{} evaporator through superheat", fluid.name());
        project.notes = "Illustrative straight round tube from subcooled inlet through superheat with a specified air film. No experimental measurements.".into();
        project.setup.model = match fluid {
            CondenserFluid::R32 => RatingModel::R32Evaporator,
            CondenserFluid::R410a => RatingModel::R410aEvaporator,
            CondenserFluid::R134a => RatingModel::DryR134aEvaporator,
        };
        project.setup.segments_per_leg = 40;
        project.geometry.finned_length_m = LengthM(if fluid == CondenserFluid::R32 {
            16.0
        } else {
            14.0
        });
        project.fluid.mass_flow_kg_s =
            MassFlowKgS(250.0 * std::f64::consts::PI * 0.006_f64.powi(2) / 4.0);
        project.fluid.state = FluidInput::Pt {
            pressure_pa: PressurePa(1_180_000.0),
            temperature_k: TemperatureK::from_celsius(8.0),
        };
        project.air.dry_bulb_k = TemperatureK::from_celsius(40.0);
        project.air.humidity = HumidityInput::RelativeHumidity(0.12);
        project.air.dry_air_mass_flow_kg_s = MassFlowKgS(0.8);
        project.setup.air_film_w_m2k = 275.0;
        project
    }

    pub fn illustrative_wet_chilled_water() -> Self {
        let mut project = Self::illustrative();
        project.name = "Partly wet bare-tube chilled-water coil".into();
        project.notes = "Illustrative cooling and dehumidification with prescribed air film. No experimental measurements.".into();
        project.geometry.fin = None;
        project.geometry.finned_length_m = LengthM(0.85);
        project.fluid.mass_flow_kg_s = MassFlowKgS(0.06);
        project.fluid.state = FluidInput::Pt {
            pressure_pa: PressurePa(380_000.0),
            temperature_k: TemperatureK::from_celsius(7.0),
        };
        project.air.dry_bulb_k = TemperatureK::from_celsius(27.0);
        project.air.humidity = HumidityInput::RelativeHumidity(0.32);
        project.air.dry_air_mass_flow_kg_s = MassFlowKgS(0.16);
        project.setup.air_film_w_m2k = 60.0;
        project.setup.model = RatingModel::WetChilledWater;
        project
    }

    pub fn illustrative_wet_plate_fin() -> Self {
        let mut project = Self::illustrative_wet_chilled_water();
        project.name = "Partly wet plate-fin chilled-water coil".into();
        project.notes = "Illustrative plain plate-fin cooling and dehumidification with prescribed air film. No experimental measurements.".into();
        project.geometry = RoundTube::illustrative();
        project.geometry.finned_length_m = LengthM(0.48);
        project.fluid.mass_flow_kg_s = MassFlowKgS(0.08);
        project.fluid.state = FluidInput::Pt {
            pressure_pa: PressurePa(420_000.0),
            temperature_k: TemperatureK::from_celsius(7.0),
        };
        project.air.humidity = HumidityInput::RelativeHumidity(0.52);
        project.air.dry_air_mass_flow_kg_s = MassFlowKgS(0.23);
        project.setup.air_film_w_m2k = 52.0;
        project
    }

    pub fn illustrative_predicted_airside(wet: bool) -> Self {
        let mut project = if wet {
            Self::illustrative_wet_plate_fin()
        } else {
            Self::illustrative()
        };
        project.name = if wet {
            "Fully wet plain-fin coil with predicted airside performance"
        } else {
            "Dry plain-fin coil with predicted airside performance"
        }
        .into();
        project.notes =
            "Illustrative rating. Operating inputs are not a measured coil dataset.".into();
        project.geometry.arrangement = Arrangement::Staggered;
        project.geometry.rows = 4;
        project.geometry.tubes_per_row = 6;
        project.geometry.finned_length_m = LengthM(0.48);
        project.geometry.outside_diameter_m = LengthM(0.00997);
        project.geometry.inside_diameter_m = LengthM(0.009298);
        let fin = project.geometry.fin.as_mut().expect("plate-fin example");
        fin.pitch_m = LengthM(0.00203);
        fin.thickness_m = LengthM(0.00013);
        project.air.dry_air_mass_flow_kg_s = MassFlowKgS(0.19);
        project.setup.airside_model = if wet {
            project.fluid.mass_flow_kg_s = MassFlowKgS(0.108);
            project.air.humidity = HumidityInput::RelativeHumidity(0.90);
            AirsideModel::WangWet
        } else {
            AirsideModel::WangDry
        };
        project
    }

    pub fn illustrative_partly_wet_airside() -> Self {
        let mut project = Self::illustrative_predicted_airside(true);
        project.name = "Illustrative partly wet staggered chilled-water coil".into();
        project.notes = "Illustrative rating with published partly wet heat and mass transfer correlations. Geometry and inputs do not represent a measured coil.".into();
        project.air.humidity = HumidityInput::RelativeHumidity(0.50);
        project.setup.airside_model = AirsideModel::PirompugdPartlyWet;
        project
    }

    pub fn validate_schema(&self) -> Result<()> {
        if self.schema_version != SCHEMA_VERSION {
            return Err(Error::Input(format!(
                "project schema {} is unsupported",
                self.schema_version
            )));
        }
        Ok(())
    }

    fn validate_inputs(&self) -> Result<()> {
        self.validate_schema()?;
        if self.name.trim().is_empty() || self.fluid.name.trim().is_empty() {
            return Err(Error::Input("project and fluid names are required".into()));
        }
        self.fluid.state.validate()?;
        positive("fluid mass flow", self.fluid.mass_flow_kg_s.0)?;
        positive("air absolute pressure", self.air.pressure_pa.0)?;
        positive("inlet dry bulb", self.air.dry_bulb_k.0)?;
        // A fan curve sets the airflow, so the stored one is not used.
        if self.fan_system.is_none() {
            match self.air.volume_flow_m3_s {
                // The rating derives the dry-air mass flow from the inlet state.
                Some(volume) => positive("inlet air volume flow", volume)?,
                None => positive("dry-air mass flow", self.air.dry_air_mass_flow_kg_s.0)?,
            }
        }
        validate_humidity(self.air.dry_bulb_k, self.air.humidity)?;
        self.validate_rows()?;
        if let Some(layout) = &self.circuit_layout {
            layout.validate(&self.geometry)?;
        }
        // A flat-tube core ignores the round-tube circuits and their headers.
        if let Some(headers) = &self.geometry.headers
            && !self.setup.model.is_microchannel()
        {
            if self.circuit_layout.is_none() {
                return Err(Error::Input(
                    "inlet and outlet headers feed the circuits of a circuit layout. Generate or draw the circuits first".into(),
                ));
            }
            headers.validate()?;
        }
        if let Some(map) = &self.air_face_map {
            map.validate(self.air.dry_bulb_k, self.air.humidity)?;
        }
        if let Some(shape) = &self.coil_shape {
            let (length, depth) = self.face_extent()?;
            positive("finned length", length)?;
            positive("core depth", depth)?;
            shape.validate(length, depth)?;
        }
        if let Some(system) = &self.fan_system {
            system.validate()?;
        }
        self.validate_segments()?;
        if let Some(cabinet) = &self.cabinet {
            if self.air_face_map.is_some() {
                return Err(Error::Input(
                    "remove the entered face map or the cabinet: the cabinet airflow sets the air over the face".into(),
                ));
            }
            cabinet.validate(self.coil_size()?)?;
        }
        if self.setup.airside_model.is_prescribed() {
            positive("specified air film coefficient", self.setup.air_film_w_m2k)?;
        } else {
            nonnegative("air film coefficient", self.setup.air_film_w_m2k)?;
        }
        nonnegative("air fouling resistance", self.setup.air_fouling_m2k_w)?;
        let wet_louver = self.setup.airside_model == AirsideModel::KimBullardLouverWet;
        if wet_louver
            && (!self.setup.dehumidifying
                || self.setup.model.microchannel_evaporator_fluid().is_none())
        {
            return Err(Error::Unsupported(
                "Fully wet louvers require a dehumidifying microchannel evaporator.".into(),
            ));
        }
        // A dry correlation on a wetted surface sets only the sensible film,
        // as in the Threlkeld and AHRI 410 wet-coil methods.
        let sensible_estimate = matches!(
            self.setup.airside_model,
            AirsideModel::WangDry
                | AirsideModel::WangLouverDry
                | AirsideModel::NasutaSlitDry
                | AirsideModel::WangSlitDry
                | AirsideModel::FinChannel
                | AirsideModel::KimBullardLouverDry
                | AirsideModel::ChangWangLouverDry
        );
        if self.setup.dehumidifying
            && (!self.supports_dehumidifying(self.setup.model)
                || !(self.setup.airside_model.is_prescribed() || wet_louver || sensible_estimate)
                || self.air.backend != AirBackend::IdealMoistAir
                || (!self.setup.model.is_microchannel()
                    && self
                        .geometry
                        .fin
                        .as_ref()
                        .is_some_and(|fin| fin.herringbone.is_some()))
                || self.setup.air_fouling_m2k_w != 0.0
                    && (self.setup.model.is_microchannel() || self.geometry.fin.is_some()))
        {
            return Err(Error::Unsupported("Dehumidifying refrigerant ratings require ideal humid air and a compatible clean surface and airside model.".into()));
        }
        if self.setup.dehumidifying && self.setup.model.is_microchannel() && !wet_louver {
            let wet = self.active_microchannel()?.wet_airside.as_ref().ok_or_else(|| {
                Error::Input("Enter the effective wet mass coefficient and source for the microchannel airside.".into())
            })?;
            positive(
                "effective microchannel wet mass coefficient",
                wet.mass_film_kg_m2s,
            )?;
            if wet.source.trim().is_empty() || self.setup.wet_mass_transfer.is_some() {
                return Err(Error::Input("A wet microchannel requires a source for the effective mass coefficient and uses that coefficient without an additional Lewis factor.".into()));
            }
        }
        if let Some(input) = &self.setup.wet_mass_transfer {
            positive("wet Lewis factor", input.lewis_factor)?;
            if input.source.trim().is_empty() {
                return Err(Error::Input(
                    "a source for the wet Lewis factor is required".into(),
                ));
            }
            if !(self.setup.model == RatingModel::WetChilledWater || self.setup.dehumidifying)
                || !self.setup.airside_model.is_prescribed()
            {
                return Err(Error::Unsupported("A sourced Lewis factor requires a dehumidifying rating with a prescribed air film.".into()));
            }
        }
        nonnegative("hairpin bend loss coefficient", self.setup.bend_loss_k)?;
        nonnegative("U-joint loss coefficient", self.setup.u_joint_k())?;
        nonnegative("Y-joint loss coefficient", self.setup.y_joint_k())?;
        if self.setup.segments_per_leg == 0
            || self.setup.iteration_limit == 0
            || self.setup.result_budget_mb == 0
        {
            return Err(Error::Input(
                "segments, iteration limit and result memory budget must all be nonzero".into(),
            ));
        }
        Ok(())
    }

    pub fn validate(&self) -> Result<RoundDerived> {
        self.validate_inputs()?;
        if self.setup.model.is_microchannel() {
            return Err(Error::Unsupported(
                "active project uses rectangular microchannel geometry".into(),
            ));
        }
        self.derive_geometry()
    }

    pub fn validate_project(&self) -> Result<RatedGeometry> {
        if self.setup.model.is_microchannel() {
            self.validate_inputs()?;
            Ok(RatedGeometry::Microchannel(
                self.active_microchannel()?.derive()?,
            ))
        } else {
            self.validate().map(RatedGeometry::Round)
        }
    }

    pub fn validate_run(&self) -> Result<RatedGeometry> {
        // In a cabinet the airflow calculation finds the fan operating point.
        if self.fan_system.is_some() && self.cabinet.is_none() {
            let water_coil = self.fluid.name.eq_ignore_ascii_case("Water")
                && matches!(
                    self.setup.model,
                    RatingModel::DrySinglePhase | RatingModel::WetChilledWater
                );
            if self.nonuniform_air()
                || !(water_coil || self.setup.model.is_standard_condenser())
                || !self.predicts_air_pressure_loss()
            {
                return Err(Error::Unsupported(
                    "fan/system rating requires uniform inlet air (no face map or bend air flow factor), a supported water coil or complete dry condenser, and a matching predicted air film with its air pressure loss: clean fins with a Wang dry plain, herringbone, louvered (two or more rows) or slit film, a Nasuta dry slit film, or a Wang fully wet film".into(),
                ));
            }
        }
        if !self.setup.model.is_microchannel() {
            return self.validate_rating().map(RatedGeometry::Round);
        }
        let geometry = self.validate_project()?;
        if let Some(fluid) = self.setup.model.microchannel_phase_fluid() {
            let core = self.active_microchannel()?;
            let full = self.setup.model.resolves_microchannel_phase_interfaces();
            if !self.fluid.name.eq_ignore_ascii_case(fluid.name())
                || !(matches!(
                    self.fluid.state,
                    FluidInput::Pq { .. } | FluidInput::Ph { .. }
                ) || (full && matches!(self.fluid.state, FluidInput::Pt { .. })))
                || (self.fluid.backend != FluidBackend::CoolProp
                    && (self.fluid.backend != fluid.table_backend()
                        || self.setup.model.microchannel_evaporator_fluid().is_some()))
            {
                return Err(Error::Unsupported("Select the matching refrigerant and a supported inlet pair. Use native CoolProp for boiling. For condensation, use native CoolProp or the matching condenser table.".into()));
            }
            if core.distributed_headers.is_some()
                || core
                    .passes
                    .iter()
                    .flat_map(|pass| &pass.tubes)
                    .any(|tube| tube.entry_loss_k != 0.0)
            {
                return Err(Error::Unsupported("Refrigerant microchannel ratings require ideal mixing headers and zero specified connector losses.".into()));
            }
        }
        let water = self.fluid.name.eq_ignore_ascii_case("Water")
            && matches!(
                self.fluid.backend,
                FluidBackend::WaterTable | FluidBackend::CoolProp
            );
        let refrigerant = [
            CondenserFluid::R134a,
            CondenserFluid::R32,
            CondenserFluid::R410a,
        ]
        .into_iter()
        .any(|fluid| {
            self.fluid.name.eq_ignore_ascii_case(fluid.name())
                && (self.fluid.backend == fluid.table_backend()
                    || self.fluid.backend == FluidBackend::CoolProp)
        });
        if self.setup.model.microchannel_phase_fluid().is_none()
            && (!(water || refrigerant)
                || matches!(self.fluid.state, FluidInput::Pq { .. })
                || (refrigerant
                    && self.fluid.backend != FluidBackend::CoolProp
                    && matches!(self.fluid.state, FluidInput::Ps { .. })))
        {
            return Err(Error::Unsupported("Microchannel rating requires liquid water or subcooled R134a, R32 or R410A with a matching property provider.".into()));
        }
        let louver = self.active_microchannel()?.louver_fin.is_some();
        let matching_airside = match self.setup.airside_model {
            AirsideModel::Prescribed => true,
            AirsideModel::KimBullardLouverDry | AirsideModel::KimBullardLouverWet => {
                louver && self.setup.air_fouling_m2k_w == 0.0
            }
            // A film only, so the fouling is simply in series with it.
            AirsideModel::ChangWangLouverDry => louver,
            _ => false,
        };
        if !matching_airside || self.circuit_layout.is_some() {
            return Err(Error::Unsupported(
                "Microchannel rating requires a prescribed air film or a matching louver model and its own pass layout."
                    .into(),
            ));
        }
        Ok(geometry)
    }

    pub fn active_microchannel(&self) -> Result<&MicrochannelCore> {
        self.microchannel.as_ref().ok_or_else(|| {
            Error::Input("microchannel geometry and pass layout are required".into())
        })
    }

    pub fn derive_geometry(&self) -> Result<RoundDerived> {
        self.geometry.derive_airside(self.full_fin_collars())
    }

    /// What each tube row holds, from the air inlet.
    pub fn row_parts(&self) -> Result<Vec<RowPart>> {
        self.geometry.row_parts_airside(self.full_fin_collars())
    }

    /// Whether the fin collars touch each other along the whole tube, so that
    /// the air sees their outside diameter.
    fn full_fin_collars(&self) -> bool {
        !self.setup.airside_model.is_prescribed() || self.staggered_prescribed()
    }

    fn staggered_prescribed(&self) -> bool {
        self.geometry.arrangement == Arrangement::Staggered
            && self.geometry.fin.is_some()
            && (matches!(
                self.setup.model,
                RatingModel::DrySinglePhase | RatingModel::WetChilledWater
            ) || self.setup.model.condenser_fluid().is_some()
                || self.setup.model.boiling_fluid().is_some()
                || self.setup.model.evaporator_fluid().is_some())
    }

    pub fn illustrative_balanced_circuits() -> Self {
        let mut project = Self::illustrative();
        project.name = "Parallel hot-water circuits with nonuniform inlet air".into();
        project.notes = "Illustrative parallel branches, inlet loss coefficient and air face map. No experimental measurements.".into();
        project.fluid.mass_flow_kg_s = MassFlowKgS(0.17);
        let mut layout =
            CircuitLayout::parallel(&project.geometry, 2).expect("illustrative geometry");
        layout.branches[1].inlet_loss_k = 12.0;
        project.circuit_layout = Some(layout);
        project.air_face_map = Some(AirFaceMap {
            x_tiles: 2,
            y_tiles: 2,
            tiles: [
                (0.55, 20.0, 0.40),
                (0.95, 25.0, 0.44),
                (1.40, 26.0, 0.34),
                (1.10, 22.0, 0.48),
            ]
            .into_iter()
            .map(|(mass_flux_weight, t, rh)| FaceTile {
                mass_flux_weight,
                dry_bulb_k: Some(TemperatureK::from_celsius(t)),
                humidity: Some(HumidityInput::RelativeHumidity(rh)),
            })
            .collect(),
        });
        project
    }

    pub fn illustrative_microchannel() -> Self {
        let mut project = Self::illustrative();
        project.name = "Two-pass flat multiport liquid-water coil".into();
        project.notes = "Illustrative unfinned slab, prescribed air film and entry loss inputs. No experimental measurements.".into();
        project.microchannel = Some(MicrochannelCore::illustrative());
        project.setup.model = RatingModel::DryMicrochannel;
        project.setup.air_film_w_m2k = 30.0;
        project.setup.bend_loss_k = 0.0;
        project.fluid.mass_flow_kg_s = MassFlowKgS(0.011);
        project.air.dry_air_mass_flow_kg_s = MassFlowKgS(0.14);
        project
    }

    pub fn illustrative_louvered_microchannel() -> Self {
        let mut project = Self::illustrative_microchannel();
        project.name = "Illustrative dry louvered liquid-water microchannel".into();
        project.notes = "Illustrative two-pass coil using the published dry airside regressions. The model uses zero added entrance and exit loss coefficients at the core faces. No measured coil results.".into();
        if let Some(core) = &mut project.microchannel {
            core.transverse_pitch_m = LengthM(0.01015);
            core.tube.width_m = LengthM(0.020);
            core.tube.height_m = LengthM(0.002);
            core.tube.ports = 14;
            core.louver_fin = Some(LouverFin::illustrative());
        }
        project.fluid.mass_flow_kg_s = MassFlowKgS(0.014);
        project.setup.airside_model = AirsideModel::KimBullardLouverDry;
        project
    }

    pub fn illustrative_condensing_microchannel(fluid: CondenserFluid) -> Self {
        let mut project = Self::illustrative_louvered_microchannel();
        project.setup.model = match fluid {
            CondenserFluid::R32 => RatingModel::R32MicrochannelCondensingSection,
            CondenserFluid::R410a => RatingModel::R410aMicrochannelCondensingSection,
            CondenserFluid::R134a => return project,
        };
        project.name = format!("{} saturated louvered microchannel condenser", fluid.name());
        project.notes = "Illustrative horizontal single-pass slab with a specified air film. No experimental measurements.".into();
        project.setup.airside_model = AirsideModel::Prescribed;
        let core = project.microchannel.as_mut().expect("illustrative slab");
        core.tube.length_m = LengthM(0.25);
        core.tube.port_width_m = LengthM(0.001);
        core.tube.port_height_m = LengthM(0.00075);
        core.generate_passes(2, 1)
            .expect("illustrative single-pass layout");
        for tube in &mut core.passes[0].tubes {
            tube.entry_loss_k = 0.0;
        }
        let port_area = core.tube.port_width_m.0 * core.tube.port_height_m.0;
        project.fluid = FluidInlet {
            name: fluid.name().into(),
            backend: fluid.table_backend(),
            mass_flow_kg_s: MassFlowKgS(
                250.0 * port_area * f64::from(core.tube.ports * core.tube_count),
            ),
            state: FluidInput::Pq {
                pressure_pa: PressurePa(2_500_000.0),
                molar_quality: 0.70,
            },
        };
        project
    }

    pub fn illustrative_boiling_microchannel(fluid: CondenserFluid) -> Self {
        let mut project = Self::illustrative_condensing_microchannel(fluid);
        project.setup.model = match fluid {
            CondenserFluid::R32 => RatingModel::R32MicrochannelBoilingSection,
            CondenserFluid::R410a => RatingModel::R410aMicrochannelBoilingSection,
            CondenserFluid::R134a => return project,
        };
        project.name = format!(
            "{} saturated louvered microchannel evaporator",
            fluid.name()
        );
        project.setup.air_film_w_m2k = 65.0;
        project.fluid.backend = FluidBackend::CoolProp;
        project.fluid.state = FluidInput::Pq {
            pressure_pa: PressurePa(1_055_000.0),
            molar_quality: 0.20,
        };
        project.air.dry_bulb_k = TemperatureK::from_celsius(36.0);
        project.air.humidity = HumidityInput::RelativeHumidity(0.12);
        project
    }

    pub fn illustrative_distributed_headers() -> Self {
        let mut project = Self::illustrative_louvered_microchannel();
        project.name =
            "Illustrative dry louvered water microchannel with distributed headers".into();
        project.notes = "Illustrative horizontal opposite-end headers with smooth bores and zero added junction run and tube-entry losses. No measured coil results.".into();
        let core = project
            .microchannel
            .as_mut()
            .expect("illustrative flat core");
        core.generate_passes(core.tube_count, 1)
            .expect("valid illustrative single-pass layout");
        for tube in core.passes.iter_mut().flat_map(|pass| &mut pass.tubes) {
            tube.entry_loss_k = 0.0;
        }
        core.distributed_headers = Some(DistributedHeaders::illustrative());
        project.fluid.mass_flow_kg_s = MassFlowKgS(0.022);
        project
    }

    pub fn illustrative_same_end_headers() -> Self {
        let mut project = Self::illustrative_distributed_headers();
        project.name = "Illustrative dry louvered water microchannel with same-end headers".into();
        project.notes = "Illustrative horizontal headers with feed and discharge at tube 1, smooth bores and zero added junction run and tube-entry losses.".into();
        let headers = project
            .microchannel
            .as_mut()
            .and_then(|core| core.distributed_headers.as_mut())
            .expect("illustrative distributed headers");
        headers.layout = HeaderLayout::SameEnd;
        project
    }

    /// Whether `model` can condense water from the air in this coil. The plain
    /// R134a evaporator has only been built for a dry surface.
    pub fn supports_dehumidifying(&self, model: RatingModel) -> bool {
        model.supports_dehumidifying_refrigerant()
            || (model == RatingModel::DryR134aEvaporator && self.geometry.grooves.is_some())
    }

    /// Validate geometry and model-specific inputs for the rating engine.
    pub fn validate_rating(&self) -> Result<RoundDerived> {
        let derived = self.validate()?;
        self.validate_row_rating()?;
        if self.geometry.grooves.is_some() {
            let model = self.setup.model;
            if model == RatingModel::DryR134aCondensation
                || model.boiling_fluid().is_some()
                || model.is_low_flow_condenser()
                || model == RatingModel::DryR134aStratifiedCondenser
            {
                return Err(Error::Unsupported(format!(
                    "{} is a plain-tube model. Inner-grooved tubes use the complete condenser and evaporator models",
                    model.label()
                )));
            }
            if model == RatingModel::DryR134aEvaporator
                && self.fluid.backend != FluidBackend::CoolProp
            {
                return Err(Error::Unsupported(
                    "the R134a evaporator with inner-grooved tubes requires native CoolProp properties"
                        .into(),
                ));
            }
        }
        if matches!(
            self.setup.airside_model,
            AirsideModel::KimBullardLouverDry | AirsideModel::ChangWangLouverDry
        ) {
            return Err(Error::Unsupported(
                "dry louvered airside prediction requires a flat multiport core".into(),
            ));
        }

        let predicted = !self.setup.airside_model.is_prescribed();
        if let Some(fin) = self
            .geometry
            .fin
            .as_ref()
            .and_then(|fin| fin.enhanced.as_ref())
        {
            if predicted {
                return Err(Error::Unsupported(
                    "Louvered and bridge plate fins require a characterized air film.".into(),
                ));
            }
            if !(fin.efficiency > 0.0 && fin.efficiency <= 1.0) || fin.source.trim().is_empty() {
                return Err(Error::Input("Enter fin efficiency above zero and at most one and identify the source of the airside characterization.".into()));
            }
            if self.setup.dehumidifying || self.setup.model == RatingModel::WetChilledWater {
                let mass_film = fin.wet_mass_film_kg_m2s.ok_or_else(|| {
                    Error::Input(
                        "Enter the characterized wet mass coefficient for the enhanced fin pack."
                            .into(),
                    )
                })?;
                positive("effective wet mass coefficient", mass_film)?;
                if self.setup.wet_mass_transfer.is_some() {
                    return Err(Error::Input("Use either the enhanced-fin wet mass coefficient or a sourced Lewis factor.".into()));
                }
            }
        }
        let louver_model = self.setup.airside_model == AirsideModel::WangLouverDry;
        let fin = self.geometry.fin.as_ref();
        if louver_model && !fin.is_some_and(|fin| fin.louver.is_some()) {
            return Err(Error::Unsupported(
                "the Wang louvered-fin model requires louvered plate fins".into(),
            ));
        }
        let slit_model = matches!(
            self.setup.airside_model,
            AirsideModel::NasutaSlitDry | AirsideModel::WangSlitDry
        );
        let slits = fin.and_then(|fin| fin.slit);
        if slit_model && slits.is_none() {
            return Err(Error::Unsupported(
                "the slit-fin model requires slit plate fins".into(),
            ));
        }
        if self.setup.airside_model == AirsideModel::WangSlitDry
            && slits.is_some_and(|slits| slits.width_m.is_none())
        {
            return Err(Error::Input(
                "enter the slit width along the airflow, which the Wang slit-fin model needs"
                    .into(),
            ));
        }
        if predicted && !louver_model && !slit_model && fin.is_some_and(|fin| fin.is_interrupted())
        {
            return Err(Error::Unsupported(
                "Louvered and slit plate fins need their own correlation or a specified air film. No plain or herringbone correlation applies to them.".into(),
            ));
        }
        let herringbone = self.setup.airside_model == AirsideModel::WangHerringboneDry;
        let has_herringbone = self
            .geometry
            .fin
            .as_ref()
            .is_some_and(|fin| fin.herringbone.is_some());
        if (herringbone && !has_herringbone)
            || (has_herringbone
                && !herringbone
                && (predicted || self.setup.model == RatingModel::WetChilledWater))
        {
            return Err(Error::Unsupported(
                "herringbone geometry requires the dry Wang herringbone model, which also requires herringbone geometry".into(),
            ));
        }
        if self.circuit_layout.is_some() && self.setup.model == RatingModel::DryR134aCondensation {
            return Err(Error::Unsupported(
                "the saturated R134a condensation section follows one serial path. Use the complete condenser model for parallel circuits".into(),
            ));
        }
        if !predicted
            && self.geometry.arrangement != Arrangement::Inline
            && !self.staggered_prescribed()
        {
            return Err(Error::Unsupported(
                "A staggered prescribed-film rating requires a fin pack and a compatible single-phase, condenser, boiling section or chilled-water model.".into(),
            ));
        }
        if predicted
            && ((self.geometry.arrangement != Arrangement::Staggered
                && self.setup.airside_model != AirsideModel::FinChannel
                // One row has no stagger.
                && !(self.geometry.rows == 1
                    && matches!(
                        self.setup.airside_model,
                        AirsideModel::WangDry
                            | AirsideModel::WangLouverDry
                            | AirsideModel::NasutaSlitDry
                            | AirsideModel::WangSlitDry
                    )))
                || self.geometry.fin.is_none()
                || (self.setup.airside_model.requires_wet_rating()
                    && self.setup.model != RatingModel::WetChilledWater)
                || (self.setup.model == RatingModel::WetChilledWater
                    && !self.setup.airside_model.requires_wet_rating()
                    && !matches!(
                        self.setup.airside_model,
                        AirsideModel::WangDry
                            | AirsideModel::WangLouverDry
                            | AirsideModel::NasutaSlitDry
                            | AirsideModel::WangSlitDry
                            | AirsideModel::FinChannel
                    )))
        {
            return Err(Error::Unsupported(
                "predicted airside performance requires plate fins, a staggered tube bank for the Wang correlations, and a matching dry or wet rating model".into(),
            ));
        }
        match self.setup.model {
            RatingModel::WetChilledWater
                if !self.fluid.name.eq_ignore_ascii_case("Water")
                    || !matches!(
                        self.fluid.backend,
                        FluidBackend::WaterTable | FluidBackend::CoolProp
                    )
                    || matches!(self.fluid.state, FluidInput::Pq { .. })
                    || self.air.backend != AirBackend::IdealMoistAir =>
            {
                return Err(Error::Unsupported("wet chilled-water rating requires single-phase water and the ASHRAE ideal humid-air provider".into()));
            }
            RatingModel::WetChilledWater
                if self.geometry.fin.is_some() && self.setup.air_fouling_m2k_w != 0.0 =>
            {
                return Err(Error::Unsupported(
                    "wet plate-fin rating requires clean airside surfaces. Distributed fin fouling is unavailable".into(),
                ));
            }
            RatingModel::DrySinglePhase
                if matches!(self.fluid.state, FluidInput::Pq { .. })
                    || self.fluid.backend == FluidBackend::R134aSaturationTable =>
            {
                return Err(Error::Unsupported(
                    "the dry single-phase model requires a single-phase property source and inlet"
                        .into(),
                ));
            }
            RatingModel::DryR134aCondensation => {
                if !self.fluid.name.eq_ignore_ascii_case("R134a")
                    || self.fluid.backend == FluidBackend::WaterTable
                {
                    return Err(Error::Unsupported(
                        "dry condensation requires pure R134a and an R134a saturation provider"
                            .into(),
                    ));
                }
                if !matches!(self.fluid.state, FluidInput::Pq { molar_quality, .. } if (0.0..1.0).contains(&molar_quality) && molar_quality > 0.0)
                {
                    return Err(Error::Unsupported("dry condensation requires a pressure–quality inlet strictly inside the R134a saturation dome".into()));
                }
            }
            RatingModel::DryR134aEvaporation
                if !self.fluid.name.eq_ignore_ascii_case("R134a")
                    || !matches!(
                        self.fluid.backend,
                        FluidBackend::CoolProp | FluidBackend::R134aSaturationTable
                    )
                    || !matches!(
                        self.fluid.state,
                        FluidInput::Pq { .. } | FluidInput::Ph { .. }
                    ) =>
            {
                return Err(Error::Unsupported("dry evaporation requires pure R134a, a saturation provider, and a P–quality or P–H inlet in the supported two-phase range".into()));
            }
            RatingModel::DryR32Evaporation | RatingModel::DryR410aEvaporation
                if self.fluid.backend != FluidBackend::CoolProp
                    || !self.fluid.name.eq_ignore_ascii_case(
                        self.setup
                            .model
                            .boiling_fluid()
                            .expect("boiling mode")
                            .name(),
                    )
                    || !matches!(
                        self.fluid.state,
                        FluidInput::Pq { .. } | FluidInput::Ph { .. }
                    ) =>
            {
                return Err(Error::Unsupported("R32 and R410A boiling sections require the matching named CoolProp refrigerant and a pressure–quality or pressure–enthalpy inlet.".into()));
            }
            RatingModel::DryR134aEvaporator
                if !self.fluid.name.eq_ignore_ascii_case("R134a")
                    || !matches!(
                        self.fluid.backend,
                        FluidBackend::CoolProp | FluidBackend::R134aEvaporatorTable
                    )
                    || matches!(self.fluid.state, FluidInput::Ps { .. }) =>
            {
                return Err(Error::Unsupported("the dry evaporator requires pure R134a, an evaporator-capable provider, and a P–T, P–H or P–quality inlet".into()));
            }
            RatingModel::R32Evaporator | RatingModel::R410aEvaporator
                if self.fluid.backend != FluidBackend::CoolProp
                    || !self.fluid.name.eq_ignore_ascii_case(
                        self.setup
                            .model
                            .evaporator_fluid()
                            .expect("evaporator mode")
                            .name(),
                    )
                    || matches!(self.fluid.state, FluidInput::Ps { .. }) =>
            {
                return Err(Error::Unsupported("The evaporator requires the matching named CoolProp refrigerant and a pressure–temperature, pressure–enthalpy or pressure–quality inlet.".into()));
            }
            RatingModel::DryR134aStratifiedCondenser
                if !matches!(
                    self.fluid.state,
                    FluidInput::Pq { .. } | FluidInput::Ph { .. }
                ) || self.geometry.roughness_m.0 > 0.001 * self.geometry.inside_diameter_m.0 =>
            {
                return Err(Error::Unsupported("dry stratified R134a requires a P–quality or P–H inlet and relative roughness at most 0.001".into()));
            }
            _ => {}
        }
        if let Some(fluid) = self.setup.model.condenser_fluid()
            && (!self.fluid.name.eq_ignore_ascii_case(fluid.name())
                || (self.fluid.backend != FluidBackend::CoolProp
                    && self.fluid.backend != fluid.table_backend())
                || matches!(self.fluid.state, FluidInput::Ps { .. }))
        {
            return Err(Error::Unsupported(format!(
                "the dry {} condenser requires {}, its phase-resolved table or CoolProp, and a P–T, P–H or P–quality inlet",
                fluid.name(),
                fluid.name()
            )));
        }
        if matches!(
            self.setup.model,
            RatingModel::DryR32LowFlowCondenser | RatingModel::DryR410aLowFlowCondenser
        ) && self.geometry.roughness_m.0 > 0.001 * self.geometry.inside_diameter_m.0
        {
            return Err(Error::Unsupported(
                "Low-flow R32 and R410A condensers require relative roughness at most 0.001."
                    .into(),
            ));
        }
        Ok(derived)
    }
}

pub fn validate_humidity(dry_bulb: TemperatureK, humidity: HumidityInput) -> Result<()> {
    match humidity {
        HumidityInput::RelativeHumidity(value) => fraction("relative humidity", value),
        HumidityInput::HumidityRatio(value) => nonnegative("humidity ratio", value),
        HumidityInput::DewPointK(value) | HumidityInput::WetBulbK(value) => {
            positive("humidity input temperature", value.0)?;
            if value.0 > dry_bulb.0 {
                return Err(Error::Input(
                    "dew point or wet bulb exceeds dry bulb".into(),
                ));
            }
            Ok(())
        }
    }
}

pub fn finite(name: &str, value: f64) -> Result<()> {
    if value.is_finite() {
        Ok(())
    } else {
        Err(Error::Input(format!("{name} must be finite")))
    }
}

pub fn fraction(name: &str, value: f64) -> Result<()> {
    if (0.0..=1.0).contains(&value) {
        Ok(())
    } else {
        Err(Error::Input(format!("{name} must be between 0 and 1")))
    }
}
