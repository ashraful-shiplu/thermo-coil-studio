//! Analytical and published reference flows.

use std::f64::consts::PI;

use crate::{
    Built, Case, CoilPatch, CoilSlab, CoilStretch, FanPatch, Resistance, Wall, build,
    flow::{CoilFace, Face, FanFace, Flow, Port},
    grid::Grid,
    solve,
};

fn line(length: f64, n: usize) -> Vec<f64> {
    (0..=n).map(|i| length * i as f64 / n as f64).collect()
}

/// Lid-driven square cavity against Ghia, Ghia and Shin (1982), J. Comput.
/// Phys. 48, 387–411, Table I: velocity along the vertical centreline.
#[test]
fn analytical_published_lid_driven_cavity_profiles() {
    let table: [(f64, [f64; 8], f64); 2] = [
        (
            400.0,
            [
                -0.08186, -0.14612, -0.24299, -0.32726, -0.17119, -0.11477, 0.02135, 0.16256,
            ],
            0.02,
        ),
        (
            1000.0,
            [
                -0.18109, -0.29730, -0.38289, -0.27805, -0.10648, -0.06080, 0.05702, 0.18719,
            ],
            0.03,
        ),
    ];
    let heights = [0.0547, 0.1016, 0.1719, 0.2813, 0.4531, 0.5, 0.6172, 0.7344];
    for (reynolds, expected, tolerance) in table {
        let n = 64;
        let grid = Grid::new([line(1.0, n), line(1.0, 1), line(1.0, n)]);
        let mut fluid = vec![false; grid.len];
        for k in 1..=n {
            for i in 1..=n {
                fluid[grid.index([i, 1, k])] = true;
            }
        }
        let mut flow = Flow::new(grid, fluid, |_, _| false, vec![], vec![], 0);
        flow.turbulent = false;
        flow.slip = [false, true, false];
        flow.viscosity = 1.0 / reynolds;
        // The lid is the ghost layer above the box.
        for i in 2..=n {
            let c = flow.grid.index([i, 1, n + 1]);
            flow.now.u[0][c] = 1.0;
        }
        let mut momentum = 1.0;
        for _ in 0..6000 {
            momentum = flow.step().momentum;
            if momentum < 1e-6 {
                break;
            }
        }
        let u = |z: f64| {
            let at = z * n as f64 + 0.5;
            let k = at.floor() as usize;
            let value = |k: usize| flow.now.u[0][flow.grid.index([n / 2 + 1, 1, k])];
            value(k) + (at - k as f64) * (value(k + 1) - value(k))
        };
        for (z, expected) in heights.into_iter().zip(expected) {
            println!("Re {reynolds} z {z} {:.5} {expected:.5}", u(z));
            assert!(
                (u(z) - expected).abs() < tolerance,
                "Re {reynolds}, z {z}: {}",
                u(z)
            );
        }
        println!("residual {momentum:.2e}");
    }
}

/// A long plane channel between an even inlet and an even outlet.
fn channel(height: f64, length: f64, n: [usize; 2], velocity: f64) -> Flow {
    let grid = Grid::new([line(length, n[0]), line(1.0, 1), line(height, n[1])]);
    let mut fluid = vec![false; grid.len];
    let mut coils = Vec::new();
    let mut fans = Vec::new();
    for k in 1..=n[1] {
        for i in 1..=n[0] {
            fluid[grid.index([i, 1, k])] = true;
        }
        coils.push(CoilFace::new(Port::new(&grid, [1, 1, k], 0, false), 1.0));
        fans.push(FanFace {
            port: Port::new(&grid, [n[0], 1, k], 0, true),
            fan: 0,
            share: 1.0 / n[1] as f64,
        });
    }
    let mut flow = Flow::new(grid, fluid, |_, _| false, coils, fans, 1);
    flow.slip = [false, true, false];
    flow.fan_out = vec![velocity * height];
    flow.velocity_scale = velocity;
    flow.length_scale = height;
    // A stiff inlet keeps the entering velocity even.
    flow.losses.extend(Resistance::new(vec![
        [0.5 * velocity, 50.0 * velocity * velocity],
        [velocity, 100.0 * velocity * velocity],
    ]));
    flow.start();
    flow
}

