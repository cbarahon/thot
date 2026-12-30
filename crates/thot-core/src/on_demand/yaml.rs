//! Load, merge, and validate the YAML contracts for Thot project configuration.
//! Author: Carlos; created 2026-12-12; last edited by Codex on 2026-12-15.

use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::ErrorKind,
    mem::MaybeUninit,
    path::{Path, PathBuf},
};

use serde_yaml::{Mapping, Value};

use super::Result;

#[derive(Debug, Clone)]
pub struct Document {
    pub value: Value,
    pub origins: BTreeMap<String, PathBuf>,
}

impl Default for Document {
    fn default() -> Self {
        Self::new(
            Value::Mapping(Mapping::new()),
            Path::new("<reference defaults>"),
        )
    }
}

impl Document {
    pub fn new(value: Value, origin: &Path) -> Self {
        let mut origins = BTreeMap::new();
        index_origins(&value, "", origin, &mut origins);
        Self { value, origins }
    }

    pub fn load(root: &Path, path: &Path, schema: &str, optional: bool) -> Result<Self> {
        if optional {
            match path.symlink_metadata() {
                Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Self::default()),
                Err(error) => return Err(format!("{}: {error}", path.display())),
                Ok(_) => {}
            }
        }
        let root = root
            .canonicalize()
            .map_err(|error| format!("{}: {error}", root.display()))?;
        let mut seen = HashSet::new();
        load(&root, path, schema, true, &mut seen)
    }

    pub fn select(&self, key: &str) -> Self {
        let Some(value) = self.value.get(key) else {
            return Self::default();
        };
        let prefix = format!("{key}.");
        let index = format!("{key}[");
        let origins = self
            .origins
            .iter()
            .filter_map(|(path, origin)| {
                if path == key {
                    Some((String::new(), origin.clone()))
                } else if let Some(path) = path.strip_prefix(&prefix) {
                    Some((path.to_owned(), origin.clone()))
                } else if path.starts_with(&index) {
                    Some((path[key.len()..].to_owned(), origin.clone()))
                } else {
                    None
                }
            })
            .collect();
        Self {
            value: value.clone(),
            origins,
        }
    }

    pub fn select_index(&self, index: usize) -> Self {
        let prefix = format!("[{index}]");
        let origins = self
            .origins
            .iter()
            .filter_map(|(path, origin)| {
                let path = path.strip_prefix(&prefix)?;
                Some((
                    path.strip_prefix('.').unwrap_or(path).to_owned(),
                    origin.clone(),
                ))
            })
            .collect();
        Self {
            value: self.value[index].clone(),
            origins,
        }
    }

    pub fn under_key(self, key: &str) -> Self {
        let origins = self
            .origins
            .into_iter()
            .map(|(path, origin)| {
                let path = if path.starts_with('[') {
                    format!("{key}{path}")
                } else {
                    child(key, &path)
                };
                (path.trim_end_matches('.').to_owned(), origin)
            })
            .collect();
        let mut value = Mapping::new();
        value.insert(Value::from(key), self.value);
        Self {
            value: Value::Mapping(value),
            origins,
        }
    }

    pub fn merge(&mut self, overlay: Self) {
        merge(
            &mut self.value,
            overlay.value,
            "",
            &mut self.origins,
            &overlay.origins,
        );
    }

    pub fn location(&self, path: &str) -> String {
        let origin = self.origins.get(path).or_else(|| {
            self.origins
                .iter()
                .find(|(leaf, _)| under(leaf, path))
                .map(|(_, origin)| origin)
        });
        match origin {
            Some(file) => format!("{}: {path}", file.display()),
            None => path.to_owned(),
        }
    }
}

