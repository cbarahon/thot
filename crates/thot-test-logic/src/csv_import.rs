//! Bounded CSV row import shared by data-operation modules.
use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

use super::aggregation::ProcessObservation;

const MAX_CSV_BYTES: u64 = 16 * 1024 * 1024;

pub fn import_process_result(
    filepath: &str,
    external_id: Option<&str>,
    delivery_name: Option<&str>,
) -> Result<ProcessObservation, String> {
    if external_id.is_some() == delivery_name.is_some() {
        return Err("import/csv requires exactly one of external_id or delivery_name".into());
    }
    let path = Path::new(filepath);
    if !path.is_absolute() || !(path.starts_with("/work") || path.starts_with("/run/thot/inputs")) {
        return Err("import/csv filepath must be a staged guest input path".into());
    }
    let metadata =
        fs::symlink_metadata(path).map_err(|error| format!("cannot inspect CSV input: {error}"))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() || metadata.len() > MAX_CSV_BYTES {
        return Err("CSV input must be a bounded regular file".into());
    }
    let canonical = path
        .canonicalize()
        .map_err(|error| format!("cannot resolve CSV input: {error}"))?;
    if !(canonical.starts_with("/work") || canonical.starts_with("/run/thot/inputs")) {
        return Err("CSV input resolves outside guest input roots".into());
    }
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(canonical)
        .map_err(|error| format!("cannot open CSV input: {error}"))?;
    let metadata = file
        .metadata()
        .map_err(|error| format!("cannot inspect opened CSV input: {error}"))?;
    if !metadata.is_file() || metadata.len() > MAX_CSV_BYTES {
        return Err("CSV input must be a bounded regular file".into());
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.by_ref()
        .take(MAX_CSV_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("cannot read CSV input: {error}"))?;
    if bytes.len() as u64 > MAX_CSV_BYTES {
        return Err("CSV input exceeds the 16 MiB limit".into());
    }
    let content =
        String::from_utf8(bytes).map_err(|error| format!("CSV input is not UTF-8: {error}"))?;
    parse_process_result(&content, external_id, delivery_name)
}

pub fn parse_process_result(
    content: &str,
    external_id: Option<&str>,
    delivery_name: Option<&str>,
) -> Result<ProcessObservation, String> {
    if content.len() as u64 > MAX_CSV_BYTES {
        return Err("CSV input exceeds the 16 MiB limit".into());
    }
    if external_id.is_some() == delivery_name.is_some() {
        return Err("import/csv requires exactly one of external_id or delivery_name".into());
    }
    let mut rows = parse_csv(content)?;
    if rows.is_empty() {
        return Err("CSV input is empty".into());
    }
    let mut headers = rows
        .remove(0)
        .into_iter()
        .map(|value| value.trim().to_ascii_lowercase())
        .collect::<Vec<_>>();
    if let Some(first) = headers.first_mut() {
        *first = first.trim_start_matches('\u{feff}').to_owned();
    }
    if headers.iter().any(String::is_empty) {
        return Err("CSV input contains an empty header".into());
    }
    let mut indexes = HashMap::new();
    for (index, header) in headers.iter().enumerate() {
        if indexes.insert(header.clone(), index).is_some() {
            return Err(format!("CSV input repeats column {header:?}"));
        }
    }
    let identity_header = if external_id.is_some() {
        "external_id"
    } else {
        "delivery_name"
    };
    let identity_index = *indexes
        .get(identity_header)
        .ok_or_else(|| format!("CSV input has no {identity_header} column"))?;
    let stdout_index = *indexes
        .get("stdout")
        .ok_or("CSV input has no stdout column")?;
    let stderr_index = indexes.get("stderr").copied();
    let exit_index = *indexes
        .get("exit_code")
        .ok_or("CSV input has no exit_code column")?;
    let identity = external_id.or(delivery_name).unwrap_or_default();
    if identity.trim().is_empty() {
        return Err(format!("{identity_header} must not be empty"));
    }
    let mut matched = None;
    let mut seen = std::collections::HashSet::new();
    for (line, row) in rows.into_iter().enumerate() {
        if row.len() != headers.len() {
            return Err(format!(
                "CSV input row {} has {} fields; expected {}",
                line + 2,
                row.len(),
                headers.len()
            ));
        }
        let row_identity = row[identity_index].trim();
        if row_identity.is_empty() {
            return Err(format!(
                "CSV row {} has an empty {identity_header}",
                line + 2
            ));
        }
        if !seen.insert(row_identity.to_owned()) {
            return Err(format!(
                "CSV input repeats {identity_header} {row_identity:?}"
            ));
        }
        if row_identity == identity {
            if matched.is_some() {
                return Err(format!(
                    "CSV input has duplicate {identity_header} {identity:?}"
                ));
            }
            matched = Some(row);
        }
    }
    let row = matched
        .ok_or_else(|| format!("CSV input has no row for {identity_header} {identity:?}"))?;
    let exit_code = row[exit_index]
        .trim()
        .parse::<i32>()
        .map_err(|error| format!("CSV exit_code is not a signed integer: {error}"))?;
    Ok(ProcessObservation {
        exit_code,
        stdout: row[stdout_index].clone(),
        stderr: stderr_index
            .map(|index| row[index].clone())
            .unwrap_or_default(),
        source_test_id: Some(identity.to_owned()),
    })
}

fn parse_csv(contents: &str) -> Result<Vec<Vec<String>>, String> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut chars = contents.chars().peekable();
    let mut quoted = false;
    let mut closed_quote = false;
    while let Some(ch) = chars.next() {
        if quoted {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    quoted = false;
                    closed_quote = true;
                }
            } else {
                field.push(ch);
            }
            continue;
        }
        if closed_quote && !matches!(ch, ',' | '\r' | '\n') && !ch.is_whitespace() {
            return Err("CSV has unexpected text after a quoted field".into());
        }
        match ch {
            '"' if field.is_empty() && !closed_quote => quoted = true,
            ',' => {
                row.push(std::mem::take(&mut field));
                closed_quote = false;
            }
            '\n' | '\r' => {
                row.push(std::mem::take(&mut field));
                if row.iter().any(|value| !value.is_empty()) {
                    rows.push(std::mem::take(&mut row));
                } else {
                    row.clear();
                }
                closed_quote = false;
                if ch == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
            }
            '"' => return Err("CSV has a quote inside an unquoted field".into()),
            value if closed_quote && value.is_whitespace() => {}
            value => field.push(value),
        }
    }
    if quoted {
        return Err("CSV has an unterminated quoted field".into());
    }
    if !row.is_empty() || !field.is_empty() || closed_quote {
        row.push(field);
        rows.push(row);
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_import_matches_group_delivery_and_parses_quoted_fields() {
        let content =
            "delivery_name,stdout,stderr,exit_code\n\"group, A\",\"line one\nline two\",,2\n";
        let result = parse_process_result(content, None, Some("group, A")).unwrap();
        assert_eq!(result.stdout, "line one\nline two");
        assert_eq!(result.stderr, "");
        assert_eq!(result.exit_code, 2);
    }

    #[test]
    fn csv_import_reports_missing_rows_and_requires_one_identity() {
        let content = "external_id,stdout,exit_code\n123,ok,0\n";
        assert!(
            parse_process_result(content, Some("999"), None)
                .unwrap_err()
                .contains("no row")
        );
        assert!(
            parse_process_result(content, Some("123"), Some("same"))
                .unwrap_err()
                .contains("exactly one")
        );
    }
}