fn gradient(flow: &Flow, from: f64, to: f64, n: [usize; 2], length: f64) -> f64 {
    let at = |x: f64| ((x * n[0] as f64) as usize).max(1);
    let mean = |i: usize| {
        (1..=n[1])
            .map(|k| flow.now.p[flow.grid.index([i, 1, k])])
            .sum::<f64>()
            / n[1] as f64
    };
    let (a, b) = (at(from), at(to));
    (mean(a) - mean(b)) / ((b - a) as f64 * length / n[0] as f64)
}

#[test]
fn analytical_laminar_channel_friction() {
    // dp/dx = 12 ν U / H² between parallel plates.
    let n = [60, 16];
    let mut flow = channel(0.1, 1.5, n, 1.0);
    flow.turbulent = false;
    flow.viscosity = 5e-3;
    for _ in 0..1500 {
        flow.step();
    }
    let found = gradient(&flow, 0.6, 0.85, n, 1.5);
    let exact = 12.0 * 5e-3 / 0.01;
    println!("laminar {found} {exact}");
    assert!((found / exact - 1.0).abs() < 0.03, "{found} for {exact}");
}

#[test]
fn analytical_published_turbulent_channel_friction() {
    // Dean (1978), J. Fluids Eng. 100, 215–223: Cf = 0.073 Re_H^-0.25.
    let (height, velocity) = (0.2, 5.0);
    let n = [120, 10];
    let length = 12.0;
    let mut flow = channel(height, length, n, velocity);
    flow.viscosity = 1.6e-5;
    for _ in 0..1500 {
        flow.step();
    }
    let found = gradient(&flow, 0.6, 0.85, n, length);
    let re = velocity * height / flow.viscosity;
    let friction = 0.073 * re.powf(-0.25);
    let exact = friction * velocity * velocity / height;
    println!("turbulent {found} {exact}");
    assert!((found / exact - 1.0).abs() < 0.15, "{found} for {exact}");
}

fn back() -> Wall {
    Wall {
        axis: 1,
        high: false,
    }
}

#[test]
fn analytical_collecting_plenum_follows_momentum_and_coil_loss() {
    // A tall shallow plenum behind a coil, drawn through its whole top. Air
    // enters without upward velocity, so the upward profile of inviscid flow
    // is a cosine over the depth with a momentum factor of π²/8 (Taylor 1956,
    // Proc. R. Soc. A 234, 456–475). Momentum then gives dp/dz = -π²/8 d(W²)/dz
    // for the mean W, and the coil -p = r u² with D dW/dz = u.
    let (depth, height, width) = (0.25, 1.0, 0.2);
    let loss = 12.0;
    let velocity = 1.5;
    let n = [1, 20, 80];
    let grid = Grid::new([line(width, n[0]), line(depth, n[1]), line(height, n[2])]);
    let mut fluid = vec![false; grid.len];
    for k in 1..=n[2] {
        for j in 1..=n[1] {
            fluid[grid.index([1, j, k])] = true;
        }
    }
    let coils = (1..=n[2])
        .map(|k| CoilFace::new(Port::new(&grid, [1, 1, k], 1, false), 1.0))
        .collect();
    let fans = (1..=n[1])
        .map(|j| FanFace {
            port: Port::new(&grid, [1, j, n[2]], 2, true),
            fan: 0,
            share: 1.0 / n[1] as f64,
        })
        .collect();
    let mut flow = Flow::new(grid, fluid, |_, _| false, coils, fans, 1);
    flow.slip = [true; 3];
    flow.turbulent = false;
    flow.viscosity = 1e-4;
    flow.fan_out = vec![velocity * height * width];
    flow.velocity_scale = velocity * height / depth;
    flow.length_scale = depth;
    flow.losses.extend(Resistance::new(vec![
        [0.1, loss * 0.01],
        [10.0, loss * 100.0],
    ]));
    flow.start();
    for _ in 0..1500 {
        flow.step();
    }
    // March the two equations upward from the closed floor and scale the floor
    // velocity to the flow. The equations are homogeneous, so one march fits.
    let steps = 4000;
    let dz = height / f64::from(steps);
    // Head h = r u²; the even outlet flow fixes the scale.
    let (mut w, mut h) = (0.0_f64, 1.0_f64);
    let mut profile = Vec::new();
    for _ in 0..steps {
        let u = (h / loss).sqrt();
        profile.push(u);
        let next = w + u * dz / depth;
        h += PI * PI / 8.0 * (next * next - w * w);
        w = next;
    }
    let mean = profile.iter().sum::<f64>() / profile.len() as f64;
    for share in [0.1, 0.5, 0.9] {
        let exact = profile[(share * f64::from(steps)) as usize] / mean;
        let found = -flow.coils[(share * n[2] as f64) as usize].outward / velocity;
        println!("plenum {share} {found:.4} {exact:.4}");
        assert!(
            (found / exact - 1.0).abs() < 0.05,
            "{share}: {found} for {exact}"
        );
    }
    assert!(flow.faces[0].iter().all(|f| *f != Face::Port));
}

