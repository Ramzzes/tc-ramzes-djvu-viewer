//! Icons of the toolbar, drawn from lines so that they are sharp in any size.

/// Side of the grid on which the icons are described.
const GRID: f32 = 16.0;
/// Half of the line width on that grid.
const HALF_WIDTH: f32 = 0.7;

type Point = (f32, f32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    First,
    Previous,
    Next,
    Last,
    ZoomOut,
    ZoomIn,
    Width,
    Height,
    Page,
    Ribbon,
    Pair,
    Thumbnails,
    Outline,
    Search,
    Up,
    Down,
    Back,
    Forward,
    TurnLeft,
    TurnRight,
    Select,
    Info,
    About,
    Settings,
    FullScreen,
    More,
}

enum Shape {
    Lines(&'static [Point]),
    Circle(Point, f32),
    /// A part of a circle, from one angle to another, in degrees clockwise from
    /// the right.
    Arc(Point, f32, f32, f32),
}

impl Icon {
    fn shapes(self) -> &'static [Shape] {
        use Shape::{Arc, Circle, Lines};
        const MINUS: Shape = Lines(&[(3.5, 8.0), (12.5, 8.0)]);
        match self {
            Self::First => &[
                Lines(&[(4.0, 3.0), (4.0, 13.0)]),
                Lines(&[(12.0, 3.0), (7.0, 8.0), (12.0, 13.0)]),
            ],
            Self::Previous => &[Lines(&[(10.5, 3.0), (5.5, 8.0), (10.5, 13.0)])],
            Self::Next => &[Lines(&[(5.5, 3.0), (10.5, 8.0), (5.5, 13.0)])],
            Self::Last => &[
                Lines(&[(4.0, 3.0), (9.0, 8.0), (4.0, 13.0)]),
                Lines(&[(12.0, 3.0), (12.0, 13.0)]),
            ],
            Self::ZoomOut => &[MINUS],
            Self::ZoomIn => &[MINUS, Lines(&[(8.0, 3.5), (8.0, 12.5)])],
            Self::Width => &[
                Lines(&[(1.5, 3.0), (1.5, 13.0)]),
                Lines(&[(14.5, 3.0), (14.5, 13.0)]),
                Lines(&[(4.0, 8.0), (12.0, 8.0)]),
                Lines(&[(6.5, 5.5), (4.0, 8.0), (6.5, 10.5)]),
                Lines(&[(9.5, 5.5), (12.0, 8.0), (9.5, 10.5)]),
            ],
            Self::Height => &[
                Lines(&[(3.0, 1.5), (13.0, 1.5)]),
                Lines(&[(3.0, 14.5), (13.0, 14.5)]),
                Lines(&[(8.0, 4.0), (8.0, 12.0)]),
                Lines(&[(5.5, 6.5), (8.0, 4.0), (10.5, 6.5)]),
                Lines(&[(5.5, 9.5), (8.0, 12.0), (10.5, 9.5)]),
            ],
            Self::Page => &[
                Lines(&[
                    (3.5, 1.5),
                    (12.5, 1.5),
                    (12.5, 14.5),
                    (3.5, 14.5),
                    (3.5, 1.5),
                ]),
                Lines(&[(6.0, 5.0), (10.0, 5.0)]),
                Lines(&[(6.0, 8.0), (10.0, 8.0)]),
                Lines(&[(6.0, 11.0), (10.0, 11.0)]),
            ],
            // The end of a page and the start of the next one.
            Self::Ribbon => &[
                Lines(&[(3.5, 1.0), (3.5, 6.0), (12.5, 6.0), (12.5, 1.0)]),
                Lines(&[(3.5, 15.0), (3.5, 10.0), (12.5, 10.0), (12.5, 15.0)]),
            ],
            Self::Pair => &[
                Lines(&[(1.2, 3.0), (6.7, 3.0), (6.7, 13.0), (1.2, 13.0), (1.2, 3.0)]),
                Lines(&[
                    (9.3, 3.0),
                    (14.8, 3.0),
                    (14.8, 13.0),
                    (9.3, 13.0),
                    (9.3, 3.0),
                ]),
            ],
            Self::Thumbnails => &[
                Lines(&[(2.0, 2.0), (6.5, 2.0), (6.5, 6.5), (2.0, 6.5), (2.0, 2.0)]),
                Lines(&[(9.5, 2.0), (14.0, 2.0), (14.0, 6.5), (9.5, 6.5), (9.5, 2.0)]),
                Lines(&[(2.0, 9.5), (6.5, 9.5), (6.5, 14.0), (2.0, 14.0), (2.0, 9.5)]),
                Lines(&[
                    (9.5, 9.5),
                    (14.0, 9.5),
                    (14.0, 14.0),
                    (9.5, 14.0),
                    (9.5, 9.5),
                ]),
            ],
            Self::Outline => &[
                Lines(&[(1.5, 3.5), (2.5, 3.5)]),
                Lines(&[(5.0, 3.5), (14.5, 3.5)]),
                Lines(&[(4.5, 8.0), (5.5, 8.0)]),
                Lines(&[(8.0, 8.0), (14.5, 8.0)]),
                Lines(&[(4.5, 12.5), (5.5, 12.5)]),
                Lines(&[(8.0, 12.5), (14.5, 12.5)]),
            ],
            Self::Search => &[Circle((6.5, 6.5), 4.5), Lines(&[(9.9, 9.9), (14.0, 14.0)])],
            Self::Up => &[Lines(&[(3.0, 10.5), (8.0, 5.5), (13.0, 10.5)])],
            Self::Back => &[
                Lines(&[(2.5, 8.0), (13.5, 8.0)]),
                Lines(&[(7.0, 3.5), (2.5, 8.0), (7.0, 12.5)]),
            ],
            Self::Forward => &[
                Lines(&[(2.5, 8.0), (13.5, 8.0)]),
                Lines(&[(9.0, 3.5), (13.5, 8.0), (9.0, 12.5)]),
            ],
            // A page and the way its upper edge goes.
            Self::TurnLeft => &[
                Lines(&[
                    (8.3, 6.3),
                    (14.3, 6.3),
                    (14.3, 14.5),
                    (8.3, 14.5),
                    (8.3, 6.3),
                ]),
                Arc((10.5, 9.8), 7.3, 180.0, 270.0),
                Lines(&[(0.6, 7.2), (3.2, 9.9), (5.8, 7.2)]),
            ],
            Self::TurnRight => &[
                Lines(&[(1.7, 6.3), (7.7, 6.3), (7.7, 14.5), (1.7, 14.5), (1.7, 6.3)]),
                Arc((5.5, 9.8), 7.3, 270.0, 360.0),
                Lines(&[(10.2, 7.2), (12.8, 9.9), (15.4, 7.2)]),
            ],
            Self::Info => &[
                Circle((8.0, 8.0), 6.3),
                Lines(&[(8.0, 4.8), (8.0, 4.9)]),
                Lines(&[(8.0, 7.4), (8.0, 11.4)]),
            ],
            Self::About => &[
                Circle((8.0, 8.0), 6.3),
                Arc((8.0, 6.4), 2.0, 180.0, 450.0),
                Lines(&[(8.0, 8.4), (8.0, 9.2)]),
                Lines(&[(8.0, 11.4), (8.0, 11.5)]),
            ],
            // A gear.
            Self::Settings => &[
                Circle((8.0, 8.0), 4.6),
                Circle((8.0, 8.0), 1.7),
                Lines(&[(8.0, 3.4), (8.0, 1.6)]),
                Lines(&[(8.0, 12.6), (8.0, 14.4)]),
                Lines(&[(3.4, 8.0), (1.6, 8.0)]),
                Lines(&[(12.6, 8.0), (14.4, 8.0)]),
                Lines(&[(4.75, 4.75), (3.5, 3.5)]),
                Lines(&[(11.25, 4.75), (12.5, 3.5)]),
                Lines(&[(4.75, 11.25), (3.5, 12.5)]),
                Lines(&[(11.25, 11.25), (12.5, 12.5)]),
            ],
            // The corners of a screen.
            Self::FullScreen => &[
                Lines(&[(2.0, 5.8), (2.0, 2.0), (5.8, 2.0)]),
                Lines(&[(10.2, 2.0), (14.0, 2.0), (14.0, 5.8)]),
                Lines(&[(14.0, 10.2), (14.0, 14.0), (10.2, 14.0)]),
                Lines(&[(5.8, 14.0), (2.0, 14.0), (2.0, 10.2)]),
            ],
            Self::More => &[
                Lines(&[(3.5, 3.5), (8.0, 8.0), (3.5, 12.5)]),
                Lines(&[(8.5, 3.5), (13.0, 8.0), (8.5, 12.5)]),
            ],
            // The mouse cursor over text.
            Self::Select => &[
                Lines(&[(8.0, 3.0), (8.0, 13.0)]),
                Lines(&[(5.2, 2.0), (6.8, 2.0), (8.0, 3.2), (9.2, 2.0), (10.8, 2.0)]),
                Lines(&[
                    (5.2, 14.0),
                    (6.8, 14.0),
                    (8.0, 12.8),
                    (9.2, 14.0),
                    (10.8, 14.0),
                ]),
            ],
            Self::Down => &[Lines(&[(3.0, 5.5), (8.0, 10.5), (13.0, 5.5)])],
        }
    }

