//! Whole-value selectors for frozen student properties.
pub fn student_property_selector(selector: &str) -> Option<String> {
    let path = selector.strip_prefix("$.student.")?;
    if let Some(key) = path.strip_prefix("properties.") {
        return (!key.is_empty()
            && key
                .chars()
                .all(|c| c.is_alphanumeric() || c == '_' || c == '-'))
        .then(|| key.to_owned());
    }
    if let Some(key) = path
        .strip_prefix("properties['")
        .and_then(|s| s.strip_suffix("']"))
        .or_else(|| {
            path.strip_prefix("properties[\"")
                .and_then(|s| s.strip_suffix("\"]"))
        })
    {
        let quote = path.chars().nth(11)?;
        let mut chars = key.chars();
        let mut decoded = String::new();
        while let Some(c) = chars.next() {
            if c == quote {
                return None;
            }
            if c == '\\' {
                let escaped = chars.next()?;
                if escaped != quote && escaped != '\\' {
                    return None;
                }
                decoded.push(escaped)
            } else {
                decoded.push(c)
            }
        }
        return (!decoded.is_empty()).then_some(decoded);
    }
    if path == "handtime_url" {
        return Some(path.to_owned());
    }
    (!path.is_empty()
        && !matches!(
            path,
            "student_id" | "id" | "name" | "email" | "properties" | "resources"
        )
        && path
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-'))
    .then(|| path.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn escaped_keys_are_single_literal_names() {
        assert_eq!(
            student_property_selector(r"$.student.properties['teacher\'s grade']").as_deref(),
            Some("teacher's grade")
        );
        assert!(student_property_selector("$.student.properties['a']['b']").is_none());
        assert!(student_property_selector("$.student.properties.a.b").is_none());
    }
}
