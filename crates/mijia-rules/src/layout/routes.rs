use super::{Edge, Rect, Report, name};
use serde_json::{Value, json};

type Point = (f64, f64);

fn hits(a: Point, b: Point, r: Rect) -> bool {
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let (mut start, mut end) = (0.0_f64, 1.0_f64);
    for (p, q) in [
        (-dx, a.0 - r.x),
        (dx, r.right() - a.0),
        (-dy, a.1 - r.y),
        (dy, r.bottom() - a.1),
    ] {
        if p == 0. {
            if q < 0. {
                return false;
            }
            continue;
        }
        if p < 0. {
            start = start.max(q / p);
        } else {
            end = end.min(q / p);
        }
        if start >= end {
            return false;
        }
    }
    true
}

fn cross(a: Point, b: Point, c: Point) -> f64 {
    (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0)
}
fn intersects(a: &[Point], b: &[Point]) -> bool {
    cross(a[0], a[1], b[0]) * cross(a[0], a[1], b[1]) < 0.
        && cross(b[0], b[1], a[0]) * cross(b[0], b[1], a[1]) < 0.
}

struct Route {
    edge: Edge,
    points: [Point; 17],
    bounds: Rect,
}

pub(super) fn inspect(
    nodes: &[Value],
    positions: &[Option<Rect>],
    edges: &[Edge],
    report: &mut Report,
) {
    let mut routes: Vec<Route> = vec![];
    for &edge in edges {
        let (Some(a), Some(b)) = (positions[edge.from], positions[edge.to]) else {
            continue;
        };
        let port_y = |rect: Rect, port: usize, obj: &Value| {
            rect.y
                + rect.height * (port + 1) as f64
                    / (obj.as_object().map_or(1, |m| m.len().max(1)) + 1) as f64
        };
        let y1 = port_y(a, edge.output, &nodes[edge.from]["outputs"]);
        let y2 = port_y(b, edge.input, &nodes[edge.to]["inputs"]);
        let bend = ((a.right() - b.x).abs() / 2.).max(80.);
        if b.x < a.x + a.width / 2. {
            report.back_edges += 1;
        }
        let points: [Point; 17] = std::array::from_fn(|i| {
            let t = i as f64 / 16.;
            let u = 1. - t;
            let x = u * u * u * a.right()
                + 3. * u * u * t * (a.right() + bend)
                + 3. * u * t * t * (b.x - bend)
                + t * t * t * b.x;
            let y = u * u * u * y1 + 3. * u * u * t * y1 + 3. * u * t * t * y2 + t * t * t * y2;
            (x, y)
        });
        let bounds = Rect::bounds(points.iter().map(|&(x, y)| Rect {
            x,
            y,
            width: 0.,
            height: 0.,
        }))
        .unwrap();
        let mut cards = vec![];
        for (i, pos) in positions.iter().enumerate() {
            let Some(rect) = pos else {
                continue;
            };
            if i == edge.from || i == edge.to || !bounds.intersects(*rect, 0.) {
                continue;
            }
            let inner = Rect {
                x: rect.x + 4.,
                y: rect.y + 4.,
                width: rect.width - 8.,
                height: rect.height - 8.,
            };
            if points.windows(2).any(|s| hits(s[0], s[1], inner)) {
                cards.push(name(&nodes[i]));
            }
        }
        if !cards.is_empty() {
            report.edges_through_cards.push(
                json!({"from":name(&nodes[edge.from]),"to":name(&nodes[edge.to]),"cards":cards}),
            );
        }
        for other in &routes {
            if !bounds.intersects(other.bounds, 0.)
                || [edge.from, edge.to]
                    .iter()
                    .any(|n| *n == other.edge.from || *n == other.edge.to)
            {
                continue;
            }
            if points
                .windows(2)
                .any(|s| other.points.windows(2).any(|t| intersects(s, t)))
            {
                report.crossings += 1;
            }
        }
        routes.push(Route {
            edge,
            points,
            bounds,
        });
    }
}
