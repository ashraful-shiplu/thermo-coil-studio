pub mod condensing_port;
pub mod dryout;
pub mod envelope;
pub mod grooved;

pub use envelope::{Envelope, Excursion, ExcursionLog, Limit};

use crate::model::{CondenserFluid, R134aSaturation, SaturatedPhase, SaturationEndpoints};
use crate::{Error, Result, nonnegative, positive};

/// Registry id of the plain-fin channel air film.
pub const FIN_CHANNEL_ID: &str = "stephan-plate-channel/1";
/// Envelope name of the plain-fin channel air film.
pub const FIN_CHANNEL: &str = "Stephan (1959) developing parallel-plate flow";
/// Registry id of the dry plate-fin efficiency.
pub const PLATE_FIN_ID: &str = "schmidt-plate-fin/1";

/// Mean Nusselt number for simultaneously developing laminar flow between
/// isothermal parallel plates, Stephan (1959) as restated by Shah and London
/// (1978), with `D_h = 2 s`. `x_star = L / (D_h Re Pr)`. The published
/// constant 7.55 rounds the fully developed value 7.541.
pub fn stephan_plate_nusselt(x_star: f64, prandtl: f64) -> Result<f64> {
    positive("plate-channel axial coordinate", x_star)?;
    positive("Prandtl number", prandtl)?;
    Ok(
        7.55 + 0.024 * x_star.powf(-1.14)
            / (1.0 + 0.0358 * prandtl.powf(0.17) * x_star.powf(-0.64)),
    )
}

#[derive(Debug, Clone, Copy)]
pub struct Correlation {
    pub id: &'static str,
    pub name: &'static str,
    pub authors: &'static str,
    pub year: u16,
    pub source: &'static str,
    pub applicability: &'static str,
    pub equation: &'static str,
    pub inputs: &'static str,
    pub output: &'static str,
}

