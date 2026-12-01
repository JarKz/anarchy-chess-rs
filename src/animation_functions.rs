//! The set of functions related to animations.
//!
//! Sources:
//!
//!   - https://easings.net/

pub trait EaseOutSine {
    fn ease_out_sine(self) -> Self;
}

impl EaseOutSine for f32 {
    fn ease_out_sine(self) -> Self {
        f32::sin(self * std::f32::consts::PI * 0.5)
    }
}

pub trait EaseInCubic {
    fn ease_in_cubic(self) -> Self;
}

impl EaseInCubic for f32 {
    fn ease_in_cubic(self) -> Self {
        self.powi(3)
    }
}