fn load(
    root: &Path,
    path: &Path,
    schema: &str,
    primary: bool,
    seen: &mut HashSet<PathBuf>,
) -> Result<Document> {
    let result = (|| {
        let canonical = path.canonicalize().map_err(|error| error.to_string())?;
        if !canonical.starts_with(root) || (primary && canonical != path) {
            return Err("configuration path escapes its owning directory or uses a symlink".into());
        }
        if !seen.insert(canonical.clone()) {
            return Err("duplicate or cyclic include".into());
        }
        if !canonical.is_file() {
            return Err("expected a regular YAML file".into());
        }
        let source = fs::read_to_string(&canonical).map_err(|error| error.to_string())?;
        reject_yaml_indirection(&source)?;
        let mut value: Value = serde_yaml::from_str(&source).map_err(|error| error.to_string())?;
        let fields = match schema {
            "defaults" => &["settings"][..],
            "platform" => &["kind", "image", "firmware", "template_packages", "settings"],
            "system" => &["host", "supervisor", "settings"],
            "user" => &["supervisor", "settings"],
            "project" => &["project_id", "name", "settings"],
            "instance" => &[
                "group_id",
                "instance_id",
                "students",
                "settings",
                "sources",
                "assignments",
            ],
            "assessment" => &[
                "platforms",
                "name",
                "settings",
                "deliveries",
                "extern",
                "checks",
                "marks",
                "rubrics",
                "grades",
                "reports",
            ],
            _ => return Err(format!("unknown schema {schema}")),
        };
        let allowed: Vec<_> = fields
            .iter()
            .copied()
            .chain(["include"])
            .chain(primary.then_some("schema_version"))
            .collect();
        keys(&value, "", &allowed)?;
        if primary {
            let version = value["schema_version"].as_str();
            let valid = if schema == "instance" {
                matches!(version, Some("thot.instance/v1" | "thot.instance/v2"))
            } else {
                version == Some(&format!("thot.{schema}/v1"))
            };
            if !valid {
                return Err(format!("schema_version: unsupported version for {schema}"));
            }
        }
        reject_unsupported_yaml_values(&value, "")?;
        let mut output = Document::default();
        if let Some(includes) = value.as_mapping_mut().unwrap().remove("include") {
            for (index, item) in list(&includes, "include")?.iter().enumerate() {
                let field = format!("include[{index}]");
                keys(item, &field, &["path"])?;
                let relative = string(&item["path"], &format!("{field}.path"))?;
                let relative = Path::new(relative);
                if relative.is_absolute() || relative.as_os_str().is_empty() {
                    return Err(format!("{field}.path: expected a relative path"));
                }
                output.merge(load(
                    root,
                    &path.parent().unwrap().join(relative),
                    schema,
                    false,
                    seen,
                )?);
            }
        }
        output.merge(Document::new(value, &canonical));
        Ok(output)
    })();
    result.map_err(|error| format!("{}: {error}", path.display()))
}

fn reject_yaml_indirection(source: &str) -> Result<()> {
    use unsafe_libyaml::*;
    // The scanner borrows source until the parser is dropped. It exposes aliases and
    // tags before serde_yaml resolves them to ordinary values.
    unsafe {
        let mut parser = MaybeUninit::uninit();
        if yaml_parser_initialize(parser.as_mut_ptr()).fail {
            return Err("cannot initialize YAML scanner".into());
        }
        let parser = parser.as_mut_ptr();
        yaml_parser_set_input_string(parser, source.as_ptr(), source.len() as u64);
        let result = loop {
            let mut token = MaybeUninit::uninit();
            if yaml_parser_scan(parser, token.as_mut_ptr()).fail {
                // Deserialization supplies the full syntax error and its location.
                break Ok(());
            }
            let mut token = token.assume_init();
            let kind = token.type_;
            let line = token.start_mark.line + 1;
            yaml_token_delete(&mut token);
            match kind {
                YAML_ALIAS_TOKEN | YAML_ANCHOR_TOKEN | YAML_TAG_TOKEN => {
                    break Err(format!(
                        "line {line}: YAML aliases, anchors and explicit tags are unsupported"
                    ));
                }
                YAML_STREAM_END_TOKEN => break Ok(()),
                _ => {}
            }
        };
        yaml_parser_delete(parser);
        result
    }
}

