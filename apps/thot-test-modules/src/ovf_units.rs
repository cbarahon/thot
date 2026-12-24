//! Convert bounded OVF disk capacities to bytes for Thot's OVA readers.
//! Author: Codex; created and last edited 2026-12-16.

/// Convert a positive OVF `capacity` with optional `units` to at most `limit` bytes.
///
/// Bare byte counts and byte multipliers written as powers of 2 or 10 are accepted.
/// Unknown units, overflowing multipliers, and out-of-range capacities fail closed.
pub(crate) fn capacity_bytes(
    capacity: Option<&str>,
    units: Option<&str>,
    limit: u64,
) -> Result<u64, &'static str> {
    let scale = match units {
        None => 1,
        Some(units) => {
            let units = units
                .split_ascii_whitespace()
                .collect::<String>()
                .to_ascii_lowercase();
            match units.as_str() {
                "byte" => 1,
                _ => {
                    let (base, exponent) = units
                        .strip_prefix("byte*")
                        .and_then(|multiplier| multiplier.split_once('^'))
                        .ok_or("unsupported OVF disk capacity units")?;
                    let base: u64 = match base {
                        "2" => 2,
                        "10" => 10,
                        _ => return Err("unsupported OVF disk capacity units"),
                    };
                    let exponent = exponent
                        .parse::<u32>()
                        .map_err(|_| "invalid OVF disk capacity exponent")?;
                    base.checked_pow(exponent)
                        .ok_or("invalid OVF disk capacity exponent")?
                }
            }
        }
    };
    capacity
        .and_then(|value| value.parse::<u64>().ok())
        .and_then(|value| value.checked_mul(scale))
        .filter(|value| (1..=limit).contains(value))
        .ok_or("invalid OVF disk capacity")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cover scaled capacity, default bytes, and fail-closed overflow and unit handling.
    #[test]
    fn converts_scaled_bytes_within_the_limit() {
        let limit = 1024 * 1024 * 1024 * 128;
        assert_eq!(
            capacity_bytes(Some("64"), Some("byte * 2^30"), limit),
            Ok(64 << 30)
        );
        assert_eq!(
            capacity_bytes(Some("32"), Some("Byte * 10^9"), limit),
            Ok(32_000_000_000)
        );
        assert_eq!(capacity_bytes(Some("512"), None, limit), Ok(512));
        assert!(capacity_bytes(Some("256"), Some("byte * 2^30"), limit).is_err());
        assert!(capacity_bytes(Some("32"), Some("byte * 2^64"), limit).is_err());
        assert!(capacity_bytes(Some("32"), Some("sector"), limit).is_err());
    }
}