pub const REGISTRY: &[Correlation] = &[
    Correlation {
        id: grooved::GROOVED_FRICTION_ID,
        name: "Jensen and Vlakancic inner-grooved tube single-phase friction",
        authors: "Michael K. Jensen and Alojz Vlakancic",
        year: 1999,
        source: "https://doi.org/10.1016/S0017-9310(98)00243-9",
        applicability: "Turbulent flow at Re 2000–80 000 in tubes with helical fins of 0.75–5 % of the inside diameter. The ratio to a smooth tube is held constant outside those Reynolds numbers.",
        equation: "Ratio of finned to smooth friction from the core-flow and swirl geometry, as restated by Meyer and Olivier (2011), Part I, Table 3, Eq. (14), on Churchill (1977) friction.",
        inputs: "Reynolds number on the groove-root diameter, groove height, count, helix angle and fin apex angle",
        output: "Darcy friction factor on the groove-root diameter",
    },
    Correlation {
        id: grooved::GROOVED_CONVECTION_ID,
        name: "Wang, Chiou and Lu inner-grooved tube single-phase convection",
        authors: "Chi-Chuan Wang, Chi-Bin Chiou and Ding-Chong Lu",
        year: 1996,
        source: "https://doi.org/10.1016/0142-727X(96)00048-3",
        applicability: "Water at Re 2500–40 000 in tubes of 6.46–8.96 mm inside diameter with 50–65 grooves 0.15–0.20 mm high at 17–25°. Refrigerant liquid and vapor extend it in Prandtl number.",
        equation: "Heat-momentum analogy, Eqs. (24)–(34), with Jensen and Vlakancic friction. Never below the plain tube of the same root diameter.",
        inputs: "Reynolds and Prandtl numbers, friction factor and groove geometry",
        output: "Nusselt number on the groove-root diameter and the wetted inside area",
    },
    Correlation {
        id: grooved::GROOVED_BOILING_ID,
        name: "Kedzierski and Lin inner-grooved tube boiling",
        authors: "Mark A. Kedzierski and Lingnan Lin",
        year: 2022,
        source: "https://doi.org/10.6028/NIST.TN.2224",
        applicability: "Flow boiling in micro-fin tubes of 2.1–12 mm inside diameter with 40–82 grooves, 48–859 kg/(m²·s) and reduced pressure 0.04–0.69.",
        equation: "Eq. (7) on the hydraulic diameter and wetted area, with Eq. (8) for the glide of a mixture.",
        inputs: "Liquid-only Reynolds and Prandtl numbers, reduced pressure, boiling number, Bond number, phase densities and vapor mass quality",
        output: "Local boiling film coefficient (W/(m²·K))",
    },
    Correlation {
        id: grooved::GROOVED_CONDENSATION_ID,
        name: "Kedzierski and Goncalves inner-grooved tube condensation",
        authors: "Mark A. Kedzierski and Joaquim M. Goncalves",
        year: 1999,
        source: "https://doi.org/10.1615/JEnhHeatTransf.v6.i2-4.90",
        applicability: "R32, R125, R410A and R134a in one 9.52 mm micro-fin tube, 8.91 mm inside diameter with 60 grooves, at 57–552 kg/(m²·s) and reduced pressure 0.22–0.62.",
        equation: "Eq. (11) on the hydraulic diameter and wetted area. It needs no wall temperature.",
        inputs: "Liquid-only Reynolds and Prandtl numbers, reduced pressure, phase densities and vapor mass quality",
        output: "Local condensation film coefficient (W/(m²·K))",
    },
    Correlation {
        id: grooved::GROOVED_TWO_PHASE_FRICTION_ID,
        name: "Choi, Kedzierski and Domanski inner-grooved tube two-phase friction",
        authors: "Jong Y. Choi, Mark A. Kedzierski and Piotr A. Domanski",
        year: 1999,
        source: "https://doi.org/10.6028/NIST.IR.6333",
        applicability: "Evaporation and condensation of refrigerants in micro-fin tubes of 4.3–8.4 mm hydraulic diameter at 85–791 kg/(m²·s).",
        equation: "Eqs. (15) and (16) with homogeneous specific volume and the phase-change number Δx h_fg / (L g).",
        inputs: "Phase densities, liquid viscosity, hydraulic diameter, mass flux, vapor mass quality and heat flux",
        output: "Frictional pressure gradient (Pa/m)",
    },
    Correlation {
        id: condensing_port::PORT_BOILING_ID,
        name: "Kim and Mudawar pre-dryout boiling and friction in rectangular ports",
        authors: "Sung-Min Kim and Issam Mudawar",
        year: 2013,
        source: "https://doi.org/10.1016/j.ijheatmasstransfer.2013.04.014",
        applicability: "Evaporating R32 and nominal R410A in smooth rectangular ports within the documented microchannel limits. The flow must stay saturated and below predicted dryout.",
        equation: "Quadratic superposition of nucleate and convective boiling, Part II (2013) Table 4. Friction uses the boiling correction of Kim and Mudawar (2013, IJHMT 58, doi:10.1016/j.ijheatmasstransfer.2012.11.045) with rectangular phase friction factors. Dryout incipience quality from Part I (doi:10.1016/j.ijheatmasstransfer.2013.04.016).",
        inputs: "Saturation properties, port dimensions, mass flux, vapor mass quality and internal heat flux",
        output: "Film coefficient, friction gradient and dryout incipience quality",
    },
    Correlation {
        id: condensing_port::JIGE_FRICTION_ID,
        name: "Jige, Inoue and Koyama rectangular-port condensation friction",
        authors: "Daisuke Jige, Norihiro Inoue and Shigeru Koyama",
        year: 2016,
        source: "https://doi.org/10.1016/j.ijrefrig.2016.03.020",
        applicability: "Local comparison for R32 and R410A in smooth horizontal rectangular ports near 0.85 mm.",
        equation: "Vapor-only multiplier with full-flow Fanning factors. Huang et al. (2024), Eqs. (31), (33) and (34).",
        inputs: "Absolute saturation pressure, vapor mass quality, phase densities and viscosities, port hydraulic diameter, aspect ratio and mass flux",
        output: "Straight frictional pressure gradient in Pa/m",
    },
    Correlation {
        id: condensing_port::JIGE_KOYAMA_FILM_ID,
        name: "Jige and Koyama wall-dependent rectangular-port condensation film",
        authors: "Daisuke Jige and Shigeru Koyama",
        year: 2012,
        source: "https://doi.org/10.11322/tjsrae.29.421",
        applicability: "Local comparison for R32 and R410A in smooth horizontal rectangular ports with specified inside wall subcooling or heat flux.",
        equation: "Table 3. Vapor shear and capillary contributions in the vapor plug, combined with the liquid slug by volume fraction.",
        inputs: "Saturated properties, port hydraulic diameter, mass flux, mass quality and inside wall thermal condition",
        output: "Local film coefficient (W/(m²·K)) and coupled wall heat flux (W/m²)",
    },
    Correlation {
        id: condensing_port::PORT_FRICTION_ID,
        name: "Kim and Mudawar condensing rectangular-port straight friction",
        authors: "Sung-Min Kim and Issam Mudawar",
        year: 2012,
        source: "https://doi.org/10.1016/j.ijheatmasstransfer.2012.02.047",
        applicability: "Saturated R32 and R410A in smooth horizontal rectangular ports, 0.66–1.16 mm hydraulic diameter and documented flow bounds. The microchannel condensers and the port diagnostics use it.",
        equation: "Table 5 with Fanning phase factors and the separated-flow multiplier.",
        inputs: "Saturation densities, viscosities, surface tension, mass flux, mass quality and rectangular geometry",
        output: "Straight friction gradient (Pa/m)",
    },
    Correlation {
        id: condensing_port::PORT_FILM_ID,
        name: "Kim and Mudawar saturated rectangular-port condensation film",
        authors: "Sung-Min Kim and Issam Mudawar",
        year: 2013,
        source: "https://doi.org/10.1016/j.ijheatmasstransfer.2012.09.032",
        applicability: "Saturated R32 and R410A with nominal full-perimeter cooling of a smooth horizontal rectangular port. The microchannel condensers and the port diagnostics use it.",
        equation: "Equations (15a)–(16) and (18), with the 2012 vapor friction multiplier.",
        inputs: "Saturated liquid transport, rectangular-port friction multiplier and saturation properties",
        output: "Local film coefficient (W/(m²·K))",
    },
    Correlation {
        id: "kim-bullard-dry-louver/1",
        name: "Kim and Bullard dry multi-louvered flat-tube airside convection and friction",
        authors: "Man-Hoe Kim and Clark W. Bullard",
        year: 2002,
        source: "https://doi.org/10.1016/S0140-7007(01)00025-1",
        applicability: "Clean brazed 20 mm louver family in a single dry flat-tube slab, within the documented geometry and louver Reynolds bounds.",
        equation: "Heat-transfer and surface-friction factors, Eqs. (13) and (14), with Eq. (12) for the face pressure change.",
        inputs: "Louver Reynolds number, fin geometry ratios, louver angle, air transport and free-flow area",
        output: "Colburn j and external-area friction factor f (dimensionless)",
    },
    Correlation {
        id: "kim-bullard-wet-louver/1",
        name: "Kim and Bullard fully wet multi-louvered flat-tube airside convection and friction",
        authors: "Man-Hoe Kim and Clark W. Bullard",
        year: 2002,
        source: "https://doi.org/10.1016/S0140-7007(01)00106-2",
        applicability: "Uncoated brazed 20 mm louver family, fully wet contact, louver Reynolds number 80–300 and air near the experimental 27 °C dry bulb and 19 °C wet bulb.",
        equation: "Sensible j and external friction f, Eqs. (17)–(18). Fin efficiency and reference water film from Eqs. (10)–(12).",
        inputs: "Louver Reynolds number, fin geometry ratios, louver angle, air transport and free-flow area",
        output: "Sensible Colburn j and external-area friction factor f (dimensionless)",
    },
    Correlation {
        id: "prescribed-lewis-factor",
        name: "Prescribed non-unit Lewis factor",
        authors: "Liang Xia, M. Y. Chan, Shiming Deng and Xiangguo Xu",
        year: 2009,
        source: "https://doi.org/10.1016/j.ijthermalsci.2009.04.002",
        applicability: "Wet chilled-water ratings and dehumidifying round-tube refrigerant ratings with an entered sensible air film and a sourced heat-to-mass transfer ratio.",
        equation: "k_m = h / (c_p,da F_L), with F_L = Le^(2/3).",
        inputs: "Sensible coefficient, dry-air-basis heat capacity and specified effective Lewis factor",
        output: "Dry-air-basis mass-transfer film coefficient (kg/(m²·s))",
    },
    Correlation {
        id: "shah-london-rectangular-laminar",
        name: "Fully developed laminar rectangular duct",
        authors: "Ramesh K. Shah and A. Louis London",
        year: 1978,
        source: "https://www.sciencedirect.com/book/monograph/9780120200511/laminar-flow-forced-convection-in-ducts",
        applicability: "Straight smooth rectangular ports with developed laminar flow and uniform wall temperature around the perimeter. See the microchannel envelope.",
        equation: "Rectangular aspect-ratio polynomials for uniform-wall-temperature Nu and Fanning f Re. Darcy f is four times Fanning f.",
        inputs: "Short-to-long port side ratio and hydraulic-diameter Reynolds number",
        output: "Nusselt number and Darcy Poiseuille number (dimensionless)",
    },
    Correlation {
        id: "jones-rectangular-turbulent-friction",
        name: "Jones friction scaling for smooth rectangular ducts",
        authors: "O. C. Jones Jr.",
        year: 1976,
        source: "https://pages.mtu.edu/~fmorriso/cm310/JonesOCpaper1976.pdf",
        applicability: "Developed single-phase turbulent flow in smooth rectangular ports.",
        equation: "Re* = 64 Re/Po_D, with smooth-pipe Darcy friction evaluated at Re*.",
        inputs: "Hydraulic-diameter Reynolds number and rectangular Darcy Poiseuille number",
        output: "Effective Reynolds number for friction (dimensionless)",
    },
    Correlation {
        id: PLATE_FIN_ID,
        name: "Schmidt dry plate-fin efficiency",
        authors: "T. E. Schmidt",
        year: 1949,
        source: "https://ots-rd.com/wp-content/uploads/2023/05/Nasuta_umd_0117N_18449.pdf",
        applicability: "Dry plate fins on round tubes with a uniform film, an adiabatic edge and ideal collar contact. Within −4.4 to +1.6% of two-dimensional conduction for longitudinal pitches of 0.55–1.2 times the transverse pitch, collars of 0.25–0.42 times it and films of 15–140 W/(m²·K) on a 0.1 mm aluminum sheet.",
        equation: "tanh(m r φ)/(m r φ) with φ = (R/r − 1)(1 + 0.35 ln(R/r)). R is the radius of a disc equivalent to a hexagon in a staggered bank, or to a rectangle in an inline bank or a single row. As given by Nasuta (2017), Eqs. (7)–(11).",
        inputs: "Air film with fouling, fin conductivity and thickness, collar radius r and tube pitches in SI",
        output: "Fin efficiency (dimensionless)",
    },
    Correlation {
        id: "wang-chi-chang-dry/1",
        name: "Wang, Chi and Chang dry plain-fin airside convection and friction",
        authors: "Chi-Chuan Wang, Kuan-Yu Chi and Chun-Jung Chang",
        year: 2000,
        source: "https://doi.org/10.1016/S0017-9310(99)00333-6",
        applicability: "Dry clean plain plate fins on one row or a staggered bank with 2–6 rows: tube OD 6.35–13.34 mm, fin pitch 1.19–8.70 mm, fin thickness 0.115–0.200 mm and 17.7–31.75 × 12.4–27.5 mm tube pitches. Collar Reynolds number 300–7000 at 0.3–6 m/s face velocity on tubes up to 10.1 mm and 800–7000 on larger ones, the airflows at which the 74 coils behind it were tested.",
        equation: "Separate one-row and multirow Colburn j equations and one surface friction f equation.",
        inputs: "Collar Reynolds number, tube row count, fin and tube pitches, collar diameter and hydraulic diameter in SI",
        output: "Colburn j and external-area friction factor f (dimensionless)",
    },
    Correlation {
        id: "wang-jang-chiou-herringbone-dry/1",
        name: "Wang, Jang and Chiou dry herringbone-fin airside convection and friction",
        authors: "Chi-Chuan Wang, Jiin Yuh Jang and Neng-Fu Chiou",
        year: 1999,
        source: "https://doi.org/10.1016/S0017-9310(98)00288-9",
        applicability: "Dry, clean herringbone fins on a 2–6 row staggered bank with 25.4 × 19.05 mm pitches and documented wave geometry and Reynolds bounds.",
        equation: "Colburn j and external-area friction f. See the first author's 2002 restatement for the friction exponent grouping.",
        inputs: "Collar Reynolds number, tube row count and pitches, fin pitch, wave slope, collar and hydraulic diameters, and external-to-primary area ratio",
        output: "Colburn j and external-area friction factor f (dimensionless)",
    },
    Correlation {
        id: "wang-lee-chang-lin-louver-dry/1",
        name: "Wang, Lee, Chang and Lin dry louvered-fin airside convection and friction",
        authors: "C.-C. Wang, C.-J. Lee, C.-T. Chang and S.-P. Lin",
        year: 1999,
        source: "https://doi.org/10.1016/S0017-9310(98)00302-0",
        applicability: "Dry clean louvered round-tube plate fins: tube OD 6.93–10.42 mm, fin pitch 1.21–2.49 mm, 17.7–25.4 × 12.7–22.0 mm tube pitches, louver height 0.9–1.4 mm, major louver pitch 1.7–3.75 mm, 1–6 rows and collar Reynolds number 300–7000. Friction needs at least two rows.",
        equation: "Low and high Reynolds Colburn j and multirow friction f. Restated by the Modelica Standard Library (kc_roundTube) and by Taylor (2004), Georgia Tech, Eqs. (6.21)–(6.31), Table 2.7.",
        inputs: "Collar Reynolds number, tube row count and pitches, fin pitch, louver height and pitch, collar and hydraulic diameters, and external-to-primary area ratio",
        output: "Colburn j and external-area friction factor f (dimensionless)",
    },
    Correlation {
        id: "nasuta-slit-dry/1",
        name: "Nasuta dry slit-fin airside convection and friction",
        authors: "Dennis Nasuta (friction and measured coils), with Chi-Chuan Wang, Kuan-Yu Chi and Chun-Jung Chang (plain-fin film)",
        year: 2017,
        source: "https://ots-rd.com/wp-content/uploads/2023/05/Nasuta_umd_0117N_18449.pdf",
        applicability: "Estimate for dry clean slit (bridge) round-tube plate fins. Measured coils: 5.2 mm tubes, 1–2 rows, 16–19.5 × 11.6–13.86 mm tube pitches, fin pitch 0.85–1.50 mm, five slits 0.5–0.7 mm high and 1 mm wide, collar Reynolds number 500–2230.",
        equation: "Film: Wang, Chi and Chang (2000) plain-fin j times 1.5, the mean gain of the four production coils (Appendix D). Friction: Appendix C log-polynomial times the measured 0.834 correction.",
        inputs: "Collar Reynolds number, tube row count and pitches, fin pitch, slit height, slits per row and collar diameter",
        output: "Colburn j and external-area friction factor f (dimensionless)",
    },
    Correlation {
        id: "wang-lee-sheu-slit-dry/1",
        name: "Wang, Lee and Sheu dry slit-fin airside convection and friction",
        authors: "Chi-Chuan Wang, Wei-Song Lee and Wen-Jenn Sheu",
        year: 2001,
        source: "https://doi.org/10.1016/S0017-9310(01)00011-4",
        applicability: "Dry clean slit (bridge) round-tube plate fins, 56 measured coils: fin collar 7.52–16.4 mm, 1–6 rows, 20–38 × 12.7–33 mm tube pitches, fin pitch 1.20–2.50 mm, fin thickness 0.11–0.20 mm, and 3–7 slits per row, 1.0–2.2 mm wide and 0.99–2.0 mm high overall. On collars below 8 mm only strips on both sides of the fin, 1.6–2.0 mm high overall. Collar Reynolds number 250–5700, read from the paper's Fig. 2.",
        equation: "Colburn j and Fanning friction f, Eqs. (1)–(15). On three or more rows, j has separate equations below and above a collar Reynolds number of 700, blended here over 630–770.",
        inputs: "Collar Reynolds number, tube row count and pitches, clear fin spacing, collar diameter, slit width, overall slit height and slits per row",
        output: "Colburn j and external-area friction factor f (dimensionless)",
    },
    Correlation {
        id: "chang-wang-louver-dry/1",
        name: "Chang and Wang dry louvered flat-tube airside convection",
        authors: "Yu-Juei Chang and Chi-Chuan Wang",
        year: 1997,
        source: "https://doi.org/10.1016/0017-9310(96)00116-0",
        applicability: "Dry louvered flat-tube slabs: louver pitch 0.5–3.0 mm, louver angle 9.5–35.9°, fin pitch 0.51–5.08 mm, fin height 2.84–20 mm, louver length 2.13–18.5 mm, depth 15.6–57.4 mm, tube pitch 7.51–25 mm, fin thickness 0.025–0.16 mm and louver Reynolds number 100–3000.",
        equation: "Generalized Colburn j. No friction equation is implemented.",
        inputs: "Louver Reynolds number, fin geometry ratios and louver angle",
        output: "Colburn j (dimensionless)",
    },
    Correlation {
        id: "wang-hsieh-lin-wet/1",
        name: "Wang, Hsieh and Lin fully wet plain-fin airside convection and friction",
        authors: "Chi-Chuan Wang, Yi-Chung Hsieh and Yur-Tsai Lin",
        year: 1997,
        source: "https://doi.org/10.1115/1.2824075",
        applicability: "Fully wet, four-row staggered plain plate fins near the documented test geometry and operating conditions.",
        equation: "Four-row sensible Colburn j and surface friction f, Eqs. (26)–(28).",
        inputs: "Collar Reynolds number, external-to-primary area ratio, fin pitch and collar diameter in SI",
        output: "Colburn j and external-area friction factor f (dimensionless)",
    },
    Correlation {
        id: FIN_CHANNEL_ID,
        name: "Stephan developing laminar flow between parallel plates, applied to the plain-fin channel",
        authors: "Karl Stephan; restated by R. K. Shah and A. L. London",
        year: 1959,
        source: "https://doi.org/10.1007/978-3-642-82890-4_6",
        applicability: "Hydrodynamically and thermally developing laminar flow between isothermal parallel plates, 0.1 < Pr < 1000, Re_Dh ≤ 2300. The coil model treats plain fins as continuous plates. This leaves out how the tubes disturb the air, so the film can be too high, mostly below 2 m/s face velocity, or too low, mostly in faster air and with fins 4 mm or more apart. Original: Chem.-Ing.-Tech. 31 (1959) 773–778.",
        equation: "Nu_m = 7.55 + 0.024 x*^(−1.14) / (1 + 0.0358 Pr^0.17 x*^(−0.64)), x* = L/(D_h Re Pr), D_h = 2 s, h = Nu_m k/D_h.",
        inputs: "Clear fin spacing s, coil depth L, mean free-flow velocity, air viscosity, conductivity and Prandtl number in SI",
        output: "Bank-average air film coefficient (W/(m²·K))",
    },
    Correlation {
        id: "pirompugd-wang-wongwises-partly-wet/1",
        name: "Pirompugd, Wang and Wongwises partly wet plain-fin transfer",
        authors: "Worachest Pirompugd, Chi-Chuan Wang and Somchai Wongwises",
        year: 2007,
        source: "https://doi.org/10.1016/j.ijheatmasstransfer.2006.07.017",
        applicability: "Four-row staggered plain-fin chilled-water banks within the documented geometry, flow and partly wet area envelope.",
        equation: "Heat Colburn j and heat-to-mass ratio R, Eqs. (32), (37), (42), (44), (48), (50), (51) and (53).",
        inputs: "Collar Reynolds number, pitch ratios, fin spacing, external-to-primary area ratio and resolved wet area fraction",
        output: "Sensible film (W/(m²·K)) and mass film (kg/(m²·s) per humidity-ratio difference)",
    },
    Correlation {
        id: "wojtan-2005-horizontal-dryout",
        name: "Wojtan, Ursenbacher and Thome annular, dryout and mist flow",
        authors: "Leszek Wojtan, Thierry Ursenbacher and John R. Thome",
        year: 2005,
        source: "https://doi.org/10.1016/j.ijheatmasstransfer.2004.12.013",
        applicability: "High-quality saturated pure R134a in the documented plain horizontal tube evaporator envelope.",
        equation: "Annular liquid-film plus suppressed nucleate boiling, quality interpolation through dryout, modified Groeneveld mist film.",
        inputs: "Local saturation properties, tube diameter, total mass flux, vapor quality and inner-wall heat flux in SI",
        output: "Local film coefficient (W/(m²·K)) and flow regime",
    },
    Correlation {
        id: "shah-2022-r134a-boiling",
        name: "Shah horizontal saturated flow boiling",
        authors: "M. Mohammed Shah",
        year: 2022,
        source: "https://doi.org/10.1016/j.ijrefrig.2022.02.019",
        applicability: "Pre-dryout pure R134a in horizontal plain round tubes within the documented evaporation envelope.",
        equation: "h_TP = F_st h_LS max(psi_0, psi_cb, psi_bs), Eqs. (5)–(7), (9), (11)–(12), (20)–(24).",
        inputs: "Saturation properties (SI), vapor mass quality, mass flux, inside diameter, and inner-wall heat flux",
        output: "h_i (W/(m²·K))",
    },
    Correlation {
        id: "shah-2022-r32-r410a-boiling",
        name: "Shah horizontal saturated flow boiling for R32 and R410A",
        authors: "M. Mohammed Shah",
        year: 2022,
        source: "https://doi.org/10.1016/j.ijrefrig.2022.02.019",
        applicability: "Pre-dryout R32 and nominal pseudo-pure R410A in horizontal plain round tubes within the documented small-tube evaporation envelope.",
        equation: "h_TP = F_st h_LS max(psi_0, psi_cb, psi_bs), Eqs. (5)–(7), (9), (11)–(12), (20)–(24).",
        inputs: "Saturation properties (SI), vapor mass quality, mass flux, inside diameter, and inner-wall heat flux",
        output: "h_i (W/(m²·K))",
    },
    Correlation {
        id: "shah-2022-horizontal-stratified-r134a",
        name: "Shah horizontal R134a condensation through stratification",
        authors: "M. Mohammed Shah",
        year: 2022,
        source: "https://doi.org/10.3390/inventions7040114",
        applicability: "Pure R134a, horizontal smooth 8.30–8.50 mm ID round tubes, 54–55 kg/(m²·s), 970–1060 kPa absolute, and vapor quality 0.10–0.90. All-liquid Froude number above 0.026.",
        equation: "Eqs. (8)–(11), (13), (14) and (20). Regime II combines shear and gravity films. Regime III uses the gravity film.",
        inputs: "Local saturation properties, total mass flux, inside diameter and vapor mass quality in SI",
        output: "Local film coefficient (W/(m²·K)) and Regime II–III boundary quality",
    },
    Correlation {
        id: "shah-2022-horizontal-low-flow",
        name: "Shah small-tube condensation at low Froude number",
        authors: "M. Mohammed Shah",
        year: 2022,
        source: "https://doi.org/10.3390/inventions7040114",
        applicability: "Horizontal smooth 5.8–6.0 mm bores and all-liquid Froude number at most 0.026. R134a uses 35–50 kg/(m²·s) and 900–1150 kPa absolute. R32 and nominal R410A use 20–40 kg/(m²·s) and 2000–3000 kPa absolute.",
        equation: "Eqs. (7), (8), (10), (12), (13), (19) and (20). The local regime changes at vapor quality 0.99.",
        inputs: "Local liquid and vapor saturation properties, inside diameter, mass flux and vapor quality in SI",
        output: "Local tube-side film coefficient (W/(m²·K))",
    },
    Correlation {
        id: "bell-ghaly-condensation/1",
        name: "Bell–Ghaly zeotropic condensation correction",
        authors: "Kenneth J. Bell and Michael A. Ghaly",
        year: 1973,
        source: "https://www.mmshah.org/publications/Mixture%20condensation%20ASHRAE%20Trans%202013.pdf",
        applicability: "Nominal R410A low-flow condensation with linear bubble-to-dew temperature glide.",
        equation: "1/h_mix = 1/h_c + Y_v/h_vs, with Y_v = x c_p,v ΔT_glide/Δh_cond. Original: AIChE Symposium Series 69(131), 1973, pp. 72–79; the linked source is Shah's 2013 restatement.",
        inputs: "Uncorrected film, vapor transport, quality and saturation glide and enthalpies",
        output: "Glide-corrected film (W/(m²·K))",
    },
    Correlation {
        id: "shah-2009-horizontal-II",
        name: "Shah horizontal condensation, Regime II",
        authors: "M. Mohammed Shah",
        year: 2009,
        source: "https://www.mmshah.org/publications/condensation%20corr%2009.pdf",
        applicability: "Complete dry R134a, R32 and pseudo-pure R410A condensers within their documented horizontal tube envelopes. Eq. (7) selects Regime II. Re_GT > 35,000.",
        equation: "h_II = h_I + 1.32 [g ρ_l (ρ_l−ρ_v) k_l³/(μ_l² Re_LS)]^(1/3), Shah Eqs. (9), (11).",
        inputs: "Saturation properties (SI), vapor mass quality, mass flux, and inside diameter",
        output: "h_i (W/(m²·K))",
    },
    Correlation {
        id: "shah-2009-horizontal-I",
        name: "Shah horizontal condensation, Regime I",
        authors: "M. Mohammed Shah",
        year: 2009,
        source: "https://www.mmshah.org/publications/condensation%20corr%2009.pdf",
        applicability: "Smooth horizontal tubes within the documented R134a, R32 or pseudo-pure R410A envelope. Eq. (7) selects Regime I. The strict in-dome mode is R134a only.",
        equation: "Shah Eqs. (2), (7), (8a–b), (10); use all-liquid Reynolds number in h_LT.",
        inputs: "Local saturation properties (SI), vapor mass quality, mass flux, inside diameter",
        output: "h_i (W/(m²·K))",
    },
    Correlation {
        id: "shah-2022-horizontal-slow-vapor",
        name: "Shah horizontal condensation with slow vapor",
        authors: "M. Mohammed Shah",
        year: 2022,
        source: "https://doi.org/10.3390/inventions7040114",
        applicability: "Complete dry R134a, R32 and pseudo-pure R410A condensers whose vapor is too slow for Regime I at the dew point, down to the mass flux where Regime III begins. The films are those of Shah (2009), with the ranges given there.",
        equation: "Regime I between the vapor qualities where Eq. (19) holds and at 0.99 and above, Regime II elsewhere. Eq. (20) over qualities of 0.01–0.99 sets the lowest mass flux. Films from Eqs. (7), (8), (10) and (11).",
        inputs: "Local saturation properties (SI), vapor mass quality, mass flux and inside diameter",
        output: "Condensation regime and lowest mass flux (kg/(m²·s))",
    },
    Correlation {
        id: "muller-steinhagen-heck",
        name: "Müller–Steinhagen and Heck friction gradient",
        authors: "H. Müller-Steinhagen and K. Heck",
        year: 1986,
        source: "https://doi.org/10.1016/0255-2701(86)80008-3",
        applicability: "Straight smooth round tubes under the respective R134a, R32 and pseudo-pure R410A condenser envelopes and the supported R134a evaporation models. The all-liquid and all-vapor gradients use Churchill Darcy factors.",
        equation: "dp/dz = [A + 2(B−A)x](1−x)^(1/3) + Bx³",
        inputs: "Vapor mass quality, all-liquid (A) and all-vapor (B) pressure gradients (Pa/m)",
        output: "Friction pressure gradient (Pa/m)",
    },
    Correlation {
        id: "round-laminar-cwt",
        name: "Fully developed laminar tube",
        authors: "Shah and London",
        year: 1978,
        source: "https://handbook.ashrae.org/handbooks/F25/IP/F25_Ch04/F25_Ch04_ip.aspx",
        applicability: "Smooth circular tube, Re < 2300, hydrodynamically and thermally developed, uniform wall temperature.",
        equation: "Nu = 3.66",
        inputs: "Re (dimensionless)",
        output: "Nu (dimensionless)",
    },
    Correlation {
        id: "gnielinski-smooth",
        name: "Gnielinski smooth-tube convection",
        authors: "Volker Gnielinski",
        year: 1976,
        source: "https://doi.org/10.1016/j.ijheatmasstransfer.2013.04.015",
        applicability: "Fully developed single-phase circular flow, 4000 ≤ Re ≤ 5e6 and 0.5 ≤ Pr ≤ 2000 (implemented envelope).",
        equation: "Nu = (f/8)(Re−1000)Pr/[1+12.7 sqrt(f/8)(Pr^(2/3)−1)], f=(0.79 ln Re−1.64)^−2",
        inputs: "Re, Pr (dimensionless)",
        output: "Nu (dimensionless)",
    },
    Correlation {
        id: "churchill-darcy",
        name: "Churchill pipe friction",
        authors: "Stuart W. Churchill",
        year: 1977,
        source: "https://files.engineering.com/files/85c0f3a6-a102-4a22-9d35-f15858c0dd2b/CEM_-_Friction-factor_equation_%281977%29.pdf",
        applicability: "Single-phase fully developed circular flow with nonnegative relative roughness. Implemented relative roughness ≤ 0.05.",
        equation: "f_D = 8[(8/Re)^12+(A+B)^−1.5]^(1/12), A=[2.457 ln(1/((7/Re)^0.9+0.27 ε/D))]^16, B=(37530/Re)^16",
        inputs: "Re, ε/D (dimensionless)",
        output: "Darcy f (dimensionless)",
    },
];

