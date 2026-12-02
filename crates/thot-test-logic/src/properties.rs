use serde_json::Value;

pub fn parse_document(value: &Value, property: &str) -> Result<Value, String> {
    match value {
        Value::String(document) => match serde_json::from_str(document) {
            Ok(json) => Ok(json),
            Err(json_error) => {
                let yaml = serde_yaml::from_str::<serde_yaml::Value>(document).map_err(|yaml_error| {
                    format!(
                        "test result property {property:?} is neither valid JSON nor YAML (JSON: {json_error}; YAML: {yaml_error})"
                    )
                })?;
                serde_json::to_value(yaml).map_err(|error| {
                    format!("cannot convert YAML property {property:?} to JSON: {error}")
                })
            }
        },
        structured => Ok(structured.clone()),
    }
}

pub fn property_value<'a>(root: &'a Value, property: &str) -> Option<&'a Value> {
    let mut value = root;
    for component in property.split('.') {
        value = if let Some(object) = value.as_object() {
            object.get(component)?
        } else if let (Some(array), Ok(index)) = (value.as_array(), component.parse::<usize>()) {
            array.get(index)?
        } else {
            return None;
        };
    }
    Some(value)
}

pub fn property_text(value: &Value) -> Option<String> {
    match value {
        Value::String(value) => Some(value.clone()),
        Value::Number(value) => Some(value.to_string()),
        Value::Bool(value) => Some(value.to_string()),
        Value::Null | Value::Array(_) | Value::Object(_) => None,
    }
}

pub fn parse_finite_number(value: &str, label: &str) -> Result<f64, String> {
    let number = value
        .parse::<f64>()
        .map_err(|error| format!("{label} is not a number: {error}"))?;
    if !number.is_finite() {
        return Err(format!("{label} must be a finite number"));
    }
    Ok(number)
}
