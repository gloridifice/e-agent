use super::*;
use e_runtime::bot::Shape;

// Coordinates in the artwork's 128 x 128 view box. Each facial feature is
// two cubic curves so that a changing expression can morph in place.
type Feature = [f32; 14];
const OPEN: Feature = [
    -3.4, 0., -3.4, -8.2, 3.4, -8.2, 3.4, 0., 3.4, 8.2, -3.4, 8.2, -3.4, 0.,
];
const WIDE: Feature = [
    -4.6, 0., -4.6, -9.6, 4.6, -9.6, 4.6, 0., 4.6, 9.6, -4.6, 9.6, -4.6, 0.,
];
const FOCUS: Feature = [
    -4.5, -3., -1., -2., 1., -2., 4.5, -1., 4.5, 7., -4.5, 7., -4.5, -3.,
];
const HAPPY: Feature = [
    -6., 3., -3., -5., 3., -5., 6., 3., 3., -6., -3., -6., -6., 3.,
];
const PINCH: Feature = [
    -5., -6., -2., -4., 2., -2., 5., 0., 2., 2., -2., 4., -5., 6.,
];
const CLOSED: Feature = [-6., 0., -3., 5., 3., 5., 6., 0., 3., 5., -3., 5., -6., 0.];

#[derive(Clone, Copy)]
pub(super) struct Face {
    angle: f32,
    pub eyes: [f32; 2],
    pub mouth: [f32; 2],
    pub lids: f32,
    pub shift: [f32; 2],
    features: [Feature; 3],
    hollow: bool,
}

impl Face {
    pub fn new(mood: Mood) -> Self {
        let (angle, eye, smile) = match mood {
            Mood::Idle => (
                -10.,
                OPEN,
                [
                    -8., -2., -4., 5., 4., 5., 8., -2., 4., 5., -4., 5., -8., -2.,
                ],
            ),
            Mood::Think => (
                8.,
                [-4., 0., -4., -2., 4., -2., 4., 0., 4., 5., -4., 5., -4., 0.],
                [-2., 0., 0., -2., 5., 1., 8., -2., 5., 1., 0., -2., -2., 0.],
            ),
            Mood::Work => (
                -2.,
                FOCUS,
                [
                    -8., -1., -4., 3., 4., 3., 8., -2., 4., 3., -4., 3., -8., -1.,
                ],
            ),
            Mood::Wait => (
                -16.,
                WIDE,
                [-3., 1., -3., -5., 3., -5., 3., 1., 3., 7., -3., 7., -3., 1.],
            ),
            Mood::Done => (
                -6.,
                HAPPY,
                [
                    -10., -4., -4., -3., 4., -3., 10., -4., 9., 11., -9., 11., -10., -4.,
                ],
            ),
            Mood::Error => (
                5.,
                PINCH,
                [
                    -8., 3., -5., -4., 5., -4., 8., 3., 5., -4., -5., -4., -8., 3.,
                ],
            ),
            Mood::Sleep => (
                -18.,
                CLOSED,
                [-3., 0., -2., 2., 2., 2., 3., 0., 2., 2., -2., 2., -3., 0.],
            ),
        };
        let right = if mood == Mood::Think {
            [
                -3.3, -3., -3.3, -11., 3.3, -11., 3.3, -3., 3.3, 5., -3.3, 5., -3.3, -3.,
            ]
        } else {
            eye
        };
        let mouth = match mood {
            Mood::Think => [3., -4.],
            Mood::Work => [0., 3.],
            Mood::Sleep => [0., 6.],
            _ => [0., 0.],
        };
        Self {
            angle,
            eyes: if mood == Mood::Think {
                [5., -7.]
            } else {
                mouth
            },
            mouth,
            lids: 1.,
            shift: [0., 0.],
            features: [eye, right, smile],
            hollow: mood == Mood::Error,
        }
    }

    pub fn blend(&mut self, old: Self, p: f32) {
        let mix = |a: f32, b: f32| a + (b - a) * p;
        self.angle = mix(old.angle, self.angle);
        for i in 0..2 {
            self.eyes[i] = mix(old.eyes[i], self.eyes[i]);
            self.mouth[i] = mix(old.mouth[i], self.mouth[i]);
        }
        for (feature, previous) in self.features.iter_mut().zip(old.features) {
            for (v, start) in feature.iter_mut().zip(previous) {
                *v = mix(start, *v);
            }
        }
    }