    /// How much of every pixel of a `size` × `size` picture the lines cover,
    /// from 0 to 1.
    pub fn coverage(self, size: u32) -> impl Iterator<Item = f32> {
        let scale = GRID / size as f32;
        // Thinner lines than a pixel would look grey.
        let half_width = HALF_WIDTH.max(scale / 2.0);
        (0..size * size).map(move |index| {
            let center = |pixel: u32| (pixel as f32 + 0.5) * scale;
            let point = (center(index % size), center(index / size));
            let distances = self.shapes().iter().map(|shape| shape.distance(point));
            let nearest = distances.fold(f32::MAX, f32::min);
            ((half_width - nearest) / scale + 0.5).clamp(0.0, 1.0)
        })
    }
}

impl Shape {
    fn distance(&self, point: Point) -> f32 {
        match self {
            Self::Lines(points) => {
                let lines = points
                    .windows(2)
                    .map(|line| to_line(point, line[0], line[1]));
                lines.fold(f32::MAX, f32::min)
            }
            Self::Arc((x, y), radius, from, to) => {
                let (dx, dy) = (point.0 - x, point.1 - y);
                let angle = (dy.atan2(dx).to_degrees() - from).rem_euclid(360.0);
                if angle <= to - from {
                    return (dx.hypot(dy) - radius).abs();
                }
                let end = |angle: f32| {
                    let (sin, cos) = angle.to_radians().sin_cos();
                    (dx - radius * cos).hypot(dy - radius * sin)
                };
                end(*from).min(end(*to))
            }
            Self::Circle((x, y), radius) => ((point.0 - x).hypot(point.1 - y) - radius).abs(),
        }
    }
}

fn to_line(point: Point, start: Point, end: Point) -> f32 {
    let (dx, dy) = (end.0 - start.0, end.1 - start.1);
    let (px, py) = (point.0 - start.0, point.1 - start.1);
    let along = ((px * dx + py * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    (px - dx * along).hypot(py - dy * along)
}