fn cabinet(cell: f64, draws: bool) -> Case<'static> {
    Case {
        size: [1.0, 0.6, 1.0],
        cell_size: cell,
        solids: vec![],
        coils: vec![CoilPatch {
            wall: back(),
            low: [0.0, 0.0],
            high: [1.0, 1.0],
            stretch: 1.0,
            depth: 0.0,
        }],
        slabs: vec![],
        fans: vec![FanPatch {
            wall: Wall {
                axis: 1,
                high: true,
            },
            centre: [0.5, 0.5],
            radius: 0.3,
            hub_radius: 0.08,
            depth: 0.0,
            flow: 1.8,
            swirl: 0.0,
        }],
        draws,
        density: 1.15,
        dynamic_viscosity: 1.9e-5,
        resistance: Resistance::new(vec![[0.5, 6.0], [2.0, 50.0], [5.0, 220.0]]).unwrap(),
        stretches: vec![],
        fan_law: None,
        max_iterations: 3000,
    }
}

#[test]
fn illustrative_central_fan_is_symmetric_and_conserves_air() {
    for draws in [true, false] {
        let case = cabinet(0.05, draws);
        let started = std::time::Instant::now();
        let air = solve(&case, None, &mut |_, _| true).unwrap();
        let total: f64 = air
            .coil
            .iter()
            .map(|c| c.velocity * (c.high[0] - c.low[0]) * (c.high[1] - c.low[1]))
            .sum();
        let (low, high) = air.coil.iter().fold((f64::MAX, 0.0_f64), |(a, b), c| {
            (a.min(c.velocity), b.max(c.velocity))
        });
        println!(
            "draws {draws}: {} cells, {} iterations, change {:.1e}, mass {:.1e}, momentum {:.1e}, {:.3}..{:.3} m/s, fan {:.2} Pa, {:?}",
            air.cells,
            air.iterations,
            air.change,
            air.mass_error,
            air.momentum_error,
            low,
            high,
            air.fans[0].pressure,
            started.elapsed()
        );
        assert!(air.converged);
        assert!((total - 1.8).abs() < 2e-3, "{total}");
        let at = |x: f64, z: f64| {
            air.coil
                .iter()
                .find(|c| c.low[0] <= x && x < c.high[0] && c.low[1] <= z && z < c.high[1])
                .unwrap()
                .velocity
        };
        for (x, z) in [(0.12, 0.12), (0.33, 0.47), (0.07, 0.61)] {
            for other in [at(1.0 - x, z), at(x, 1.0 - z), at(z, x)] {
                assert!((at(x, z) - other).abs() < 0.02 * 1.8, "{x} {z}");
            }
        }
    }
}

/// A V of two slabs, 0.8 m long and inclined 30° from upright, under a fan on
/// top, with 0.15 m of box above their upper edges.
fn v_cabinet(cell: f64, draws: bool) -> Case<'static> {
    let half = 30.0_f64.to_radians();
    let (wide, tall) = (0.8 * half.sin(), 0.8 * half.cos());
    Case {
        size: [0.6, 2.0 * wide, tall + 0.15],
        cell_size: cell,
        solids: vec![],
        coils: vec![],
        slabs: vec![
            CoilSlab {
                lower: [wide, 0.0],
                upper: [0.0, tall],
            },
            CoilSlab {
                lower: [wide, 0.0],
                upper: [2.0 * wide, tall],
            },
        ],
        fans: vec![FanPatch {
            wall: Wall {
                axis: 2,
                high: true,
            },
            centre: [0.3, wide],
            radius: 0.25,
            hub_radius: 0.06,
            depth: 0.0,
            flow: 1.0,
            swirl: 0.0,
        }],
        draws,
        density: 1.15,
        dynamic_viscosity: 1.9e-5,
        resistance: Resistance::new(vec![[0.5, 6.0], [2.0, 50.0], [5.0, 220.0]]).unwrap(),
        stretches: vec![],
        fan_law: None,
        max_iterations: 3000,
    }
}