pub const GNIELINSKI: &str = "Gnielinski (1976) tube convection";
pub const CHURCHILL: &str = "Churchill (1977) pipe friction";
pub const SHAH_CONDENSATION: &str = "Shah (2009) horizontal condensation";
pub const SHAH_STRATIFIED: &str = "Shah (2022) stratified R134a condensation";
pub const SHAH_LOW_FLOW: &str = "Shah (2022) small-tube low-flow condensation";

pub fn round_tube_nusselt(reynolds: f64, prandtl: f64) -> Result<f64> {
    round_tube_nusselt_in(reynolds, prandtl, Envelope::STRICT)
}

/// Fully developed laminar flow below Re = 2300 and Gnielinski above 4000.
/// Outside a strict envelope the transitional range interpolates linearly in
/// Re between the two, in the manner of Gnielinski (2013), Int. J. Heat Mass
/// Transfer 63, 134–140.
pub fn round_tube_nusselt_in(reynolds: f64, prandtl: f64, envelope: Envelope) -> Result<f64> {
    positive("Reynolds number", reynolds)?;
    positive("Prandtl number", prandtl)?;
    if reynolds < 2300.0 {
        return Ok(3.66);
    }
    envelope.check(
        GNIELINSKI,
        &[
            Limit::new("Reynolds number", "", reynolds, 4000.0, 5e6),
            Limit::new("Prandtl number", "", prandtl, 0.5, 2000.0),
        ],
        || {
            format!(
                "round-tube convection falls outside the available regime (Re={reynolds:.1}, Pr={prandtl:.3})"
            )
        },
    )?;
    if reynolds < 4000.0 {
        let weight = (reynolds - 2300.0) / (4000.0 - 2300.0);
        return Ok(3.66 + weight * (gnielinski(4000.0, prandtl) - 3.66));
    }
    Ok(gnielinski(reynolds, prandtl))
}

