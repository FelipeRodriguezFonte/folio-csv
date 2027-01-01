// Fixed-point for values that round-trip exactly at six decimal places.
// Each term is at most 2^52 units, so u64::MAX terms fit in i128.
// Preserve finer fractions and larger values with Neumaier compensation.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct AggregateSum {
    units: i128,
    extra: f64,
    correction: f64,
    large: f64,
    large_error: f64,
}

impl AggregateSum {
    const SCALE: f64 = 1_000_000.0;

    pub(super) fn add(&mut self, value: f64) {
        self.repeat(value, 1)
    }

    pub(super) fn repeat(&mut self, value: f64, count: u64) {
        if value.abs() > 1e280 {
            // Reserve enough exponent headroom even for u64::MAX repetitions.
            self.add_large((value * 2f64.powi(-64)) * count as f64);
            return;
        }
        let units = (value * Self::SCALE).round();
        if units.abs() <= (1u64 << 52) as f64 && units / Self::SCALE == value {
            self.units += units as i128 * i128::from(count);
        } else {
            self.compensate(value * count as f64);
        }
    }

    fn add_large(&mut self, value: f64) {
        let next = self.large + value;
        self.large_error += if self.large.abs() >= value.abs() {
            (self.large - next) + value
        } else {
            (value - next) + self.large
        };
        self.large = next;
    }

    fn compensate(&mut self, value: f64) {
        let next = self.extra + value;
        self.correction += if self.extra.abs() >= value.abs() {
            (self.extra - next) + value
        } else {
            (value - next) + self.extra
        };
        self.extra = next;
    }

    pub(super) fn merge(&mut self, other: Self) {
        self.add_large(other.large);
        self.add_large(other.large_error);
        self.units += other.units;
        self.compensate(other.extra);
        self.compensate(other.correction);
    }

    pub(super) fn result(mut self, count: u64, average: bool) -> Option<f64> {
        if count == 0 {
            return None;
        }
        let divisor = if average { count as f64 } else { 1.0 };
        // Cancel trailing decimal zeros before converting very large amounts.
        let mut scale = Self::SCALE;
        while scale > 1.0 && self.units % 10 == 0 {
            self.units /= 10;
            scale /= 10.0;
        }
        // Combine the scaled and ordinary sums before rounding away their
        // compensation. Opposite terms may straddle the scaling threshold.
        if self.large != 0.0 || self.large_error != 0.0 {
            self.add_large(self.extra * 2f64.powi(-64));
            self.add_large(self.correction * 2f64.powi(-64));
            self.add_large((self.units as f64 / scale) * 2f64.powi(-64));
            let total = ((self.large + self.large_error) / divisor) * 2f64.powi(64);
            return total.is_finite().then_some(total);
        }
        let total = if self.extra == 0.0 && self.correction == 0.0 {
            self.units as f64 / (scale * divisor)
        } else {
            let scale = scale as i128;
            self.compensate((self.units / scale) as f64);
            self.compensate((self.units % scale) as f64 / scale as f64);
            (self.extra + self.correction) / divisor
        };
        total.is_finite().then_some(total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_decimal_batches_and_fine_fractions() {
        let mut a = AggregateSum::default();
        let mut b = a;
        a.repeat(0.1, 1_000_000);
        b.repeat(0.2, 1_000_000);
        a.merge(b);
        assert_eq!(a.result(2_000_000, false), Some(300_000.0));
        assert_eq!(a.result(2_000_000, true), Some(0.15));
        a.add(-300_000.0);
        a.add(1e-10);
        assert_eq!(a.result(2_000_002, false), Some(1e-10));
        assert_eq!(a.result(0, false), None);
    }
}