#[cfg(test)]
mod boundary_tests {
    use super::*;

    #[test]
    fn csv_accepts_exact_sixteen_mib_and_rejects_one_byte_over() {
        let prefix = "external_id,stdout,exit_code\nx,";
        let suffix = ",0\n";
        let payload = "a".repeat(MAX_CSV_BYTES as usize - prefix.len() - suffix.len());
        let exact = format!("{prefix}{payload}{suffix}");
        assert_eq!(exact.len() as u64, MAX_CSV_BYTES);
        assert!(parse_process_result(&exact, Some("x"), None).is_ok());
        let oversized = format!("{exact} ");
        assert!(
            parse_process_result(&oversized, Some("x"), None)
                .unwrap_err()
                .contains("16 MiB")
        );
    }

    #[test]
    fn csv_rejects_missing_columns_duplicate_keys_and_imports_exit_101_as_data() {
        assert!(
            parse_process_result("external_id,stdout\nx,ok\n", Some("x"), None)
                .unwrap_err()
                .contains("exit_code")
        );
        assert!(
            parse_process_result(
                "external_id,stdout,exit_code\nx,a,0\nx,b,0\n",
                Some("x"),
                None
            )
            .unwrap_err()
            .contains("repeats")
        );
        assert_eq!(
            parse_process_result(
                "external_id,stdout,exit_code\nx,observed,101\n",
                Some("x"),
                None
            )
            .unwrap()
            .exit_code,
            101
        );
    }
}