#[test]
fn analytical_slab_steps_hold_the_slab_area() {
    // A step faces the slab area of its own area times the normal's share
    // along it; the shares square to one, so a staircase holds the slab. It
    // stops about half a cell short of each end, by which the steps are
    // stretched to share the whole slab.
    for (cell, short) in [(0.04, 0.10), (0.025, 0.065)] {
        let case = v_cabinet(cell, true);
        let Built { flow, patches, .. } = build(&case).unwrap();
        for (slab, shape) in case.slabs.iter().enumerate() {
            let (_, normal) = shape.directions();
            let steps: Vec<_> = flow
                .coils
                .iter()
                .zip(&patches)
                .filter(|(_, p)| **p == slab)
                .map(|(c, _)| c)
                .collect();
            let held: f64 = steps.iter().map(|c| c.port.area * c.stretch).sum();
            let area = case.size[0] * shape.length();
            assert!(
                (held / area - 1.0).abs() < 1e-9,
                "{cell} {slab}: {held} {area}"
            );
            for step in &steps {
                assert!(step.oblique);
                let stretched = step.stretch / normal[step.port.axis - 1].abs();
                assert!(
                    stretched > 1.0 && stretched < 1.0 + short,
                    "{cell}: {stretched}"
                );
            }
        }
    }
}

#[test]
fn analytical_v_slabs_carry_the_fan_flow_equally() {
    for draws in [true, false] {
        let case = v_cabinet(0.04, draws);
        let air = solve(&case, None, &mut |_, _| true).unwrap();
        let through = |slab: usize| -> f64 {
            air.coil
                .iter()
                .filter(|c| c.patch == slab)
                .map(|c| c.velocity * (c.high[0] - c.low[0]) * (c.high[1] - c.low[1]))
                .sum()
        };
        let [back, front] = [through(0), through(1)];
        println!(
            "V draws {draws}: {} cells, {} iterations, slabs {back:.4} {front:.4} m³/s",
            air.cells, air.iterations
        );
        assert!(air.converged);
        assert!((back + front - 1.0).abs() < 2e-3, "{back} {front}");
        assert!((back / front - 1.0).abs() < 0.02, "{back} {front}");
        let [low, high] = air.patches[1];
        assert!(
            low == [0.0, 0.0] && (high[0] - 0.6).abs() < 1e-12 && (high[1] - 0.8).abs() < 1e-12
        );
    }
}

#[test]
fn analytical_field_carries_the_fan_flow_and_the_coil_loss() {
    let case = cabinet(0.05, true);
    let air = solve(&case, None, &mut |_, _| true).unwrap();
    // Trapezoid sums over the samples of a plane parallel to the coil.
    let over = |cut: &crate::Slice, value: &dyn Fn([f32; 4]) -> f64| {
        let [nx, nz] = cut.points;
        let [dx, dz] = [0, 1].map(|n| cut.size[n] / (cut.points[n] - 1) as f64);
        let mut sum = 0.0;
        for j in 0..nz {
            for i in 0..nx {
                let edge = |k: usize, n: usize| if k == 0 || k == n - 1 { 0.5 } else { 1.0 };
                let v = cut.values[j * nx + i].unwrap();
                sum += edge(i, nx) * edge(j, nz) * dx * dz * value(v);
            }
        }
        sum
    };
    // Mass: the air crossing the middle of the box is the fan flow.
    let middle = air.field.slice(1, 0.3, 0.02);
    let flow = over(&middle, &|v| f64::from(v[2]));
    assert!((flow / 1.8 - 1.0).abs() < 0.01, "{flow} m³/s");
    // Momentum: next to an even coil the static pressure is the coil loss and
    // the velocity pressure below the still air outside.
    let inside = air.field.slice(1, 0.025, 0.02);
    let mean = over(&inside, &|v| f64::from(v[3]));
    let (loss, _) = case.resistance.at(1.8);
    let expected = -(loss + 0.5 * case.density * 1.8 * 1.8);
    assert!(
        (mean / expected - 1.0).abs() < 0.03,
        "{mean} Pa for {expected}"
    );
}