fn gnielinski(reynolds: f64, prandtl: f64) -> f64 {
    let f_over_8 = (0.79 * reynolds.ln() - 1.64).powi(-2) / 8.0;
    f_over_8 * (reynolds - 1000.0) * prandtl
        / (1.0 + 12.7 * f_over_8.sqrt() * (prandtl.powf(2.0 / 3.0) - 1.0))
}

#[derive(Debug, Clone, Copy)]
pub struct RectangularLaminar {
    pub nusselt: f64,
    pub darcy_poiseuille: f64,
}

impl RectangularLaminar {
    pub fn uniform_wall_temperature(aspect_ratio: f64) -> Result<Self> {
        if !(0.0 < aspect_ratio && aspect_ratio <= 1.0) {
            return Err(Error::Input(
                "rectangular port aspect ratio must be in (0, 1]".into(),
            ));
        }
        let polynomial = |coefficients: [f64; 6]| {
            coefficients
                .into_iter()
                .rev()
                .fold(0.0_f64, |value, c| value.mul_add(aspect_ratio, c))
        };
        // Shah and London, fully developed rectangular duct with boundary condition T.
        Ok(Self {
            nusselt: 7.541 * polynomial([1.0, -2.610, 4.970, -5.119, 2.702, -0.548]),
            darcy_poiseuille: 96.0 * polynomial([1.0, -1.3553, 1.9467, -1.7012, 0.9564, -0.2537]),
        })
    }
}

pub fn churchill_darcy(reynolds: f64, relative_roughness: f64) -> Result<f64> {
    churchill_darcy_in(reynolds, relative_roughness, Envelope::STRICT)
}

pub fn churchill_darcy_in(
    reynolds: f64,
    relative_roughness: f64,
    envelope: Envelope,
) -> Result<f64> {
    positive("Reynolds number", reynolds)?;
    nonnegative("relative roughness", relative_roughness)?;
    envelope.check(
        CHURCHILL,
        &[Limit::new(
            "relative roughness",
            "",
            relative_roughness,
            0.0,
            0.05,
        )],
        || "relative roughness above 0.05".into(),
    )?;
    // Below 1000 the turbulent term is negligible, and the exact laminar branch avoids overflow.
    if reynolds < 1000.0 {
        return Ok(64.0 / reynolds);
    }
    let a = (-2.457 * ((7.0 / reynolds).powf(0.9) + 0.27 * relative_roughness).ln()).powi(16);
    let b = (37_530.0 / reynolds).powi(16);
    Ok(8.0 * ((8.0 / reynolds).powi(12) + (a + b).powf(-1.5)).powf(1.0 / 12.0))
}

#[derive(Clone, Copy)]
pub struct ShahRegimeI {
    pub liquid_only_reynolds: f64,
    pub liquid_prandtl: f64,
    reduced_pressure: f64,
    vapor_velocity_scale: f64,
    film_scale: f64,
}

/// Shah (2022) has Regime I at vapor qualities of 0.99 and above at any flow.
const NEAR_DEW_QUALITY: f64 = 0.99;
/// The lowest values of the horizontal data for which Shah (2009) recommends
/// both regimes.
const MIN_MASS_FLUX: f64 = 100.0;
const MIN_LIQUID_REYNOLDS: f64 = 68.0;
const MIN_VAPOR_REYNOLDS: f64 = 35_000.0;

impl ShahRegimeI {
    pub fn from_saturation(sat: R134aSaturation, diameter: f64, mass_flux: f64) -> Result<Self> {
        Self::for_condenser(CondenserFluid::R134a, sat, diameter, mass_flux)
    }

    pub fn for_condenser(
        fluid: CondenserFluid,
        sat: SaturationEndpoints,
        diameter: f64,
        mass_flux: f64,
    ) -> Result<Self> {
        Self::for_condenser_in(fluid, sat, diameter, mass_flux, Envelope::STRICT)
    }

