//! Render Thot student and professor grade PDFs and Moodle CSV exports.
//! Original implementation: Carlos, 2026-11-10. Migrated by Codex on 2026-12-15.

use crate::tables::write_csv_record;
use flate2::{Compression, write::ZlibEncoder};
use image::{ImageReader, Limits};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fs,
    io::{self, Cursor, Write},
    path::{Path, PathBuf},
};

pub(crate) struct StudentArtifact {
    pub(crate) test_id: String,
    pub(crate) path: String,
    pub(crate) relative_path: String,
    pub(crate) file_name: String,
    pub(crate) bytes: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Audience {
    Students,
    Professor,
    EvaluationItems,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Pdf,
    Csv,
}

struct Options {
    audience: Audience,
    format: Format,
    all_reports: bool,
    run_id: Option<String>,
    output_dir: Option<PathBuf>,
}

/// Generate grades from the run selected by `args` in the project containing `cwd`.
pub(crate) fn handle(cwd: &Path, args: &[String]) -> Result<(), Box<dyn Error>> {
    if let [option] = args
        && matches!(option.as_str(), "--help" | "-h")
    {
        println!(
            "{}",
            crate::HELP
                .lines()
                .filter(|line| line.starts_with("thot report grades"))
                .collect::<Vec<_>>()
                .join("\n")
        );
        return Ok(());
    }
    let options = parse_args(args)?;
    let run = super::saved::select(cwd, options.run_id.as_deref())?;
    let run_id = run.status.run_id.clone();
    let reports = run.grade_reports();
    if reports.is_empty() {
        return Err(format!("run {run_id:?} has no student expedients").into());
    }
    let project_name = reports
        .first()
        .and_then(|report| report["activity_name"].as_str())
        .unwrap_or("Thot project")
        .to_owned();
    if options.all_reports {
        let directory = all_output_directory(options.output_dir, &run_id)?;
        let student_directory = directory.join("students");
        fs::create_dir_all(&student_directory)?;
        let student_paths =
            generate_student_pdfs(&run, &reports, &project_name, &run_id, &student_directory)?;

        let professor_path = directory.join("professor_grades.pdf");
        let mut professor_pdf = PdfDocument::new(842.0, 595.0);
        render_professor_report(&mut professor_pdf, &reports, &project_name, &run_id);
        fs::write(&professor_path, professor_pdf.finish())?;

        let moodle_path = directory.join("moodle_grades.csv");
        fs::write(&moodle_path, evaluation_csv(&reports)?)?;
        println!(
            "Generated {} student PDF report(s), professor PDF, and Moodle CSV in {}",
            student_paths.len(),
            directory.display()
        );
        for path in student_paths {
            println!("{}", path.display());
        }
        println!("{}", professor_path.display());
        println!("{}", moodle_path.display());
        return Ok(());
    }
    match (options.audience, options.format) {
        (Audience::EvaluationItems, Format::Csv) => {
            print_evaluation_csv(&reports)?;
        }
        (Audience::Students, Format::Pdf) => {
            let directory = output_directory(options.output_dir, &run_id, "students")?;
            let paths = generate_student_pdfs(&run, &reports, &project_name, &run_id, &directory)?;
            println!(
                "Generated {} student PDF report(s) in {}",
                paths.len(),
                directory.display()
            );
            for path in paths {
                println!("{}", path.display());
            }
        }
        (Audience::Professor, Format::Pdf) => {
            let directory = options
                .output_dir
                .unwrap_or_else(|| PathBuf::from("grades").join(safe_filename(&run_id)));
            fs::create_dir_all(&directory)?;
            let path = directory.join("professor_grades.pdf");
            let mut pdf = PdfDocument::new(842.0, 595.0);
            render_professor_report(&mut pdf, &reports, &project_name, &run_id);
            fs::write(&path, pdf.finish())?;
            println!("Generated professor grade report: {}", path.display());
        }
        _ => unreachable!("argument parser validates report format"),
    }
    Ok(())
}

/// Validate audience, format, run, and destination options from `args`.
fn parse_args(args: &[String]) -> Result<Options, Box<dyn Error>> {
    let mut audience = None;
    let mut format = None;
    let mut all_reports = false;
    let mut run_id = None;
    let mut output_dir = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--all" => all_reports = true,
            "--students" => audience = select_once(audience, Audience::Students, "audience")?,
            "--professor" => audience = select_once(audience, Audience::Professor, "audience")?,
            "--evaluation-items" => {
                audience = select_once(audience, Audience::EvaluationItems, "audience")?
            }
            "--pdf" => format = select_once(format, Format::Pdf, "output format")?,
            "--csv" => format = select_once(format, Format::Csv, "output format")?,
            "--output-dir" => {
                index += 1;
                output_dir = Some(PathBuf::from(
                    args.get(index)
                        .ok_or("--output-dir needs a directory path")?,
                ));
            }
            value if value.starts_with('-') => {
                return Err(format!("unknown grades report option {value:?}").into());
            }
            value if run_id.is_none() => run_id = Some(value.to_owned()),
            value => return Err(format!("unexpected grades report argument {value:?}").into()),
        }
        index += 1;
    }
    if all_reports && (audience.is_some() || format.is_some()) {
        return Err("--all cannot be combined with an audience or format option".into());
    }
    let (audience, format) = if all_reports {
        (Audience::Students, Format::Pdf)
    } else {
        let audience = audience
            .ok_or("choose --all or one of --students, --professor, or --evaluation-items")?;
        let format = format.ok_or("choose --pdf or --csv")?;
        match (audience, format) {
            (Audience::Students | Audience::Professor, Format::Pdf)
            | (Audience::EvaluationItems, Format::Csv) => {}
            (Audience::EvaluationItems, Format::Pdf) => {
                return Err("--evaluation-items currently supports --csv".into());
            }
            (_, Format::Csv) => return Err("--csv is supported with --evaluation-items".into()),
        }
        (audience, format)
    };
    if output_dir.is_some() && format != Format::Pdf && !all_reports {
        return Err("--output-dir can only be used with --pdf".into());
    }
    Ok(Options {
        audience,
        format,
        all_reports,
        run_id,
        output_dir,
    })
}

/// Create the bundle directory at the `requested` path or the default for `run_id`.
fn all_output_directory(
    requested: Option<PathBuf>,
    run_id: &str,
) -> Result<PathBuf, Box<dyn Error>> {
    let directory = requested.unwrap_or_else(|| {
        let run_component = safe_filename(run_id);
        PathBuf::from("grades").join(if run_component.is_empty() {
            "run".into()
        } else {
            run_component
        })
    });
    fs::create_dir_all(&directory)?;
    Ok(directory)
}

/// Render individual `reports` in `directory` with evidence from `run` and the displayed `project_name` and `run_id`.
fn generate_student_pdfs(
    run: &super::saved::Run,
    reports: &[Value],
    project_name: &str,
    run_id: &str,
    directory: &std::path::Path,
) -> Result<Vec<PathBuf>, Box<dyn Error>> {
    fs::create_dir_all(directory)?;
    let mut paths = Vec::new();
    let mut used_names = BTreeSet::new();
    for report in reports {
        let student = &report["student"];
        let label = student["external_id"]
            .as_str()
            .or_else(|| student["name"].as_str())
            .or_else(|| report["expedient_id"].as_str())
            .unwrap_or("student");
        let mut filename = safe_filename(label);
        if filename.is_empty() {
            filename = "student".to_owned();
        }
        let base_name = filename.clone();
        let mut suffix = student["student_id"]
            .as_i64()
            .map(|id| id.to_string())
            .unwrap_or_else(|| used_names.len().to_string());
        while !used_names.insert(filename.clone()) {
            filename = format!("{base_name}-{suffix}");
            suffix.push_str("-2");
        }
        let path = directory.join(format!("{filename}.pdf"));
        let mut report = report.clone();
        let artifacts = run.student_evidence(&mut report);
        let sidecar_name = format!("{filename}_artifacts");
        let sidecar_dir = directory.join(&sidecar_name);
        let mut pdf = PdfDocument::new(595.0, 842.0);
        render_student_report(
            &mut pdf,
            &report,
            project_name,
            run_id,
            &artifacts,
            &sidecar_dir,
            &sidecar_name,
        )?;
        fs::write(&path, pdf.finish())?;
        paths.push(path);
    }
    Ok(paths)
}

/// Return `selected` if `current` is unset, or report a repeated option with `label`.
fn select_once<T: Copy>(
    current: Option<T>,
    selected: T,
    label: &str,
) -> Result<Option<T>, Box<dyn Error>> {
    if current.is_some() {
        return Err(format!("choose only one grades report {label}").into());
    }
    Ok(Some(selected))
}

/// Create the `requested` output directory or derive one for `run_id` and report `kind`.
fn output_directory(
    requested: Option<PathBuf>,
    run_id: &str,
    kind: &str,
) -> Result<PathBuf, Box<dyn Error>> {
    let directory = requested.unwrap_or_else(|| {
        let run_component = safe_filename(run_id);
        PathBuf::from("grades")
            .join(if run_component.is_empty() {
                "run".into()
            } else {
                run_component
            })
            .join(kind)
    });
    fs::create_dir_all(&directory)?;
    Ok(directory)
}

/// Escape `value` as a single segment in a relative PDF link.
fn encode_path_segment(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

/// Convert the label `value` into a portable output filename component.
fn safe_filename(value: &str) -> String {
    let mut result = String::new();
    for character in value.chars() {
        if character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.') {
            result.push(character);
        } else if character.is_whitespace() {
            result.push('_');
        } else if character.is_alphanumeric() {
            result.push('x');
        }
    }
    result.trim_matches('.').to_owned()
}

/// Write the Moodle CSV for `reports` to stdout.
fn print_evaluation_csv(reports: &[Value]) -> Result<(), Box<dyn Error>> {
    io::stdout().write_all(&evaluation_csv(reports)?)?;
    Ok(())
}