fn coil_flow(air: &crate::Airflow) -> f64 {
    let area = |c: &crate::CoilVelocity| (c.high[0] - c.low[0]) * (c.high[1] - c.low[1]);
    air.coil.iter().map(|c| c.velocity * area(c)).sum()
}

/// Loss of `factor` times the square of the velocity.
fn square(factor: f64) -> Resistance {
    Resistance::new(vec![[0.1, 0.01 * factor], [10.0, 100.0 * factor]]).unwrap()
}

#[test]
fn analytical_parts_of_a_face_share_one_pressure() {
    // With losses of a V² and b V², the common pressure X gives the velocities
    // √(X / (a + ρ/2)) and √(X / (b + ρ/2)), and the face has a square law too.
    let (a, b, density) = (12.0, 5.0, 1.15);
    let half = 0.5 * density;
    for share in [0.2, 0.5, 0.9] {
        let face =
            Resistance::side_by_side(&[(share, &square(a)), (1.0 - share, &square(b))], density)
                .unwrap();
        let mean = share / (a + half).sqrt() + (1.0 - share) / (b + half).sqrt();
        let factor = mean.powi(-2) - half;
        assert!(factor < a && factor > b);
        for v in [0.05, 0.7, 2.0, 9.0, 20.0] {
            let (loss, slope) = face.at(v);
            assert!((loss / (factor * v * v) - 1.0).abs() < 1e-9, "{share} {v}");
            assert!((slope / (2.0 * factor * v) - 1.0).abs() < 1e-9);
        }
    }
    // Parts with one loss are a face with that loss.
    let whole = cabinet(0.05, true).resistance;
    let face = Resistance::side_by_side(&[(0.3, &whole), (0.7, &whole)], density).unwrap();
    for v in [0.2, 1.1, 3.0, 7.0] {
        assert!((face.at(v).0 / whole.at(v).0 - 1.0).abs() < 1e-12);
    }
}

#[test]
fn analytical_a_stretch_with_less_loss_passes_more_air() {
    // A coil loss far above the pressures in the box sets the air alone. The
    // stretch ends at 0.62 m, within a grid column.
    let (a, b) = (900.0, 300.0);
    for draws in [true, false] {
        let mut case = cabinet(0.05, draws);
        case.resistance = square(a);
        case.stretches = vec![CoilStretch {
            patch: 0,
            from: 0.62,
            to: 1.0,
            resistance: square(b),
        }];
        let air = solve(&case, None, &mut |_, _| true).unwrap();
        assert!(air.converged);
        assert!((coil_flow(&air) - 1.8).abs() < 2e-3);
        let half = 0.5 * case.density;
        let speed = |factor: f64| (factor + half).sqrt().recip();
        let mean = 0.62 * speed(a) + 0.38 * speed(b);
        assert_eq!(air.losses.len(), 3);
        for face in &air.coil {
            let share = ((face.high[0] - 0.62) / (face.high[0] - face.low[0])).clamp(0.0, 1.0);
            let by_hand = 1.8 * ((1.0 - share) * speed(a) + share * speed(b)) / mean;
            assert!(
                (face.velocity / by_hand - 1.0).abs() < 0.02,
                "{face:?} for {by_hand}"
            );
            let expected = match share {
                0.0 => 0,
                1.0 => 1,
                _ => 2,
            };
            assert_eq!(face.loss, expected);
        }
    }
}