    pub fn for_condenser_in(
        fluid: CondenserFluid,
        sat: SaturationEndpoints,
        diameter: f64,
        mass_flux: f64,
        envelope: Envelope,
    ) -> Result<Self> {
        let l = sat.liquid;
        let v = sat.vapor;
        let reduced_pressure = sat.pressure_pa.0 / sat.critical_pressure_pa.0;
        let re = mass_flux * diameter / l.transport.viscosity_pa_s;
        let re_vapor = mass_flux * diameter / v.transport.viscosity_pa_s;
        let pr = l.transport.prandtl();
        let (diameters, max_flux) = match fluid {
            CondenserFluid::R134a => ((0.007, 0.011), 750.0),
            CondenserFluid::R32 => ((0.008, 0.0088), 600.0),
            CondenserFluid::R410a => ((0.008, 0.0088), 750.0),
        };
        let (p_min, p_max) = fluid.pressure_limits();
        envelope.check(
            SHAH_CONDENSATION,
            &[
                Limit::millimetres("inside diameter", diameter, diameters.0, diameters.1),
                Limit::new(
                    "mass flux",
                    "kg/(m²·s)",
                    mass_flux,
                    MIN_MASS_FLUX,
                    max_flux,
                ),
                Limit::kilopascals("saturation pressure", sat.pressure_pa.0, p_min, p_max),
                Limit::new("reduced pressure", "", reduced_pressure, 0.0008, 0.9),
                Limit::new(
                    "liquid-only Reynolds number",
                    "",
                    re,
                    MIN_LIQUID_REYNOLDS,
                    85_000.0,
                ),
                Limit::new(
                    "vapor-only Reynolds number",
                    "",
                    re_vapor,
                    MIN_VAPOR_REYNOLDS,
                    f64::INFINITY,
                ),
                Limit::new("liquid Prandtl number", "", pr, 1.0, 18.0),
            ],
            || {
                format!(
                    "Shah horizontal {} applicability exceeded (D={:.3} mm, G={mass_flux:.2} kg/(m²·s), p={:.2} kPa abs, Re_LT={re:.1}, Re_GT={re_vapor:.1}, Pr_l={pr:.3})",
                    fluid.name(),
                    diameter * 1000.0,
                    sat.pressure_pa.kpa_absolute()
                )
            },
        )?;
        Self::from_local_properties(sat, diameter, mass_flux)
    }

    /// The lowest mass flux (kg/(m²·s)) of the published data in a tube.
    pub fn lowest_published_flux(sat: SaturationEndpoints, diameter: f64) -> f64 {
        let flux_at = |reynolds: f64, phase: SaturatedPhase| {
            reynolds * phase.transport.viscosity_pa_s / diameter
        };
        MIN_MASS_FLUX
            .max(flux_at(MIN_LIQUID_REYNOLDS, sat.liquid))
            .max(flux_at(MIN_VAPOR_REYNOLDS, sat.vapor))
    }

    /// The lowest mass flux that keeps a condensing path out of Regime III,
    /// relative to this tube's: above one when its vapor is too slow. Shah
    /// (2022), Eq. (20), over the vapor qualities of 0.01–0.99 in the data. The
    /// vapor velocity is proportional to mass flux.
    pub fn lowest_flux_ratio(self) -> f64 {
        let weight = 2.27 * self.reduced_pressure.powf(0.4 * 1.249);
        // x (1.254 + 2.27 Z^1.249) is concave in quality, so one end is lowest.
        let score = |x: f64| 1.254 * x + weight * (1.0 - x).powf(0.9992) * x.powf(0.0008);
        0.95 / (score(0.01).min(score(0.99)) * self.vapor_velocity_scale)
    }

    /// Whether Eq. (7) holds at the dew point, where Z is zero. Regime I then
    /// lasts from there to [`Self::transition_quality`].
    pub fn regime_i_at_dew_point(self) -> bool {
        self.vapor_velocity_scale >= regime_i_velocity(0.0)
    }

    /// This film with the regime boundary of a tube whose vapor is at least
    /// fast enough for Regime I at the dew point.
    pub fn at_least_dew_point_flux(mut self) -> Self {
        self.vapor_velocity_scale = self.vapor_velocity_scale.max(regime_i_velocity(0.0));
        self
    }

    /// The vapor qualities between which Eq. (7) holds in a tube whose vapor is
    /// too slow for it at the dew point, highest first. Eq. (7) needs the least
    /// flow in between. Both are that quality in a tube with less, so they move
    /// without a jump as the flow changes. `None` with enough flow for Regime I
    /// at the dew point.
    pub fn slow_vapor_turns(self) -> Result<Option<[f64; 2]>> {
        if self.regime_i_at_dew_point() {
            return Ok(None);
        }
        let least = self.least_flow_quality();
        if !self.regime_i_boundary_side(least) {
            return Ok(Some([least; 2]));
        }
        Ok(Some([
            self.regime_i_crossing(1.0, least, 0.5 * (1.0 + least))?,
            self.regime_i_crossing(0.0, least, 0.5 * least)?,
        ]))
    }

    /// Whether Shah (2022) has Regime I at a quality whatever the flow is.
    pub fn is_near_dew_point(quality: f64) -> bool {
        quality >= NEAR_DEW_QUALITY
    }

    /// The Regime II film of a span between two qualities, with `middle` halfway.
    /// There is no gravity film at qualities of 0.99 and above. The two parts
    /// of a span on both sides count by their share of its heat.
    pub fn regime_ii_span_film(self, ends: [f64; 2], middle: f64, sat: SaturationEndpoints) -> f64 {
        let (low, high) = (ends[0].min(ends[1]), ends[0].max(ends[1]));
        if high <= NEAR_DEW_QUALITY {
            return self.regime_ii_film_coefficient(middle, sat);
        }
        if low >= NEAR_DEW_QUALITY {
            return self.trial_film_coefficient(middle);
        }
        let below = (NEAR_DEW_QUALITY - low) / (high - low);
        let film_below = self.regime_ii_film_coefficient(0.5 * (low + NEAR_DEW_QUALITY), sat);
        let film_above = self.trial_film_coefficient(0.5 * (NEAR_DEW_QUALITY + high));
        (below / film_below + (1.0 - below) / film_above).recip()
    }

    /// The quality where Eq. (7) needs the least flow: x (Z + 0.263)^0.62 peaks
    /// where 0.496 Z = (1 − x)(Z + 0.263).
    fn least_flow_quality(self) -> f64 {
        let pressure_scale = self.reduced_pressure.powf(0.4);
        let (mut low, mut high) = (0.5_f64, 1.0_f64);
        for _ in 0..30 {
            let x = 0.5 * (low + high);
            let z = ((1.0 - x) / x).powf(0.8) * pressure_scale;
            if (1.0 - x) * (z + 0.263) > 0.496 * z {
                low = x;
            } else {
                high = x;
            }
        }
        0.5 * (low + high)
    }

    fn from_local_properties(
        sat: SaturationEndpoints,
        diameter: f64,
        mass_flux: f64,
    ) -> Result<Self> {
        let l = sat.liquid;
        let v = sat.vapor;
        let re = mass_flux * diameter / l.transport.viscosity_pa_s;
        let pr = l.transport.prandtl();
        let reduced_pressure = sat.pressure_pa.0 / sat.critical_pressure_pa.0;
        let film_scale = 0.023 * re.powf(0.8) * pr.powf(0.4) * l.transport.conductivity_w_mk
            / diameter
            * (l.transport.viscosity_pa_s / (14.0 * v.transport.viscosity_pa_s))
                .powf(0.0058 + 0.557 * reduced_pressure);
        let gravity_scale =
            (9.80665 * diameter * v.density_kg_m3 * (l.density_kg_m3 - v.density_kg_m3)).sqrt();
        positive("Shah film scale", film_scale)?;
        positive("Shah vapor velocity denominator", gravity_scale)?;
        Ok(Self {
            liquid_only_reynolds: re,
            liquid_prandtl: pr,
            reduced_pressure,
            vapor_velocity_scale: mass_flux / gravity_scale,
            film_scale,
        })
    }

    pub fn is_regime_i(self, quality: f64) -> bool {
        if !(0.0 < quality && quality < 1.0) {
            return false;
        }
        self.regime_i_boundary_side(quality)
    }

    fn regime_i_boundary_side(self, quality: f64) -> bool {
        let z = ((1.0 - quality) / quality).powf(0.8) * self.reduced_pressure.powf(0.4);
        quality * self.vapor_velocity_scale >= regime_i_velocity(z)
    }

    /// Where Regime I ends below the dew point. It must hold there.
    pub fn transition_quality(self) -> Result<f64> {
        if !self.regime_i_boundary_side(1.0) {
            return Err(Error::Unsupported(
                "condenser envelope requires Shah Regime I at the saturated-vapor end".into(),
            ));
        }
        self.regime_i_crossing(0.0, 1.0, 0.5)
    }

    /// The one quality between `fails` and `holds` where Eq. (7) starts to hold.
    fn regime_i_crossing(self, mut fails: f64, mut holds: f64, start: f64) -> Result<f64> {
        let pressure_scale = self.reduced_pressure.powf(0.4);
        let velocity_scale = self.vapor_velocity_scale / 0.98;
        let mut x = start;
        for _ in 0..44 {
            let z = ((1.0 - x) / x).powf(0.8) * pressure_scale;
            let ratio = x * velocity_scale * (z + 0.263).powf(0.62);
            let residual = ratio - 1.0;
            if residual.abs() < 1e-12 || (holds - fails).abs() < 1e-11 {
                return Ok(x);
            }
            if residual > 0.0 {
                holds = x;
            } else {
                fails = x;
            }
            let slope = ratio / x * (1.0 - 0.496 * z / ((1.0 - x) * (z + 0.263)));
            let next = x - residual / slope;
            x = if next > fails.min(holds) && next < fails.max(holds) {
                next
            } else {
                0.5 * (fails + holds)
            };
        }
        Err(Error::Numerical(
            "Shah horizontal regime boundary did not converge".into(),
        ))
    }

    pub fn regime_ii_film_coefficient(self, quality: f64, sat: SaturationEndpoints) -> f64 {
        let re_ls = (1.0 - quality) * self.liquid_only_reynolds;
        self.trial_film_coefficient(quality) + shah_gravity_film(sat, re_ls)
    }

    /// Evaluate Eq. 8a on an in-dome nonlinear trial. Accept only solutions passing Eq. 7.
    pub fn trial_film_coefficient(self, quality: f64) -> f64 {
        let liquid_fraction = 1.0 - quality;
        self.film_scale
            * (liquid_fraction.powf(0.8)
                + 3.8 * quality.powf(0.76) * liquid_fraction.powf(0.04)
                    / self.reduced_pressure.powf(0.38))
    }
}

/// Dimensionless vapor velocity at the lower boundary of Regime I in a
/// horizontal tube, Shah (2009), Eq. (7).
fn regime_i_velocity(z: f64) -> f64 {
    0.98 * (z + 0.263).powf(-0.62)
}

