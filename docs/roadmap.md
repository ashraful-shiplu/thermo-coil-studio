# Roadmap

Version 1.0.0 is the first public release. This page says what comes next, and for each capability which evidence it has and what is still missing. [Known limitations](known-limitations.md) has the details for daily use.

## Next steps

**Measurements.** These would improve the program most. A useful test report states the coil dimensions, the circuit paths, the inlet states, the mass flows, the absolute pressures at both ends, the duty, the pressure losses and their uncertainty.

- Complete condensers and evaporators with several circuits: duty, pressure losses and the flow of each circuit.
- Plain-fin coils in slow air, with inline tubes, with fins 4 mm or more apart, and with 12.7 mm tubes below 2 m/s.
- Louvered coils, and slit fins on 7 mm tubes with strips on one side.
- Inner-grooved 7 mm and 5 mm tubes: condensing film and complete coils.
- Face velocities of an outdoor unit with the fan in front and of one with the fan on top, and the air split between the slabs of a V.
- Condensing R32 at low mass flux, and refrigerant pressure loss at low mass flux.
- Microchannels: pressure and vapor quality at both ends of a test section on the same run, and complete coils.
- A coil with a shorter tube row, a bent coil, and a coil with subcooling circuits.

**Models.**

- Condensation in ordinary bores where gravity alone drives the flow (Shah's Regime III).
- Microchannel evaporation through dryout to superheat.
- An R134a evaporator from a low-quality inlet to superheat in plain tubes.
- Wet air films outside the four-row data of Wang and of Pirompugd, and the air pressure loss of partly wet coils.
- Phase separation in distributors and headers, and its effect on parallel circuits.
- Fan speeds between the entered curves, motor and drive losses.

**Program.**

- Tests on a separate Windows computer, and signed packages.
- Global sensitivity and uncertainty of a design study, and fabrication limits of single processes.
- Import of results from other flow programs, detailed CAD drawings, REFPROP, frost and transient operation.

## Refrigerant and water side

| Capability | Evidence | Open |
| --- | --- | --- |
| Dry R134a, R32 and R410A condensers from vapor to subcooled liquid (Shah) | Phase boundaries, mesh studies, a separate calculation with native CoolProp. [Staggered coils](validation.md#staggered-refrigerant-condensers) · [R134a](validation.md#complete-dry-r134a-condenser) · [R32 and R410A](validation.md#dry-r32-and-r410a-condensers) | Complete measured coils |
| Condensers with slow vapor, down to Shah's Regime III | 52 measured films: 9% off on average for R134a, 10% too low for R410A. A refused coil names a flow at which it rates. [Films](validation.md#condensers-with-slow-vapor) · [Refusals](validation.md#condensers-with-too-little-refrigerant-flow) | R32 films, pressure losses, Regime III |
| Low-flow condensers in 5.8–6.0 mm tubes, and a stratified R134a section | Separate film and friction calculations, mesh studies. Friction is about twice a published estimate at 75 kg/(m²·s). [Low flow](validation.md#dry-low-flow-r134a-condenser) · [Stratified](validation.md#dry-stratified-r134a-condensing-section) · [Friction](validation.md#low-flow-condenser-pressure-loss-diagnostic) | Matched pressure measurements |
| R32 and R410A evaporators from liquid to superheat, dry and wet | Phase boundaries, partial dryout, balances and mesh studies with native CoolProp. [Full path](validation.md#full-path-evaporators-and-two-phase-finned-microchannels) · [Boiling sections](validation.md#saturated-boiling-and-custom-mixtures) | Measured tubes and coils |
| Dry R134a evaporation at low and high vapor quality | Separate equations for the film, dryout and mist, mesh studies. [Low quality](validation.md#dry-r134a-evaporating-section) · [High quality](validation.md#high-quality-dry-r134a-evaporator) | One path from low quality to superheat, measured coils |
| Inner-grooved tubes in condensers, evaporators and water coils | Films and friction compared with published tube tests. [Evidence](validation.md#inner-grooved-tubes) | 7 mm and 5 mm tubes, complete coils |
| Water coils, dry and with condensation from the air | One complete dry coil measured: duty +10.5%. Four wet points: cooling 17.5% too high on average. [Dry](validation.md#dry-cross-counterflow-circuitry-and-taylor-coil-c) · [Wet](validation.md#published-plain-fin-coil-campaign) | Coils with a fully documented circuit |
| Properties: embedded CoolProp tables, native CoolProp, ideal humid air | Checks against direct CoolProp calls, and of liquid R410A against NIST measurements. [Native CoolProp](validation.md#native-coolprop-and-dry-airside-prediction) · [NIST](validation.md#condensers-with-slow-vapor) | Coil models for mixtures other than R410A |

## Air side

| Capability | Evidence | Open |
| --- | --- | --- |
| Dry staggered plain fins (Wang, Chi and Chang 2000) | Seven measured films: mean absolute error 16%. The range follows the tests in the paper. [Films](validation.md#published-plain-fin-coil-campaign) · [Airflow](validation.md#plain-fin-correlation-in-slow-and-fast-air) · [12.7 mm tubes](validation.md#tubes-of-127-mm-after-expansion) | Independent coils in slow air and with large tubes |
| Plain-fin channel film outside that range (Stephan 1959) | Compared with the Wang correlation on 80 illustrative coils: heat up to 23% higher and 38% lower. [Comparison](validation.md#plain-fin-channel-film-against-the-wang-correlation) | Measured inline and single-row coils, wide fins |
| Slit fins | Compared with coils to which they were fitted: six of the 56 with larger tubes, and eight with 5.2 mm tubes. [Larger tubes](validation.md#slit-fins-on-tubes-of-about-7-mm-and-larger) · [5 mm tubes](validation.md#louvered-and-slit-fins-from-their-dimensions) | Independent coils |
| Louvered fins on round and flat tubes, herringbone fins | Separate restatements of the published equations, balances and mesh studies. [Louvers](validation.md#louvered-and-slit-fins-from-their-dimensions) · [Flat tubes](validation.md#dry-louvered-microchannel-rating) · [Herringbone](validation.md#dry-herringbone-fin-rating) | Measured coils, friction of one louvered row |
| Fully wet and partly wet plain fins, wet flat-tube louvers | Published equations, separate fin solutions, condensate balances. [Predicted films](validation.md#predicted-airside-film-and-core-pressure) · [Partly wet](validation.md#predicted-partly-wet-plain-fin-rating) · [Fin conduction](validation.md#wet-and-partly-wet-plate-fins) | Other coil depths, partly wet pressure loss |
| Fin efficiency (Schmidt 1949) | Within −4.4 to +1.6% of two-dimensional finite elements on 168 cells. [Evidence](validation.md#plate-fin-efficiency-by-schmidts-formula) | Contact resistance |
| Uneven inlet air | An even map gives the results without a map, uneven maps conserve air, water and energy. [Face maps](validation.md#face-maps-with-per-lane-calculated-air-films) · [Partly wet](validation.md#partly-wet-face-lanes) | Coils measured in uneven air |

## Coil layout and circuits

| Capability | Evidence | Open |
| --- | --- | --- |
| Up to 64 parallel circuits with or against the air | Copies of one circuit reproduce it, flows balance to one outlet pressure, and an analytical counterflow solution. [Circuits](validation.md#parallel-refrigerant-circuits-and-extended-applicability) · [Large coils](validation.md#more-than-16-parallel-circuits) · [Counterflow](validation.md#dry-cross-counterflow-circuitry-and-taylor-coil-c) | Measured circuit flows |
| Hairpin circuits, tees and Y-joints | Flow splits and joint losses by hand, random editing and joining of illustrative coils. [Hairpins](validation.md#hairpin-circuits) · [Y-joints](validation.md#y-joints-between-circuits) · [Different rows](validation.md#joints-between-circuits-in-different-rows) | Measured joint losses, mixing of two phases |
| Subcooling circuits after a liquid header | Mass closes in both stages within 10⁻¹², energy within 10⁻⁶. [Evidence](validation.md#subcooling-circuits-after-a-liquid-header) · [Slow settling](validation.md#subcooling-circuits-that-settle-slowly) | Measured coils, separation of liquid and vapor |
| Sized headers | Wide headers give the heat of ideal junctions within 10⁻⁶, and the header losses close the momentum balance. [Evidence](validation.md#sized-round-tube-headers-and-a-pressure-balanced-segment-split) | Measured header pressures, gravity |
| Two coil segments side by side, stacked or in a V | Two copies give exactly twice one coil, unequal segments balance to one outlet pressure. [Evidence](validation.md#two-coil-segments) | Measured V and A coils |
| Bent coils | Row lengths and bend airflow by hand. [Evidence](validation.md#bent-coils) | Measured bent coils |
| Tube rows of different length | Each stretch matches a coil with its rows and air velocity within 0.2%, and all stretches share one pressure loss. [Evidence](validation.md#tube-rows-of-different-length) | A measured coil with a shorter row |

## Fans and cabinet

| Capability | Evidence | Open |
| --- | --- | --- |
| Fan curves at several speeds, with external resistance | The operating point agrees with a separate bisection at given airflows. [Dry](validation.md#dry-fan-and-system-operating-point) · [Condensers](validation.md#complete-dry-condenser-fan-operating-point) · [Wet](validation.md#fully-wet-fan-and-system-operating-point) · [Curves](validation.md#fan-curves-and-condenser-temperature-checks) | Installed fans |
| Calculated cabinet airflow with fans in front of the coil or on top | Flow solver compared with published and analytical flows, cabinets on three grids. [Evidence](validation.md#calculated-cabinet-airflow) · [Air film at the fan airflow](validation.md#air-film-at-the-airflow-of-the-fans) · [Several fans](validation.md#fan-power-shared-ducts-segment-means-and-applicability) | Measured face velocities |

## Microchannels

| Capability | Evidence | Open |
| --- | --- | --- |
| Dry R32 and R410A condensers from vapor to subcooled liquid | Phase boundaries, two balanced passes, mesh studies and native CoolProp. [Evidence](validation.md#full-path-microchannel-condensers) | Measured coils, uneven quality in headers |
| R32 and R410A evaporation up to dryout, dry and wet | Phase boundaries, moisture balances and mesh studies. [Evidence](validation.md#full-path-evaporators-and-two-phase-finned-microchannels) · [Subcooled entry](validation.md#low-flow-condensers-subcooled-entry-and-wet-louvers) | Dryout, mist and superheat, measured coils |
| Water and subcooled refrigerant with several passes and uneven flow in the headers | Analytical duct and pressure checks, mesh studies. [Passes](validation.md#dry-liquid-microchannels-with-several-passes) · [Headers](validation.md#distributed-liquid-microchannel-headers) | Measured tube flows |
| Saturated condensation in rectangular ports: point, section and test campaign | Values read from published figures: friction 7 to 52% off and film 19 to 57% off, depending on specimen and model. [Points](validation.md#saturated-rectangular-port-condensation-diagnostic) · [Friction](validation.md#rectangular-port-straight-friction-candidate) · [Sections](validation.md#axial-rectangular-port-condensation) | Matched pressure and quality at both ends |
| R410A take-off of liquid and vapor in a vertical header | Published correlation at given branch flows. [Applicability](physics-models.md#r410a-vertical-header-phase-take-off) | R32, and coupling to the coil |

## Studies, files and app

| Capability | Evidence | Open |
| --- | --- | --- |
| Automatic selection of the models from coil type and duty | All 57 examples rated, and thousands of varied coils compared with their stored models. [Examples](validation.md#examples-that-open-as-their-files-describe-them) · [Saved projects](validation.md#saved-projects-that-follow-your-changes) | |
| Design studies: sweeps, sampling and a genetic search, with mass, cost and manufacturing limits | Equal results on one and on many processor cores, exact continuation after a stop, cost by hand. [Studies](validation.md#design-studies-manufacturing-and-cost) · [Stops](validation.md#design-studies-that-keep-every-rated-design) · [Genetic search](validation.md#genetic-search-and-circuit-length-ratio) · [Air films](validation.md#air-films-for-each-design-of-a-study) | Global sensitivity, other search methods |
| Reports in HTML and XLSX, data in CSV and JSON | Same numbers as the rating on all 57 examples, and every value outside a published range is listed. [Evidence](validation.md#reports-that-show-extrapolations-and-the-real-status) · [Export checks](validation.md#visualization-and-reports) | Direct PDF export |
| STEP export of fins, tubes, bends and joints | OpenCascade finds every solid valid and closed, and the volumes exact. [Evidence](validation.md#saved-results-and-step-geometry) · [Y-joints](validation.md#y-joints-clear-of-other-parts) | Headers and tube sheets, checks in other CAD programs |
| Comparison with measured data and calibration of one factor | Analytical campaign, and two published theses. [Evidence](validation.md#experimental-validation-and-calibration) · [CETIAT coil, not compared yet](pardo-2019-coil-observations.md) | Several factors, prediction intervals |
| Desktop app for Windows with a 3D view | Automated tests of the pages without a window, and checks on screen. [Files and forms](validation.md#design-study-form-and-desktop-files) | A walk through the whole manual on screen |