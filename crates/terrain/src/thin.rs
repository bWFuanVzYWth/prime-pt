fn exact_sum(a: f64, b: f64) -> (f64, f64) {
    let sum = a + b;
    let b_virtual = sum - a;
    (sum, (a - (sum - b_virtual)) + (b - b_virtual))
}
fn affine<const N: usize>(values: [[f32; N]; 4]) -> bool {
    (0..N).all(|i| {
        exact_sum(f64::from(values[0][i]), f64::from(values[2][i]))
            == exact_sum(f64::from(values[1][i]), f64::from(values[3][i]))
    })
}
fn nondegenerate(positions: [[f32; 3]; 4]) -> bool {
    let p = positions.map(|p| p.map(f64::from));
    (0..3).any(|axis| {
        let (x, y) = ((axis + 1) % 3, (axis + 2) % 3);
        // Each product of two source f32 values is exact in f64. An expansion keeps every
        // residual of the projected (p1-p0) x (p3-p0), including nearly collinear input.
        let terms = [
            p[1][x] * p[3][y],
            -p[1][x] * p[0][y],
            -p[0][x] * p[3][y],
            -p[1][y] * p[3][x],
            p[1][y] * p[0][x],
            p[0][y] * p[3][x],
        ];
        let mut expansion = [0.; 6];
        let mut count = 0;
        for mut sum in terms {
            let mut next = 0;
            for i in 0..count {
                let (high, low) = exact_sum(sum, expansion[i]);
                sum = high;
                if low != 0. {
                    expansion[next] = low;
                    next += 1;
                }
            }
            if sum != 0. {
                expansion[next] = sum;
                next += 1;
            }
            count = next;
        }
        count != 0
    })
}

#[derive(Clone, Copy, PartialEq)]
struct SheetPlane {
    // Canonical leading +1: axis planes and x/y/z pair sums or differences.
    normal: [i8; 3],
    distance: [u64; 2],
}
fn sheet_plane(positions: [[f32; 3]; 4]) -> Option<SheetPlane> {
    if positions.iter().flatten().any(|v| !v.is_finite())
        || !affine(positions)
        || !nondegenerate(positions)
    {
        return None;
    }
    for normal in [
        [1, 0, 0],
        [0, 1, 0],
        [0, 0, 1],
        [1, 1, 0],
        [1, -1, 0],
        [1, 0, 1],
        [1, 0, -1],
        [0, 1, 1],
        [0, 1, -1],
    ] {
        let value = |p: [f32; 3]| {
            let mut components = normal
                .into_iter()
                .zip(p)
                .filter(|(n, _)| *n != 0)
                .map(|(n, v)| f64::from(n) * f64::from(v));
            let (high, low) =
                exact_sum(components.next().unwrap(), components.next().unwrap_or(0.));
            [high, low].map(|v| if v == 0. { 0 } else { v.to_bits() })
        };
        let distance = value(positions[0]);
        if positions.into_iter().all(|p| value(p) == distance) {
            return Some(SheetPlane { normal, distance });
        }
    }
    None
}
/// A complete source contains one planar sheet or two intersecting planar sheets.
/// This positive zero-thickness proof rejects parallel shells, closed objects and unknown
/// geometry. Coverage, names, winding duplicates and a failed volume proof play no role.
pub(super) fn material_thin(quads: impl Iterator<Item = [[f32; 3]; 4]>) -> bool {
    let mut first = None::<SheetPlane>;
    let mut second = None::<SheetPlane>;
    for q in quads {
        let Some(plane) = sheet_plane(q) else {
            return false;
        };
        let Some(a) = first else {
            first = Some(plane);
            continue;
        };
        if plane == a || second == Some(plane) {
            continue;
        }
        if plane.normal == a.normal || second.is_some() {
            return false;
        }
        second = Some(plane);
    }
    first.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn coplanar_faces_and_crossed_sheets_qualify_but_a_parallel_shell_does_not() {
        let a = [[0., 0., 0.], [1., 0., 0.], [1., 1., 0.], [0., 1., 0.]];
        let cross = a.map(|[x, y, _]| [0.5, y, x]);
        let shell = a.map(|[x, y, _]| [x, y, 0.001]);
        assert!(material_thin([a, a].into_iter()));
        assert!(material_thin([a, cross].into_iter()));
        assert!(!material_thin([a, shell].into_iter()));
        assert!(!material_thin([a, [a[0]; 4]].into_iter()));
    }
}