/// Reject unsupported values in the YAML `value` at its configuration `path`.
fn reject_unsupported_yaml_values(value: &Value, path: &str) -> Result<()> {
    match value {
        Value::Mapping(map) => {
            for (key, value) in map {
                let key = string(key, path)?;
                let key_path = child(path, key);
                if key == "<<" {
                    return Err(format!("{key_path}: YAML merge keys are unsupported"));
                }
                let blank_student = key == "student_id"
                    && path
                        .strip_prefix("assignments[")
                        .and_then(|row| row.strip_suffix(']'))
                        .is_some_and(|index| index.parse::<usize>().is_ok());
                if value.is_null()
                    && !(blank_student
                        || (path.starts_with("students[") && path.ends_with("].properties"))
                        || path.starts_with("grades.") && key == "not_delivered_mark")
                {
                    return Err(format!("{key_path}: null is unsupported"));
                }
                reject_unsupported_yaml_values(value, &key_path)?;
            }
        }
        Value::Sequence(items) => {
            for (index, item) in items.iter().enumerate() {
                let key_path = format!("{path}[{index}]");
                if item.is_null() {
                    return Err(format!("{key_path}: null is unsupported"));
                }
                reject_unsupported_yaml_values(item, &key_path)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn child(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_owned()
    } else {
        format!("{path}.{key}")
    }
}

fn index_origins(value: &Value, path: &str, file: &Path, out: &mut BTreeMap<String, PathBuf>) {
    match value {
        Value::Mapping(map) if !map.is_empty() => {
            for (key, value) in map {
                index_origins(value, &child(path, key.as_str().unwrap()), file, out);
            }
        }
        Value::Sequence(list) if !list.is_empty() => {
            for (index, value) in list.iter().enumerate() {
                index_origins(value, &format!("{path}[{index}]"), file, out);
            }
        }
        _ => {
            out.insert(path.to_owned(), file.to_owned());
        }
    }
}

fn under(candidate: &str, path: &str) -> bool {
    path.is_empty()
        || candidate == path
        || candidate
            .strip_prefix(path)
            .is_some_and(|suffix| suffix.starts_with(['.', '[']))
}

fn merge(
    base: &mut Value,
    next: Value,
    path: &str,
    origins: &mut BTreeMap<String, PathBuf>,
    next_origins: &BTreeMap<String, PathBuf>,
) {
    let parts: Vec<_> = path.split('.').collect();
    let atomic = matches!(parts.as_slice(), ["sources", _] | [.., "parameters", _])
        || matches!(
            parts.last(),
            Some(&("stdout_grep" | "stdout_jsonpath" | "stderr_grep" | "stderr_jsonpath"))
        );
    if !atomic && let (Some(base), Some(next)) = (base.as_mapping_mut(), next.as_mapping()) {
        for (key, value) in next {
            let next_path = child(path, key.as_str().unwrap());
            merge(
                base.entry(key.clone()).or_insert(Value::Null),
                value.clone(),
                &next_path,
                origins,
                next_origins,
            );
        }
        if !base.is_empty() {
            origins.remove(path);
        }
    } else {
        *base = next;
        origins.retain(|candidate, _| !under(candidate, path));
        origins.extend(
            next_origins
                .iter()
                .filter(|(candidate, _)| under(candidate, path))
                .map(|(key, value)| (key.clone(), value.clone())),
        );
    }
}

pub fn map<'a>(value: &'a Value, path: &str) -> Result<&'a Mapping> {
    value
        .as_mapping()
        .ok_or_else(|| format!("{path}: expected a mapping"))
}

pub fn keys(value: &Value, path: &str, allowed: &[&str]) -> Result<()> {
    for key in map(value, path)?.keys() {
        let key = string(key, path)?;
        if !allowed.contains(&key) {
            return Err(format!("{}: unknown field", child(path, key)));
        }
    }
    Ok(())
}

pub fn string<'a>(value: &'a Value, path: &str) -> Result<&'a str> {
    value
        .as_str()
        .ok_or_else(|| format!("{path}: expected a string"))
}

pub fn list<'a>(value: &'a Value, path: &str) -> Result<&'a [Value]> {
    value
        .as_sequence()
        .map(Vec::as_slice)
        .ok_or_else(|| format!("{path}: expected a list"))
}