#[test]
fn analytical_a_stretch_of_a_slab_passes_more_air() {
    let (a, b) = (900.0, 300.0);
    let mut case = v_cabinet(0.04, true);
    case.resistance = square(a);
    // The far third of both slabs, which run along X.
    case.stretches = [0, 1]
        .map(|patch| CoilStretch {
            patch,
            from: 0.4,
            to: 0.6,
            resistance: square(b),
        })
        .to_vec();
    let air = solve(&case, None, &mut |_, _| true).unwrap();
    assert!((coil_flow(&air) - 1.0).abs() < 2e-3);
    let mean = |from: f64, to: f64| {
        let faces = air
            .coil
            .iter()
            .filter(|c| c.low[0] >= from && c.high[0] <= to);
        let (flow, area) = faces.fold((0.0, 0.0), |(flow, sum), c| {
            let area = (c.high[0] - c.low[0]) * (c.high[1] - c.low[1]);
            (flow + c.velocity * area, sum + area)
        });
        flow / area
    };
    let ratio = mean(0.41, 0.61) / mean(-0.01, 0.39);
    let by_hand = (a / b).sqrt();
    assert!(
        (ratio / by_hand - 1.0).abs() < 0.02,
        "{ratio} for {by_hand}"
    );
}

#[test]
fn analytical_stretches_of_the_same_loss_change_nothing() {
    let mut case = cabinet(0.05, true);
    let whole = solve(&case, None, &mut |_, _| true).unwrap();
    case.stretches = vec![CoilStretch {
        patch: 0,
        from: 0.33,
        to: 0.71,
        resistance: case.resistance.clone(),
    }];
    let divided = solve(&case, None, &mut |_, _| true).unwrap();
    assert_eq!(whole.iterations, divided.iterations);
    for (a, b) in whole.coil.iter().zip(&divided.coil) {
        assert!((a.velocity - b.velocity).abs() < 1e-9, "{a:?} {b:?}");
    }
}

#[test]
fn analytical_plate_on_the_coil_closes_the_part_it_covers() {
    // Sheet metal far thinner than a cell, and a box of two cells.
    for thickness in [0.002, 0.1] {
        let mut case = cabinet(0.05, true);
        case.solids = vec![[[0.0; 3], [0.4, thickness, 0.5]]];
        let air = solve(&case, None, &mut |_, _| true).unwrap();
        let open: f64 = air
            .coil
            .iter()
            .map(|c| (c.high[0] - c.low[0]) * (c.high[1] - c.low[1]))
            .sum();
        assert!((open - 0.8).abs() < 1e-9, "{thickness} m: {open} m² open");
        assert!((coil_flow(&air) - 1.8).abs() < 2e-3, "{thickness} m");
    }
    // The same plate over the whole fan leaves the air no way out.
    let mut case = cabinet(0.05, true);
    case.solids = vec![[[0.0, 0.598, 0.0], [1.0, 0.6, 1.0]]];
    assert!(solve(&case, None, &mut |_, _| true).is_err());
}

/// The U coil of `top_fan` with its inner faces `depth` inside a wider box.
fn set_back(cell: f64, depth: f64) -> Case<'static> {
    let mut case = top_fan(cell, 1.2, true);
    case.size[0] += 2.0 * depth;
    case.size[1] += depth;
    for corner in case.solids.iter_mut().flatten() {
        corner[0] += depth;
        corner[1] += depth;
    }
    for coil in &mut case.coils {
        coil.depth = depth;
        coil.low[0] += depth;
        coil.high[0] += depth;
    }
    case.fans[0].centre = case.fans[0].centre.map(|c| c + depth);
    case
}

#[test]
fn analytical_coil_inside_the_walls_bounds_the_same_air() {
    // A coil as high as the box leaves no air behind its inner faces.
    let run = |case: &Case<'_>| solve(case, None, &mut |_, _| true).unwrap();
    let (flush, inside) = (run(&top_fan(0.06, 1.2, true)), run(&set_back(0.06, 0.025)));
    assert_eq!(flush.cells, inside.cells);
    assert_eq!(flush.coil.len(), inside.coil.len());
    assert!((inside.fans[0].flow / flush.fans[0].flow - 1.0).abs() < 1e-3);
    for (a, b) in flush.coil.iter().zip(&inside.coil) {
        assert!((a.velocity - b.velocity).abs() < 0.02, "{a:?} {b:?}");
    }
}

