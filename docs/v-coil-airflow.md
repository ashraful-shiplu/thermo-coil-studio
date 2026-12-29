# Air through a V of two slabs

The cabinet airflow can rate a coil whose two flat slabs stand in a V under fans on top. [Model](physics-models.md#calculated-cabinet-airflow) · [Numerical checks](validation.md#calculated-cabinet-airflow) The calculated split of the air between the slabs **has not been compared with a measured V or A coil**. This page collects the published measurements that suit such a comparison, and the other methods in the literature.

## Measured A-coils

An A-coil in a duct is the geometric twin of a V. NIST measured and simulated several of them:

- **One slab, tilted 65° to the duct wall, and an A-coil with an apex angle of 34°.** Yashar, Domanski and Cho measured the velocities with particle image velocimetry. The air was very uneven along the slab. Their simulation treated the coil as a porous zone with a momentum loss, and most velocities were within 10% of the measured ones. [Record](https://www.nist.gov/node/569136) · [Publication](https://www.nist.gov/publications/particle-image-velocimetry-measurements-and-cfd-based-predictions-air-distribution-0)
- **An A-coil evaporator with a condensate pan.** The pan blocks part of the lower slab, and about 20% more air passed the upper one. About 90% of the simulated points were within 15% on the upper slab and within 20% on the lower one. [Record](https://www.nist.gov/node/627811)
- **NISTIR 7474 (2007).** The shape of the duct and the orientation of the coil change the velocity profile strongly. [Report](https://nvlpubs.nist.gov/nistpubs/Legacy/IR/nistir7474.pdf)

A comparison needs the slab dimensions, the pressure loss of the core, the duct and the pan, all of which the full papers give.

## Method in this program and others

Each slab is a staircase of grid faces with the loss of the core. The fins turn the air, so the loss acts on the velocity through the slab, and air cannot run along the slab inside the fins. The inside of the V is the calculated space, and the outside air is at rest.

| Method | Description | Difference |
| --- | --- | --- |
| Porous zone | Cells inside the slab get the core loss along its normal, and a much larger loss across it. The usual method, also for [outdoor units](https://iifiir.org/en/fridoc/performance-evaluation-of-fin-and-tube-heat-exchangers-in-an-outdoor-146226) | Needs several cells across the depth of the slab, so a much finer grid |
| Cut cells | The slab surface divides the cells it crosses, which [keeps the mass exactly](https://orca.cardiff.ac.uk/151788/1/1-s2.0-S0045782522004881-main.pdf) | More accurate on coarse grids. Small cells need [extra care](https://arxiv.org/pdf/1411.1004) |

## Open checks

- The share of each slab and the velocity profiles of the NIST coils above.
- The air on the outside of the slabs, which is taken to be at rest at the inlet pressure.