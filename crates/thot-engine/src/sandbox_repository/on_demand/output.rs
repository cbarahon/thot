//! What each test wrote, as the student file shows it to people.
//!
//! The complete output is always in the files of the test. Here it is only filtered, cleaned and
//! shortened to be read.
use super::*;
use std::cell::RefCell;

/// Text of one output in the student file.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Shown {
    pub text: String,
    /// Why the text is not the complete output, when the reader could not know it.
    pub note: Option<String>,
}

/// Outputs already prepared, so that saving one result does not read those of other tests.
#[derive(Default)]
pub(super) struct ShownOutputs(RefCell<BTreeMap<StudentTest, (Attempt, [Shown; 2])>>);

/// Student ID and test ID.
type StudentTest = (String, String);

impl ShownOutputs {
    /// Return `stdout` and `stderr` of an attempt, reading their files only the first time.
    ///
    /// # Parameters
    /// - `run`: run folder.
    /// - `student`: student ID.
    /// - `node`: test, with its filters and limits.
    /// - `attempt`: attempt that gives the result of the test.
    pub(super) fn get(
        &self,
        run: &Path,
        student: &str,
        node: &Node,
        attempt: &Attempt,
    ) -> Result<[Shown; 2]> {
        let key = (student.to_owned(), node.id.clone());
        if let Some((saved, shown)) = self.0.borrow().get(&key)
            && saved == attempt
        {
            return Ok(shown.clone());
        }
        let folder = saved_test_folder(run, student, &node.id);
        let shown = [
            show(
                &read_stream(run, &attempt.stdout)?,
                &View {
                    name: "stdout",
                    grep: node.stdout_grep.as_deref(),
                    jsonpath: node.stdout_jsonpath.as_deref(),
                    max_bytes: node.settings.stdout_max_bytes,
                    folder: &folder,
                },
            ),
            show(
                &read_stream(run, &attempt.stderr)?,
                &View {
                    name: "stderr",
                    grep: node.stderr_grep.as_deref(),
                    jsonpath: node.stderr_jsonpath.as_deref(),
                    max_bytes: node.settings.stderr_max_bytes,
                    folder: &folder,
                },
            ),
        ];
        self.0
            .borrow_mut()
            .insert(key, (attempt.clone(), shown.clone()));
        Ok(shown)
    }
}

/// How the professor wants to see one output.
struct View<'a> {
    /// `stdout` or `stderr`.
    name: &'a str,
    /// Regular expression of the lines to show.
    grep: Option<&'a str>,
    /// Part of a JSON output to show.
    jsonpath: Option<&'a str>,
    max_bytes: usize,
    /// Folder of the complete output, below the run.
    folder: &'a str,
}

/// Select, clean and shorten one output.
fn show(raw: &[u8], view: &View) -> Shown {
    let name = view.name;
    let mut text = clean(&String::from_utf8_lossy(raw));
    let mut notes = Vec::new();
    let empty = text.trim().is_empty();
    // Both expressions were checked when the run was planned.
    if let Some(regex) = view.grep.and_then(|grep| regex::Regex::new(grep).ok()) {
        let lines: Vec<_> = text.lines().filter(|line| regex.is_match(line)).collect();
        if lines.is_empty() && !empty {
            notes.push(format!("no line matches {name}_grep"));
        }
        text = lines.join("\n");
    }
    if let Some(path) = view.jsonpath
        && !text.trim().is_empty()
    {
        match select(&text, path) {
            Ok(selected) => text = selected,
            Err(problem) => notes.push(format!("{name}_jsonpath was not applied: {problem}")),
        }
    }
    let text = indented(&text).unwrap_or(text);
    let mut text = text.trim_end_matches('\n').to_owned();
    let length = text.len();
    if length > view.max_bytes {
        text.truncate(text.floor_char_boundary(view.max_bytes));
        notes.push(format!("only the first {} of {length} bytes", text.len()));
    }
    let note = (!notes.is_empty()).then(|| {
        format!(
            "{}; the complete output is in {}/{name}",
            notes.join("; "),
            view.folder
        )
    });
    Shown { text, note }
}

/// Select part of a JSON text. A text value is returned without quotes.
fn select(text: &str, path: &str) -> std::result::Result<String, &'static str> {
    let document: serde_json::Value =
        serde_json::from_str(text).map_err(|_| "the output is not valid JSON")?;
    let path = serde_json_path::JsonPath::parse(path).map_err(|_| "it is not a valid JSONPath")?;
    let selected = path.query(&document).all();
    let selected = match selected.as_slice() {
        [] => return Err("it selects nothing"),
        [serde_json::Value::String(text)] => return Ok(clean(text)),
        [one] => serde_json::to_string(one),
        several => serde_json::to_string(several),
    };
    selected.map_err(|_| "the selected value cannot be written")
}