#[test]
fn illustrative_fan_reaches_over_a_lower_coil() {
    // The opening is wider than the 0.8 m between the coil and the front.
    let mut case = set_back(0.05, 0.04);
    for coil in &mut case.coils {
        coil.high[1] = 0.95;
    }
    case.fans[0].radius = 0.415;
    case.fans[0].centre[1] = 0.42;
    let air = solve(&case, None, &mut |_, _| true).unwrap();
    assert!(air.converged);
    let (coil, fan) = (coil_flow(&air), air.fans[0].flow);
    assert!((coil / fan - 1.0).abs() < 2e-3, "{coil} of {fan} m³/s");
    // Solid beside the air at the height of the coil, and open above it.
    assert!(air.velocity([0.02, 0.4, 0.5]).is_none());
    assert!(air.velocity([0.02, 0.02, 0.5]).is_none());
    assert!(air.velocity([0.02, 0.4, 1.1]).is_some());
    // A box from the back wall that ends just inside the coil closes it there.
    case.solids = vec![[[0.04, 0.0, 0.0], [1.04, 0.042, 0.5]]];
    let covered = solve(&case, None, &mut |_, _| true).unwrap();
    assert!(covered.coil.iter().all(|c| c.patch != 1 || c.low[1] > 0.49));
    assert!((coil_flow(&covered) / covered.fans[0].flow - 1.0).abs() < 2e-3);
}

#[test]
fn analytical_sides_without_coil_pass_no_air() {
    // The front of a U coil is closed, so the fan on top gets its air from the
    // three coil faces alone.
    let air = solve(&top_fan(0.06, 1.2, true), None, &mut |_, _| true).unwrap();
    let (coil, fan) = (coil_flow(&air), air.fans[0].flow);
    assert!((coil / fan - 1.0).abs() < 2e-3, "{coil} of {fan} m³/s");
}

#[test]
#[ignore = "prints a grid study"]
fn illustrative_grid_study() {
    for draws in [true, false] {
        for cell in [0.05, 0.035, 0.025, 0.0175] {
            let case = cabinet(cell, draws);
            let started = std::time::Instant::now();
            let air = solve(&case, None, &mut |_, _| true).unwrap();
            let mean = 1.8;
            let deviation = (air
                .coil
                .iter()
                .map(|c| {
                    (c.velocity - mean).powi(2) * (c.high[0] - c.low[0]) * (c.high[1] - c.low[1])
                })
                .sum::<f64>())
            .sqrt()
                / mean;
            let high = air.coil.iter().map(|c| c.velocity).fold(0.0, f64::max);
            let low = air.coil.iter().map(|c| c.velocity).fold(9.0, f64::min);
            println!(
                "draws {draws} {cell}: {} cells, {} iterations, change {:.1e}, momentum {:.1e}, deviation {deviation:.4}, {low:.3}..{high:.3}, fan {:.2} Pa, {:.1} s",
                air.cells,
                air.iterations,
                air.change,
                air.momentum_error,
                air.fans[0].pressure,
                started.elapsed().as_secs_f64()
            );
        }
    }
}
#[test]
fn analytical_sudden_expansion_recovers_the_borda_carnot_pressure() {
    // A plane channel that doubles its height behind a step. Momentum over the
    // step gives p2 - p1 = U2 (U1 - U2) for even profiles and no wall friction.
    let (step, length, velocity) = (0.1, 3.0, 10.0);
    let n = [150, 20];
    let grid = Grid::new([line(length, n[0]), line(1.0, 1), line(2.0 * step, n[1])]);
    let mut fluid = vec![false; grid.len];
    let (mut coils, mut fans) = (Vec::new(), Vec::new());
    let edge = n[0] / 10;
    for k in 1..=n[1] {
        for i in 1..=n[0] {
            fluid[grid.index([i, 1, k])] = k > n[1] / 2 || i > edge;
        }
        if k > n[1] / 2 {
            coils.push(CoilFace::new(Port::new(&grid, [1, 1, k], 0, false), 1.0));
        }
        fans.push(FanFace {
            port: Port::new(&grid, [n[0], 1, k], 0, true),
            fan: 0,
            share: 1.0 / n[1] as f64,
        });
    }
    let mut flow = Flow::new(grid, fluid, |_, _| false, coils, fans, 1);
    flow.slip = [false, true, false];
    flow.fan_out = vec![velocity * step];
    flow.velocity_scale = velocity;
    flow.length_scale = step;
    flow.losses
        .extend(Resistance::new(vec![[5.0, 5e3], [10.0, 1e4]]));
    flow.start();
    for _ in 0..3000 {
        flow.step();
    }
    let mean = |i: usize, from: usize| {
        (from..=n[1])
            .map(|k| flow.now.p[flow.grid.index([i, 1, k])])
            .sum::<f64>()
            / (n[1] - from + 1) as f64
    };
    let rise = (edge + 1..n[0])
        .map(|i| mean(i, 1))
        .fold(f64::MIN, f64::max)
        - mean(edge - 2, n[1] / 2 + 1);
    let exact = 0.5 * velocity * 0.5 * velocity;
    // Where the flow along the lower wall turns forward again.
    let turn = (edge + 1..n[0])
        .rfind(|i| flow.now.u[0][flow.grid.index([*i, 1, 1])] < 0.0)
        .unwrap();
    let reattachment = (turn - edge) as f64 * length / n[0] as f64 / step;
    println!("expansion {rise:.2} {exact:.2}, reattachment {reattachment:.2} steps");
    // Friction on the walls up to the peak takes part of it.
    assert!((0.83..1.0).contains(&(rise / exact)), "{rise} for {exact}");
    // Measured lengths are 6 to 8 steps. The standard model is known to be short.
    assert!((4.5..8.0).contains(&reattachment), "{reattachment}");
}
/// A U-shaped coil around a cabinet with its fan on top.
fn top_fan(cell: f64, height: f64, draws: bool) -> Case<'static> {
    let (width, depth) = (1.0, 0.8);
    let side = |axis, high| CoilPatch {
        wall: Wall { axis, high },
        low: [0.0, 0.0],
        high: [if axis == 1 { width } else { depth }, height],
        stretch: 1.0,
        depth: 0.0,
    };
    Case {
        size: [width, depth, height],
        cell_size: cell,
        solids: vec![[[0.1, 0.45, 0.0], [0.4, 0.7, 0.45]]],
        coils: vec![side(0, false), side(1, false), side(0, true)],
        slabs: vec![],
        fans: vec![FanPatch {
            wall: Wall {
                axis: 2,
                high: true,
            },
            centre: [0.5, 0.4],
            radius: 0.355,
            hub_radius: 0.1,
            depth: 0.12,
            flow: 3.5,
            swirl: 0.0,
        }],
        draws,
        density: 1.1,
        dynamic_viscosity: 1.9e-5,
        resistance: Resistance::new(vec![[0.5, 4.0], [1.5, 22.0], [4.0, 110.0]]).unwrap(),
        stretches: vec![],
        fan_law: Some(&|q: f64, _: f64| 140.0 - 20.0 * q - 2.0 * q * q),
        max_iterations: 3000,
    }
}