/// Serialize student identity and final grades from `reports` as Moodle CSV.
fn evaluation_csv(reports: &[Value]) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut item_names = Vec::new();
    for report in reports {
        for item in array(&report["evaluation"]["results"]) {
            if let Some(name) = item["name"].as_str()
                && !item_names.iter().any(|existing| existing == name)
            {
                item_names.push(name.to_owned());
            }
        }
    }
    let mut output = Vec::new();
    let mut headers = vec![
        "student_name".to_owned(),
        "student_external_id".to_owned(),
        "student_email".to_owned(),
    ];
    headers.extend(item_names.iter().cloned());
    write_csv_record(&mut output, &headers)?;
    for report in reports {
        let student = &report["student"];
        let full_name = [
            student["name"].as_str().unwrap_or_default(),
            student["surname"].as_str().unwrap_or_default(),
        ]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
        let mut row = vec![
            full_name,
            string(&student["external_id"]),
            string(&student["email"]),
        ];
        for name in &item_names {
            let result = array(&report["evaluation"]["results"])
                .iter()
                .find(|item| item["name"].as_str() == Some(name));
            row.push(
                result
                    .map(|item| display_value(&item["result"]))
                    .unwrap_or_default(),
            );
        }
        write_csv_record(&mut output, &row)?;
    }
    Ok(output)
}

/// Render `report` and its `artifacts` into `pdf` for `project` and `run_id`.
/// Artifact copies go to `sidecar_dir` and links use `sidecar_name` relative to the PDF.
fn render_student_report(
    pdf: &mut PdfDocument,
    report: &Value,
    project: &str,
    run_id: &str,
    artifacts: &[StudentArtifact],
    sidecar_dir: &std::path::Path,
    sidecar_name: &str,
) -> Result<(), Box<dyn Error>> {
    let student = &report["student"];
    let student_name = [
        student["name"].as_str().unwrap_or_default(),
        student["surname"].as_str().unwrap_or_default(),
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join(" ");
    pdf.heading("Student progress report");
    pdf.text(&format!("Project: {project}"));
    pdf.text(&format!("Project ID: {}", string(&report["project_id"])));
    pdf.text(&format!(
        "Run: {run_id}    Report date: {}",
        string(&report["finished_at"])
    ));
    pdf.text(&format!(
        "Student: {}",
        if student_name.is_empty() {
            "Not recorded"
        } else {
            &student_name
        }
    ));
    pdf.text(&format!(
        "Student ID: {}    Email: {}",
        string(&student["external_id"]),
        string(&student["email"])
    ));
    pdf.text(&format!(
        "Submitted work: {}",
        string(&report["delivery_filename"])
    ));
    pdf.heading("Final grades");

    let evaluations = array(&report["evaluation"]["results"]);
    let eval_rows = evaluations
        .iter()
        .map(|item| {
            let name = string(&item["name"]);
            vec![
                name,
                string(&item["description"]),
                display_mark(&item["result"]),
            ]
        })
        .collect::<Vec<_>>();
    if eval_rows.is_empty() {
        pdf.text("No final evaluation marks are available for this report.");
    } else {
        pdf.table(
            &["Evaluation item", "Description", "Mark"],
            &eval_rows,
            &[150.0, 320.0, 55.0],
        );
    }

    let rubric_rows = array(&report["rubrics"]);
    let check_rows = array(&report["checks"]);
    let check_codes = codes(
        "C",
        check_rows.iter().filter_map(|row| row["name"].as_str()),
    );
    pdf.heading("Rubric results by evaluation item");
    let mut found_rubric = false;
    for item in evaluations {
        let item_name = string(&item["name"]);
        pdf.subheading(&name_description(&item_name, &item["description"]));
        let mut rows = Vec::new();
        for ref_row in array(&item["rubric_results"]) {
            let name = string(&ref_row["name"]);
            let rubric = rubric_rows
                .iter()
                .find(|row| row["name"].as_str() == Some(&name));
            rows.push(vec![
                name,
                rubric
                    .map(|row| string(&row["description"]))
                    .unwrap_or_default(),
                display_mark(&ref_row["result"]),
            ]);
        }
        if !rows.is_empty() {
            found_rubric = true;
            pdf.table(
                &["Rubric", "Description", "Mark"],
                &rows,
                &[150.0, 320.0, 55.0],
            );
        }
    }
    if !found_rubric {
        pdf.text("No rubric marks are available.");
    }

    pdf.section_break();
    pdf.heading("How rubric marks were calculated");
    let mut abbreviated_checks = BTreeSet::new();
    for item in evaluations {
        let ei_name = string(&item["name"]);
        let mut check_names = Vec::new();
        for rubric_ref in array(&item["rubric_results"]) {
            let r_name = string(&rubric_ref["name"]);
            if let Some(rubric) = rubric_rows
                .iter()
                .find(|row| row["name"].as_str() == Some(&r_name))
            {
                for check in array(&rubric["check_results"]) {
                    let check_name = string(&check["name"]);
                    if !check_names.contains(&check_name) {
                        check_names.push(check_name);
                    }
                }
            }
        }
        if check_names.is_empty() {
            continue;
        }
        let use_names = full_column_names_fit(&check_names, 245.0, pdf.width);
        if !use_names {
            abbreviated_checks.extend(check_names.iter().cloned());
        }
        pdf.subheading(&name_description(&ei_name, &item["description"]));
        let mut matrix_rows = Vec::new();
        for rubric_ref in array(&item["rubric_results"]) {
            let r_name = string(&rubric_ref["name"]);
            let rubric = rubric_rows
                .iter()
                .find(|row| row["name"].as_str() == Some(&r_name));
            let Some(rubric) = rubric else { continue };
            let mut row = vec![r_name, display_mark(&rubric_ref["result"])];
            row.extend(check_names.iter().map(|check_name| {
                array(&rubric["check_results"])
                    .iter()
                    .find(|check| check["name"].as_str() == Some(check_name))
                    .map(check_symbol)
                    .unwrap_or_default()
            }));
            matrix_rows.push(row);
        }
        let mut headers = vec!["Rubric".to_owned(), "Rubric mark".to_owned()];
        headers.extend(check_names.iter().map(|name| {
            if use_names {
                name.clone()
            } else {
                check_codes
                    .get(name)
                    .cloned()
                    .unwrap_or_else(|| name.clone())
            }
        }));
        pdf.table_dynamic(&headers, &matrix_rows);
    }

    pdf.section_break();
    pdf.heading("Code guide");
    let check_key = check_rows
        .iter()
        .filter(|check| abbreviated_checks.contains(check["name"].as_str().unwrap_or_default()))
        .map(|check| {
            let name = string(&check["name"]);
            (
                check_codes.get(&name).cloned().unwrap_or_default(),
                name_description(&name, &check["description"]),
            )
        })
        .collect::<Vec<_>>();
    write_code_key(pdf, "Check reference", &check_key, 3);
    pdf.text("A check mark indicates a pass. X indicates failure or an error. A blank rubric mark means no result was recorded.");

    pdf.section_break();
    pdf.heading("Test results appendix");
    pdf.text("These results show the evidence used to calculate the marks. Process output is included when available.");
    let tests = array(&report["test_results"]);
    if tests.is_empty() {
        pdf.text("No tests were recorded for this student.");
    }
    for test in tests {
        let test_id = string(&test["test_id"]);
        let description = test["test_description"]
            .as_str()
            .filter(|description| !description.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| friendly_test_name(&test_id, test["test_reference"].as_str()));
        pdf.space(8.0);
        pdf.subheading(&format!("{test_id} — {description}"));
        pdf.text(&format!(
            "Result: {}    Exit code: {}    Duration: {} ms",
            friendly_status(test["status"].as_str().unwrap_or("not_run")),
            display_value(&test["exit_code"]),
            display_value(&test["duration_ms"])
        ));
        let cut = string_array(&test["output_cut"]);
        if !cut.is_empty() {
            pdf.text(&format!("Output cut at its limit: {}", cut.join(", ")));
        }
        if let Some(code) = test["runner_exit_code"].as_i64() {
            pdf.text(&format!("Runner exit code: {code}"));
        }
        if let Some(signal) = test["signal"].as_i64() {
            pdf.text(&format!("Process signal: {signal}"));
        }
        if let Some(signal) = test["runner_signal"]
            .as_i64()
            .filter(|_| test["signal"].is_null())
        {
            pdf.text(&format!("Runner signal: {signal}"));
        }
        if let Some(diagnostic) = test["process_diagnostic"].as_str() {
            pdf.text(&format!(
                "Attempt {}: {diagnostic}",
                display_value(&test["attempt"])
            ));
        }
        append_output(pdf, "Output", test["stdout"].as_str().unwrap_or_default());
        append_output(
            pdf,
            "Additional output",
            test["stderr"].as_str().unwrap_or_default(),
        );
        for artifact in artifacts
            .iter()
            .filter(|artifact| artifact.test_id == test_id)
        {
            pdf.subheading(&format!("Test artifact: {}", artifact.file_name));
            let rendered_image = is_image_artifact(artifact) && pdf.add_image(&artifact.bytes);
            if !rendered_image && is_text_artifact(artifact) {
                let content = String::from_utf8_lossy(&artifact.bytes);
                pdf.source_code_block(&artifact.file_name, &content);
            }
            let mut destination = sidecar_dir.join(safe_filename(&artifact.test_id));
            let safe_parts = artifact
                .relative_path
                .split('/')
                .filter(|part| !part.is_empty())
                .map(safe_filename)
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>();
            for part in &safe_parts {
                destination.push(part);
            }
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&destination, &artifact.bytes)?;
            let relative_uri = std::iter::once(sidecar_name.to_owned())
                .chain(std::iter::once(safe_filename(&artifact.test_id)))
                .chain(safe_parts)
                .map(|part| encode_path_segment(&part))
                .collect::<Vec<_>>()
                .join("/");
            pdf.link_text(&format!("Open artifact: {}", artifact.path), &relative_uri);
        }
    }
    render_student_calculation_guide(pdf, report);
    Ok(())
}

