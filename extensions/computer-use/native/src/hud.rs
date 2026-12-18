//! The visible tip follows the shared pointer. Its interpolation never delays
//! the system pointer or acknowledges a request from the input worker.
pub mod art;

use serde::Deserialize;

pub type Point = (i16, i16);

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
pub struct Frame {
    pub x: i16,
    pub y: i16,
    #[serde(default)]
    pub angle: i16,
}

pub struct Follower {
    real: Point,
    tip: Point,
    angle: f64,
    heading: f64,
    last_move: f64,
    last_tick: f64,
    last_jump: f64,
    flight: Option<(Point, f64)>,
}

fn wrap(angle: f64) -> f64 {
    (angle + 180.0).rem_euclid(360.0) - 180.0
}

fn delta(from: Point, to: Point) -> (f64, f64) {
    (to.0 as f64 - from.0 as f64, to.1 as f64 - from.1 as f64)
}

impl Follower {
    pub fn new(real: Point, now: f64) -> Self {
        Self {
            real,
            tip: real,
            angle: 0.0,
            heading: 0.0,
            last_move: now,
            last_tick: now,
            last_jump: 0.0,
            flight: None,
        }
    }

    pub fn follow(
        &mut self,
        real: Point,
        now: f64,
        hint: impl FnOnce() -> Option<(Point, f64)>,
    ) -> Frame {
        if real != self.real {
            self.flight = None;
            let (dx, dy) = delta(self.real, real);
            if dx.hypot(dy) >= 8.0
                && let Some((target, stamp)) = hint()
                && real == target
                && stamp > self.last_jump
                && (0.0..0.08).contains(&(now - stamp))
            {
                self.flight = Some((self.tip, stamp));
                self.last_jump = stamp;
            }
            self.real = real;
        }
        let mut tip = real;
        if let Some((from, start)) = self.flight {
            let t = (now - start) / 0.08;
            if t < 1.0 {
                let ease = t * (2.0 - t);
                let (dx, dy) = delta(from, real);
                tip = (
                    (from.0 as f64 + dx * ease).round() as i16,
                    (from.1 as f64 + dy * ease).round() as i16,
                );
            } else {
                self.flight = None;
            }
        }
        if tip != self.tip {
            let (dx, dy) = delta(self.tip, tip);
            self.heading = dy.atan2(dx).to_degrees() + 135.0;
            self.last_move = now;
            self.tip = tip;
        } else if now - self.last_move > 0.045 {
            self.heading = 0.0;
        }
        let turn = 1.0 - (-(now - self.last_tick) / 0.03).exp();
        self.angle = wrap(self.angle + turn * wrap(self.heading - self.angle));
        self.last_tick = now;
        Frame {
            x: tip.0,
            y: tip.1,
            angle: self.angle.round() as i16,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn visual_jumps_retarget_then_yield_to_real_motion() {
        let mut arrow = Follower::new((0, 0), 1.0);
        let mid = arrow.follow((100, 0), 1.04, || Some(((100, 0), 1.0)));
        assert_eq!(mid.x, 75);
        assert!(mid.angle > 0);
        let next = arrow.follow((175, 0), 1.08, || Some(((175, 0), 1.04)));
        assert_eq!(next.x, 150);
        assert_eq!(arrow.follow((178, 0), 1.09, || panic!()).x, 178);
        assert_eq!(arrow.follow((178, 0), 1.45, || panic!()).angle, 0);
        assert_eq!(
            arrow.follow((100, 0), 1.50, || Some(((100, 0), 1.0))).x,
            100
        );
        assert_eq!(
            arrow.follow((140, 0), 1.51, || Some(((141, 0), 1.50))).x,
            140
        );
    }
}
