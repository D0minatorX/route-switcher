pub type Point = (f64, f64);
pub type Rect = (f64, f64, f64, f64);
#[derive(Debug)]
pub struct Path {
    pub points: Vec<Point>,
    pub active: bool,
    pub arrow: bool,
}
pub fn paths(
    starts: [Point; 2],
    vpn: Rect,
    end: Point,
    active: [bool; 2],
    via: bool,
    vertical: bool,
) -> Vec<Path> {
    let (x, y, w, h) = vpn;
    let join = if vertical {
        (
            x + w / 2.,
            (y - 18.).min(starts[0].1.max(starts[1].1) + 18.),
        )
    } else {
        (starts[0].0.max(starts[1].0) + 20., y + h / 2.)
    };
    let mut result = Vec::new();
    for (i, start) in starts.into_iter().enumerate() {
        let corner = if vertical {
            (start.0, join.1)
        } else {
            (join.0, start.1)
        };
        result.push(Path {
            points: vec![start, corner, join],
            active: active[i],
            arrow: false,
        });
    }
    let mut output = |points| {
        result.push(Path {
            points,
            active: active[0] || active[1],
            arrow: true,
        })
    };
    match (vertical, via) {
        (false, true) => {
            output(vec![join, (x, join.1)]);
            output(vec![(x + w, join.1), end]);
        }
        (true, true) => {
            output(vec![join, (join.0, y)]);
            output(vec![(join.0, y + h), end]);
        }
        (false, false) => output(vec![
            join,
            (x - 16., join.1),
            (x - 16., y + h + 22.),
            (x + w + 16., y + h + 22.),
            (x + w + 16., end.1),
            end,
        ]),
        (true, false) => output(vec![
            join,
            (join.0, join.1 + 12.),
            (x + w + 22., join.1 + 12.),
            (x + w + 22., end.1 - 18.),
            (end.0, end.1 - 18.),
            end,
        ]),
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    fn wide(via: bool) -> Vec<Path> {
        paths(
            [(100., 30.), (100., 110.)],
            (220., 40., 150., 60.),
            (470., 70.),
            [false, true],
            via,
            false,
        )
    }
    #[test]
    fn direct_runs_below_inactive_vpn() {
        let p = wide(false);
        assert_eq!(p.len(), 3);
        assert_eq!(
            p[2].points,
            [
                (120., 70.),
                (204., 70.),
                (204., 122.),
                (386., 122.),
                (386., 70.),
                (470., 70.)
            ]
        );
        assert!(!p[0].active && p[1].active && p[2].active);
        assert_eq!(p[0].points, [(100., 30.), (120., 30.), (120., 70.)]);
        assert!(!p[0].arrow && !p[1].arrow && p[2].arrow);
    }
    #[test]
    fn vpn_enters_and_leaves_pill() {
        let p = wide(true);
        assert_eq!(p.len(), 4);
        assert_eq!(p[2].points, [(120., 70.), (220., 70.)]);
        assert_eq!(p[3].points, [(370., 70.), (470., 70.)]);
    }
    #[test]
    fn narrow_bypasses_to_right() {
        let p = paths(
            [(60., 80.), (180., 80.)],
            (60., 140., 120., 60.),
            (120., 280.),
            [true, false],
            false,
            true,
        );
        assert_eq!(p.len(), 3);
        assert_eq!(
            p[2].points,
            [
                (120., 98.),
                (120., 110.),
                (202., 110.),
                (202., 262.),
                (120., 262.),
                (120., 280.)
            ]
        );
    }
}