/// Append the formula and result tables from a student `report` to `pdf`.
fn render_student_calculation_guide(pdf: &mut PdfDocument, report: &Value) {
    pdf.section_break();
    pdf.heading("How final marks are calculated");
    pdf.text("Tests provide evidence for checks and numeric marks. Rubrics combine checks and marks, then grades combine rubric scores.");

    let plan = &report["grading_plan"];
    let tests = array(&plan["tests"]);
    let configured_checks = array(&plan["checks"]);
    let test_results = array(&report["test_results"]);
    let check_results = array(&report["checks"]);
    let mut checks_seen = BTreeSet::new();
    let mut pipeline_rows = Vec::new();
    for check in configured_checks {
        let name = string(&check["name"]);
        checks_seen.insert(name.clone());
        let test_names = string_array(&check["tests"]);
        let test_label = test_evidence_label(&test_names, tests);
        let test_status = test_names
            .iter()
            .map(|name| {
                let status = test_results
                    .iter()
                    .find(|row| row["test_id"] == name.as_str())
                    .and_then(|row| row["status"].as_str())
                    .unwrap_or("not_run");
                format!("{name}: {}", friendly_status(status))
            })
            .collect::<Vec<_>>()
            .join(", ");
        let result = find_result(&report["checks"], &name)
            .map(check_symbol)
            .unwrap_or_else(|| "—".to_owned());
        let criterion = check_criterion(check);
        pipeline_rows.push(vec![
            test_label,
            format!("{} — {}", name, string(&check["description"])),
            criterion,
            format!("Test: {test_status}; check: {result}"),
        ]);
    }
    for check in check_results {
        let name = string(&check["name"]);
        if checks_seen.insert(name.clone()) {
            pipeline_rows.push(vec![
                "Imported or generated".to_owned(),
                format!("{} — {}", name, string(&check["description"])),
                "Result was imported or combined from other checks".to_owned(),
                check_symbol(check),
            ]);
        }
    }
    pdf.subheading("Test evidence and checks");
    if pipeline_rows.is_empty() {
        pdf.text("No check definitions are available in this saved expedient.");
    } else {
        pdf.table_dynamic(
            &[
                "Test evidence".to_owned(),
                "Check".to_owned(),
                "Rule".to_owned(),
                "Outcome".to_owned(),
            ],
            &pipeline_rows,
        );
    }

    let multiplier = plan["rubrics_multiplier"]
        .as_f64()
        .or_else(|| report["evaluation"]["rubrics_multiplier"].as_f64())
        .unwrap_or(1.0);
    let mut rubric_rows = Vec::new();
    let mut rubric_names = BTreeSet::new();
    for rubric in calculation_definitions(plan, "rubrics", &report["rubrics"]) {
        let name = string(&rubric["name"]);
        rubric_names.insert(name.clone());
        let checks = string_array(&rubric["checks"]);
        let row = find_result(&report["rubrics"], &name);
        let weights = numeric_array(row.map(|row| &row["weights"]).unwrap_or(&rubric["weights"]));
        let formula = calculation_formula(
            &string(&rubric["calculation"]),
            &checks,
            &weights,
            Some(multiplier),
        );
        rubric_rows.push(vec![
            format!("{} — {}", name, string(&rubric["description"])),
            formula,
            display_optional_mark(row.map(|row| &row["result"])),
        ]);
    }
    for rubric in array(&report["rubrics"]) {
        let name = string(&rubric["name"]);
        if !rubric_names.insert(name.clone()) {
            continue;
        }
        rubric_rows.push(vec![
            format!("{} — {}", name, string(&rubric["description"])),
            calculation_formula(
                &string(&rubric["calculation"]),
                &string_array(&rubric["checks"]),
                &numeric_array(&rubric["weights"]),
                Some(multiplier),
            ),
            display_optional_mark(Some(&rubric["result"])),
        ]);
    }
    render_mark_formulas(pdf, plan);
    pdf.subheading("Rubric marks from check outcomes");
    if rubric_rows.is_empty() {
        pdf.text("No rubric calculation definitions are available.");
    } else {
        pdf.table_formula(
            &["Rubric".into(), "Formula".into(), "Mark".into()],
            &rubric_rows,
        );
    }

    let eval_multiplier = plan["evaluation_multiplier"]
        .as_f64()
        .or_else(|| report["evaluation"]["evaluation_multiplier"].as_f64())
        .unwrap_or(1.0);
    let mut evaluation_rows = Vec::new();
    let mut evaluation_names = BTreeSet::new();
    for item in calculation_definitions(plan, "evaluation", &report["evaluation"]["results"]) {
        let name = string(&item["name"]);
        evaluation_names.insert(name.clone());
        let rubrics = normalized_rubrics(&item);
        let row = find_result(&report["evaluation"]["results"], &name);
        let weights = numeric_array(row.map(|row| &row["weights"]).unwrap_or(&item["weights"]));
        let formula = if row.is_some_and(|row| row["calculation"] == "not_delivered_mark") {
            format!(
                "No-delivery mark: {}",
                plan["not_delivered_mark"]
                    .as_f64()
                    .map(|mark| display_value(&serde_json::json!(mark)))
                    .unwrap_or_else(|| "not configured".to_owned())
            )
        } else {
            calculation_formula(
                &string(&item["calculation"]),
                &rubrics,
                &weights,
                item["scale"].as_f64().or(Some(eval_multiplier)),
            )
        };
        evaluation_rows.push(vec![
            format!("{} — {}", name, string(&item["description"])),
            formula,
            display_optional_mark(row.map(|row| &row["result"])),
        ]);
    }
    for item in array(&report["evaluation"]["results"]) {
        let name = string(&item["name"]);
        if !evaluation_names.insert(name.clone()) {
            continue;
        }
        let formula = if item["calculation"] == "not_delivered_mark" {
            format!(
                "No-delivery mark: {}",
                plan["not_delivered_mark"]
                    .as_f64()
                    .map(|mark| display_value(&serde_json::json!(mark)))
                    .unwrap_or_else(|| "not configured".to_owned())
            )
        } else {
            calculation_formula(
                &string(&item["calculation"]),
                &normalized_rubrics(item),
                &numeric_array(&item["weights"]),
                item["scale"].as_f64().or(Some(eval_multiplier)),
            )
        };
        evaluation_rows.push(vec![
            format!("{} — {}", name, string(&item["description"])),
            formula,
            display_optional_mark(Some(&item["result"])),
        ]);
    }
    pdf.subheading("Final evaluation items from rubric marks");
    if evaluation_rows.is_empty() {
        pdf.text("No final evaluation definitions are available.");
    } else {
        pdf.table_formula(
            &[
                "Evaluation item".into(),
                "Formula".into(),
                "Final mark".into(),
            ],
            &evaluation_rows,
        );
    }
    pdf.text("A check mark indicates a pass. X indicates failure or an error. A blank mark means no score was recorded. Final grades use rubric marks divided by their scales.");
}

/// Recognize whether `artifact` may be rendered as an image.
fn is_image_artifact(artifact: &StudentArtifact) -> bool {
    image::guess_format(&artifact.bytes).is_ok()
        || matches!(
            extension(&artifact.file_name).as_str(),
            "png"
                | "jpg"
                | "jpeg"
                | "gif"
                | "bmp"
                | "tif"
                | "tiff"
                | "ico"
                | "tga"
                | "pnm"
                | "ppm"
                | "pgm"
                | "pbm"
                | "qoi"
                | "webp"
        )
}

/// Recognize whether `artifact` may be displayed as text.
fn is_text_artifact(artifact: &StudentArtifact) -> bool {
    matches!(
        extension(&artifact.file_name).as_str(),
        "txt"
            | "log"
            | "html"
            | "htm"
            | "py"
            | "js"
            | "ts"
            | "rs"
            | "sh"
            | "bash"
            | "css"
            | "json"
            | "yaml"
            | "yml"
            | "csv"
            | "md"
            | "xml"
            | "conf"
            | "ini"
            | "sql"
            | "java"
            | "c"
            | "h"
            | "cpp"
            | "hpp"
            | "toml"
            | "go"
            | "rb"
            | "php"
            | "pl"
            | "lua"
            | "properties"
            | "kt"
            | "swift"
            | "cs"
            | "dockerfile"
            | "makefile"
    ) || looks_like_text(&artifact.bytes)
}

/// Check whether `bytes` look like readable UTF-8 rather than binary data.
fn looks_like_text(bytes: &[u8]) -> bool {
    let sample = &bytes[..bytes.len().min(8192)];
    if sample.is_empty() || std::str::from_utf8(sample).is_err() || sample.contains(&0) {
        return false;
    }
    let non_text_controls = sample
        .iter()
        .filter(|byte| **byte < 0x20 && !matches!(**byte, b'\n' | b'\r' | b'\t' | 0x0c))
        .count();
    non_text_controls * 100 <= sample.len()
}