    pub fn paint(self, shape: Shape, tint: u32, ink: u32, bounds: Bounds<Pixels>, w: &mut Window) {
        let size = f32::from(bounds.size.width);
        let (bloom, face, stroke) = if size <= 20. {
            (1.04, 1.28, 6.)
        } else if size <= 64. {
            (1., 1.13, 5.)
        } else {
            (1., 1., 4.5)
        };
        let unit = size * bloom / 128.;
        let (sin, cos) = self.angle.to_radians().sin_cos();
        let at = |x: f32, y: f32| {
            bounds.center()
                + point(
                    px((x * cos - y * sin + self.shift[0]) * unit),
                    px((y * cos + x * sin + self.shift[1]) * unit),
                )
        };
        let mut path = PathBuilder::fill();
        outline(&mut path, shape, |x, y| at(x - 64., y - 64.));
        path.close();
        if let Ok(path) = path.build() {
            w.paint_path(path, rgb(tint));
        }
        for (i, points) in self.features.into_iter().enumerate() {
            let eye = i < 2;
            let scale = if eye && size == 20. { 0.85 } else { 1. };
            let dx = if i == 1 { -scale } else { scale };
            let dy = if eye { scale * self.lids } else { scale };
            let [x, y] = if eye {
                [
                    self.eyes[0] + if i == 0 { -15. } else { 15. },
                    self.eyes[1] - 6.,
                ]
            } else {
                [self.mouth[0], self.mouth[1] + 11.]
            };
            let p = |n: usize| at((x + points[n] * dx) * face, (y + points[n + 1] * dy) * face);
            let paint = |mut path: PathBuilder, w: &mut Window| {
                path.move_to(p(0));
                path.cubic_bezier_to(p(6), p(2), p(4));
                path.cubic_bezier_to(p(12), p(8), p(10));
                if let Ok(path) = path.build() {
                    w.paint_path(path, rgb(ink));
                }
            };
            if !eye || !self.hollow {
                paint(PathBuilder::fill(), w);
            }
            paint(
                PathBuilder::default().with_style(PathStyle::Stroke(StrokeOptions {
                    line_width: stroke * unit * face * scale,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Default::default()
                })),
                w,
            );
        }
    }
}

fn outline(path: &mut PathBuilder, shape: Shape, p: impl Fn(f32, f32) -> Point<Pixels>) {
    let (start, curves): (_, &[[i16; 6]]) = match shape {
        Shape::Bloom => (
            (48., 30.),
            &[
                [44, 2, 77, -4, 80, 30],
                [100, 6, 125, 32, 98, 48],
                [131, 45, 133, 81, 99, 79],
                [124, 103, 95, 124, 79, 98],
                [82, 132, 45, 132, 48, 98],
                [25, 123, 3, 95, 30, 79],
                [-4, 82, -4, 46, 30, 48],
                [4, 26, 32, 4, 48, 30],
            ],
        ),
        Shape::Petal => (
            (42., 33.),
            &[
                [43, 0, 85, 0, 86, 33],
                [118, 21, 132, 63, 100, 75],
                [122, 104, 84, 129, 64, 102],
                [44, 129, 6, 104, 28, 75],
                [-4, 63, 10, 21, 42, 33],
            ],
        ),
        Shape::Clover => (
            (64., 26.),
            &[
                [32, -9, -9, 32, 26, 64],
                [-9, 96, 32, 137, 64, 102],
                [96, 137, 137, 96, 102, 64],
                [137, 32, 96, -9, 64, 26],
            ],
        ),
        Shape::Ripple => (
            (64., 9.),
            &[
                [71, 9, 72, 18, 78, 20],
                [84, 22, 91, 15, 96, 20],
                [101, 25, 97, 31, 101, 37],
                [105, 43, 114, 40, 116, 47],
                [118, 54, 110, 57, 110, 64],
                [110, 71, 118, 74, 116, 81],
                [114, 88, 105, 85, 101, 91],
                [97, 97, 102, 104, 96, 108],
                [90, 112, 85, 106, 78, 108],
                [71, 110, 71, 119, 64, 119],
                [57, 119, 56, 110, 50, 108],
                [44, 106, 37, 113, 32, 108],
                [27, 103, 31, 97, 27, 91],
                [23, 85, 14, 88, 12, 81],
                [10, 74, 18, 71, 18, 64],
                [18, 57, 10, 54, 12, 47],
                [14, 40, 23, 43, 27, 37],
                [31, 31, 26, 24, 32, 20],
                [38, 16, 43, 22, 50, 20],
                [57, 18, 57, 9, 64, 9],
            ],
        ),
        Shape::Star => {
            path.move_to(p(53., 15.));
            for [a, b, x, y, l, m] in [
                [64, -3, 75, 15, 86, 33],
                [88, 37, 93, 38, 113, 43],
                [131, 47, 119, 61, 104, 78],
                [101, 81, 101, 86, 102, 105],
                [103, 122, 86, 115, 68, 107],
                [64, 105, 60, 107, 42, 115],
                [25, 122, 26, 105, 27, 86],
                [27, 81, 24, 78, 9, 61],
                [-3, 47, 15, 43, 35, 38],
                [40, 37, 42, 33, 53, 15],
            ] {
                path.curve_to(p(x as f32, y as f32), p(a as f32, b as f32));
                path.line_to(p(l as f32, m as f32));
            }
            return;
        }
    };
    path.move_to(p(start.0, start.1));
    for &[a, b, c, d, x, y] in curves {
        path.cubic_bezier_to(
            p(x.into(), y.into()),
            p(a.into(), b.into()),
            p(c.into(), d.into()),
        );
    }
}