fn shah_gravity_film(sat: SaturationEndpoints, liquid_reynolds: f64) -> f64 {
    let l = sat.liquid;
    1.32 * (9.80665
        * l.density_kg_m3
        * (l.density_kg_m3 - sat.vapor.density_kg_m3)
        * l.transport.conductivity_w_mk.powi(3)
        / (l.transport.viscosity_pa_s.powi(2) * liquid_reynolds))
        .cbrt()
}

/// Bounded Regime II/III application of Shah (2022), Inventions 7(4), 114.
#[derive(Clone, Copy)]
pub struct ShahStratifiedR134a {
    pub film: ShahRegimeI,
}

impl ShahStratifiedR134a {
    pub const MIN_QUALITY: f64 = 0.10;
    pub const MAX_QUALITY: f64 = 0.90;

    pub fn new(sat: SaturationEndpoints, diameter: f64, mass_flux: f64) -> Result<Self> {
        Self::new_in(sat, diameter, mass_flux, Envelope::STRICT)
    }

    pub fn new_in(
        sat: SaturationEndpoints,
        diameter: f64,
        mass_flux: f64,
        envelope: Envelope,
    ) -> Result<Self> {
        let rho_l = sat.liquid.density_kg_m3;
        let froude = (mass_flux / rho_l).powi(2) / (9.80665 * diameter);
        envelope.check(
            SHAH_STRATIFIED,
            &[
                Limit::millimetres("inside diameter", diameter, 0.00830, 0.00850),
                Limit::new("mass flux", "kg/(m²·s)", mass_flux, 54.0, 55.0),
                Limit::kilopascals(
                    "saturation pressure",
                    sat.pressure_pa.0,
                    970_000.0,
                    1_060_000.0,
                ),
                Limit::new("liquid-only Froude number", "", froude, 0.026, f64::INFINITY),
            ],
            || {
                format!(
                    "Shah stratified R134a envelope exceeded (D={:.3} mm, G={mass_flux:.2} kg/(m²·s), p={:.2} kPa abs, Fr_LT={froude:.5})",
                    diameter * 1000.0,
                    sat.pressure_pa.kpa_absolute()
                )
            },
        )?;
        let film = ShahRegimeI::from_local_properties(sat, diameter, mass_flux)?;
        envelope.check(
            SHAH_STRATIFIED,
            &[
                Limit::new(
                    "liquid-only Reynolds number",
                    "",
                    film.liquid_only_reynolds,
                    100.0,
                    85_000.0,
                ),
                Limit::new("liquid Prandtl number", "", film.liquid_prandtl, 1.0, 18.0),
            ],
            || "Shah stratified R134a requires Re_LT of 100–85,000 and liquid Pr of 1–18".into(),
        )?;
        // Bound x*(Z + 0.263)^0.62 by subadditivity and weighted AM–GM.
        // This excludes the Eq. (19) shear transition throughout the quality interval.
        let shear_limit = film.vapor_velocity_scale
            * (0.504 * film.reduced_pressure.powf(0.248) + 0.263_f64.powf(0.62));
        if shear_limit >= 0.98 {
            return Err(Error::Unsupported(
                "Shah stratified R134a requires the quality interval to remain below Regime I"
                    .into(),
            ));
        }
        Ok(Self { film })
    }

    pub fn transition_quality(self) -> Result<f64> {
        let scale = self.film.vapor_velocity_scale;
        let weight = 2.27 * self.film.reduced_pressure.powf(0.4 * 1.249);
        let residual = |x: f64| {
            let power = weight * (1.0 - x).powf(0.9992) * x.powf(0.0008);
            (
                scale * (1.254 * x + power) - 0.95,
                scale * (1.254 + power * (0.0008 / x - 0.9992 / (1.0 - x))),
            )
        };
        let (mut low, mut high) = (Self::MIN_QUALITY, Self::MAX_QUALITY);
        // The Eq. (20) score is concave. Opposite endpoint signs give one crossing.
        if residual(low).0 >= 0.0 || residual(high).0 <= 0.0 {
            return Err(Error::Unsupported(
                "Shah stratified transition lies outside vapor quality 0.10–0.90".into(),
            ));
        }
        let mut x = (low + high) * 0.5;
        for _ in 0..42 {
            let (value, slope) = residual(x);
            if value.abs() <= 1e-13 || high - low <= 1e-11 {
                return Ok(x);
            }
            if value > 0.0 {
                high = x;
            } else {
                low = x;
            }
            let next = x - value / slope;
            x = if next > low && next < high {
                next
            } else {
                (low + high) * 0.5
            };
        }
        Err(Error::Numerical(
            "Shah stratified quality boundary did not converge".into(),
        ))
    }

    pub fn regime_iii_film_coefficient(self, quality: f64, sat: SaturationEndpoints) -> f64 {
        shah_gravity_film(sat, (1.0 - quality) * self.film.liquid_only_reynolds)
    }
}

/// The small horizontal tube branch of Shah (2022), Inventions 7(4), 114.
#[derive(Clone, Copy)]
pub struct ShahLowFlow {
    pub liquid_only_reynolds: f64,
    pub liquid_prandtl: f64,
    liquid_only_film: f64,
    vapor_enhancement: f64,
}

impl ShahLowFlow {
    pub const TRANSITION_QUALITY: f64 = NEAR_DEW_QUALITY;

    pub fn new(sat: SaturationEndpoints, diameter: f64, mass_flux: f64) -> Result<Self> {
        Self::for_refrigerant(CondenserFluid::R134a, sat, diameter, mass_flux)
    }

    pub fn for_refrigerant(
        fluid: CondenserFluid,
        sat: SaturationEndpoints,
        diameter: f64,
        mass_flux: f64,
    ) -> Result<Self> {
        Self::for_refrigerant_in(fluid, sat, diameter, mass_flux, Envelope::STRICT)
    }

    pub fn for_refrigerant_in(
        fluid: CondenserFluid,
        sat: SaturationEndpoints,
        diameter: f64,
        mass_flux: f64,
        envelope: Envelope,
    ) -> Result<Self> {
        let l = sat.liquid;
        let v = sat.vapor;
        let re = mass_flux * diameter / l.transport.viscosity_pa_s;
        let pr = l.transport.prandtl();
        let froude = (mass_flux / l.density_kg_m3).powi(2) / (9.80665 * diameter);
        let (flux, pressure) = match fluid {
            CondenserFluid::R134a => ((35.0, 50.0), (900_000.0, 1_150_000.0)),
            _ => ((20.0, 40.0), fluid.pressure_limits()),
        };
        envelope.check(
            SHAH_LOW_FLOW,
            &[
                Limit::millimetres("inside diameter", diameter, 0.0058, 0.0060),
                Limit::new("mass flux", "kg/(m²·s)", mass_flux, flux.0, flux.1),
                Limit::kilopascals("saturation pressure", sat.pressure_pa.0, pressure.0, pressure.1),
                Limit::new("liquid-only Reynolds number", "", re, 100.0, 85_000.0),
                Limit::new("liquid Prandtl number", "", pr, 1.0, 18.0),
                Limit::new("liquid-only Froude number", "", froude, 0.0, 0.026),
            ],
            || {
                format!(
                    "Shah low-flow {} envelope exceeded (D={:.3} mm, G={mass_flux:.2} kg/(m²·s), p={:.2} kPa abs, Re_LT={re:.1}, Pr_l={pr:.3}, Fr_LT={froude:.5})",
                    fluid.name(),
                    diameter * 1000.0,
                    sat.pressure_pa.kpa_absolute()
                )
            },
        )?;
        let viscosity_ratio = v.transport.viscosity_pa_s / l.transport.viscosity_pa_s;
        let vapor_enhancement = 1.128
            * (l.density_kg_m3 / v.density_kg_m3).powf(0.3685)
            * viscosity_ratio.powf(-0.2363)
            * (1.0 - viscosity_ratio).powf(2.144)
            * pr.powf(-0.1);
        let liquid_only_film =
            0.023 * re.powf(0.8) * pr.powf(0.4) * l.transport.conductivity_w_mk / diameter;
        positive("Shah low-flow vapor enhancement", vapor_enhancement)?;
        positive("Shah low-flow liquid film", liquid_only_film)?;
        Ok(Self {
            liquid_only_reynolds: re,
            liquid_prandtl: pr,
            liquid_only_film,
            vapor_enhancement,
        })
    }

    pub fn regime_i_film_coefficient(self, quality: f64) -> f64 {
        self.liquid_only_film * (1.0 + self.vapor_enhancement * quality.powf(0.817))
    }

    pub fn regime_ii_film_coefficient(self, quality: f64, sat: SaturationEndpoints) -> f64 {
        let re_ls = (1.0 - quality) * self.liquid_only_reynolds;
        self.regime_i_film_coefficient(quality) + shah_gravity_film(sat, re_ls)
    }
}

pub fn muller_steinhagen_heck_gradient(quality: f64, liquid_only: f64, vapor_only: f64) -> f64 {
    (liquid_only + 2.0 * (vapor_only - liquid_only) * quality) * (1.0 - quality).cbrt()
        + vapor_only * quality.powi(3)
}

fn r134a_surface_tension(temperature_k: f64) -> Result<f64> {
    // Mulero, Cachadiña and Parra (2012), R134a coefficients.
    let sigma = 0.05801 * (1.0 - temperature_k / 374.21).powf(1.241);
    positive("R134a surface tension", sigma)?;
    Ok(sigma)
}

/// Shah (2022), equations (5)–(7), (9), (11)–(12), and (20)–(24),
/// for saturated boiling in a plain horizontal round tube.
pub struct ShahBoiling {
    liquid_reynolds_all: f64,
    liquid_conductivity: f64,
    diameter: f64,
    convection_scale: f64,
    liquid_froude: f64,
    vapor_weber: f64,
    boiling_scale: f64,
    pub liquid_prandtl: f64,
}

impl ShahBoiling {
    pub fn from_saturation(sat: R134aSaturation, diameter: f64, mass_flux: f64) -> Result<Self> {
        Self::for_refrigerant(CondenserFluid::R134a, sat, diameter, mass_flux)
    }

