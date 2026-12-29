# User manual

[Windows guide](windows.md) · [Known limitations](known-limitations.md) · [What has been verified](validation.md)

## Projects

The app opens a blank round-tube project. Choose **New** or press **Ctrl+N** to start a blank round-tube or microchannel project. Enter geometry and operating conditions in the project tree. **Open**, **Save** and **Save as** use the Windows file dialogs, so you can keep an incomplete project anywhere and reopen it later. Starting another project or closing the window asks first when there are unsaved changes.

**Run rating** checks inputs and runs the solver on a background thread. **Results** shows outlet values for each segment in fluid-path order. Hover to read the physical row, tube position, cell and local states. Air temperatures are local air-streamtube outlet temperatures.

Use **Examples** to open a built-in refrigerant or water coil as its file in the program's `examples` folder describes it. The app asks before switching examples if the current project has unsaved changes. Of the 43 examples, 34 use automatic model selection, which follows your changes. The [other nine](validation.md#saved-projects-that-follow-your-changes) keep the models of their files, because automatic selection would choose others. The status bar says so when you open one. If you change such a coil, press **Select models automatically** in **Simulation setup**. **Setup** shows the graphics backend and checks an optional native CoolProp library. [Windows guide](windows.md)

Use the project tree to edit geometry, tube fluid, air boundary conditions, materials and simulation setup. Dimensions in the inspector are entered in millimetres, temperatures in Celsius, pressure in kPa absolute and mass flow in kg/s.

