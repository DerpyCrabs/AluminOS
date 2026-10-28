//! Exact cached conversion for a retained, stable counter frequency.
#![forbid(unsafe_code)]
use crate::Error;

#[derive(Clone, Copy, Debug)]
pub struct TickScale {
    hz: u64,
    ticks_numerator: u64,
    ticks_denominator: u64,
}
impl TickScale {
    pub fn new(hz: u64) -> Result<Self, Error> {
        if hz == 0 {
            return Err(Error::Unsupported);
        }
        let mut a = hz;
        let mut b = 1_000_000_000;
        while b != 0 {
            (a, b) = (b, a % b);
        }
        Ok(Self {
            hz,
            ticks_numerator: 1_000_000_000 / a,
            ticks_denominator: hz / a,
        })
    }
    pub fn frequency(&self) -> u64 { self.hz }
    pub fn ticks_to_ns(&self, ticks: u64) -> Result<u64, Error> {
        scale(ticks, self.ticks_numerator, self.ticks_denominator, false)
    }
    pub fn ns_to_ticks(&self, ns: u64) -> Result<u64, Error> {
        scale(ns, self.ticks_denominator, self.ticks_numerator, true)
    }
}

#[inline]
fn scale(value: u64, numerator: u64, denominator: u64, ceil: bool) -> Result<u64, Error> {
    // Integral ratios never need the wide division helper, even on overflow.
    if denominator == 1 {
        return value.checked_mul(numerator).ok_or(Error::Overflow);
    }
    if let Some(product) = value.checked_mul(numerator) {
        let quotient = product / denominator;
        return Ok(quotient + u64::from(ceil && product % denominator != 0));
    }
    let product = value as u128 * numerator as u128;
    let quotient = if ceil {
        product.div_ceil(denominator as u128)
    } else {
        product / denominator as u128
    };
    u64::try_from(quotient).map_err(|_| Error::Overflow)
}