    pub fn for_refrigerant(
        fluid: CondenserFluid,
        sat: SaturationEndpoints,
        diameter: f64,
        mass_flux: f64,
    ) -> Result<Self> {
        sat.validate(sat.pressure_pa)?;
        positive("boiling tube diameter", diameter)?;
        positive("boiling mass flux", mass_flux)?;
        let liquid = sat.liquid.transport;
        let density_ratio = sat.vapor.density_kg_m3 / sat.liquid.density_kg_m3;
        let froude = (mass_flux / sat.liquid.density_kg_m3).powi(2) / (9.80665 * diameter);
        let surface_tension = match fluid {
            CondenserFluid::R134a => r134a_surface_tension(sat.temperature_k.0)?,
            _ => extended_surface_tension(fluid, sat.temperature_k.0)?,
        };
        let weber = mass_flux.powi(2) * diameter / (sat.vapor.density_kg_m3 * surface_tension);
        let stratification = if froude < 0.04 {
            0.38 * froude.powf(-0.3)
        } else {
            1.0
        };
        Ok(Self {
            liquid_reynolds_all: mass_flux * diameter / liquid.viscosity_pa_s,
            liquid_conductivity: liquid.conductivity_w_mk,
            diameter,
            convection_scale: density_ratio.sqrt() * stratification,
            liquid_froude: froude,
            vapor_weber: weber,
            boiling_scale: (mass_flux * (sat.vapor.enthalpy_j_kg.0 - sat.liquid.enthalpy_j_kg.0))
                .recip(),
            liquid_prandtl: liquid.prandtl(),
        })
    }

    pub fn evaluate(&self, quality: f64, heat_flux_w_m2: f64) -> Result<(f64, f64)> {
        if !(0.0..1.0).contains(&quality) {
            return Err(Error::Unsupported(
                "Shah boiling requires 0 ≤ vapor quality < 1".into(),
            ));
        }
        nonnegative("boiling heat flux", heat_flux_w_m2)?;
        let reynolds = self.liquid_reynolds_all * (1.0 - quality);
        // As x approaches zero, J tends to infinity and its inverse terms vanish.
        let j = if quality == 0.0 {
            f64::INFINITY
        } else {
            self.convection_scale * ((1.0 - quality) / quality).powf(0.8)
        };
        let bo = heat_flux_w_m2 * self.boiling_scale;
        let psi_nucleate = 1.0 + 560.0 * bo.powf(0.65);
        let psi_convective = 2.0 / j.powf(0.8);
        let psi_suppressed = psi_nucleate * (1.0 + 0.16 / j.powf(0.87));
        let surface_factor = if self.liquid_froude < 0.04 {
            1.0
        } else {
            (2.1 - 0.008 * self.vapor_weber - 110.0 * bo).max(1.0)
        };
        let liquid_film =
            0.023 * reynolds.powf(0.8) * self.liquid_prandtl.powf(0.4) * self.liquid_conductivity
                / self.diameter;
        let film =
            surface_factor * psi_convective.max(psi_suppressed).max(psi_nucleate) * liquid_film;
        positive("boiling film coefficient", film)?;
        Ok((film, reynolds))
    }
}