/// Get the lowercase extension of `file_name`.
fn extension(file_name: &str) -> String {
    std::path::Path::new(file_name)
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// Draw the instructor `reports` in `pdf` with the `project` and `run_id` heading.
fn render_professor_report(pdf: &mut PdfDocument, reports: &[Value], project: &str, run_id: &str) {
    let evaluation_names = union_names(reports, |report| &report["evaluation"]["results"]);
    let rubric_names = union_names(reports, |report| &report["rubrics"]);
    let check_names = union_names(reports, |report| &report["checks"]);
    let test_names = union_names(reports, |report| &report["test_results"]);
    let ei_codes = codes("EI", evaluation_names.iter().map(String::as_str));
    let rubric_codes = codes("R", rubric_names.iter().map(String::as_str));
    let check_codes = codes("C", check_names.iter().map(String::as_str));
    let mut abbreviated_evaluations = BTreeSet::new();
    let mut abbreviated_rubrics = BTreeSet::new();
    let mut abbreviated_checks = BTreeSet::new();

    pdf.heading("Professor grade summary");
    pdf.text(&format!("Project: {project}    Run: {run_id}"));
    pdf.text(&format!("Students included: {}", reports.len()));
    let mut headers = vec!["Student".to_owned(), "External ID".to_owned()];
    let use_evaluation_names = full_column_names_fit(&evaluation_names, 230.0, pdf.width);
    if !use_evaluation_names {
        abbreviated_evaluations.extend(evaluation_names.iter().cloned());
    }
    headers.extend(evaluation_names.iter().map(|name| {
        if use_evaluation_names {
            name.clone()
        } else {
            ei_codes[name].clone()
        }
    }));
    let rows = reports
        .iter()
        .map(|report| {
            let mut row = student_columns(report);
            row.extend(evaluation_names.iter().map(|name| {
                find_result(&report["evaluation"]["results"], name)
                    .map(|item| display_mark(&item["result"]))
                    .unwrap_or_default()
            }));
            row
        })
        .collect::<Vec<_>>();
    pdf.table_dynamic_section("Final grades by evaluation item", &headers, &rows);

    for evaluation_name in &evaluation_names {
        let rubric_order = reports
            .iter()
            .find_map(|report| find_result(&report["evaluation"]["results"], evaluation_name))
            .map(|evaluation| {
                array(&evaluation["rubric_results"])
                    .iter()
                    .filter_map(|row| row["name"].as_str())
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let evaluation_description = reports
            .iter()
            .find_map(|report| {
                find_result(&report["evaluation"]["results"], evaluation_name)
                    .and_then(|item| item["description"].as_str())
            })
            .unwrap_or_default();
        let evaluation_heading = format!(
            "Rubric marks grouped by evaluation item — {}",
            name_description_value(evaluation_name, evaluation_description)
        );
        let use_rubric_names = full_column_names_fit(&rubric_order, 230.0, pdf.width);
        if !use_rubric_names {
            abbreviated_rubrics.extend(rubric_order.iter().cloned());
        }
        let mut headers = vec!["Student".to_owned(), "External ID".to_owned()];
        headers.extend(rubric_order.iter().map(|name| {
            if use_rubric_names {
                name.clone()
            } else {
                rubric_codes
                    .get(name)
                    .cloned()
                    .unwrap_or_else(|| name.clone())
            }
        }));
        let rows = reports
            .iter()
            .map(|report| {
                let mut row = student_columns(report);
                row.extend(rubric_order.iter().map(|name| {
                    find_result(&report["rubrics"], name)
                        .map(|item| display_mark(&item["result"]))
                        .unwrap_or_default()
                }));
                row
            })
            .collect::<Vec<_>>();
        if rubric_order.is_empty() {
            pdf.text("No rubric results are configured for this evaluation item.");
        } else {
            pdf.table_dynamic_section(&evaluation_heading, &headers, &rows);
        }
    }

    for rubric_name in &rubric_names {
        let check_order = reports
            .iter()
            .flat_map(|report| array(&report["rubrics"]).iter())
            .find(|rubric| rubric["name"].as_str() == Some(rubric_name))
            .map(|rubric| {
                array(&rubric["checks"])
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_else(|| check_names.clone());
        let rubric_description = reports
            .iter()
            .find_map(|report| {
                find_result(&report["rubrics"], rubric_name)
                    .and_then(|rubric| rubric["description"].as_str())
            })
            .unwrap_or_default();
        let rubric_code = rubric_codes
            .get(rubric_name)
            .cloned()
            .unwrap_or_else(|| rubric_name.clone());
        let rubric_label = if rubric_description.is_empty() {
            format!("{rubric_code} — {rubric_name}")
        } else {
            format!("{rubric_code} — {rubric_description}")
        };
        let rubric_heading = format!("Check results by rubric — {rubric_label}");
        let use_check_names = full_column_names_fit(&check_order, 230.0, pdf.width);
        if !use_check_names {
            abbreviated_checks.extend(check_order.iter().cloned());
        }
        let mut headers = vec!["Student".to_owned(), "External ID".to_owned()];
        headers.extend(check_order.iter().map(|name| {
            if use_check_names {
                name.clone()
            } else {
                check_codes
                    .get(name)
                    .cloned()
                    .unwrap_or_else(|| name.clone())
            }
        }));
        let rows = reports
            .iter()
            .map(|report| {
                let mut row = student_columns(report);
                let rubric = find_result(&report["rubrics"], rubric_name);
                row.extend(check_order.iter().map(|name| {
                    rubric
                        .and_then(|rubric| find_result(&rubric["check_results"], name))
                        .map(check_symbol)
                        .or_else(|| find_result(&report["checks"], name).map(check_symbol))
                        .unwrap_or_default()
                }));
                row
            })
            .collect::<Vec<_>>();
        if check_order.is_empty() {
            pdf.section_break();
            pdf.heading(&rubric_heading);
            pdf.text("No checks are configured for this rubric.");
        } else {
            pdf.table_dynamic_section(&rubric_heading, &headers, &rows);
        }
    }

    let mut headers = vec!["Student".to_owned(), "External ID".to_owned()];
    headers.extend(test_names.iter().cloned());
    let rows = reports
        .iter()
        .map(|report| {
            let mut row = student_columns(report);
            row.extend(test_names.iter().map(|name| {
                find_result(&report["test_results"], name)
                    .map(|test| match test["status"].as_str().unwrap_or("") {
                        "passed" => "Pass".to_owned(),
                        "timed_out" => "Timeout".to_owned(),
                        "skipped" => "Skipped".to_owned(),
                        "not_run" => "Not run".to_owned(),
                        "running" => "Running".to_owned(),
                        _ => "No pass".to_owned(),
                    })
                    .unwrap_or_default()
            }));
            row
        })
        .collect::<Vec<_>>();
    pdf.table_dynamic_section("Test outcomes by student", &headers, &rows);

    pdf.section_break();
    pdf.heading("Code guide");
    write_code_key(
        pdf,
        "Evaluation item references",
        &code_key_entries(&abbreviated_evaluations, &ei_codes, reports, "evaluation"),
        4,
    );
    write_code_key(
        pdf,
        "Rubric references",
        &code_key_entries(&abbreviated_rubrics, &rubric_codes, reports, "rubrics"),
        4,
    );
    write_code_key(
        pdf,
        "Check references",
        &code_key_entries(&abbreviated_checks, &check_codes, reports, "checks"),
        4,
    );
    pdf.text("In test tables, Pass is green, No pass is red, and Timeout is amber. Skipped tests have no result; check symbols use v for pass and X for no pass.");
    pdf.section_break();
    render_professor_calculation_guide(pdf, reports);
}

/// Append calculation guides and class summaries for `reports` to `pdf`.
fn render_professor_calculation_guide(pdf: &mut PdfDocument, reports: &[Value]) {
    pdf.heading("How final marks are calculated");
    pdf.text("Tests produce evidence for checks and numeric marks. Rubrics combine checks and marks; grades combine rubric scores. These tables show the configured inputs, calculations, and weights.");
    let empty = Value::Null;
    let plan = reports
        .iter()
        .find(|report| report["grading_plan"].is_object())
        .map(|report| &report["grading_plan"])
        .unwrap_or(&empty);
    let tests = array(&plan["tests"]);
    let checks = array(&plan["checks"]);
    let mut check_rows = Vec::new();
    for check in checks {
        let test_label = test_evidence_label(&string_array(&check["tests"]), tests);
        let check_name = string(&check["name"]);
        let evaluated_rows = reports
            .iter()
            .filter_map(|report| find_result(&report["checks"], &check_name))
            .collect::<Vec<_>>();
        let pass_count = evaluated_rows
            .iter()
            .filter(|row| row["result"].as_i64() == Some(1))
            .count();
        check_rows.push(vec![
            test_label,
            format!("{} — {}", check_name, string(&check["description"])),
            check_criterion(check),
            format!("{pass_count}/{} passed", evaluated_rows.len()),
        ]);
    }
    let mut check_names = checks
        .iter()
        .filter_map(|check| check["name"].as_str().map(str::to_owned))
        .collect::<BTreeSet<_>>();
    let mut other_check_rows = Vec::new();
    for check in reports.iter().flat_map(|report| array(&report["checks"])) {
        let name = string(&check["name"]);
        if !check_names.insert(name.clone()) {
            continue;
        }
        let evaluated_rows = reports
            .iter()
            .filter_map(|report| find_result(&report["checks"], &name))
            .collect::<Vec<_>>();
        let pass_count = evaluated_rows
            .iter()
            .filter(|row| row["result"].as_i64() == Some(1))
            .count();
        other_check_rows.push(vec![
            format!("{} — {}", name, string(&check["description"])),
            format!("{pass_count}/{} passed", evaluated_rows.len()),
        ]);
    }
    pdf.subheading("Test evidence feeding checks");
    if check_rows.is_empty() {
        pdf.text("This saved run does not contain definitions linking tests to checks.");
    } else {
        pdf.table_dynamic(
            &[
                "Test".into(),
                "Check".into(),
                "Rule".into(),
                "Outcomes".into(),
            ],
            &check_rows,
        );
    }
    if !other_check_rows.is_empty() {
        pdf.subheading("Imported or combined checks");
        pdf.table_dynamic(&["Check".into(), "Outcomes".into()], &other_check_rows);
    }

    let rubric_multiplier = plan["rubrics_multiplier"].as_f64().unwrap_or(1.0);
    let rubric_fallback = reports
        .first()
        .map(|report| &report["rubrics"])
        .unwrap_or(&empty);
    let mut rubric_rows = Vec::new();
    let mut rubric_names = BTreeSet::new();
    for rubric in calculation_definitions(plan, "rubrics", rubric_fallback) {
        let name = string(&rubric["name"]);
        rubric_names.insert(name.clone());
        let inputs = string_array(&rubric["checks"]);
        let formula = calculation_formula(
            &string(&rubric["calculation"]),
            &inputs,
            &numeric_array(&rubric["weights"]),
            Some(rubric_multiplier),
        );
        rubric_rows.push(vec![
            format!("{} — {}", name, string(&rubric["description"])),
            formula,
        ]);
    }
    for rubric in reports.iter().flat_map(|report| array(&report["rubrics"])) {
        let name = string(&rubric["name"]);
        if !rubric_names.insert(name.clone()) {
            continue;
        }
        rubric_rows.push(vec![
            format!("{} — {}", name, string(&rubric["description"])),
            calculation_formula(
                &string(&rubric["calculation"]),
                &string_array(&rubric["checks"]),
                &numeric_array(&rubric["weights"]),
                Some(rubric_multiplier),
            ),
        ]);
    }
    render_mark_formulas(pdf, plan);
    pdf.subheading("Rubric formulas");
    if rubric_rows.is_empty() {
        pdf.text("No rubric calculation definitions are available in this run.");
    } else {
        pdf.table_formula(&["Rubric".into(), "Formula".into()], &rubric_rows);
    }

    let evaluation_multiplier = plan["evaluation_multiplier"].as_f64().unwrap_or(1.0);
    let evaluation_fallback = reports
        .first()
        .map(|report| &report["evaluation"]["results"])
        .unwrap_or(&empty);
    let mut evaluation_rows = Vec::new();
    let mut evaluation_names = BTreeSet::new();
    for item in calculation_definitions(plan, "evaluation", evaluation_fallback) {
        let name = string(&item["name"]);
        evaluation_names.insert(name.clone());
        let formula = calculation_formula(
            &string(&item["calculation"]),
            &normalized_rubrics(&item),
            &numeric_array(&item["weights"]),
            item["scale"].as_f64().or(Some(evaluation_multiplier)),
        );
        evaluation_rows.push(vec![
            format!("{} — {}", name, string(&item["description"])),
            formula,
        ]);
    }
    for item in reports
        .iter()
        .flat_map(|report| array(&report["evaluation"]["results"]))
    {
        let name = string(&item["name"]);
        if !evaluation_names.insert(name.clone()) {
            continue;
        }
        let formula = if item["calculation"] == "not_delivered_mark" {
            format!(
                "No-delivery mark: {}",
                plan["not_delivered_mark"]
                    .as_f64()
                    .map(|mark| display_value(&serde_json::json!(mark)))
                    .unwrap_or_else(|| "not configured".to_owned())
            )
        } else {
            calculation_formula(
                &string(&item["calculation"]),
                &normalized_rubrics(item),
                &numeric_array(&item["weights"]),
                item["scale"].as_f64().or(Some(evaluation_multiplier)),
            )
        };
        evaluation_rows.push(vec![
            format!("{} — {}", name, string(&item["description"])),
            formula,
        ]);
    }
    pdf.subheading("Final evaluation formulas");
    if evaluation_rows.is_empty() {
        pdf.text("No evaluation calculation definitions are available in this run.");
    } else {
        pdf.table_formula(
            &["Evaluation item".into(), "Formula".into()],
            &evaluation_rows,
        );
        pdf.text("Final grades combine rubric marks divided by their scales, then multiply by the grade scale.");
    }
}

/// Read the definition list for `key` in `plan`, using `fallback` if it is unavailable.
fn calculation_definitions(plan: &Value, key: &str, fallback: &Value) -> Vec<Value> {
    let configured = array(&plan[key]);
    if configured.is_empty() {
        array(fallback).to_vec()
    } else {
        configured.to_vec()
    }
}

/// Extract string entries from the list `value`.
fn string_array(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

/// Extract numeric entries from the list `value`.
fn numeric_array(value: &Value) -> Vec<f64> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_f64)
        .collect()
}

/// Display a recorded score `value` or the missing score marker.
fn display_optional_mark(value: Option<&Value>) -> String {
    value
        .filter(|value| !value.is_null())
        .map(display_mark)
        .unwrap_or_else(|| "—".to_owned())
}

/// Render intermediate mark formulas from the frozen grading `plan` in the PDF.
fn render_mark_formulas(pdf: &mut PdfDocument, plan: &Value) {
    let rows = array(&plan["marks"])
        .iter()
        .map(|mark| {
            vec![
                name_description(&string(&mark["name"]), &mark["description"]),
                if mark["formula"].as_str().is_some() {
                    format!(
                        "{}; tests: {}",
                        string(&mark["formula"]),
                        string_array(&mark["tests"]).join(", ")
                    )
                } else {
                    calculation_formula(
                        &string(&mark["calculation"]),
                        &string_array(&mark["inputs"]),
                        &numeric_array(&mark["weights"]),
                        None,
                    )
                },
            ]
        })
        .collect::<Vec<_>>();
    if !rows.is_empty() {
        pdf.subheading("Intermediate mark formulas");
        pdf.table_formula(&["Mark".into(), "Formula".into()], &rows);
    }
}

/// Display each rubric reference in `item` divided by its frozen scale.
fn normalized_rubrics(item: &Value) -> Vec<String> {
    string_array(&item["rubrics"])
        .into_iter()
        .enumerate()
        .map(|(index, name)| {
            match item["rubric_scales"]
                .get(index)
                .filter(|scale| scale.is_number())
            {
                Some(scale) => format!("({name} / {})", display_value(scale)),
                None => name,
            }
        })
        .collect()
}

/// Describe the named `ids` using the frozen workflow `tests` shown in the PDF.
fn test_evidence_label(ids: &[String], tests: &[Value]) -> String {
    ids.iter()
        .map(|id| {
            let Some(test) = tests.iter().find(|test| test["name"] == id.as_str()) else {
                return id.clone();
            };
            let label = format!("{id} ({})", string(&test["test"]));
            name_description(&label, &test["description"])
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Describe the `calculation` of `inputs` using the configured `weights` and optional `multiplier`.
fn calculation_formula(
    calculation: &str,
    inputs: &[String],
    weights: &[f64],
    multiplier: Option<f64>,
) -> String {
    if calculation == "import/csv" {
        return "Imported from CSV".to_owned();
    }
    if inputs.is_empty() {
        return "No inputs are configured".to_owned();
    }
    let mut formula = if matches!(calculation, "weighted_avg" | "weighted_sum")
        && weights.len() == inputs.len()
    {
        let weighted_terms = inputs
            .iter()
            .zip(weights)
            .map(|(input, weight)| {
                format!("({input} × {})", display_value(&serde_json::json!(weight)))
            })
            .collect::<Vec<_>>()
            .join(" + ");
        let weight_total = weights
            .iter()
            .map(|weight| display_value(&serde_json::json!(weight)))
            .collect::<Vec<_>>()
            .join(" + ");
        if calculation == "weighted_sum" {
            format!("({weighted_terms})")
        } else {
            format!("(({weighted_terms}) / ({weight_total}))")
        }
    } else {
        let arguments = inputs.join(", ");
        format!("{calculation}({arguments})")
    };
    if let Some(multiplier) = multiplier.filter(|multiplier| *multiplier != 1.0) {
        formula = format!(
            "{} × {formula}",
            display_value(&serde_json::json!(multiplier))
        );
    }
    formula
}

/// Describe the operation and parameters of the frozen `check`.
fn check_criterion(check: &Value) -> String {
    let check_type = string(&check["check"]);
    let property = check["property"].as_str().unwrap_or_default();
    let details = check["parameters"]
        .as_object()
        .into_iter()
        .flat_map(|parameters| parameters.iter())
        .map(|(key, value)| {
            let value = value
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| value.to_string());
            format!("{key}={value}")
        })
        .collect::<Vec<_>>()
        .join("; ");
    let mut summary = check_type;
    if !property.is_empty() {
        summary.push_str(&format!(" on {property}"));
    }
    if !details.is_empty() {
        summary.push_str(&format!(": {details}"));
    }
    summary
}

/// Check whether column `names` fit in `page_width` after allocating `reserved_width` elsewhere.
fn full_column_names_fit(names: &[String], reserved_width: f32, page_width: f32) -> bool {
    let names_width = names
        .iter()
        .map(|name| name.chars().count() as f32 * 3.8 + 10.0)
        .sum::<f32>();
    reserved_width + names_width <= page_width - 72.0
}

/// Combine a field `name` and its optional YAML-derived `description`.
fn name_description(name: &str, description: &Value) -> String {
    name_description_value(name, description.as_str().unwrap_or_default())
}

/// Combine the display `name` with a nonempty `description`.
fn name_description_value(name: &str, description: &str) -> String {
    if description.trim().is_empty() {
        name.to_owned()
    } else {
        format!("{name} — {}", description.trim())
    }
}

/// Render the outcome or numeric input score in the rubric reference `check`.
fn check_symbol(check: &Value) -> String {
    // Rubric check results are scaled for the rubric multiplier. Their
    // raw_result field retains the underlying 0/1 check value.
    let result = check.get("raw_result").unwrap_or(&check["result"]);
    if !check["calculation"].is_null() {
        return display_mark(result);
    }
    if result.is_null() && check["err"].is_null() {
        return "—".to_owned();
    }
    if result.as_i64() == Some(1) || result.as_f64() == Some(1.0) {
        "✓".to_owned()
    } else {
        "X".to_owned()
    }
}

/// Build the `category` legend for abbreviated `names` and `codes` from the saved `reports`.
fn code_key_entries(
    names: &BTreeSet<String>,
    codes: &BTreeMap<String, String>,
    reports: &[Value],
    category: &str,
) -> Vec<(String, String)> {
    names
        .iter()
        .filter_map(|name| {
            let code = codes.get(name)?.clone();
            let description = reports.iter().find_map(|report| {
                let rows = match category {
                    "evaluation" => &report["evaluation"]["results"],
                    "rubrics" => &report["rubrics"],
                    "checks" => &report["checks"],
                    _ => return None,
                };
                find_result(rows, name)
                    .and_then(|row| row["description"].as_str())
                    .map(str::to_owned)
            });
            Some((
                code,
                name_description_value(name, description.as_deref().unwrap_or_default()),
            ))
        })
        .collect()
}

/// Write legend `entries` to `pdf` under `title`, using up to `columns` entries per row.
fn write_code_key(
    pdf: &mut PdfDocument,
    title: &str,
    entries: &[(String, String)],
    columns: usize,
) {
    if entries.is_empty() {
        return;
    }
    pdf.subheading(title);
    for chunk in entries.chunks(columns.max(1)) {
        let headers = chunk
            .iter()
            .map(|(code, _)| code.clone())
            .collect::<Vec<_>>();
        let descriptions = chunk
            .iter()
            .map(|(_, description)| description.clone())
            .collect::<Vec<_>>();
        let widths = vec![(pdf.width - 72.0) / chunk.len() as f32; chunk.len()];
        pdf.table_with_widths(&headers, &[descriptions], &widths);
    }
}

/// Append captured stream `value` to `pdf` under `label`.
fn append_output(pdf: &mut PdfDocument, label: &str, value: &str) {
    if value.trim().is_empty() {
        return;
    }
    pdf.text(label);
    let safe = redact_sensitive_output(value);
    for line in safe.split_inclusive('\n') {
        let content = line.strip_suffix('\n').unwrap_or(line);
        let content = content.strip_suffix('\r').unwrap_or(content);
        pdf.code_text(content);
    }
}

/// Redact lines in `text` that contain recognized credential terms.
fn redact_sensitive_output(text: &str) -> String {
    let mut result = String::new();
    for segment in text.split_inclusive('\n') {
        let line = segment.strip_suffix('\n').unwrap_or(segment);
        let lowered = line.to_ascii_lowercase();
        let is_sensitive = lowered.contains("password")
            || lowered.contains("passwd")
            || lowered.contains("secret")
            || lowered.contains("token")
            || lowered.contains("pass=")
            || lowered.contains("pass:");
        if is_sensitive {
            result.push_str("[Sensitive credential-like output omitted]");
            if segment.ends_with('\n') {
                result.push('\n');
            }
        } else {
            result.push_str(segment);
        }
    }
    result
}

/// Choose a readable name for `test_id` using its operation `reference` when recognized.
fn friendly_test_name(test_id: &str, reference: Option<&str>) -> String {
    match reference.unwrap_or("") {
        "VirtualBox/import_ova" => "Virtual machine import".into(),
        "VirtualBox/start_vm" => "Virtual machine startup".into(),
        "VirtualBox/stop_vm" => "Virtual machine shutdown".into(),
        "ssh/get_host_info" => "Remote system information".into(),
        "network/nmap" => "Network service availability".into(),
        "libguestfs/linux_rootfs_info" => "Linux installation information".into(),
        "libguestfs/linux_tinycore_info" | "libguestfs/linux_livefs_info" => {
            "Live Linux system information".into()
        }
        _ => test_id.replace('_', " "),
    }
}

/// Convert the persisted test `status` into a student-facing label.
fn friendly_status(status: &str) -> &'static str {
    match status {
        "passed" => "Passed",
        "failed" | "error" => "Did not pass",
        "timed_out" => "Timed out",
        "skipped" | "not_run" => "Not run",
        "running" => "In progress",
        _ => "No result",
    }
}

/// Extract the student name and external ID from `report`.
fn student_columns(report: &Value) -> Vec<String> {
    let student = &report["student"];
    let name = [
        student["name"].as_str().unwrap_or_default(),
        student["surname"].as_str().unwrap_or_default(),
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join(" ");
    vec![name, string(&student["external_id"])]
}

/// Collect the distinct result names obtained by `get` from `reports`.
fn union_names(reports: &[Value], get: impl Fn(&Value) -> &Value) -> Vec<String> {
    let mut names = Vec::new();
    for report in reports {
        for row in array(get(report)) {
            if let Some(name) = row["name"].as_str().or_else(|| row["test_id"].as_str())
                && !names.iter().any(|item| item == name)
            {
                names.push(name.to_owned());
            }
        }
    }
    names
}

/// Assign abbreviations with `prefix` to the listed `names`.
fn codes<'a>(prefix: &str, names: impl Iterator<Item = &'a str>) -> BTreeMap<String, String> {
    let mut codes = BTreeMap::new();
    for name in names {
        if !codes.contains_key(name) {
            let code = format!("{prefix}{:02}", codes.len() + 1);
            codes.insert(name.to_owned(), code);
        }
    }
    codes
}

/// Look up `name` among the result `rows`.
fn find_result<'a>(rows: &'a Value, name: &str) -> Option<&'a Value> {
    array(rows)
        .iter()
        .find(|row| row["name"].as_str() == Some(name) || row["test_id"].as_str() == Some(name))
}

/// Read the JSON `value` as an array, defaulting to an empty list.
fn array(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

/// Read the JSON `value` as text, defaulting to an empty string.
fn string(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

/// Render a JSON scalar `value`, leaving nulls blank.
fn display_value(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(value) => value.clone(),
        _ => value.to_string(),
    }
}

/// Format numeric marks in `value` with the legacy PDF display precision.
fn display_mark(value: &Value) -> String {
    let Some(number) = value.as_f64().filter(|number| number.is_finite()) else {
        return display_value(value);
    };
    let absolute = number.abs();
    let decimals = if absolute > 100.0 {
        0
    } else if absolute > 10.0 {
        1
    } else if absolute > 1.0 || absolute == 0.0 {
        2
    } else {
        (2.0 - absolute.log10().floor()).clamp(0.0, 8.0) as usize
    };
    format!("{number:.decimals$}")
}

struct PdfLink {
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    uri: String,
}

struct PdfImage {
    name: String,
    width: u32,
    height: u32,
    data: Vec<u8>,
}

struct PdfDocument {
    width: f32,
    height: f32,
    pages: Vec<Vec<String>>,
    page_links: Vec<Vec<PdfLink>>,
    images: Vec<PdfImage>,
    y: f32,
}

impl PdfDocument {
    /// Create a PDF document with page `width` and `height` in points.
    fn new(width: f32, height: f32) -> Self {
        let mut document = Self {
            width,
            height,
            pages: vec![Vec::new()],
            page_links: vec![Vec::new()],
            images: Vec::new(),
            y: 44.0,
        };
        document.line(36.0, 28.0, width - 36.0, 28.0);
        document
    }

    /// Finish the current page and move the cursor to a fresh page.
    fn page(&mut self) {
        self.pages.push(Vec::new());
        self.page_links.push(Vec::new());
        self.y = 42.0;
        self.line(36.0, 28.0, self.width - 36.0, 28.0);
    }

    /// Start a new page if the requested block `height` exceeds the room left.
    fn ensure(&mut self, height: f32) {
        if self.y + height > self.height - 40.0 {
            self.page();
        }
    }

    /// Leave space for the next document section or start a fresh page.
    fn section_break(&mut self) {
        if self.y > 45.0 {
            self.page();
        }
    }

    /// Draw section heading `text` at the current cursor position.
    fn heading(&mut self, text: &str) {
        self.ensure(36.0);
        self.y += 4.0;
        self.draw_text(36.0, self.y, 15.0, true, text);
        self.y += 22.0;
    }

    /// Draw a subheading with the given `text`.
    fn subheading(&mut self, text: &str) {
        for line in wrap_text(text, 90) {
            self.ensure(15.0);
            self.draw_text(36.0, self.y, 11.0, true, &line);
            self.y += 14.0;
        }
    }

    /// Wrap and draw paragraph `text`.
    fn text(&mut self, text: &str) {
        for line in wrap_text(text, 108) {
            self.ensure(14.0);
            self.draw_text(36.0, self.y, 9.0, false, &line);
            self.y += 12.0;
        }
    }

    /// Move the vertical cursor down by `height` points.
    fn space(&mut self, height: f32) {
        self.ensure(height);
        self.y += height;
    }

    /// Draw one line of monospaced `text`.
    fn code_text(&mut self, text: &str) {
        for line in wrap_code_line(text, 112) {
            self.ensure(12.0);
            self.draw_text_font(43.0, self.y, 7.3, "F3", &line);
            self.y += 9.0;
        }
    }

    /// Render `source` as wrapped monospaced text under `file_name`.
    fn source_code_block(&mut self, file_name: &str, source: &str) {
        self.text(&format!("File: {file_name}"));
        const DISPLAY_LIMIT: usize = 48 * 1024;
        let mut source = source.to_owned();
        let was_truncated = source.len() > DISPLAY_LIMIT;
        if was_truncated {
            let mut boundary = DISPLAY_LIMIT;
            while !source.is_char_boundary(boundary) {
                boundary -= 1;
            }
            source.truncate(boundary);
        }
        let lines = source
            .lines()
            .flat_map(|line| wrap_code_line(line, 112))
            .collect::<Vec<_>>();
        let was_line_truncated = lines.len() > 1400;
        for line in lines.into_iter().take(1400) {
            self.ensure(11.0);
            self.pages.last_mut().unwrap().push(format!(
                "q 0.94 g 40 {:.1} {:.1} 10 re f Q\n",
                self.height - self.y - 2.0,
                self.width - 80.0
            ));
            self.draw_text_font(44.0, self.y + 5.5, 7.0, "F3", &line);
            self.y += 10.0;
        }
        if was_truncated || was_line_truncated {
            self.text("[File shortened to fit the student report]");
        }
    }

    /// Decode and embed the `encoded` image bytes within the page bounds.
    fn add_image(&mut self, encoded: &[u8]) -> bool {
        if encoded.len() > 32 * 1024 * 1024 {
            return false;
        }
        let mut limits = Limits::default();
        limits.max_image_width = Some(6000);
        limits.max_image_height = Some(6000);
        limits.max_alloc = Some(64 * 1024 * 1024);
        let mut reader = match ImageReader::new(Cursor::new(encoded)).with_guessed_format() {
            Ok(reader) => reader,
            Err(_) => return false,
        };
        reader.limits(limits);
        let image = match reader.decode() {
            Ok(image) => image.to_rgb8(),
            Err(_) => return false,
        };
        let width = image.width();
        let height = image.height();
        if width == 0 || height == 0 {
            return false;
        }
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        if encoder.write_all(image.as_raw()).is_err() {
            return false;
        }
        let Ok(data) = encoder.finish() else {
            return false;
        };
        let max_width = self.width - 72.0;
        let max_height = (self.height - 140.0).min(380.0);
        let scale = (max_width / width as f32)
            .min(max_height / height as f32)
            .min(1.0);
        let draw_width = width as f32 * scale;
        let draw_height = height as f32 * scale;
        self.ensure(draw_height + 18.0);
        let name = format!("Im{}", self.images.len());
        let x = (self.width - draw_width) / 2.0;
        let y = self.height - self.y - draw_height;
        self.pages.last_mut().unwrap().push(format!(
            "q {draw_width:.2} 0 0 {draw_height:.2} {x:.2} {y:.2} cm /{name} Do Q\n"
        ));
        self.images.push(PdfImage {
            name,
            width,
            height,
            data,
        });
        self.y += draw_height + 12.0;
        true
    }

    /// Draw clickable `text` linked to the relative `uri`.
    fn link_text(&mut self, text: &str, uri: &str) {
        for line in wrap_text(text, 105) {
            self.ensure(15.0);
            let y_top = self.y;
            let baseline = self.height - y_top;
            let x = 40.0;
            self.pages.last_mut().unwrap().push(format!(
                "0.05 0.25 0.65 rg BT /F1 8.5 Tf 1 0 0 1 {x:.1} {baseline:.1} Tm ({}) Tj ET 0 0 0 rg\n",
                pdf_literal(&line)
            ));
            let width = (line.chars().count() as f32 * 4.6).min(self.width - 80.0);
            self.page_links.last_mut().unwrap().push(PdfLink {
                x1: x,
                y1: self.height - y_top - 3.0,
                x2: x + width,
                y2: self.height - y_top + 10.0,
                uri: uri.to_owned(),
            });
            self.y += 13.0;
        }
    }

    /// Draw `headers` and `rows` using fixed column `widths`.
    fn table(&mut self, headers: &[&str], rows: &[Vec<String>], widths: &[f32]) {
        let headers = headers
            .iter()
            .map(|value| (*value).to_owned())
            .collect::<Vec<_>>();
        self.table_with_widths(&headers, rows, widths);
    }

    /// Draw `headers` and `rows` with widths based on their content.
    fn table_dynamic(&mut self, headers: &[String], rows: &[Vec<String>]) {
        self.table_dynamic_inner(headers, rows, None);
    }

    /// Draw a named `section_heading` for a table of `headers` and `rows` sized to the page.
    fn table_dynamic_section(
        &mut self,
        section_heading: &str,
        headers: &[String],
        rows: &[Vec<String>],
    ) {
        self.table_dynamic_inner(headers, rows, Some(section_heading));
    }

    /// Draw `headers` and `rows` with extra room for formula cells.
    fn table_formula(&mut self, headers: &[String], rows: &[Vec<String>]) {
        if headers.is_empty() {
            return;
        }
        let usable = self.width - 72.0;
        let label_width = 145.0_f32.min(usable * 0.34);
        let mark_width = if headers.len() > 2 { 48.0 } else { 0.0 };
        let formula_width = (usable - label_width - mark_width).max(80.0);
        let mut widths = vec![label_width, formula_width];
        if headers.len() > 2 {
            widths.push(mark_width);
        }
        self.table_with_widths(headers, rows, &widths);
    }

    /// Fit `headers` and `rows` to the page using the optional repeating section title.
    fn table_dynamic_inner(
        &mut self,
        headers: &[String],
        rows: &[Vec<String>],
        repeated_heading: Option<&str>,
    ) {
        if headers.is_empty() {
            return;
        }
        let usable = self.width - 72.0;
        let widths = headers
            .iter()
            .enumerate()
            .map(|(column, header)| {
                let max_chars = rows
                    .iter()
                    .filter_map(|row| row.get(column))
                    .map(|value| value.chars().count())
                    .chain(std::iter::once(header.chars().count()))
                    .max()
                    .unwrap_or(0) as f32;
                let desired = max_chars * 3.8 + 10.0;
                match column {
                    0 => desired.clamp(58.0, 125.0),
                    1 => desired.clamp(48.0, 105.0),
                    _ => desired.clamp(30.0, 82.0),
                }
            })
            .collect::<Vec<_>>();
        let total = widths.iter().sum::<f32>();
        if total <= usable || headers.len() <= 2 {
            self.table_with_widths_repeating(headers, rows, &widths, repeated_heading);
            return;
        }

        // Keep student identity columns fixed and split wider matrices into readable blocks.
        let identity_width = widths.iter().take(2).sum::<f32>().min(usable * 0.55);
        let mut chunks: Vec<Vec<usize>> = Vec::new();
        let mut current = Vec::new();
        let mut current_width = identity_width;
        for (column, width) in widths.iter().enumerate().take(headers.len()).skip(2) {
            if !current.is_empty() && current_width + *width > usable {
                chunks.push(std::mem::take(&mut current));
                current_width = identity_width;
            }
            current.push(column);
            current_width += *width;
        }
        if !current.is_empty() {
            chunks.push(current);
        }
        for chunk in chunks {
            let mut indexes = vec![0, 1];
            indexes.extend(chunk);
            let chunk_headers = indexes
                .iter()
                .map(|&column| headers[column].clone())
                .collect::<Vec<_>>();
            let chunk_widths = indexes
                .iter()
                .map(|&column| widths[column])
                .collect::<Vec<_>>();
            let chunk_rows = rows
                .iter()
                .map(|row| {
                    indexes
                        .iter()
                        .map(|&column| row.get(column).cloned().unwrap_or_default())
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>();
            self.table_with_widths_repeating(
                &chunk_headers,
                &chunk_rows,
                &chunk_widths,
                repeated_heading,
            );
        }
    }

    /// Draw `headers` and `rows` with explicit `widths`.
    fn table_with_widths(&mut self, headers: &[String], rows: &[Vec<String>], widths: &[f32]) {
        self.table_with_widths_repeating(headers, rows, widths, None);
    }

    /// Draw paginated `headers` and `rows` at the given `widths` with a repeating title.
    fn table_with_widths_repeating(
        &mut self,
        headers: &[String],
        rows: &[Vec<String>],
        widths: &[f32],
        repeated_heading: Option<&str>,
    ) {
        let total_width = widths.iter().sum::<f32>();
        let headers = (0..headers.len())
            .map(|index| headers.get(index).cloned().unwrap_or_default())
            .collect::<Vec<_>>();
        if let Some(heading) = repeated_heading {
            self.section_break();
            self.heading(heading);
        }
        if self.y + table_row_height(&headers, widths) > self.height - 40.0 {
            self.page();
            if let Some(heading) = repeated_heading {
                self.heading(heading);
            }
        }
        self.draw_table_row(&headers, widths, total_width, true);
        for row in rows {
            let cells = (0..headers.len())
                .map(|index| row.get(index).cloned().unwrap_or_default())
                .collect::<Vec<_>>();
            if self.y + table_row_height(&cells, widths) > self.height - 40.0 {
                self.page();
                if let Some(heading) = repeated_heading {
                    self.heading(heading);
                }
                self.draw_table_row(&headers, widths, total_width, true);
            }
            self.draw_table_row(&cells, widths, total_width, false);
        }
        self.y += 8.0;
    }

    /// Draw `cells` in columns sized by `widths`, within `total_width`, using `is_header` to decide the styling.
    fn draw_table_row(
        &mut self,
        cells: &[String],
        widths: &[f32],
        total_width: f32,
        is_header: bool,
    ) {
        let lines = cells
            .iter()
            .zip(widths)
            .map(|(cell, width)| wrap_text(cell, ((*width - 8.0) / 4.2).max(5.0) as usize))
            .collect::<Vec<_>>();
        let row_height =
            (lines.iter().map(Vec::len).max().unwrap_or(1) as f32 * 9.0 + 7.0).max(18.0);
        let mut x = 40.0;
        for (index, column) in lines.iter().enumerate() {
            let width = widths.get(index).copied().unwrap_or(40.0);
            if cells.get(index).is_some_and(|cell| cell == "✓") {
                self.draw_checkmark(x + width / 2.0, self.y);
            } else if cells.get(index).is_some_and(|cell| cell == "X") {
                self.draw_text(x + (width - 5.0) / 2.0, self.y, 7.3, is_header, "X");
            } else if !is_header {
                match cells.get(index).map(String::as_str) {
                    Some("Pass") => {
                        self.draw_colored_text(x, self.y, 7.3, (0.05, 0.42, 0.16), "Pass")
                    }
                    Some("No pass") => {
                        self.draw_colored_text(x, self.y, 7.3, (0.72, 0.08, 0.08), "No pass")
                    }
                    Some("Timeout") => {
                        self.draw_colored_text(x, self.y, 7.3, (0.68, 0.38, 0.02), "Timeout")
                    }
                    _ => {
                        for (line_index, line) in column.iter().enumerate() {
                            self.draw_text(
                                x,
                                self.y + line_index as f32 * 9.0,
                                7.3,
                                is_header,
                                line,
                            );
                        }
                    }
                }
            } else {
                for (line_index, line) in column.iter().enumerate() {
                    self.draw_text(x, self.y + line_index as f32 * 9.0, 7.3, is_header, line);
                }
            }
            x += width;
        }
        self.y += row_height;
        self.line(36.0, self.y - 12.0, 36.0 + total_width, self.y - 12.0);
    }

    /// Draw `value` at `x` and `y_from_top` using the font `size` and `bold` flag.
    fn draw_text(&mut self, x: f32, y_from_top: f32, size: f32, bold: bool, value: &str) {
        let font = if bold { "F2" } else { "F1" };
        self.draw_text_font(x, y_from_top, size, font, value);
    }

    /// Draw `value` at `x` and `y_from_top` with the supplied `size` and `color`.
    fn draw_colored_text(
        &mut self,
        x: f32,
        y_from_top: f32,
        size: f32,
        color: (f32, f32, f32),
        value: &str,
    ) {
        let y = self.height - y_from_top;
        self.pages.last_mut().unwrap().push(format!(
            "{:.2} {:.2} {:.2} rg BT /F2 {size:.1} Tf 1 0 0 1 {x:.1} {y:.1} Tm ({}) Tj ET 0 0 0 rg\n",
            color.0,
            color.1,
            color.2,
            pdf_literal(value)
        ));
    }

    /// Draw a vector check mark at `center_x` and `top`.
    fn draw_checkmark(&mut self, center_x: f32, top: f32) {
        let points = [
            (center_x - 9.0, top - 1.0),
            (center_x - 6.0, top + 2.0),
            (center_x + 0.0, top - 5.0),
        ];
        let pdf_y = |y_from_top: f32| self.height - y_from_top;
        self.pages.last_mut().unwrap().push(format!(
            "0.08 0.38 0.14 RG 1.2 w {:.1} {:.1} m {:.1} {:.1} l {:.1} {:.1} l S 0 0 0 RG 0.65 w\n",
            points[0].0,
            pdf_y(points[0].1),
            points[1].0,
            pdf_y(points[1].1),
            points[2].0,
            pdf_y(points[2].1)
        ));
    }

    /// Draw `value` at `x` and `y_from_top` in the specified `size` and PDF `font`.
    fn draw_text_font(&mut self, x: f32, y_from_top: f32, size: f32, font: &str, value: &str) {
        let y = self.height - y_from_top;
        self.pages.last_mut().unwrap().push(format!(
            "BT /{font} {size:.1} Tf 1 0 0 1 {x:.1} {y:.1} Tm ({}) Tj ET\n",
            pdf_literal(value)
        ));
    }

    /// Draw a rule from `x1`, `y1_from_top` to `x2`, `y2_from_top`.
    fn line(&mut self, x1: f32, y1_from_top: f32, x2: f32, y2_from_top: f32) {
        let y1 = self.height - y1_from_top;
        let y2 = self.height - y2_from_top;
        self.pages
            .last_mut()
            .unwrap()
            .push(format!("0.65 w {x1:.1} {y1:.1} m {x2:.1} {y2:.1} l S\n"));
    }

    /// Serialize the document pages, fonts, images, and links to a PDF file.
    fn finish(mut self) -> Vec<u8> {
        let pages_count = self.pages.len();
        for (index, page) in self.pages.iter_mut().enumerate() {
            let page_num = index + 1;
            page.push(format!(
                "BT /F1 7 Tf 1 0 0 1 36 18 Tm (Page {page_num} of {pages_count}) Tj ET\n"
            ));
        }
        let mut objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            Vec::new(),
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_vec(),
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>".to_vec(),
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Courier /Encoding /WinAnsiEncoding >>".to_vec(),
        ];
        let mut image_resources = Vec::new();
        for image in &self.images {
            let object_id = objects.len() + 1;
            image_resources.push(format!("/{} {object_id} 0 R", image.name));
            let mut object = format!(
                "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>\nstream\n",
                image.width,
                image.height,
                image.data.len()
            )
            .into_bytes();
            object.extend_from_slice(&image.data);
            object.extend_from_slice(b"\nendstream");
            objects.push(object);
        }
        let mut kids = Vec::new();
        for (index, page) in self.pages.into_iter().enumerate() {
            let page_object = objects.len() + 1;
            let stream_object = page_object + 1;
            kids.push(format!("{page_object} 0 R"));
            let content = page.concat().into_bytes();
            let annotation_start = stream_object + 1;
            let annotation_ids = self.page_links[index]
                .iter()
                .enumerate()
                .map(|(offset, _)| format!("{} 0 R", annotation_start + offset))
                .collect::<Vec<_>>();
            let annotations = if annotation_ids.is_empty() {
                String::new()
            } else {
                format!(" /Annots [{}]", annotation_ids.join(" "))
            };
            objects.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {:.1} {:.1}] /Resources << /Font << /F1 3 0 R /F2 4 0 R /F3 5 0 R >> /XObject << {} >> >> /Contents {stream_object} 0 R{annotations} >>", self.width, self.height, image_resources.join(" ")).into_bytes());
            let mut stream = format!("<< /Length {} >>\nstream\n", content.len()).into_bytes();
            stream.extend_from_slice(&content);
            stream.extend_from_slice(b"endstream");
            objects.push(stream);
            for link in &self.page_links[index] {
                objects.push(format!(
                    "<< /Type /Annot /Subtype /Link /Rect [{:.1} {:.1} {:.1} {:.1}] /Border [0 0 0] /A << /S /URI /URI ({}) >> >>",
                    link.x1,
                    link.y1,
                    link.x2,
                    link.y2,
                    pdf_literal(&link.uri)
                ).into_bytes());
            }
        }
        objects[1] = format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            kids.join(" "),
            pages_count
        )
        .into_bytes();
        let mut output = b"%PDF-1.4\n%THOT\n".to_vec();
        let mut offsets = vec![0usize];
        for (index, object) in objects.iter().enumerate() {
            offsets.push(output.len());
            output.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
            output.extend_from_slice(object);
            output.extend_from_slice(b"\nendobj\n");
        }
        let xref_offset = output.len();
        output.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
        );
        for offset in offsets.iter().skip(1) {
            output.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        output.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
                objects.len() + 1
            )
            .as_bytes(),
        );
        output
    }
}

/// Calculate the wrapped height of `cells` in columns with the given `widths`.
fn table_row_height(cells: &[String], widths: &[f32]) -> f32 {
    let lines = cells
        .iter()
        .zip(widths)
        .map(|(cell, width)| wrap_text(cell, ((*width - 8.0) / 4.2).max(5.0) as usize).len())
        .max()
        .unwrap_or(1);
    (lines as f32 * 9.0 + 7.0).max(18.0)
}

/// Wrap the string `value` at a character `limit` where practical.
fn wrap_text(value: &str, limit: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in value.replace('\r', "").split('\n') {
        if paragraph.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut current = String::new();
        for word in paragraph.split_whitespace() {
            if !current.is_empty() && current.chars().count() + 1 + word.chars().count() > limit {
                lines.push(std::mem::take(&mut current));
            }
            if current.is_empty() && word.chars().count() > limit {
                let mut part = String::new();
                for ch in word.chars() {
                    part.push(ch);
                    if part.chars().count() >= limit {
                        lines.push(std::mem::take(&mut part));
                    }
                }
                current = part;
            } else {
                if !current.is_empty() {
                    current.push(' ');
                }
                current.push_str(word);
            }
        }
        if !current.is_empty() {
            lines.push(current);
        }
    }
    if lines.is_empty() {
        vec![String::new()]
    } else {
        lines
    }
}

/// Split a monospaced line `value` at the character `limit`.
fn wrap_code_line(value: &str, limit: usize) -> Vec<String> {
    let characters = value.chars().collect::<Vec<_>>();
    if characters.is_empty() {
        return vec![String::new()];
    }
    characters
        .chunks(limit.max(1))
        .map(|chunk| chunk.iter().collect())
        .collect()
}

/// Encode and escape the plain text `value` for a PDF literal string.
fn pdf_literal(value: &str) -> String {
    let mut escaped = String::new();
    for character in value.chars() {
        let byte = match character {
            '✓' => b'v',
            '\u{20ac}' => 0x80,
            '\u{201a}' => 0x82,
            '\u{0192}' => 0x83,
            '\u{201e}' => 0x84,
            '\u{2026}' => 0x85,
            '\u{2020}' => 0x86,
            '\u{2021}' => 0x87,
            '\u{02c6}' => 0x88,
            '\u{2030}' => 0x89,
            '\u{0160}' => 0x8a,
            '\u{2039}' => 0x8b,
            '\u{0152}' => 0x8c,
            '\u{017d}' => 0x8e,
            '\u{2018}' => 0x91,
            '\u{2019}' => 0x92,
            '\u{201c}' => 0x93,
            '\u{201d}' => 0x94,
            '\u{2022}' => 0x95,
            '\u{2013}' => 0x96,
            '\u{2014}' => 0x97,
            '\u{02dc}' => 0x98,
            '\u{2122}' => 0x99,
            '\u{0161}' => 0x9a,
            '\u{203a}' => 0x9b,
            '\u{0153}' => 0x9c,
            '\u{017e}' => 0x9e,
            '\u{0178}' => 0x9f,
            '\u{00a0}'..='\u{00ff}' => character as u8,
            '\n' | '\r' => b' ',
            c if c.is_ascii() => c as u8,
            _ => b'?',
        };
        match byte {
            b'(' | b')' | b'\\' => {
                escaped.push('\\');
                escaped.push(byte as char);
            }
            0x20..=0x7e => escaped.push(byte as char),
            _ => escaped.push_str(&format!("\\{byte:03o}")),
        }
    }
    escaped
}
