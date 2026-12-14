//! The line icons of the picker's category bar that the Phosphor font does not give us (or whose
//! code points are not worth guessing): a burger, a ball, a plane, a bulb, a hand, a leaf and a
//! symbols mark, all drawn as strokes in a 20 x 20 box.

use egui::{Color32, Painter, Pos2, Shape, Stroke, pos2, vec2};
use std::f32::consts::{PI, TAU};

/// What a bar button shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Burger,
    Ball,
    Plane,
    Bulb,
    Hand,
    Leaf,
    Symbols,
}

fn arc(c: Pos2, r: f32, a0: f32, a1: f32) -> Vec<Pos2> {
    (0..=18)
        .map(|i| {
            #[expect(clippy::cast_precision_loss, reason = "tiny counts")]
            let a = a0 + (a1 - a0) * i as f32 / 18.0;
            pos2(c.x + r * a.cos(), c.y + r * a.sin())
        })
        .collect()
}

/// Draws the custom `icon` centred at `c`, `size` points high, in `color`.
#[expect(clippy::too_many_lines, reason = "one arm per icon")]
pub fn paint(painter: &Painter, icon: Icon, c: Pos2, size: f32, color: Color32) {
    let k = size / 20.0;
    let at = |x: f32, y: f32| pos2(c.x + (x - 10.0) * k, c.y + (y - 10.0) * k);
    let stroke = Stroke::new(1.7 * k.max(0.8), color);
    let line = |pts: Vec<Pos2>| painter.add(Shape::line(pts, stroke));
    let closed = |pts: Vec<Pos2>| painter.add(Shape::closed_line(pts, stroke));
    match icon {
        Icon::Burger => {
            // Top bun, lettuce, patty, bottom bun.
            let top = arc(at(10.0, 9.0), 7.5 * k, PI, TAU);
            let mut bun = top;
            bun.push(at(17.5, 9.0));
            bun.insert(0, at(2.5, 9.0));
            closed(bun);
            line(vec![
                at(2.0, 12.0),
                at(5.0, 13.5),
                at(8.0, 12.0),
                at(11.0, 13.5),
                at(14.0, 12.0),
                at(18.0, 13.0),
            ]);
            closed(vec![
                at(3.0, 15.5),
                at(17.0, 15.5),
                at(15.0, 18.0),
                at(5.0, 18.0),
            ]);
        }
        Icon::Ball => {
            painter.circle_stroke(c, 8.2 * k, stroke);
            let pent: Vec<Pos2> = (0..5)
                .map(|i| {
                    #[expect(clippy::cast_precision_loss, reason = "tiny counts")]
                    let a = -PI / 2.0 + i as f32 * TAU / 5.0;
                    c + vec2(a.cos(), a.sin()) * 3.2 * k
                })
                .collect();
            for p in &pent {
                let d = (*p - c).normalized();
                line(vec![*p, c + d * 8.0 * k]);
            }
            closed(pent);
        }
        Icon::Plane => {
            let pts = [
                (0.0, -9.0),
                (1.6, -4.5),
                (9.0, 1.5),
                (9.0, 3.8),
                (1.6, 1.5),
                (1.2, 6.5),
                (4.0, 8.4),
                (4.0, 9.8),
                (0.0, 9.0),
                (-4.0, 9.8),
                (-4.0, 8.4),
                (-1.2, 6.5),
                (-1.6, 1.5),
                (-9.0, 3.8),
                (-9.0, 1.5),
                (-1.6, -4.5),
            ];
            let (s, co) = (PI / 4.0).sin_cos();
            closed(
                pts.iter()
                    .map(|(x, y)| {
                        at(
                            10.0 + (x * co - y * s) * 0.92,
                            10.0 + (x * s + y * co) * 0.92,
                        )
                    })
                    .collect(),
            );
        }
        Icon::Bulb => {
            line(arc(at(10.0, 8.0), 6.2 * k, 0.75 * PI, 2.25 * PI));
            line(vec![at(7.4, 13.2), at(7.4, 15.6)]);
            line(vec![at(12.6, 13.2), at(12.6, 15.6)]);
            line(vec![at(7.4, 15.6), at(12.6, 15.6)]);
            line(vec![at(8.2, 18.2), at(11.8, 18.2)]);
        }
        Icon::Hand => {
            // Four fingers, a thumb and the palm.
            closed(vec![
                at(5.0, 10.0),
                at(5.0, 5.0),
                at(7.0, 5.0),
                at(7.0, 3.0),
                at(9.0, 3.0),
                at(9.0, 2.5),
                at(11.0, 2.5),
                at(11.0, 3.0),
                at(13.0, 3.0),
                at(13.0, 6.0),
                at(15.0, 6.0),
                at(15.0, 12.5),
                at(12.5, 17.5),
                at(8.0, 17.5),
                at(5.0, 13.5),
            ]);
        }
        Icon::Leaf => {
            closed(
                [
                    arc(at(10.0, 10.0), 7.2 * k, PI * 1.25, PI * 1.25 + PI)
                        .into_iter()
                        .collect::<Vec<_>>(),
                    vec![at(16.0, 3.0)],
                ]
                .concat(),
            );
            line(vec![at(4.0, 17.0), at(11.0, 9.0)]);
        }
        Icon::Symbols => {
            // A hash sign.
            line(vec![at(7.5, 3.0), at(6.0, 17.0)]);
            line(vec![at(13.5, 3.0), at(12.0, 17.0)]);
            line(vec![at(3.5, 7.5), at(17.0, 7.5)]);
            line(vec![at(3.0, 12.5), at(16.5, 12.5)]);
        }
    }
}