/// CoolProp HEOS ancillaries sourced to Mulero et al. and Okada et al.
pub fn extended_surface_tension(fluid: CondenserFluid, bubble_k: f64) -> Result<f64> {
    positive("saturation temperature", bubble_k)?;
    let (scale, critical_temperature_k) = match fluid {
        CondenserFluid::R32 => (0.07147, 351.255),
        CondenserFluid::R410a => (0.06238, 344.56),
        CondenserFluid::R134a => return r134a_surface_tension(bubble_k),
    };
    let sigma = scale * (1.0 - bubble_k / critical_temperature_k).powf(1.246);
    positive("refrigerant surface tension", sigma)?;
    Ok(sigma)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::units::PressurePa;

    #[test]
    fn analytical_shah_boiling_matches_independent_equation_evaluations() {
        use crate::{
            model::{SaturatedPhase, Transport},
            units::{EnthalpyJKg, PressurePa, TemperatureK},
        };
        let liquid = SaturatedPhase {
            density_kg_m3: 1230.0,
            enthalpy_j_kg: EnthalpyJKg(210_000.0),
            entropy_j_kgk: 1050.0,
            transport: Transport {
                viscosity_pa_s: 0.00025,
                conductivity_w_mk: 0.085,
                cp_j_kgk: 1420.0,
            },
        };
        let sat = R134aSaturation {
            pressure_pa: PressurePa(450_000.0),
            temperature_k: TemperatureK(285.0),
            critical_pressure_pa: PressurePa(4_059_276.0),
            liquid,
            vapor: SaturatedPhase {
                density_kg_m3: 21.0,
                enthalpy_j_kg: EnthalpyJKg(400_000.0),
                entropy_j_kgk: 1720.0,
                ..liquid
            },
        };
        // Separate scalar evaluation of the published equations. These points
        // exercise convection, low-Froude bubble suppression, and F_st > 1.
        for (d, g, x, q, h_expected, re_expected) in [
            (0.008, 400.0, 0.35, 9500.0, 4_059.967_239_363_43, 8320.0),
            (0.006, 40.0, 0.30, 5000.0, 868.977_123_330_410, 672.0),
            (0.001, 145.0, 0.10, 1000.0, 1_649.872_150_312_99, 522.0),
        ] {
            let boiling = ShahBoiling::from_saturation(sat, d, g).unwrap();
            let (h, re) = boiling.evaluate(x, q).unwrap();
            assert!((h - h_expected).abs() < 1e-8);
            assert!((re - re_expected).abs() < 1e-10);
            assert!(boiling.evaluate(1.0, q).is_err());
            assert!(boiling.evaluate(x, f64::NAN).is_err());
        }
    }

    #[test]
    fn analytical_laminar_pressure_matches_hagen_poiseuille() {
        let (density, viscosity, diameter, speed, length) = (1000.0, 0.001, 0.008, 0.10, 1.25);
        let re = density * speed * diameter / viscosity;
        let drop =
            churchill_darcy(re, 0.0001).unwrap() * length / diameter * density * speed * speed
                / 2.0;
        let analytical = 32.0 * viscosity * length * speed / (diameter * diameter);
        assert!((drop - analytical).abs() < 1e-10);
        assert_eq!(round_tube_nusselt(re, 7.0).unwrap(), 3.66);
    }

    #[test]
    fn analytical_turbulent_reference_and_transition_guard() {
        assert!((round_tube_nusselt(10_000.0, 7.0).unwrap() - 79.491).abs() < 0.002);
        assert!(round_tube_nusselt(3000.0, 7.0).is_err());
    }

    #[test]
    fn analytical_shah_regime_i_reference_and_boundary() {
        use crate::model::{SaturatedPhase, Transport};
        use crate::units::{EnthalpyJKg, PressurePa, TemperatureK};
        let liquid = SaturatedPhase {
            enthalpy_j_kg: EnthalpyJKg(250_000.0),
            entropy_j_kgk: 1000.0,
            density_kg_m3: 1100.0,
            transport: Transport {
                viscosity_pa_s: 0.00016,
                conductivity_w_mk: 0.07,
                cp_j_kgk: 1500.0,
            },
        };
        let vapor = SaturatedPhase {
            enthalpy_j_kg: EnthalpyJKg(400_000.0),
            entropy_j_kgk: 1500.0,
            density_kg_m3: 45.0,
            transport: Transport {
                viscosity_pa_s: 0.000012,
                conductivity_w_mk: 0.013,
                cp_j_kgk: 900.0,
            },
        };
        // Analytical equation fixture. These are illustrative property inputs, not measured data.
        let sat = R134aSaturation {
            pressure_pa: PressurePa(1e6),
            temperature_k: TemperatureK(310.0),
            critical_pressure_pa: PressurePa(4e6),
            liquid,
            vapor,
        };
        let model = ShahRegimeI::from_saturation(sat, 0.008, 320.0).unwrap();
        assert!((model.trial_film_coefficient(0.55) - 3386.589294975176).abs() < 1e-8);
        assert!(model.is_regime_i(0.55));
        assert!(!model.is_regime_i(0.015));
        assert!(ShahRegimeI::from_saturation(sat, 0.002, 320.0).is_err());
        let transition = model.transition_quality().unwrap();
        assert!(!model.is_regime_i(transition - 1e-8));
        assert!(model.is_regime_i(transition + 1e-8));
        let gravity_film =
            model.regime_ii_film_coefficient(0.015, sat) - model.trial_film_coefficient(0.015);
        assert!((gravity_film - 281.27330648117197).abs() < 1e-8);
    }

    fn heos_r134a_reference() -> SaturationEndpoints {
        use crate::model::{SaturatedPhase, Transport};
        use crate::units::{EnthalpyJKg, PressurePa, TemperatureK};

        // Properties from CoolProp 8.0.0 at 1016.6 kPa absolute. Film values
        // come from independent scalar evaluations of the published equations.
        SaturationEndpoints {
            pressure_pa: PressurePa(1_016_600.0),
            temperature_k: TemperatureK(313.150_255_936_922_7),
            critical_pressure_pa: PressurePa(4_059_276.373_791_066_5),
            liquid: SaturatedPhase {
                enthalpy_j_kg: EnthalpyJKg(256_409.626_712_885_66),
                entropy_j_kgk: 1_190.477_913_958_975,
                density_kg_m3: 1_146.738_157_698_778_2,
                transport: Transport {
                    viscosity_pa_s: 0.000_161_448_986_141_151_34,
                    conductivity_w_mk: 0.074_718_698_819_539_46,
                    cp_j_kgk: 1_498.412_479_883_188_8,
                },
            },
            vapor: SaturatedPhase {
                enthalpy_j_kg: EnthalpyJKg(419_428.635_257_592_25),
                entropy_j_kgk: 1_711.055_513_542_809,
                density_kg_m3: 50.085_386_715_567_17,
                transport: Transport {
                    viscosity_pa_s: 0.000_012_372_958_042_977_815,
                    conductivity_w_mk: 0.015_448_522_134_418_245,
                    cp_j_kgk: 1_144.510_345_569_433_4,
                },
            },
        }
    }

    /// Shah's Eq. (7), and Eq. (20) of the 2022 paper: whether a flux is in
    /// Regime I or III at a quality.
    fn published_regimes(sat: SaturationEndpoints, d: f64) -> [impl Fn(f64, f64) -> bool; 2] {
        let (l, v) = (sat.liquid.density_kg_m3, sat.vapor.density_kg_m3);
        let gravity = (9.80665 * d * v * (l - v)).sqrt();
        let pressure = (sat.pressure_pa.0 / sat.critical_pressure_pa.0).powf(0.4);
        [false, true].map(|third| {
            move |flux: f64, x: f64| {
                let velocity = x * flux / gravity;
                let z = ((1.0 - x) / x).powf(0.8) * pressure;
                if third {
                    velocity <= 0.95 / (1.254 + 2.27 * z.powf(1.249))
                } else {
                    velocity >= 0.98 * (z + 0.263).powf(-0.62)
                }
            }
        })
    }

    #[test]
    fn analytical_slow_vapor_turns_follow_the_published_regimes() {
        let sat = heos_r134a_reference();
        let diameter = 0.00838;
        let film = |sat, flux| ShahRegimeI::from_local_properties(sat, diameter, flux).unwrap();
        // Regime I at the dew point: Eq. (7) with Z = 0. The other values come
        // from a bisection of the published conditions outside this program.
        let at_dew = 150.704_404_273_608_62;
        assert!(
            film(sat, 1.000_001 * at_dew)
                .slow_vapor_turns()
                .unwrap()
                .is_none()
        );
        for (flux, turns) in [
            (150.7, [0.999_998_430_703, 0.463_492_783_870]),
            (149.0, [0.996_361_565_422, 0.479_310_746_235]),
            (142.0, [0.957_674_860_893, 0.561_064_983_325]),
            (134.5, [0.790_911_810_797, 0.771_264_334_416]),
            // Too slow for any Regime I.
            (134.48, [0.781_135; 2]),
            (60.0, [0.781_135; 2]),
        ] {
            let found = film(sat, flux).slow_vapor_turns().unwrap().unwrap();
            for (found, turn) in found.into_iter().zip(turns) {
                assert!((found - turn).abs() < 1e-7, "{flux}: {found} for {turn}");
            }
        }
        let mut before = 0.99;
        for short in [1e-3, 1e-5, 1e-7, 1e-9, 1e-12] {
            let slow = film(sat, (1.0 - short) * at_dew);
            let [first, _] = slow.slow_vapor_turns().unwrap().unwrap();
            assert!(first > before && first <= 1.0, "{short}: {first}");
            before = first;
        }
        // Regime I lies between the turns and nowhere else.
        for reduced_pressure in [0.03, 0.1, 0.25, 0.45, 0.6, 0.9] {
            let sat = SaturationEndpoints {
                critical_pressure_pa: PressurePa(sat.pressure_pa.0 / reduced_pressure),
                ..sat
            };
            let [regime_i, _] = published_regimes(sat, diameter);
            for share in 30..100 {
                let flux = at_dew * f64::from(share) / 100.0;
                let [first, last] = film(sat, flux).slow_vapor_turns().unwrap().unwrap();
                for x in (1..1000).map(|x| f64::from(x) / 1000.0) {
                    assert_eq!(
                        (last..first).contains(&x),
                        regime_i(flux, x),
                        "{reduced_pressure}, {flux}, {x}: {first} to {last}"
                    );
                }
            }
        }
    }

    #[test]
    fn analytical_gravity_film_ends_near_the_dew_point() {
        let sat = heos_r134a_reference();
        let film = ShahRegimeI::from_local_properties(sat, 0.00838, 75.0).unwrap();
        let span = |high: f64, low: f64| {
            let forward = film.regime_ii_span_film([high, low], 0.5 * (high + low), sat);
            let back = film.regime_ii_span_film([low, high], 0.5 * (high + low), sat);
            assert_eq!(forward, back);
            forward
        };
        // One regime over the whole span: the film halfway.
        let point = 0.5 * (0.99 + 0.9);
        assert_eq!(span(0.99, 0.9), film.regime_ii_film_coefficient(point, sat));
        assert_eq!(span(1.0, 0.99), film.trial_film_coefficient(0.995));
        assert!(film.regime_ii_film_coefficient(0.989, sat) > 2.0 * span(1.0, 0.99));
        // Both: the resistances to heat of 2,000 thin slices, one after another.
        for low in [0.97, 0.985, 0.9899] {
            let slices = 2000;
            let step = (1.0 - low) / f64::from(slices);
            let resistance: f64 = (0..slices)
                .map(|slice| {
                    let x = low + (f64::from(slice) + 0.5) * step;
                    if ShahRegimeI::is_near_dew_point(x) {
                        film.trial_film_coefficient(x).recip()
                    } else {
                        film.regime_ii_film_coefficient(x, sat).recip()
                    }
                })
                .sum();
            let mean = f64::from(slices) / resistance;
            assert!((span(1.0, low) / mean - 1.0).abs() < 0.02, "{low}");
        }
        // No jump as a span starts to reach across.
        for (one, both) in [
            ((0.99, 0.95), (0.990_000_1, 0.95)),
            ((1.0, 0.99), (1.0, 0.989_999_9)),
        ] {
            assert!((span(one.0, one.1) / span(both.0, both.1) - 1.0).abs() < 1e-4);
        }
    }

    #[test]
    fn analytical_lowest_condensing_flux_keeps_out_shah_regime_iii() {
        let sat = heos_r134a_reference();
        for (reduced_pressure, diameter) in [
            (0.03, 0.007),
            (0.25, 0.00838),
            (0.35, 0.0064),
            (0.6, 0.011),
            (0.9, 0.0085),
        ] {
            let sat = SaturationEndpoints {
                critical_pressure_pa: PressurePa(sat.pressure_pa.0 / reduced_pressure),
                ..sat
            };
            let film = |flux| ShahRegimeI::from_local_properties(sat, diameter, flux).unwrap();
            let lowest = 100.0 * film(100.0).lowest_flux_ratio();
            assert!((film(lowest).lowest_flux_ratio() - 1.0).abs() < 1e-12);
            let [_, third] = published_regimes(sat, diameter);
            let qualities = || (10..=990).map(|x| f64::from(x) / 1000.0);
            assert!(qualities().all(|x| !third(1.000_001 * lowest, x)));
            assert!(qualities().any(|x| third(0.999_999 * lowest, x)));
        }
        let film = ShahRegimeI::from_local_properties(sat, 0.00838, 100.0).unwrap();
        assert!((100.0 * film.lowest_flux_ratio() - 56.300_149_863_058).abs() < 1e-9);
        // The published data end at the vapor Reynolds number of 35,000 in small
        // tubes and at 100 kg/(m²·s) in these.
        assert_eq!(ShahRegimeI::lowest_published_flux(sat, 0.00838), 100.0);
        let small = ShahRegimeI::lowest_published_flux(sat, 0.004);
        assert!((small - 35_000.0 * sat.vapor.transport.viscosity_pa_s / 0.004).abs() < 1e-9);
    }

    #[test]
    fn analytical_dew_point_flux_carries_the_regime_boundary() {
        let sat = heos_r134a_reference();
        let film = |flux| ShahRegimeI::from_local_properties(sat, 0.00838, flux).unwrap();
        let (enough, short) = (film(150.71), film(150.69));
        let boundary = enough.transition_quality().unwrap();
        assert!(short.transition_quality().is_err());
        // Slower vapor takes the boundary of that flux and keeps its own film.
        let carried = short.at_least_dew_point_flux();
        assert!((carried.transition_quality().unwrap() - boundary).abs() < 1e-3);
        assert_eq!(
            carried.trial_film_coefficient(0.5),
            short.trial_film_coefficient(0.5)
        );
        let kept = enough
            .at_least_dew_point_flux()
            .transition_quality()
            .unwrap();
        assert_eq!(kept, boundary);
        // Regime I ends at the same quality on both sides of that flux.
        let [first, last] = short.slow_vapor_turns().unwrap().unwrap();
        assert!((last - boundary).abs() < 1e-3 && first > 0.9999);
    }

    #[test]
    fn analytical_shah_small_tube_low_flow_reference_and_guards() {
        let sat = heos_r134a_reference();
        let film = ShahLowFlow::new(sat, 0.0058, 42.0).unwrap();
        assert!((film.regime_i_film_coefficient(1.0) - 979.165_121_320_553_1).abs() < 1e-9);
        assert!((film.regime_ii_film_coefficient(0.3, sat) - 1_224.411_345_824_627_2).abs() < 1e-9);
        assert!(
            (film.regime_ii_film_coefficient(0.99, sat) - 4_082.678_280_895_085_7).abs() < 1e-8
        );
        assert!(
            ShahLowFlow::new(sat, 0.0058, 48.0)
                .err()
                .unwrap()
                .to_string()
                .contains("Fr_LT")
        );
        assert!(ShahLowFlow::new(sat, 0.0061, 42.0).is_err());
    }

    #[test]
    fn analytical_shah_stratified_root_and_two_film_equations() {
        let sat = heos_r134a_reference();
        let model = ShahStratifiedR134a::new(sat, 0.00838, 55.0).unwrap();
        let quality = model.transition_quality().unwrap();
        assert!((quality - 0.211_189_345_393_924_6).abs() < 1e-11);
        let film = model.film.regime_ii_film_coefficient(0.55, sat);
        assert!((film - 1_553.279_904_558_72).abs() < 1e-8);
        let film = model.regime_iii_film_coefficient(0.15, sat);
        assert!((film - 571.918_668_286_838_5).abs() < 1e-8);
        assert!(ShahStratifiedR134a::new(sat, 0.00838, 50.0).is_err());
    }

    #[test]
    fn analytical_muller_steinhagen_heck_pressure_gradient_limits_and_reference() {
        assert_eq!(muller_steinhagen_heck_gradient(0.0, 80.0, 1200.0), 80.0);
        assert_eq!(muller_steinhagen_heck_gradient(1.0, 80.0, 1200.0), 1200.0);
        assert!(
            (muller_steinhagen_heck_gradient(0.55, 80.0, 1200.0) - 1205.0479753003417).abs() < 1e-9
        );
    }
}