/// Remove what a terminal would not show: colours, carriage returns and control characters.
fn clean(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut rest = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(character) = rest.next() {
        match character {
            '\r' => {
                if rest.peek() != Some(&'\n') {
                    output.push('\n');
                }
            }
            '\u{1b}' if rest.peek() == Some(&'[') => {
                rest.next();
                // A sequence ends with its first letter or symbol after the numbers.
                for next in rest.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
            // YAML would read these as ends of line.
            '\u{85}' | '\u{2028}' | '\u{2029}' => output.push('\n'),
            '\n' | '\t' => output.push(character),
            '\u{feff}' | '\u{fffe}' | '\u{ffff}' => output.push('\u{fffd}'),
            _ if character.is_control() => output.push('\u{fffd}'),
            _ => output.push(character),
        }
    }
    output
}

/// Write a JSON object or list on several lines, without changing its values or their order.
fn indented(text: &str) -> Option<String> {
    let text = text.trim();
    if !text.starts_with(['{', '[']) || serde_json::from_str::<serde::de::IgnoredAny>(text).is_err()
    {
        return None;
    }
    let mut output = String::with_capacity(text.len() * 2);
    let mut depth = 0;
    let mut quoted = false;
    let mut characters = text.chars().peekable();
    let line = |output: &mut String, depth: usize| {
        output.push('\n');
        output.extend(std::iter::repeat_n("  ", depth));
    };
    while let Some(character) = characters.next() {
        if quoted {
            output.push(character);
            match character {
                '\\' => output.extend(characters.next()),
                '"' => quoted = false,
                _ => {}
            }
            continue;
        }
        match character {
            '{' | '[' => {
                output.push(character);
                while characters.next_if(|next| next.is_whitespace()).is_some() {}
                if let Some(close) = characters.next_if(|next| matches!(next, '}' | ']')) {
                    output.push(close);
                } else {
                    depth += 1;
                    line(&mut output, depth);
                }
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                line(&mut output, depth);
                output.push(character);
            }
            ',' => {
                output.push(character);
                line(&mut output, depth);
            }
            ':' => output.push_str(": "),
            '"' => {
                quoted = true;
                output.push(character);
            }
            _ if character.is_whitespace() => {}
            _ => output.push(character),
        }
    }
    Some(output)
}

/// Write a student file with the outputs of its tests as blocks of text.
///
/// The YAML library writes a text between quotes, with `\n` for each line, when it contains tabs,
/// emojis or spaces at the end of a line. Test outputs often do, so they are written here.
pub(super) fn readable_yaml(document: &serde_yaml::Value) -> Result<String> {
    let mark = format!("block{}n", uuid::Uuid::new_v4().simple());
    let mut marked = document.clone();
    let mut blocks = Vec::new();
    let tests = marked
        .get_mut("tests")
        .and_then(serde_yaml::Value::as_sequence_mut);
    for test in tests.into_iter().flatten() {
        for name in ["stdout", "stderr"] {
            if let Some(serde_yaml::Value::String(text)) = test.get_mut(name)
                && text.contains(|character| {
                    matches!(character, '\n' | '\t') || character > '\u{ffff}'
                })
            {
                let place = format!("{mark}{}", blocks.len());
                blocks.push(std::mem::replace(text, place));
            }
        }
    }
    let write =
        |value: &serde_yaml::Value| serde_yaml::to_string(value).map_err(|error| error.to_string());
    let mut blocks = blocks.iter();
    let mut output = String::new();
    for line in write(&marked)?.lines() {
        match line
            .find(&mark)
            .and_then(|at| Some((&line[..at], blocks.next()?)))
        {
            Some((field, text)) => push_block(&mut output, field, text),
            None => {
                output.push_str(line);
                output.push('\n');
            }
        }
    }
    // The file must say exactly the same as the document.
    match serde_yaml::from_str::<serde_yaml::Value>(&output) {
        Ok(read) if &read == document => Ok(output),
        _ => write(document),
    }
}

/// Add `field` with `text` as a YAML block.
fn push_block(output: &mut String, field: &str, text: &str) {
    let indent = field.len() - field.trim_start().len() + 2;
    output.push_str(field);
    output.push('|');
    // Without this number, YAML takes the spaces of the first line as part of the indentation.
    if text.starts_with(char::is_whitespace) {
        output.push('2');
    }
    output.push_str("-\n");
    for line in text.split('\n') {
        if !line.is_empty() {
            output.extend(std::iter::repeat_n(' ', indent));
            output.push_str(line);
        }
        output.push('\n');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view<'a>(grep: Option<&'a str>, jsonpath: Option<&'a str>) -> View<'a> {
        View {
            name: "stdout",
            grep,
            jsonpath,
            max_bytes: 1024,
            folder: "ana/divide",
        }
    }

    fn text(raw: &str, grep: Option<&str>, jsonpath: Option<&str>) -> String {
        let shown = show(raw.as_bytes(), &view(grep, jsonpath));
        assert_eq!(shown.note, None);
        shown.text
    }

    #[test]
    fn filters_select_lines_and_json_values() {
        assert_eq!(text("skip\nkeep\r\nskip", Some("^keep$"), None), "keep");
        let json = r#"{"status":"ok","count":3,"items":[{"id":1,"log":"a\nb"},{"id":2}]}"#;
        assert_eq!(text(json, None, Some("$.count")), "3");
        assert_eq!(text(json, None, Some("$.items[0].log")), "a\nb");
        assert_eq!(text(json, None, Some("$.items[*].id")), "[\n  1,\n  2\n]");
        let log = format!("starting\n{json}\n");
        assert_eq!(text(&log, Some("^\\{"), Some("$.status")), "ok");
    }

    #[test]
    fn filter_that_finds_nothing_is_explained() {
        let note = |raw: &str, grep, jsonpath| {
            let shown = show(raw.as_bytes(), &view(grep, jsonpath));
            (shown.text, shown.note.unwrap())
        };
        assert_eq!(
            note("text", Some("other"), None),
            (
                String::new(),
                "no line matches stdout_grep; the complete output is in ana/divide/stdout".into()
            )
        );
        let (shown, reason) = note("text", None, Some("$.a"));
        assert_eq!(shown, "text");
        assert!(reason.contains("the output is not valid JSON"), "{reason}");
        let (_, reason) = note("{}", None, Some("$.a"));
        assert!(reason.contains("it selects nothing"), "{reason}");
        assert_eq!(text("", Some("other"), Some("$.a")), "");
    }

    #[test]
    fn long_output_is_shortened_between_characters() {
        let mut view = view(None, None);
        view.max_bytes = 4;
        let shown = show("abcñz".as_bytes(), &view);
        assert_eq!(shown.text, "abc");
        assert_eq!(
            shown.note.unwrap(),
            "only the first 3 of 6 bytes; the complete output is in ana/divide/stdout"
        );
        assert_eq!(show(b"four\n", &view).note, None);
    }

    #[test]
    fn json_is_indented_without_changing_its_values() {
        assert_eq!(
            text(
                r#"{"z":1.50,"a":[],"t":"a, {b}: \" c","n":{"x":null}}"#,
                None,
                None
            ),
            "{\n  \"z\": 1.50,\n  \"a\": [],\n  \"t\": \"a, {b}: \\\" c\",\n  \"n\": {\n    \"x\": null\n  }\n}"
        );
        assert_eq!(text("{not json}", None, None), "{not json}");
    }

    #[test]
    fn colours_and_control_characters_are_removed() {
        assert_eq!(
            clean("\u{1b}[1;31mred\u{1b}[0m 10%\r20%\0"),
            "red 10%\n20%\u{fffd}"
        );
    }

    #[test]
    fn student_file_shows_real_lines_and_keeps_the_text() {
        let outputs = [
            "one\ntwo",
            "  indented\n\n\ttab  \nend ",
            "\n\nblank first",
            "emoji 😀",
            "\tonly a tab",
            "42",
            "",
            "# no: comment\n- 'item'",
        ];
        let tests: Vec<_> = outputs
            .iter()
            .map(|text| serde_json::json!({"id":"t", "stdout":text, "stderr":"plain"}))
            .collect();
        let document = serde_yaml::to_value(serde_json::json!({"tests":tests})).unwrap();
        let yaml = readable_yaml(&document).unwrap();
        assert!(yaml.contains("  stdout: |-\n    one\n    two\n"), "{yaml}");
        assert!(yaml.contains("    emoji 😀\n"), "{yaml}");
        assert!(!yaml.contains("\\n") && !yaml.contains("\\t"), "{yaml}");
        let read: serde_yaml::Value = serde_yaml::from_str(&yaml).unwrap();
        assert_eq!(read, document);
    }
}