#[test]
#[ignore = "prints a grid study"]
fn illustrative_top_fan_study() {
    for (draws, height) in [(true, 1.2), (false, 1.2)] {
        for cell in [0.06, 0.045, 0.032, 0.024] {
            let case = top_fan(cell, height, draws);
            let started = std::time::Instant::now();
            let air = solve(&case, None, &mut |_, _| true).unwrap();
            let area = |c: &crate::CoilVelocity| (c.high[0] - c.low[0]) * (c.high[1] - c.low[1]);
            let band = |from: f64, to: f64| {
                let cells = air.coil.iter().filter(|c| {
                    let z = 0.5 * (c.low[1] + c.high[1]);
                    z >= from && z < to
                });
                let (flow, size) = cells.fold((0.0, 0.0), |(f, s), c| {
                    (f + c.velocity * area(c), s + area(c))
                });
                flow / size
            };
            let fifths: Vec<String> = (0..5)
                .map(|i| {
                    format!(
                        "{:.3}",
                        band(height * f64::from(i) / 5.0, height * f64::from(i + 1) / 5.0)
                    )
                })
                .collect();
            println!(
                "top {draws} {cell}: {} cells, {} it, converged {} change {:.1e}, momentum {:.1e}, flow {:.3} at {:.1} Pa, fifths {fifths:?}, {:.1} s",
                air.cells,
                air.iterations,
                air.converged,
                air.change,
                air.momentum_error,
                air.fans[0].flow,
                air.fans[0].pressure,
                started.elapsed().as_secs_f64()
            );
        }
    }
}
