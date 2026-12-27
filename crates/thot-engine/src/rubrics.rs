//! Numeric primitives shared by the frozen evaluator.
pub fn calculate(
    values: &[f64],
    calculation: &str,
    weights: Option<&[f64]>,
) -> Result<f64, String> {
    if values.is_empty() || values.iter().any(|n| !n.is_finite()) {
        return Err("expected finite scoring inputs".into());
    }
    let value = match calculation {
        "sum" => values.iter().sum(),
        "min" => values.iter().copied().fold(f64::INFINITY, f64::min),
        "weighted_avg" => {
            let weights = weights.ok_or("weights missing")?;
            if weights.len() != values.len() || weights.iter().any(|w| !w.is_finite() || *w <= 0.) {
                return Err("invalid scoring weights".into());
            }
            values.iter().zip(weights).map(|(v, w)| v * w).sum::<f64>()
                / weights.iter().sum::<f64>()
        }
        _ => return Err("unsupported scoring calculation".into()),
    };
    if !value.is_finite() {
        return Err("non-finite scoring result".into());
    }
    Ok(value)
}