Enter tube diameters as they are in the finished coil, after expansion into the fins. With the size before expansion, the air pressure loss of plain fins comes out [1 to 6% too low](validation.md#tubes-of-127-mm-after-expansion).

A round-tube coil has the views **Isometric**, **Front**, **Tube bank** and **3D core**, a flat-tube coil **Port section** and **3D core**. With two segments, **Segments** draws both.

**Save** also keeps the results. The rating and the Design Discovery study, with its setup, go to a second file beside the project, named after it: `Condenser.json` keeps them in `Condenser.results.json`.

**Open** restores them and shows **Results**. A saved rating is restored only when its inputs are those of the project, so a project edited outside the app opens without it, and the status bar says so. It also says when a rating was made with another version of ThermoCoil Studio. Run the project again then, because results can differ.

Keep both files together when you copy or send a project. The project file stays plain inputs, which the command line reads. A finished rating or study counts as an unsaved change, so closing asks first. [Results file](project-format.md#results-saved-beside-a-project)

A project embeds material properties. Supply a source for every material record. **Materials → Save to catalog** copies the current material into your SQLite catalog under its ID. Opening another project loads that project's own snapshots.

**About** shows the program version, the developer and the contact address.

## Simulation setup

In **Simulation setup**, choose the **Coil type** (fin-and-tube or microchannel) and the **Duty** (condenser, evaporator or water coil). The app picks the rating model, air-side correlation, air film and property providers. It shows its choice and the reason.

If no published model covers the bore and mass flux, it uses the nearest one and says so. Tick or clear **Correlation range › Allow extrapolation beyond published correlation ranges** to choose. When it is ticked (the default), **Results** and the exported report list every quantity outside its source data under **Outside published correlation ranges**. Treat those results as unvalidated estimates. Clear it to stop at the first published limit. Physics and property limits apply either way. Where a one-click fix exists, such as **Use uniform inlet air**, the app offers it.

Use **Circuitry** to split any round-tube coil into parallel circuits: water, refrigerant condensers and evaporators, and wet coils. The solver balances the flow so every circuit ends at the same outlet pressure, and it reports each circuit's flow, duty, subcooling or superheat. Choose **Air film → Measured value** to use a supplier or test film instead.

A project that you save with automatic selection still follows your changes after you open it again. The app keeps the selection on wherever that leaves an opened project just as it was saved. Any other project, such as one whose file names a special model, keeps its own models, and the status bar says so when you open it. So does a coil that was rated already if automatic selection would refuse it. Press **Select models automatically** to have others chosen. Changing the coil type, the duty or the air film on this page does the same. When the models of such a project refuse it and automatic selection would take others, the status bar says so. If the saved models cannot run at all, for example with a stored air film of 0, the app selects others when it opens the project.

From the command line, `thermocoil rate <project> --duty fin-tube-condenser` selects the models automatically. Add `--published-only` to stop at published limits. [Selection rules](physics-models.md#duty-based-model-selection)

Enter the hairpin bend and U-joint loss coefficients and choose the mesh and memory budget. Until a U-joint value is entered, U-joints use the hairpin bend coefficient. **Y-joint loss K** applies to the joined flow of a Y-joint and follows the U-joint value until entered; take it from the fitting supplier. The example inputs are illustrative.

Use the CLI `mesh` command to compare mesh sensitivity before relying on a discretization. Start coarse, at 8–16 cells per tube leg, and refine only while the duty still changes. Run time grows with the cell count.

Parallel circuits first balance their flows over several trials. While they do, the progress bar reads "Balancing circuit flows · trial N · cells done/total" for the circuits being re-rated. It then counts the cells of the final recorded rating. Circuits that do not share tube positions are re-rated only when their own flow changes, and they run in parallel on every CPU core. The result does not depend on the number of cores. A large illustrative R410A condenser with native CoolProp, at 8 cells per leg, takes about 2 s on a 12-thread PC when its circuits run with the air. Against the air, which couples the rows, it takes about 4 s. [Benchmark](benchmarks.md#complete-ratings) Thousands of cells per leg add hours without changing the answer.

## Airflow and air film

Under **Airside › Airflow**, choose **Volume flow** to enter the moist-air volume flow at the inlet dry bulb, humidity and absolute pressure. The inspector shows the dry-air mass flow `V̇/v` and the inlet moist-air density it calculates. Choose **Dry-air mass flow** to enter the mass directly. Switching converts the current value. A fan/system operating point resolves the airflow itself. In project JSON the volume is `air.volume_flow_m3_s`. [Airflow conversion](physics-models.md#volumetric-airflow-input)

In automatic mode the air film is calculated from the geometry and the airflow. Plain fins on one row or a staggered bank, and herringbone fins on a staggered bank, use the correlations of Wang and colleagues inside their tested range. For plain fins on tubes up to 10.1 mm, that is a face velocity of about 0.3 to 6 m/s. On 12.7 mm tubes it is about 0.5 to 4 m/s.

Every other bank with plain fins uses the plain-fin channel film: inline banks of two or more rows, and all banks outside that range. That film is based on the clear fin spacing `s`, the hydraulic diameter `2s`, the channel velocity and the Reynolds number. This estimate leaves out how the tubes disturb the air. It can be too high, mostly below 2 m/s face velocity, or too low, mostly in faster air and with [fins 4 mm or more apart](validation.md#wide-fins). So leave a margin or enter a measured film.

**Results** shows these values under **Calculated air film (plain-fin channel)**. It also shows the tube-side film under **Tube-side film**, as the length-weighted mean and the range over all cells. Hover a cell in the profile to read its local tube-side film, Reynolds number and air film. In a cabinet, or with an entered face map, each part of the face uses the film of its own air.

Bare tubes, fins with supplier data, and herringbone, louvered and slit fins on inline banks still need an entered film. [Air film rules](physics-models.md#duty-based-model-selection) · [Channel model](physics-models.md#calculated-plain-fin-channel-air-film)

The air film is calculated, unless you choose **Air film › Measured value** in **Simulation setup** and enter a sourced coefficient. Within their tested range, the app uses the dry or the fully wet correlations of Wang and colleagues, and the rating also gives the core air pressure drop. The calculated core pressure drop, film, Colburn factor, friction factor and mixed-outlet absolute pressure appear in **Results**. [Dry example](../examples/dry-predicted-airside.thermocoil.json) · [Fully wet example](../examples/wet-predicted-airside.thermocoil.json) · [Applicability limits](physics-models.md#predicted-airside-convection-and-core-pressure-drop)

An air film that is a fixed value does not follow the dimensions or the airflow. Where a correlation could calculate the film, **Geometry**, **Airside** and **Simulation setup** say so. Choose **Air film → Correlation** to have it calculated.

A project file holds a measured film as a number, and the calculated film of many wet coils too. When you open a project, the app compares that number with the film it calculates. If they are equal, **Correlation** is chosen and the film follows your changes. Otherwise it is a **Measured value** and stays. A measured film that equals the calculated one therefore opens as **Correlation**.

Under **Airside**, create a face map and select tiles to edit relative dry-air mass flux and optional dry-bulb and humidity inputs. The map is normalized to the total dry-air mass flow. X follows tube length and Y points upward. The face map works with inline and staggered fin-and-tube coils and with microchannel cores, for condensers, evaporators and water coils, on the serial path or parallel circuits.

With **Air film › Correlation**, each face lane recalculates the film at its own inlet air and face mass flux. **Results** and the Excel **Air Distribution** sheet list each lane's dry-air flow, inlet and outlet air, film and, where predicted, air pressure change. With the partly wet Pirompugd model, each lane solves its own wet area; **Results** gives the range and the Air Distribution sheet each lane's value.

An entered face map cannot be combined with a fan curve or a cabinet; **Remove face map** returns to even air. A cabinet calculates the uneven air over the face and the fans' airflow together. [Physics and limits](physics-models.md#nonuniform-inlet-air-face-maps)

## Fins

Choose plain, herringbone, louvered or slit (bridge) plate fins for a round-tube project. Louvered fins need the height of the louver above the fin sheet and its pitch along the airflow. Slit fins need the height of a raised strip above the sheet, its width along the airflow and the number of slits the air crosses over one tube row. Strips side by side count once. If strips stand on both sides of the sheet, enter the height on one side and tick **Strips on both sides of the fin**.

Fin area, fin mass and fin efficiency are calculated. Louvered banks of two or more staggered rows, and slit fins on one row or a staggered bank, get a predicted air film and air pressure drop. One louvered row gets a film only.

Slit fins on tubes of about 7 mm and larger use a correlation from 56 measured coils, which needs the slit width. If you do not know the width, leave it at 0. The film is then an estimate, as it is on smaller tubes: 1.5 times the plain-fin film, where measured slit coils with 5 mm tubes reached 1.1–1.6. In the estimate, slit height and count change the air pressure drop, not the film. Enter a measured film when you have one.

Changing the fin profile clears the stored film, because it belongs to the other fins, and turns on automatic model selection. The app then calculates the film where a correlation applies. For a measured film of the new fins, choose **Measured value** again. Entering the slit width for the first time, or setting it back to 0, also turns on automatic selection, unless you entered the film yourself. Other fin changes leave an air film that is a fixed value as it is, and the page says so where a correlation could calculate it.

Projects saved with supplier area, mass and efficiency keep those inputs, and the profile list shows them as supplier data. Choose plain, wavy (corrugated), louvered or bare for a microchannel project. For plain and wavy webs, enter pitch, thickness, material and a prescribed air film. [Fin applicability](physics-models.md#additional-fin-profiles)

For dry herringbone fins, start with the hot-water example under **Examples → Water coils**, or the R32 or R410A examples under **Examples → Refrigerant coils**. In **Geometry**, enter the corrugation’s projected half-wavelength and peak-to-valley depth. Within its tested range the app then takes the correlation **Wang et al. (1999) · dry herringbone fin**. Results show the predicted air film and core static pressure change. The displayed fin sheets represent the core envelope. Generate the same starting projects with `thermocoil example <output> --herringbone-airside` and add `--condenser --condenser-fluid r32` or `--condenser --condenser-fluid r410a` for a refrigerant project. [Applicability](physics-models.md#dry-herringbone-fin-airside-prediction)

For partly wet airside prediction, open **Examples → Water coils → Chilled water · predicted partly wet airside**. The example uses the correlation **Pirompugd et al. (2007) · partly wet plain fin**. The app keeps it while the coil stays inside its range, but never chooses it for another project, so start from this example. Results show the sensible film, mass film, external wet area and condensate. The airflow must stay within the documented range. With a face map or bend air flow factors, every face lane must stay within it and is solved for its own wet area. This model gives no air pressure loss. [Illustrative project](../examples/wet-partly-predicted-airside.thermocoil.json) · [Applicability](physics-models.md#predicted-partly-wet-plain-fin-transfer)

## Refrigerants and native CoolProp

In **Tube fluid**, select **CoolProp HEOS** to enter a refrigerant name, **Load refrigerant catalog** for pure and predefined blend names, or **Create blend** for your own composition. Enter each component and its mole fraction so the fractions sum to 1.

Choose an inlet pair and select **Check inlet state** to see the phase and properties. If an inlet pair is unavailable for a particular blend and state, the diagnostic displays the error from CoolProp. Use **Setup** to verify the library.

Air inputs include relative humidity, humidity ratio and dew point. Native humid air also accepts wet bulb. [Windows guide](windows.md)

For native CoolProp, pick the DLL or SO with **Browse** in **Setup**, **Tube fluid** or **Airside**, or set `THERMOCOIL_COOLPROP` before launch. Choose the desired provider explicitly. **Load refrigerant catalog** in **Tube fluid** lists the library's fluids. On Windows, place any accompanying runtime DLLs next to the CoolProp DLL. Dry Wang and dry fan/system ratings accept native humid air. Wet chilled-water ratings use ideal humid air and can use native CoolProp on the water side.

## Condensers

For R32 or R410A, choose its built-in table as the provider in **Tube fluid**, or **CoolProp HEOS** and enter the name R32 or R410A. The rating model follows the refrigerant. Each example uses a built-in table. Use absolute pressure with enthalpy or quality for an inlet within the saturation interval. R410A's temperature changes through condensation and outlet subcooling is measured from its bubble temperature. [R32 example](../examples/dry-r32-condenser.thermocoil.json) · [R410A example](../examples/dry-r410a-condenser.thermocoil.json) · [Applicability](physics-models.md#complete-dry-r32-and-r410a-condensers)

The built-in predicted-airside condenser examples use clean staggered plain fins and calculate the airside film and core static pressure drop. To use a measured or supplied film instead, choose **Air film › Measured value** in **Simulation setup**. [Airside ranges](physics-models.md#predicted-airside-convection-and-core-pressure-drop)

Open the [complete condenser example](../examples/dry-r134a-condenser.thermocoil.json) to follow superheated vapor through condensation to subcooled liquid. It uses **Dry R134a condenser** and the **HEOS R134a phase-resolved table**. The results report the refrigerant dew point, Shah regime change and bubble point along the fluid path. The chart marks these positions by distance. A liquid outlet reports subcooling in K.

For condensers with little flow in small bores, near 5.8–6.0 mm, the app picks **Dry low-flow R32 condenser** or **Dry low-flow R410A condenser** by itself. The low-flow examples show inlet vapor, condensation and outlet subcooling. [Low-Froude condenser](physics-models.md#dry-low-froude-condensers)

For low-flow R134a, open the small-tube example. The app takes the model **Dry low-flow R134a condenser** by itself when the bore and flow are closest to its data, with the phase-resolved R134a table or native CoolProp. The example starts with superheated vapor and reports the dew point, the quality-0.99 regime change and the bubble point. The CLI can generate the same project with `example <output> --condenser --condenser-low-flow`. [Low-flow example](../examples/dry-r134a-low-flow-condenser.thermocoil.json) · [Applicability](physics-models.md#dry-low-flow-r134a-condenser)

The model **Dry stratified R134a condenser** covers a two-phase path from Regime II to III in a narrow range of bore, flow and pressure. Automatic selection takes it only within that range and with extrapolation off. The [stratified example](../examples/dry-r134a-stratified-condenser.thermocoil.json) names it and keeps it. Use absolute pressure paired with quality or enthalpy in **Tube fluid**. The results show the outlet quality and the distance to the regime boundary when crossed. The CLI generates the matching example with `example <output> --condenser --condenser-stratified`. [Applicability](physics-models.md#dry-stratified-r134a-condensing-section)

Open the [illustrative R134a project](../examples/dry-r134a-condensing.thermocoil.json) with **Open** to run a condensing section that starts and ends as a two-phase mixture. Its file names the model **Dry R134a condensation**, which automatic selection never takes, the **HEOS R134a saturation table** and a pressure–quality inlet. The result shows outlet quality and net mass of R134a condensed. The entire path must meet the in-dome and Shah Regime I limits. Air humidity remains constant.

## Evaporators

For an R32 or R410A evaporator, choose **Fin-and-tube** and **Evaporator** in **Simulation setup** and enter the refrigerant in **Tube fluid**. These ratings use native CoolProp. Give the inlet as absolute pressure with quality, enthalpy or temperature. The app takes the **evaporator · full path** model, which follows the refrigerant from subcooled liquid through boiling and dryout to superheated vapor.

Condensation from the air is calculated wherever the surface is colder than the dew point, so there is nothing to turn on. It needs clean fins without a herringbone profile. With other fins the rating is dry and stops where the surface would get wet. The two full-path evaporators under **Examples** are dry too, as their files say, so press **Select models automatically** there before you enter more humid air.

**Results** gives the total, sensible and latent duty, the wet fraction and drain flow, the net evaporated mass, and the saturated-vapor boundary and outlet superheat when the path reaches them. For fins with supplier data, enter the effective wet mass coefficient and its source under **Geometry**. [Full-path applicability](physics-models.md#full-path-r32-and-r410a-round-tube-evaporators)

When extrapolation is off, a tube or flow outside the full-path data can take the **saturated boiling section** instead, for an inlet quality of 0.05–0.60. That section ends at quality 0.60. The examples **R32 boiling · partly wet plain fin** and **R410A boiling · partly wet plain fin** show it. [Boiling applicability](physics-models.md#r32-and-r410a-saturated-boiling-sections)

For an R134a evaporator with plain tubes, choose **Fin-and-tube** and **Evaporator**. The app takes one of two models. Neither follows R134a from a low-quality inlet to superheat, but the grooved-tube evaporator does. An inlet quality below 0.60 takes the saturated boiling section. Open its [illustrative project](../examples/dry-r134a-evaporation.thermocoil.json) and select **Run rating**. The **R134a saturated boiling section** model accepts a pressure–quality or pressure–enthalpy inlet within its boiling envelope. The results show negative heat to air, outlet vapor quality and net R134a evaporated. A case that exceeds the supported quality range stops with the location of the affected cell.

Open the [high-quality evaporator example](../examples/dry-r134a-evaporator.thermocoil.json) to follow annular boiling through partial dryout and mist flow into superheat. An inlet quality of 0.60 or more, or superheated vapor, takes this model, **Dry R134a evaporator**, with the **HEOS R134a low-pressure vapor table** or CoolProp. The chart marks the saturated-vapor boundary, and segment tooltips show the current flow regime. The results report net mass evaporated and superheat. In plain tubes this model rates the air side dry and stops if the surface reaches the air dew point.

## Water coils

Open the [partly wet chilled-water example](../examples/wet-chilled-water.thermocoil.json) to rate dehumidification. For a coil of your own, choose **Fin-and-tube** and **Water coil** and give the water inlet as pressure and temperature. When the water enters colder than the dew point of the inlet air, the app takes the **Wet chilled-water coil** model and ASHRAE ideal humid air. Wet contact is the fraction of equivalent external tube area that condenses water. The results report outlet humidity ratio, positive condensate flow and coolant heat gain. Sensible and latent duty use the heat-to-air sign convention, so cooling appears as a negative value. Segment tooltips show the local wet fraction and condensate flow.

The [plain plate-fin example](../examples/wet-plate-fin.thermocoil.json) uses the same model with fins and zero airside fouling. The results report the wet fraction of the fin area and net fin efficiency. The wet contact figure combines exposed tube and fin surfaces. Hover over a temperature or pressure profile to read the local fin results.

## Microchannels

For a flat-tube condenser, choose **Microchannel (MCHE)** and **Condenser** in **Simulation setup** and enter R32 or R410A in **Tube fluid**. Enter the refrigerant inlet using pressure and temperature, enthalpy or quality. Use pressure–enthalpy or pressure–quality within the saturation interval. Build the pass assignments in **Circuitry** with ideal headers and zero connector losses. The full-path examples in **Examples → Refrigerant coils** show two passes and use the embedded tables by default. Review the outlet subcooling in **Results** and export the segments to inspect each tube's phase transition. [Condenser applicability](physics-models.md#full-path-r32-and-r410a-microchannel-condensers)

For a dry flat-tube evaporator, choose **Microchannel (MCHE)** and **Evaporator**. The app takes the **pre-dryout path** from a subcooled or boiling inlet. The result records the bubble boundary, and the rating stops where the tube would dry out. The models **condensing section** and dry **boiling section** rate one saturated piece of a flat-tube coil. Only a project that names them uses them, such as the four examples of saturated condensation and boiling in microchannels under **Examples → Refrigerant coils**. [Microchannel applicability](physics-models.md#saturated-refrigerant-microchannel-sections)

A flat-tube evaporator that also condenses water from the air needs wet-surface data. Tick **Specify effective mass transfer** under **Geometry › Wet airside characterization**, enter the coefficient and its source, and give the inlet as pressure with quality or enthalpy. The app then takes the wet **boiling section**. For the louver family of Kim and Bullard (2002), the two fully wet louver examples in **Examples → Refrigerant coils** calculate the sensible film and the air pressure loss instead. The app keeps that model in a project that has it but does not choose it by itself, so start from one of these examples. They use the ideal humid-air provider with above-freezing wet-bulb input. [Fully wet louver applicability](physics-models.md#fully-wet-louvered-microchannel-airside)

For a flat-tube coil with water or subcooled refrigerant, choose **Microchannel (MCHE)** and **Water coil** in **Simulation setup**, or open an illustrative project.

In **Geometry**, edit the flat tube, transverse pitch and port dimensions. In **Circuitry**, set the tube and pass counts, then use **Generate passes** to create a new assignment. Select a tube to edit its entry K or move it to another pass. K is based on velocity through the open ports. Each pass needs at least one tube. The first pass flows in the +X direction and subsequent passes alternate.

Bare flat tubes, and plain or wavy fins, need an entered air film. Results show the mixed outlet pressure and flow variation for each pass. The list above the profile chart shows one tube's temperature or pressure. [Water example](../examples/dry-microchannel-multipass.thermocoil.json) · [Subcooled R134a example](../examples/dry-microchannel-r134a.thermocoil.json) · [Physics and limits](physics-models.md#dry-liquid-microchannel-multipass-rating)

For a dry louvered slab, open **Examples → Water coils → Hot water · dry louvered microchannel**. The **Geometry** inspector exposes louver dimensions and air face-loss coefficients. **Results** reports the core static air loss, louver Reynolds number, film coefficient and fin efficiency. Generate the same project from the CLI with `thermocoil example <output> --microchannel --louvered`. [Illustrative project](../examples/dry-louvered-microchannel.thermocoil.json) · [Applicability](physics-models.md#dry-louvered-microchannel-airside)

For distributed liquid headers, choose one of the two distributed-header examples under **Examples → Water coils**. For an existing slab, generate one pass in **Circuitry**, then enable **Distributed headers** under **Geometry → Liquid headers**. Set **Collector discharge** to **Same end** for collection at tube 1 or **Opposite end** for collection at the last tube. Enter each bore in mm, roughness in µm, and the dimensionless junction run loss K. **Generate passes** preserves entry K for retained tube positions. In **Results**, select a flat tube to inspect its flow and absolute station pressures. Generate the illustrative project with `thermocoil example <output> --microchannel --distributed-headers` and add `--same-end-headers` for same-end collection. [Model bounds and junction basis](physics-models.md#distributed-liquid-microchannel-headers)

## Inner-grooved tubes

Under **Geometry → Tube and fins → Inside surface**, choose **Plain** or **Inner grooved (IGT)**. For a grooved tube, enter these from its data sheet:

- **Bottom wall thickness**, the wall under the grooves without the fins. The inside diameter at the groove root follows from it, and you can enter that diameter instead.
- **Groove fin height**, from the groove root to the fin tip.
- **Number of grooves** around the tube.
- **Helix angle**, also called lead angle, between the grooves and the tube axis.
- **Fin apex angle** between the two sides of one fin.

New grooves start from usual values for the tube size. The page shows the inside area and its ratio to a plain bore. If the current tube model only covers plain tubes, the app selects another. Grooves raise both the inside film and the pressure drop, so compare both in **Results** and check the mass flux of each circuit. Evaporators with grooved tubes need CoolProp. **Examples** has a grooved condenser, evaporator and water coil. [Models and limits](physics-models.md#inner-grooved-tubes)

## Circuits

Open the [parallel hot-water example](../examples/balanced-circuits.thermocoil.json) to work with **Circuitry**. Every tube is one leg of a hairpin that joins tubes 1–2, 3–4, … of a row at the far end. Inlets, outlets, U-joints and Y-joints are at the header end.

**Generate hairpin circuits** splits the hairpins of each row into bands, one per circuit, running through every row. **Refrigerant enters** chooses row 1, with the air, or the last row, against it. A coil can have up to 64 circuits, with at least one hairpin per row in each.

The grid shows each hairpin as a pair of tiles, labeled with the circuit, its path (b for path 2 of a Y-joint), the pass, and **in**, **Y** where a path reaches its Y-joint, **out**, or **Y out** for a joint at the outlet.

Select a tube to edit its hairpin: **Swap hairpin inlet leg** chooses the leg the fluid enters, **Earlier** and **Later** move the hairpin along its path, and **Move hairpin** gives it to another circuit, or with **To circuit** set to **New circuit** makes it a circuit of its own, numbered last. Move more hairpins into the new circuit, or join it to another at a Y-joint. A circuit's last hairpin can move too: the emptied circuit is removed and the circuits after it are renumbered, and a Y-joint that loses a path becomes a plain circuit. A move that would break the layout rules is refused with the reason, and the layout stays as it was. **Earlier** and **Later** are grey where the circuit would cross back into a row it has left, and where the path ends; hold the pointer over them to see why.

A moved hairpin joins the target in air-row order; **Selected circuit › Tidy hairpin order** then orders each row's hairpins along the tube positions, so the U-joints join neighbouring tubes. In a circuit with a Y-joint it also runs both paths along their rows so that they end beside each other where they can, and the Y fitting joins neighbouring tubes. For example, moving two one-hairpin circuits into the circuit beside them, then **Tidy hairpin order** and **Reverse flow**, gives a circuit that enters at the lowest tube of the last row, runs up it and back down the row before.

Under **Selected circuit**, **Reverse flow** turns the selected circuit around so that the refrigerant enters where it left, for one circuit that runs the other way from the rest. A circuit joined at a Y-joint keeps its joint: it is mirrored across the rows instead, row 1 swapping with the last row, so its inlets move to the other outer row and its outlet with them. That needs the circuit to hold the same tube positions in the swapped rows; otherwise the layout is left unchanged and the message says so. Separate it, reverse each circuit and join them again.

For a round-tube coil with two or more rows and drawn circuits, **Circuitry → Reverse flow in all circuits** reverses the pass sequence and axial direction of every circuit. It is unavailable while circuits are joined at a Y-joint; generate them again with the refrigerant entering in the other row. With a reverse-row path, **Results** displays the number of air-interface sweeps and the final residual. [Taylor Coil C workflow](taylor-2004-campaign.md)

The refrigerant **Total fluid mass flow** is the supply header flow. Parallel circuits share it, split so that every circuit ends at the same outlet pressure, and **Results** lists each circuit's flow, mass flux and duty. Fewer circuits raise the mass flux in each, and the refrigerant pressure drop grows roughly with its square and with the path length.

At part load, or with many circuits, the vapor in a smooth condenser tube can be slow. Such a coil rates with a warning, because its film is less certain. [Slow vapor](physics-models.md#condensation-with-slow-vapor) Each circuit still needs a lowest flow, for example about 0.0039 kg/s of R410A in a 9.52 mm tube at 45 °C. If a circuit gets less, the rating stops, and the status bar names that circuit and a total flow at which the coil rates. [Lowest flow by tube size](physics-models.md#lowest-mass-flux-for-condensation)

A condenser's **Refrigerant phase change** section gives the dew temperature at the inlet and outlet pressures. When the pressure drop uses more than half of the inlet difference between the dew temperature and the air, or all of it, the rating warns: use more or shorter circuits, or check the entered flow.

The **Design Discovery** variable **Parallel circuits** compares circuit counts. Grooved tubes lose more pressure than plain ones, so compare the two at several circuit counts.

A project file whose layout is not made of hairpins opens with an error that names the circuit; generate hairpin circuits to replace it. If you change rows or tube positions, regenerate the layout or restore the default serial path. **Results** reports each branch flow, and the list above its profile chart shows one circuit at a time.

## Y-joints

Two circuits can join at a Y-joint at the header end. Select a tube of one, then under **Y-joint** choose **Join with** the other circuit and where they join, and select **Join at a Y-joint**. **After row N** joins them once both have crossed middle row N, counted from the air inlet: neither the row where the refrigerant enters nor the last one. Each circuit keeps its own hairpins up to the joint, and the joined flow carries on through both circuits' remaining hairpins.

On a three-row coil whose circuits enter in row 3, **After row 2** gives two paths from the inlet header that each cross rows 3 and 2, a Y-joint, and the joined flow through row 1 to the outlet header.

**At the outlet** keeps both circuits whole and joins them just before the outlet header. There the two may lie in different rows, for example one in row 1 and the other in rows 2 and 3, and you can select either one first. The circuit you select first becomes path 1. With sized headers, the joined flow enters the outlet header at the height of path 1's last tube. Two circuits that cross the rows in opposite directions cannot join: turn one of them around first with **Reverse flow**. A circuit that stays in one row can join either kind.

To join a whole coil this way, tick **Join neighbouring circuits in pairs at Y-joints** before **Generate hairpin circuits**: circuits 1 and 2, 3 and 4, … join where chosen, an odd last circuit stays on its own, and **Circuits to generate** counts the inlet paths.

**Separate into two circuits** undoes a joint: path 1 keeps the joined hairpins. The solver balances both paths of each Y-joint to one pressure where they meet. [Model and limits](physics-models.md#hairpin-circuits-and-y-joints)

## Subcooling circuits

Some condensers end in dedicated subcooling hairpins. Every other circuit leaves to a liquid header, which feeds the subcooling circuits of one hairpin each in one row. Set **Subcooling circuits** before **Generate hairpin circuits**, with **Subcooling row**, row 1 where the air enters or the last row where it leaves, and **Subcooling at**, the bottom of the coil from tube 1 or the top. A middle row is not offered, as the other circuits cross it. The generator takes those hairpins from the circuits that held them, and the subcooling circuits are numbered last. Where a pair to be joined after a middle row lost the hairpins after its joint, it joins at the outlet instead and a note says how many. Their tiles have a blue outline.

To mark circuits by hand, select one and tick **Subcooling circuit**: it must stay in row 1 or the last row, in one row with the other subcooling circuits, without a Y-joint. **Results** lists them as **Circuit N (subcooling)** and gives the **Liquid header** state.

The solver rates the other circuits, mixes their outlets in the liquid header and rates the subcooling circuits from that state, balancing their flows to one outlet pressure. In the air outlet row the subcooling circuits receive the air the other circuits leave. In the air inlet row they warm the air the other circuits receive, so the two are rated in turn until the liquid settles, and **Liquid header iterations** gives the count. Subcooling circuits are for refrigerant condensers. [Model and limits](physics-models.md#subcooling-circuits-after-a-liquid-header)

## Sized headers

By default the circuits start and end at ideal junctions. Under **Circuitry › Inlet and outlet headers**, tick **Size the headers** and enter each header's inside diameter, roughness, run loss K and the end where its pipe connects, **Bottom** or **Top**. The circuits branch from the inlet header at their first tube and join the outlet header at their last, so the layout sets where each branch sits.

The solver then calculates the pressure along both headers, gives each circuit its own inlet pressure, and balances the flows to one pressure at the outlet connection. **Results › Pressure loss** lists each header's loss and the header pressures of every circuit. The entered fluid inlet pressure is that at the inlet header's connection. Open **Examples → Refrigerant coils → R134a condenser · sized inlet and outlet headers** to start. [Model and limits](physics-models.md#sized-round-tube-headers)

## Bent coils

For an L, U (C) or G coil that wraps around the unit, choose the shape under **Geometry › Coil shape**. A preset places equal straight faces and 90° bends; edit each bend's start, angle and inner-face radius, and choose whether air enters on the outside or inside of the bends. Bend starts are developed lengths along the mid-depth line from the x = 0 end, the same direction as the face map's X.

The plan view highlights the air-inlet face. For round-tube coils, the **Isometric** view draws the bent core with its x = 0 end at the front left, the length of each straight face, and teal tubes on the air-inlet face; **Front** shows the developed face. The inspector lists each row's developed tube length.

Leave a bend's **Air flow factor** at 1 unless the corner airflow has been measured; a lower value moves air from that bend to the straight faces. [Physics and limits](physics-models.md#bent-coils)

## Tube rows of different length

The tube rows of a fin-and-tube coil can have different lengths. Under **Geometry › Core envelope**, tick **Rows have different lengths** and enter **Row 1 length**, **Row 2 length** and so on, with row 1 at the air inlet. Enter the finned length that each row is cut to, measured along the row itself, also around bends. All rows start at the header end, x = 0, so a shorter row ends before the others, with its hairpins at its own end. **Finned length** then shows the farthest row end.

On a bent coil, rows cut to one length do not end together, because an outer row has a longer way around the bends. **Coil shape** shows where each row ends. Clear the box, and all rows are as long as the coil and end flush.

When rows end at different places, the rating treats each stretch between two row ends as a coil of the rows it has. More air passes where there are fewer rows, and **Results › Between the row ends** lists the rows, the face velocity, the heat, the outlet air and the air pressure loss of each stretch. The steps appear in all views, the report and the STEP file.

A coil needs at least as many segments per tube leg as it has stretches, and it can take up to about three times as long to rate. The page lists up to 64 rows. In a two-segment coil, segment 2 has row lengths of its own when it has its **Own core**. [Model and limits](physics-models.md#tube-rows-of-different-length) · [Evidence](validation.md#tube-rows-of-different-length)

## Two coil segments

A refrigerant condenser or evaporator can have two segments fed from the same inlet. Under **Geometry › Coil segments**, tick **Two segments sharing the refrigerant**. **Refrigerant split** chooses **Equal (distributor)**, half to each segment, or **Pressure balanced (common header)**, where the flows adjust until both segments end at one outlet pressure, their own headers included. A balanced rating rates both segments several times, so it takes longer.

Choose where segment 2 stands: **Side by side** along the tubes, **Stacked** above segment 1, or in a **V** with the angle between the two faces, for a flat coil. For a bent coil, **Facing each other** places two L coils (L ⅃) or two U coils (⊂ ⊃) with their open sides facing. Enter the gap between the segments.

Segment 2 is a **Copy of segment 1** or has its **Own core**. With its own core, **Segment 1** and **Segment 2** at the top of **Geometry** and **Circuitry** choose the core and circuits you edit. The **Segments** view draws both segments to scale.

Without a cabinet, the air divides between the segments by face area, so the V angle changes the drawing, not the rating. In a cabinet the calculated airflow divides it. That needs two equal segments: side by side, stacked, facing, or in a V under fans on top.

**Results › Coil segments** lists the refrigerant, air, duty and outlet of each segment; with an equal split the outlets mix at the lower outlet pressure. Circuit and pass results below it are those of segment 1. Open **Examples → Refrigerant coils → R134a condenser · two segments in a V** to start. [Model and limits](physics-models.md#two-coil-segments)

## Fans

Open a fan operating-point example under **Examples → Refrigerant coils** to see the resolved airflow, duty, fan total-pressure rise, core and external total losses, and pressure residual.

For a coil of your own, tick **Find the airflow from a fan curve** under **Airside › Fan**. Without a cabinet this works for round-tube water coils and complete dry condensers with even inlet air, clean fins and a calculated air pressure drop. Any other coil needs a cabinet, described below. The airflow entered under **Airside** is then not used: the rating finds it from the curve. **Select models automatically** chooses the air-film correlation at 0.6 of the largest flow on each fan's curve, and the rating calculates the film at the airflow it finds. An entered film keeps its value whatever the fans deliver.

Enter the fan name and data source, and choose whether the curve gives **Static** or **Total** pressure. With **Static**, the velocity pressure at the fan outlet counts as lost, which fits a fan that blows to open air, so leave it out of the external resistance. With **Total**, include that outlet loss in the external resistance. Enter the reference moist-air density of the curve, and any external resistance at the same density.

Under **Fan curves**, choose m³/h or m³/s, enter the speed, and fill in flow and pressure in order of increasing flow; **Sort by flow** appears when they are not. Tick **Include shaft power** to enter it at every point. **Add speed** starts another curve with the same pressures. **Speed to rate** selects the curve that sets the airflow, and the others are kept in the project. The chart shows every curve, and after a rating a diamond marks the operating point.

**Results** gives the airflow, pressures, shaft power and fan efficiency. Motor and drive losses are not included. If a condenser trial reports a temperature-approach or phase limit, use **Limit flow search** to select a valid interval that brackets the operating point. Clear the fan checkbox to restore the stored prescribed airflow.

[Illustrative R32](../examples/dry-r32-condenser-fan.thermocoil.json) · [Illustrative R410A](../examples/dry-r410a-herringbone-condenser-fan.thermocoil.json) · [Illustrative water](../examples/dry-fan-system.thermocoil.json) · [Fan applicability and pressure definitions](physics-models.md#fan-and-system-operating-point)

A fan curve also works with a chilled-water coil that the fully wet correlation of Wang and colleagues covers; the app takes that model by itself. Use **Limit flow search** under **Airside › Fan** to enter a minimum and maximum actual inlet volume flow that bracket the operating point within the fully wet, single-vapor regime. The original fan points stay available over their supplied range. **Results** shows the same fan pressure balance alongside sensible and latent duty and condensate flow. [Illustrative fully wet project](../examples/wet-fan-system.thermocoil.json)

From the CLI, generate a plain-fin example with `thermocoil example <output> --condenser --condenser-fluid r32 --condenser-fan`. Use `--condenser-fluid r410a` and add `--herringbone-airside` for the herringbone example.

## Airflow in a cabinet

To calculate how the unit spreads the air over the coil, tick **Calculate the airflow over the coil** under **Airside › Cabinet airflow**:

1. Choose the **Fan position**, in front of the coil or on top, and whether the fans draw or blow through the coil.
2. Enter the inside dimensions of the cabinet. Left and right are as seen from behind the coil, facing the front. The bends of a U or G coil set some of them. For a bent coil, **Space around the coil** is the distance from the inner face of the coil out to the cabinet, on each side with coil. Raise it until the fan opening fits. The fan then reaches over the coil, so the cabinet should be higher than the coil by at least the shroud depth. Sides without coil are closed panels, so all air passes through the coil. A U coil with the fan on top therefore has a closed front, with nothing more to enter.
3. Enter the opening, the hub, how far the shroud reaches into the cabinet, and the centre of each fan. **Add fan** adds equal fans and **Space evenly** places them.
4. Add a box for each large part between the coil and the fans, such as a compressor or an electrical box. A plate or box against the coil closes the part of the coil that it covers. For a blanking plate on the back, enter the space around the coil as its distance from the back, or 0 mm for a flat coil, and the thickness of the plate as its depth.
5. Leave the grid at **Normal**. **Coarse** is quicker for trying layouts, and **Fine** checks a final one.

The drawing follows every change and says what does not fit. **Run rating** then solves the airflow first and rates the coil with it, usually in a few seconds. Enter a curve for one fan under **Fan** to find the airflow as well. Without one, the entered airflow is shared by the fans.

If the program has no pressure drop for your fins, or you have measured it, tick **Enter a known coil pressure drop**. Fouled fins get the pressure drop of clean ones, because no correlation covers them. The fans then deliver less air in reality than the rating finds.

**Results → Cabinet airflow** shows the velocity through the cabinet and over the unrolled coil. To compare layouts, use **Design Discovery** with cabinet depth, height, fan opening, fan position or shroud depth. Use the result to compare layouts and find starved areas. It is a calculation, not a measurement of your unit. [Fan in front](../examples/r410a-front-fan-cabinet.thermocoil.json) · [Fan on top](../examples/r410a-top-fan-cabinet.thermocoil.json) · [Model and limits](physics-models.md#calculated-cabinet-airflow)

## Views and profiles

**3D core** shows the tube and fin envelopes with the model's X, Y and Z dimensions. A bent coil is drawn in its shape, turning as in the plan view, with its overall size and developed length; **Top** matches the plan view, and the axial section cuts along the developed length. The view needs only valid dimensions and bends, so it works before flows and films are entered.

Drag with the left button to orbit, drag with the right or middle button to pan, and scroll to zoom. Use **Fit** to recenter and **Front**, **End** or **Top** for orthographic views. In **Display**, adjust representative fins, tube transparency, exploded spacing, flow arrows, and the axial section. Click a visible tube to select it. The displayed and total counts indicate when the viewer is sampling geometry.

After running a rating, **3D overlay** colors tubes by mean surface temperature in kelvins. Select a tube to see its duty and outlet absolute pressure, then choose **Show the profile of this tube** for the temperature or pressure along that tube. **Show the full path** restores the coil or circuit plot.

## Reports and export

**Open**, **Save** and **Save as** work with project JSON. **Open** also restores the snapshot stored in a ThermoCoil workbook.

The **Export** menu offers an engineering HTML report, a native workbook, structured JSON, a segment CSV and the coil's 3D geometry as STEP. The HTML can be printed to PDF from a browser. Below the main results it says whether the solver converged fully and lists the correlations used outside their data. Its numbers are rounded; the workbook, JSON and CSV keep full precision. For a bent coil it includes a plan view to scale, with the straight lengths, inner-face bend radii and angles, overall size, tube rows and air-inlet face. When tube rows have lengths of their own, it lists them and the stretches between their ends, and a flat coil with steps gets a plan view too.

The workbook contains numeric worksheets in SI and an embedded input project for round-trip import. Edits to result cells have no effect on that snapshot. Editing an input clears export eligibility until the current inputs match a completed rating. Each export asks where to save with a Windows dialog.

Shortcuts are Ctrl+N, Ctrl+O, Ctrl+S, Ctrl+Shift+S (save as) and Ctrl+Enter (run rating). The moon or sun button switches between light and dark. [Workbook format](project-format.md#engineering-reports-and-workbooks)

**Export › 3D geometry (STEP)** writes the coil for CAD as one part with a body for the fin pack, each tube and each return bend. The fin pack is a single block with a bore for every tube, not hundreds of fins, and each tube runs whole through it and past both ends by one and a half outside diameters. Where tube rows end at different places, each group of rows that end together has a block of its own. Return bends join the passes of each circuit, and each Y-joint is a Y fitting at the header end, two branches merging into a stem, with, after a middle row, a connecting tube from the stem over to the joined tube; clear **Draw return bends** to leave both out.

Bent coils follow their bends, and both segments of a two-segment coil stand as the **Segments** view places them. A flat-tube core is a fin layer between each pair of tubes and solid bars for the tubes, without ports. Headers, distributors and tube sheets are not drawn.

Circuits arranged by hand can lead return bends or Y-joints through each other. The status bar then says so and names the circuits, and the file is saved all the same: choose **Tidy hairpin order** for them and export again. Between two segments, leave a wider gap.

The file is in millimetres and needs no rating. From the command line: `thermocoil step <project> <file.step>`, with `--no-bends` or `--tube-extension-m`. [What is drawn](project-format.md#step-geometry)

## Design Discovery

**Design Discovery** rates many versions of the open coil and compares them. No file editing is needed. On **Setup**:

1. **Parameters to vary:** add a parameter and give a range (from, to, number of values) or a list. Only parameters that the open coil has are offered, such as fin pitch, rows, tubes per row, parallel circuits, slit or louver dimensions, air volume flow and inlet conditions. With a cabinet, its depth and height, the fan opening and position, and the shroud depth are offered too. **Circuit length ratio, bottom to top** makes the generated circuits longer at the bottom than at the top (above 1) or the other way round (below 1). With a fan on top, which draws more air through the upper tubes, try 1 to 3 together with **Parallel circuits**. With sized headers, **Inlet header inside diameter** and **Outlet header inside diameter** are offered as well. When tube rows have lengths of their own, **Finned tube length** makes every row longer or shorter by the same amount, and the number of rows is not offered. On a coil with two segments, coil parameters change both: a second segment with its own core keeps its tube length in proportion to the first, and **Parallel circuits** counts the circuits of each segment.
2. **Goals and limits:** maximize or minimize a result, or only limit it with **At least** and **At most**. Metal mass, core volume and cost cover both segments of a two-segment coil. There, **Lowest segment subcooling** or **Lowest segment superheat** limits each segment outlet before the streams mix, so that neither segment leaves two-phase.
3. **Method:** all combinations, a spread or random sample, sensitivity around the current design, or a **Genetic search** (NSGA-II). The genetic search breeds each generation from the best designs so far. Set the designs per generation and the number of generations. It needs at least one goal to maximize or minimize, and the table shows the generation of every design.
4. Optionally, set manufacturing limits and enter your own prices for a cost estimate.

A design with other fins, rows or airflow has another air film. For wet coils and fouled fins the app calculates it for each design with the correlation of the open coil, and the text below **Run study** says so. A film that you measured stays the same in every design. To keep a calculated one as well, tick **Keep the air film of the open coil**. [Air film of each design](design-studies.md#air-film-of-each-design)

Choose **Run study**. **Results** shows a chart (hover for values), the selected design next to your current one, and a sortable table. **Open this design** loads it as a new, unsaved project. **Save setup**, **Save results**, **Open study** and **Export table for Excel (CSV)** use the Windows file dialogs. **Stop study** keeps every finished design, and **Continue** carries on.

If the progress file under **Run settings** cannot be saved, the study goes on, shows the reason and tries again. A design that cannot be rated is listed as **Not rated** with the reason, and the study goes on with the others. Every design is a full rating, so large coils take minutes. [Variables, workflow and applicability](design-studies.md)

## Test data and single models

Comparing predictions with measurements and calibrating an input are command-line tasks: `thermocoil experiment-import`, `validate` and `calibrate`. [Measurement format, tolerance settings and calibration example](experimental-validation.md)

For as-built round coils, **Geometry** accepts the measured fin-pack height and depth. For sourced wet transport inputs, tick **Specify wet Lewis factor** under **Simulation setup › Solver and surface details** and enter the factor and its source. It needs an entered air film, and works for wet water coils and for round-tube evaporators that condense water from the air. Run the published datasets with `thermocoil validate`; each campaign file records its measurement protocol and assumptions. [Published campaign](saglia-2018-campaign.md)

To evaluate the straight-tube friction at a nominal saturated state, run `thermocoil condenser-friction --help`. Supply the refrigerant, absolute pressure in Pa, vapor mass quality, mass flux, inside diameter, roughness and straight length. The JSON provides the friction gradient and the loss implied if that gradient is constant over the length. Use `--native-coolprop` with the optional library path to compare property providers. [Worked pressure comparison](validation.md#low-flow-condenser-pressure-loss-diagnostic)

Run `thermocoil port-condensation --help` to evaluate local condensation in a smooth rectangular port with R32 or R410A. Enter absolute pressure in Pa, mass quality, mass flux, port hydraulic diameter, short-to-long side ratio and roughness in SI. Add either `--wall-subcooling-k` for the difference between saturation and inner-wall temperatures or `--internal-heat-flux-w-m2` for positive heat removed per unit wetted area. With either option, the JSON adds a `jige_koyama_film` object with film coefficient, Nusselt components, inner-wall subcooling and internal heat flux. The inverse mode also reports the signed flux residual in W/m². [Illustrative command and comparisons](validation.md#wall-dependent-rectangular-port-film)

Add `--compare-jige-friction` to `thermocoil port-condensation` for a side-by-side point comparison. The `jige_friction` object gives the vapor-only multiplier and straight pressure gradient in Pa/m. `transport.friction_gradient_pa_m` gives the Kim–Mudawar value at the same nominal state. The comparison applies to smooth horizontal 0.78–0.86 mm ports with short-to-long side ratio 0.68–1.0 and mass flux 100–400 kg/(m²·s). [Worked comparison](validation.md#rectangular-port-straight-friction-candidate)

Run `thermocoil port-section --help` to march one horizontal passage. Supply inlet absolute pressure and inlet vapor mass quality, the same port geometry, passage length and a positive internal heat flux. Use `--cells` to refine the axial mesh and `--wall-film` to include the Jige–Koyama wall subcooling profile. The output gives heat removed, inlet and outlet states, both pressure components and balance residuals. [Example and applicability](validation.md#axial-rectangular-port-condensation)

Run `thermocoil validate-port-sections <dataset.json> --json <results.json>` to compare multiple test records. Provide the same-record inlet and outlet pressures and vapor qualities, internal heat flux by cooling zone, total mass flow and the geometry of the identical ports. Include the measurement source and how outlet quality was determined. [Example and schema](experimental-validation.md#matched-rectangular-multiport-tests)

Add `--compare-jige-friction` to the campaign command to compare both axial pressure predictions against the same records. Each `jige_friction` result contains its hydraulic prediction or the reason it was unavailable. Use `friction_comparison.paired` to compare both error summaries on the same set of test records. [Worked campaign](validation.md#paired-axial-friction-comparison)

To estimate R410A phase take-off in the specified vertical split header, run `thermocoil header-distribution examples/r410a-vertical-header-distribution.json` with CoolProp available. Enter the specified total outlet flows in bottom-to-top order in the diagnostic input. The optional `notes` field records where the inputs come from; the bundled input is an illustrative even split, not a measured distribution. [Header inputs](physics-models.md#r410a-vertical-header-phase-take-off)
