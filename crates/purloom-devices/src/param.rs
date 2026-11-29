use crate::descriptor::BoundaryPolicy;
use crate::{Normalized, ParameterError, ParameterSpec};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Modulation {
    pub source: f32,
    pub amount: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Param {
    spec: ParameterSpec,
    base: Normalized,
}

impl Param {
    pub fn new(spec: ParameterSpec) -> Self {
        Self {
            spec,
            base: spec.default_normalized(),
        }
    }

    pub fn spec(&self) -> ParameterSpec {
        self.spec
    }

    pub fn normalized(&self) -> Normalized {
        self.base
    }

    pub fn value(&self) -> f32 {
        self.spec.denormalize(self.base)
    }

    pub fn set_normalized(&mut self, normalized: Normalized) {
        self.base = self.spec.quantize(normalized);
    }

    /// Rejects non-finite input and keeps the previous base; finite values clamp to 0..=1.
    pub fn try_set_normalized(&mut self, normalized: f32) -> Result<(), ParameterError> {
        self.set_normalized(Normalized::new(normalized)?);
        Ok(())
    }

    /// Rejects non-finite input and keeps the previous base; finite values clamp to the range.
    pub fn set_value(&mut self, value: f32) -> Result<(), ParameterError> {
        self.base = self.spec.normalize(value)?;
        Ok(())
    }

    pub fn reset(&mut self) {
        self.base = self.spec.default_normalized();
    }

    /// Sums routes in slice order; a non-finite source or amount drops its whole route.
    pub fn effective_normalized(&self, modulations: &[Modulation]) -> Normalized {
        // Real-time: no allocation, locks or system calls; each supplied route is visited once.
        if !self.spec.is_modulatable() {
            return self.base;
        }
        let mut sum = f64::from(self.base.value());
        for modulation in modulations {
            if modulation.source.is_finite() && modulation.amount.is_finite() {
                sum += f64::from(modulation.source.clamp(-1.0, 1.0))
                    * f64::from(modulation.amount.clamp(-1.0, 1.0));
            }
        }
        Normalized::from_f64(sum)
    }

    pub fn effective_value(&self, modulations: &[Modulation]) -> f32 {
        self.spec
            .denormalize(self.effective_normalized(modulations))
    }

    /// Sums finite modulation routes without clamping individual route terms, applying `policy` at the boundary.
    pub fn effective_normalized_with_policy(
        &self,
        modulations: &[Modulation],
        policy: BoundaryPolicy,
    ) -> Normalized {
        if !self.spec.is_modulatable() {
            return self.base;
        }
        let mut sum = f64::from(self.base.value());
        for modulation in modulations {
            if modulation.source.is_finite() && modulation.amount.is_finite() {
                sum += f64::from(modulation.source) * f64::from(modulation.amount);
            }
        }
        policy.apply_f64(sum)
    }

    pub fn effective_value_with_policy(
        &self,
        modulations: &[Modulation],
        policy: BoundaryPolicy,
    ) -> f32 {
        self.spec
            .denormalize(self.effective_normalized_with_policy(modulations, policy))
    }
}
