//! Kubernetes resource quantity 的精确解析与归一化;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum QuantityOutcome {
    Canonical(String),
    BelowOneMi,
    NotIntegerMi,
    NotIntegerMilli,
}

struct ExactValue {
    numerator: i128,
    denominator: i128,
}

impl ExactValue {
    fn multiply(&self, factor: i128) -> Option<Self> {
        Some(Self { numerator: self.numerator.checked_mul(factor)?, denominator: self.denominator })
    }

    fn divide(&self, factor: i128) -> Option<Self> {
        Some(Self { numerator: self.numerator, denominator: self.denominator.checked_mul(factor)? })
    }

    fn integer_multiple(&self, factor: i128) -> Option<i128> {
        let numerator = self.numerator.checked_mul(factor)?;
        if numerator % self.denominator != 0 {
            return Some(i128::MIN + 1);
        }
        Some(numerator / self.denominator)
    }
}

fn power_of_ten(exponent: u32) -> Option<i128> {
    let mut result = 1_i128;
    for _ in 0..exponent {
        result = result.checked_mul(10)?;
    }
    Some(result)
}

fn power_of_two(exponent: u32) -> Option<i128> {
    let mut result = 1_i128;
    for _ in 0..exponent {
        result = result.checked_mul(2)?;
    }
    Some(result)
}

fn parse_exact(raw: &str) -> Option<ExactValue> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let bytes = raw.as_bytes();
    let mut index = 0;
    if matches!(bytes[index], b'+' | b'-') {
        if bytes[index] == b'-' {
            return None;
        }
        index += 1;
    }
    let integer_start = index;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        index += 1;
    }
    let mut fraction_digits = 0_u32;
    if index < bytes.len() && bytes[index] == b'.' {
        index += 1;
        let fraction_start = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
            fraction_digits += 1;
        }
        if index == fraction_start {
            return None;
        }
    }
    if index == integer_start || (index == integer_start + 1 && bytes[integer_start] == b'.') {
        return None;
    }
    let mut mantissa = 0_i128;
    for byte in &bytes[integer_start..index] {
        if *byte == b'.' {
            continue;
        }
        mantissa = mantissa.checked_mul(10)?.checked_add(i128::from(*byte - b'0'))?;
    }
    let suffix = &raw[index..];
    let mut value = ExactValue { numerator: mantissa, denominator: power_of_ten(fraction_digits)? };
    if suffix.is_empty() {
        return Some(value);
    }
    if let Some(exponent) = suffix.strip_prefix('e').or_else(|| suffix.strip_prefix('E')) {
        if !exponent.is_empty() && (exponent.as_bytes()[0].is_ascii_digit() || matches!(exponent.as_bytes()[0], b'+' | b'-')) {
            let exponent_value = exponent.parse::<i32>().ok()?;
            if exponent_value >= 0 {
                value = value.multiply(power_of_ten(u32::try_from(exponent_value).ok()?)?)?;
            } else {
                value = value.divide(power_of_ten(u32::try_from(-exponent_value).ok()?)?)?;
            }
            return Some(value);
        }
        if suffix != "E" {
            return None;
        }
    }
    let (multiplier, divisor) = match suffix {
        "Ki" => (power_of_two(10)?, 1),
        "Mi" => (power_of_two(20)?, 1),
        "Gi" => (power_of_two(30)?, 1),
        "Ti" => (power_of_two(40)?, 1),
        "Pi" => (power_of_two(50)?, 1),
        "Ei" => (power_of_two(60)?, 1),
        "n" => (1, power_of_ten(9)?),
        "u" => (1, power_of_ten(6)?),
        "m" => (1, power_of_ten(3)?),
        "k" => (power_of_ten(3)?, 1),
        "M" => (power_of_ten(6)?, 1),
        "G" => (power_of_ten(9)?, 1),
        "T" => (power_of_ten(12)?, 1),
        "P" => (power_of_ten(15)?, 1),
        "E" => (power_of_ten(18)?, 1),
        _ => return None,
    };
    value = value.multiply(multiplier)?;
    if divisor != 1 {
        value = value.divide(divisor)?;
    }
    Some(value)
}

pub(crate) fn normalize_cpu(raw: &str) -> Option<QuantityOutcome> {
    let value = parse_exact(raw)?;
    let millis = value.integer_multiple(1000)?;
    if millis == i128::MIN + 1 {
        return Some(QuantityOutcome::NotIntegerMilli);
    }
    Some(QuantityOutcome::Canonical(format!("{millis}m")))
}

pub(crate) fn normalize_memory(raw: &str) -> Option<QuantityOutcome> {
    let value = parse_exact(raw)?;
    let one_mi = 1_i128 << 20;
    if value.numerator < value.denominator.checked_mul(one_mi)? {
        return Some(QuantityOutcome::BelowOneMi);
    }
    let mi = value.integer_multiple(1)?;
    let Some(mi) = (mi != i128::MIN + 1).then_some(mi) else {
        return Some(QuantityOutcome::NotIntegerMi);
    };
    if mi % one_mi != 0 {
        return Some(QuantityOutcome::NotIntegerMi);
    }
    Some(QuantityOutcome::Canonical(format!("{}Mi", mi / one_mi)))
}
