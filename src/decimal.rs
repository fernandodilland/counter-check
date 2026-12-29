//! Numbers compared digit by digit, as on paper, instead of as `f64` or `i64`.
use std::cmp::Ordering;

/// `0.d₁d₂d₃… × 10^point`, where `d₁` is not zero.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Decimal<'a> {
    negative: bool,
    whole: &'a [u8],
    fraction: &'a [u8],
    point: i64,
}

/// A [`Decimal`] with its own digits.
#[derive(Debug, Clone)]
pub(crate) struct Number {
    negative: bool,
    whole: Box<[u8]>,
    fraction: Box<[u8]>,
    point: i64,
}

impl Number {
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let decimal = Decimal::parse(text)?;
        Some(Self {
            negative: decimal.negative,
            whole: decimal.whole.into(),
            fraction: decimal.fraction.into(),
            point: decimal.point,
        })
    }

    pub(crate) fn view(&self) -> Decimal<'_> {
        Decimal {
            negative: self.negative,
            whole: &self.whole,
            fraction: &self.fraction,
            point: self.point,
        }
    }
}

fn trim_start(digits: &[u8]) -> &[u8] {
    let zeros = digits.iter().take_while(|d| **d == b'0').count();
    digits.get(zeros..).unwrap_or_default()
}

fn trim_end(digits: &[u8]) -> &[u8] {
    let zeros = digits.iter().rev().take_while(|d| **d == b'0').count();
    digits.get(..digits.len() - zeros).unwrap_or_default()
}

fn length(digits: &[u8]) -> i64 {
    i64::try_from(digits.len()).unwrap_or(i64::MAX)
}

impl<'a> Decimal<'a> {
    /// Accepts JSON numbers and also what `str::parse` does in Rust, such as `+5`,
    /// `007` and `.5`, but neither infinity nor `NaN`.
    pub(crate) fn parse(text: &'a str) -> Option<Self> {
        let (negative, text) = match text.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, text.strip_prefix('+').unwrap_or(text)),
        };
        let (digits, exponent) = match text.split_once(['e', 'E']) {
            Some((digits, exponent)) => (digits, parse_exponent(exponent)?),
            None => (text, 0),
        };
        let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
        let all_digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
        if (whole.is_empty() && fraction.is_empty()) || !all_digits(whole) || !all_digits(fraction)
        {
            return None;
        }
        let whole = trim_start(whole.as_bytes());
        let all = fraction.as_bytes();
        let (fraction, point) = if whole.is_empty() {
            let fraction = trim_start(all);
            (fraction, length(fraction) - length(all))
        } else {
            (all, length(whole))
        };
        let fraction = trim_end(fraction);
        let whole = if fraction.is_empty() {
            trim_end(whole)
        } else {
            whole
        };
        let zero = whole.is_empty() && fraction.is_empty();
        Some(Self {
            negative: negative && !zero,
            whole,
            fraction,
            point: if zero {
                i64::MIN
            } else {
                point.saturating_add(exponent)
            },
        })
    }

    fn is_zero(self) -> bool {
        self.whole.is_empty() && self.fraction.is_empty()
    }

    fn digits(self) -> impl Iterator<Item = u8> + 'a {
        self.whole.iter().chain(self.fraction).copied()
    }

    /// Whether it has no fraction, however it is written: `1.0` and `1e2` have none.
    pub(crate) fn is_integer(self) -> bool {
        self.is_zero() || length(self.whole) + length(self.fraction) <= self.point
    }

    pub(crate) fn compare(self, other: Self) -> Ordering {
        // Without zeros at the end, digits are ordered like words in a dictionary.
        let size = |a: Self, b: Self| {
            a.point
                .cmp(&b.point)
                .then_with(|| a.digits().cmp(b.digits()))
        };
        match (self.negative, other.negative) {
            (false, true) => Ordering::Greater,
            (true, false) => Ordering::Less,
            (false, false) => size(self, other),
            (true, true) => size(other, self),
        }
    }

    /// Whether an integer is a multiple of `divisor`, by long division.
    pub(crate) fn is_multiple_of(self, divisor: u64) -> bool {
        let divisor = u128::from(divisor);
        if self.is_zero() {
            return true;
        }
        let step = |rest: u128, digit: u8| (rest * 10 + u128::from(digit - b'0')) % divisor;
        let mut rest = self.digits().fold(0, step);
        let zeros = self.point - length(self.whole) - length(self.fraction);
        // Powers of ten repeat or vanish. 128 zeros exhaust every factor of 2 and 5.
        for _ in 0..zeros.min(128) {
            rest = rest * 10 % divisor;
        }
        rest == 0
    }
}

fn parse_exponent(text: &str) -> Option<i64> {
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // Beyond this, the exact value no longer changes any comparison.
    let size = digits.parse::<i64>().unwrap_or(i64::MAX).min(i64::MAX / 4);
    Some(if text.starts_with('-') { -size } else { size })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn d(text: &str) -> Decimal<'_> {
        Decimal::parse(text).unwrap()
    }

    #[test]
    fn numbers_are_equal_however_they_are_written() {
        for (a, b) in [
            ("1", "1.0"),
            ("100", "1e2"),
            ("0.001", "1E-3"),
            ("-0", "0"),
            ("0e99999999999999999999", "0"),
            ("120.50", "0.1205e3"),
            ("+007", "7"),
            (".5", "0.5"),
        ] {
            assert_eq!(d(a).compare(d(b)), Ordering::Equal, "{a} {b}");
        }
    }

    #[test]
    fn numbers_that_an_f64_confuses_are_told_apart() {
        assert_eq!(
            d("9007199254740993").compare(d("9007199254740992")),
            Ordering::Greater
        );
        assert_eq!(d("1e400").compare(d("1e399")), Ordering::Greater);
        assert_eq!(
            d("18446744073709551616").compare(d("18446744073709551615")),
            Ordering::Greater
        );
    }

    #[test]
    fn integers() {
        for yes in [
            "0",
            "0.0",
            "1.0",
            "1e2",
            "1.5e1",
            "120",
            "1e99999999999999999999",
        ] {
            assert!(d(yes).is_integer(), "{yes}");
        }
        for no in ["0.5", "1.01", "15e-1", "1e-99999999999999999999"] {
            assert!(!d(no).is_integer(), "{no}");
        }
        assert!(d("1e30").is_multiple_of(1 << 30));
        assert!(!d("1e30").is_multiple_of(3));
        assert!(!d("1e99999999999").is_multiple_of(7));
    }

    #[test]
    fn other_text_is_not_a_number() {
        for text in [
            "", "-", ".", "NaN", "inf", "1e", "1e+", "0x1", "1_0", " 1", "--1", "٣",
        ] {
            assert!(Decimal::parse(text).is_none(), "{text}");
        }
    }

    proptest! {
        #[test]
        fn agrees_with_integers(a: i64, b: i64, m in 1..u64::MAX) {
            let (x, y) = (a.to_string(), b.to_string());
            prop_assert_eq!(d(&x).compare(d(&y)), a.cmp(&b));
            prop_assert_eq!(d(&x).is_multiple_of(m), i128::from(a) % i128::from(m) == 0);
            prop_assert!(d(&x).is_multiple_of(a.unsigned_abs().max(1)));
        }

        #[test]
        fn agrees_with_floats(a: f64, b: f64) {
            let (x, y) = (format!("{a:e}"), format!("{b}"));
            if let Some(order) = a.partial_cmp(&b).filter(|_| a.is_finite() && b.is_finite()) {
                prop_assert_eq!(d(&x).compare(d(&y)), order);
            }
        }
    }
}
