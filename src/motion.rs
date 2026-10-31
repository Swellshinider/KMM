use std::time::Duration;

use schemars::JsonSchema;
use serde::Serialize;

/// Axis-aligned area in physical desktop pixels; the origin may be negative on multi-monitor setups.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
pub(crate) struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub(crate) fn at_origin(width: i32, height: i32) -> Self {
        Self {
            x: 0,
            y: 0,
            width,
            height,
        }
    }

    pub(crate) fn contains(&self, (x, y): (i32, i32)) -> bool {
        let inside = |p: i32, origin: i32, size: i32| {
            i64::from(p) >= i64::from(origin) && i64::from(p) < i64::from(origin) + i64::from(size)
        };
        inside(x, self.x, self.width) && inside(y, self.y, self.height)
    }

    /// Last addressable pixel on each axis.
    fn max(&self) -> (f64, f64) {
        (
            f64::from(self.x) + f64::from(self.width) - 1.0,
            f64::from(self.y) + f64::from(self.height) - 1.0,
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct MotionStep {
    pub at: Duration,
    pub x: i32,
    pub y: i32,
}

pub(crate) fn validate_position(position: (i32, i32), desktop: Rect) -> Result<(), String> {
    if desktop.width <= 0 || desktop.height <= 0 {
        return Err("Display dimensions must be positive".into());
    }
    if !desktop.contains(position) {
        return Err("Position must be within the desktop".into());
    }
    Ok(())
}

pub(crate) fn plan_motion(
    start: (i32, i32),
    target: (i32, i32),
    desktop: Rect,
    duration_ms: Option<u64>,
) -> Result<Vec<MotionStep>, String> {
    validate_position(start, desktop)?;
    validate_position(target, desktop)?;
    if duration_ms.is_some_and(|ms| !(100..=5_000).contains(&ms)) {
        return Err("Duration must be between 100 and 5000 milliseconds".into());
    }
    if start == target {
        return Ok(Vec::new());
    }

    let (sx, sy) = (f64::from(start.0), f64::from(start.1));
    let (tx, ty) = (f64::from(target.0), f64::from(target.1));
    let (dx, dy) = (tx - sx, ty - sy);
    let distance = dx.hypot(dy);
    let ms = duration_ms.unwrap_or_else(|| (250.0 + distance).round().clamp(250.0, 1500.0) as u64);
    let (max_x, max_y) = desktop.max();
    let (min_x, min_y) = (f64::from(desktop.x), f64::from(desktop.y));
    let (nx, ny) = (-dy / distance, dx / distance);
    // Bend toward the display center to preserve curvature near its edges.
    let toward_center = nx * (min_x + max_x - sx - tx) + ny * (min_y + max_y - sy - ty);
    let bend = (distance * 0.15).min(80.0) * if toward_center < 0.0 { -1.0 } else { 1.0 };
    let control = |fraction: f64| {
        (
            (sx + dx * fraction + nx * bend).clamp(min_x, max_x),
            (sy + dy * fraction + ny * bend).clamp(min_y, max_y),
        )
    };
    let (c1x, c1y) = control(1.0 / 3.0);
    let (c2x, c2y) = control(2.0 / 3.0);
    let intervals = (ms * 120).div_ceil(1000);
    let mut steps = Vec::with_capacity(intervals as usize + 1);
    for index in 0..=intervals {
        let t = index as f64 / intervals as f64;
        // Quintic easing gives zero velocity and acceleration at both endpoints.
        let u = t * t * t * (10.0 + t * (-15.0 + 6.0 * t));
        let v = 1.0 - u;
        let coordinate = |a: f64, b: f64, c: f64, d: f64, min: f64, max: f64| {
            (v * v * v * a + 3.0 * v * v * u * b + 3.0 * v * u * u * c + u * u * u * d)
                .round()
                .clamp(min, max) as i32
        };
        let (x, y) = if index == 0 {
            start
        } else if index == intervals {
            target
        } else {
            (
                coordinate(sx, c1x, c2x, tx, min_x, max_x),
                coordinate(sy, c1y, c2y, ty, min_y, max_y),
            )
        };
        steps.push(MotionStep {
            at: Duration::from_nanos(ms * 1_000_000 * index / intervals),
            x,
            y,
        });
    }
    Ok(steps)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Tuple adapters: most tests describe a display anchored at the origin.
    fn plan_motion(
        start: (i32, i32),
        target: (i32, i32),
        display: (i32, i32),
        duration_ms: Option<u64>,
    ) -> Result<Vec<MotionStep>, String> {
        super::plan_motion(
            start,
            target,
            Rect::at_origin(display.0, display.1),
            duration_ms,
        )
    }

    fn validate_position(position: (i32, i32), display: (i32, i32)) -> Result<(), String> {
        super::validate_position(position, Rect::at_origin(display.0, display.1))
    }

    #[test]
    fn negative_origin_desktops_accept_and_bound_paths() {
        // Secondary monitor left of and above the primary: x in -1920..2560, y in -300..1140.
        let desktop = Rect {
            x: -1920,
            y: -300,
            width: 4480,
            height: 1440,
        };
        for (start, target) in [
            ((-1920, -300), (2559, 1139)),
            ((2559, 1139), (-1920, -300)),
            ((-1000, 500), (1000, 500)),
            ((-5, -5), (5, 5)),
        ] {
            let steps = super::plan_motion(start, target, desktop, Some(500)).unwrap();
            assert_eq!(steps.first().map(|s| (s.x, s.y)), Some(start));
            assert_eq!(steps.last().map(|s| (s.x, s.y)), Some(target));
            assert!(
                steps
                    .iter()
                    .all(|s| super::validate_position((s.x, s.y), desktop).is_ok())
            );
        }
        for outside in [(-1921, 0), (0, -301), (2560, 0), (0, 1140)] {
            assert!(super::validate_position(outside, desktop).is_err());
            assert!(super::plan_motion((0, 0), outside, desktop, None).is_err());
        }
    }

    fn assert_path(start: (i32, i32), target: (i32, i32), display: (i32, i32)) -> Vec<MotionStep> {
        let steps = plan_motion(start, target, display, Some(1000)).unwrap();
        assert_eq!(steps.len(), 121);
        assert_eq!(
            steps.first(),
            Some(&MotionStep {
                at: Duration::ZERO,
                x: start.0,
                y: start.1
            })
        );
        assert_eq!(
            steps.last(),
            Some(&MotionStep {
                at: Duration::from_secs(1),
                x: target.0,
                y: target.1
            })
        );
        assert!(steps.windows(2).all(|pair| pair[0].at < pair[1].at));
        assert!(
            steps
                .iter()
                .all(|step| validate_position((step.x, step.y), display).is_ok())
        );
        steps
    }

    #[test]
    fn interior_paths_have_visible_curvature() {
        for (start, target) in [
            ((100, 100), (700, 100)),
            ((100, 100), (100, 700)),
            ((100, 100), (700, 700)),
            ((700, 100), (100, 700)),
            ((700, 700), (100, 100)),
        ] {
            let steps = assert_path(start, target, (1000, 1000));
            let dx = f64::from(target.0 - start.0);
            let dy = f64::from(target.1 - start.1);
            assert!(steps.iter().any(|step| {
                let cross = dx * f64::from(step.y - start.1) - dy * f64::from(step.x - start.0);
                cross.abs() / dx.hypot(dy) > 5.0
            }));
        }
    }

    #[test]
    fn edges_corners_and_tiny_displays_stay_bounded() {
        for start in [(0, 0), (999, 0), (0, 799), (999, 799)] {
            for target in [(0, 0), (999, 0), (0, 799), (999, 799)] {
                if start != target {
                    assert_path(start, target, (1000, 800));
                }
            }
        }
        assert_path((0, 0), (0, 1), (1, 2));
        assert_path((0, 0), (1, 0), (2, 1));
        assert_path((0, 0), (1, 1), (2, 2));
    }

    #[test]
    fn maximum_dimensions_do_not_overflow() {
        let max = i32::MAX - 1;
        assert_path((0, max), (max, 0), (i32::MAX, i32::MAX));
        assert_path((max, max), (max - 1, max), (i32::MAX, i32::MAX));
    }

    #[test]
    fn rejects_invalid_displays_and_endpoints() {
        for display in [(0, 10), (10, 0), (-1, 10), (10, -1), (i32::MIN, i32::MAX)] {
            assert!(validate_position((0, 0), display).is_err());
            assert!(plan_motion((0, 0), (0, 0), display, None).is_err());
        }
        for invalid in [(-1, 0), (0, -1), (10, 0), (0, 10), (i32::MIN, i32::MAX)] {
            assert!(validate_position(invalid, (10, 10)).is_err());
            assert!(plan_motion(invalid, (1, 1), (10, 10), None).is_err());
            assert!(plan_motion((1, 1), invalid, (10, 10), None).is_err());
            assert!(plan_motion(invalid, invalid, (10, 10), None).is_err());
        }
    }

    #[test]
    fn validates_duration_even_without_movement() {
        for ms in [0, 99, 5001, u64::MAX] {
            for target in [(0, 0), (1, 1)] {
                assert!(plan_motion((0, 0), target, (10, 10), Some(ms)).is_err());
            }
        }
        for ms in [None, Some(100), Some(5000)] {
            assert!(plan_motion((0, 0), (0, 0), (1, 1), ms).unwrap().is_empty());
        }
    }

    #[test]
    fn defaults_and_explicit_durations_set_schedule() {
        for (target, explicit, expected) in [
            ((3, 4), None, 255),
            ((1, 1), None, 251),
            ((1000, 1000), None, 1500),
            ((3, 4), Some(100), 100),
            ((3, 4), Some(333), 333),
            ((3, 4), Some(5000), 5000),
        ] {
            let steps = plan_motion((0, 0), target, (2000, 2000), explicit).unwrap();
            assert_eq!(steps.last().unwrap().at, Duration::from_millis(expected));
            assert_eq!(steps.len() as u64, (expected * 120).div_ceil(1000) + 1);
            assert!(steps.windows(2).all(|pair| pair[0].at < pair[1].at));
        }
    }

    #[test]
    fn easing_has_smaller_endpoint_steps_than_middle_steps() {
        let steps = assert_path((100, 100), (900, 100), (1000, 1000));
        let distance =
            |a: &MotionStep, b: &MotionStep| f64::from(a.x - b.x).hypot(f64::from(a.y - b.y));
        let middle = distance(&steps[59], &steps[60]);
        assert!(distance(&steps[0], &steps[1]) < middle);
        assert!(distance(&steps[119], &steps[120]) < middle);
    }
}
