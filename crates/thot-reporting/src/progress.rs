//! Table of a run for `thot status`: students in rows, tests in columns.
use crate::{
    Result,
    saved::{Run, Student},
    tables::{terminal_size, truncate},
};
use chrono::{DateTime, Utc};
use std::{io::IsTerminal, path::Path};

/// Narrowest column that shows the name of a test. Narrower columns show a number.
const NAME_WIDTH: usize = 6;
const STUDENT_WIDTH: usize = 24;

/// State of one test of one student.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cell {
    Pending,
    Running,
    /// Exit code 0.
    Ok,
    /// Another exit code.
    Ko,
    /// No result, because of the infrastructure or because the attempt was stopped.
    Problem,
}

impl Cell {
    const LEGEND: [(Self, &str); 5] = [
        (Self::Ok, "exit code 0"),
        (Self::Ko, "other exit code"),
        (Self::Problem, "infrastructure error"),
        (Self::Running, "running"),
        (Self::Pending, "pending"),
    ];

    fn text(self, utf8: bool) -> &'static str {
        match (self, utf8) {
            (Self::Pending, true) => "·",
            (Self::Running, true) => "▶",
            (Self::Ok, true) => "✔",
            (Self::Ko, true) => "✘",
            (Self::Problem, _) => "!",
            (Self::Pending, false) => "P",
            (Self::Running, false) => "R",
            (Self::Ok, false) => "Ok",
            (Self::Ko, false) => "Ko",
        }
    }
}

struct Row {
    student: String,
    cells: Vec<Cell>,
    /// Time used by the tests, if any has started.
    minutes: Option<f64>,
}

/// Where the table is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Screen {
    pub width: usize,
    /// Lines available for the table. Without it, all the students are written.
    pub height: Option<usize>,
    /// Use symbols instead of letters.
    pub utf8: bool,
}

impl Screen {
    /// Describe the terminal of the standard output.
    pub fn detect() -> Self {
        let (width, height) = terminal_size();
        // The first of these variables that is set decides the encoding.
        let locale = ["LC_ALL", "LC_CTYPE", "LANG"]
            .into_iter()
            .filter_map(|name| std::env::var(name).ok())
            .find(|value| !value.is_empty())
            .unwrap_or_default()
            .to_lowercase();
        Self {
            width,
            height,
            utf8: std::io::stdout().is_terminal()
                && (locale.contains("utf-8") || locale.contains("utf8")),
        }
    }
}

/// What every test of a run has done until now.
pub struct Progress {
    tests: Vec<String>,
    rows: Vec<Row>,
}

impl Progress {
    /// Read a run, also while it is in progress.
    ///
    /// # Parameters
    /// - `run`: run folder.
    /// - `now`: present time, to count the test that is running.
    ///
    /// # Returns
    /// Nothing when the plan of the run has not been saved.
    pub fn read(run: &Path, now: DateTime<Utc>) -> Result<Option<Self>> {
        let run = Run::open(run.to_owned())?;
        let tests = run.columns("tests");
        if tests.is_empty() {
            return Ok(None);
        }
        let active = run.status.active();
        let rows = run
            .students
            .iter()
            .filter(|student| !student.added_later)
            .map(|student| row(student, &tests, active, now))
            .collect();
        Ok(Some(Self { tests, rows }))
    }

    /// Count the tests that have ended, and all of them.
    pub fn ended(&self) -> (usize, usize) {
        let cells = self.rows.iter().flat_map(|row| &row.cells);
        let ended = cells
            .clone()
            .filter(|cell| !matches!(cell, Cell::Pending | Cell::Running))
            .count();
        (ended, cells.count())
    }

    /// Write the table, with its legend.
    pub fn render(&self, screen: &Screen) -> String {
        let count = |rows: &[Row]| {
            let longest = rows.iter().map(|row| row.student.chars().count()).max();
            longest.unwrap_or(0).clamp("Student".len(), STUDENT_WIDTH)
        };
        let student_width = count(&self.rows);
        let minutes: Vec<_> = self
            .rows
            .iter()
            .map(|row| {
                row.minutes
                    .map_or_else(|| "-".to_owned(), |minutes| format!("{minutes:.1}"))
            })
            .collect();
        let time_width = minutes.iter().map(String::len).max().unwrap_or(0).max(3);
        let cell_width = if screen.utf8 { 1 } else { 2 };
        let space = screen
            .width
            .saturating_sub(student_width + time_width + 1)
            .max(8);

        // Each column needs one more character, to separate it from the previous one.
        let name_width = (space / self.tests.len()).saturating_sub(1);
        let longest = self.tests.iter().map(|test| test.len()).max().unwrap_or(0);
        let named = name_width >= NAME_WIDTH.min(longest);
        let headings: Vec<Vec<String>> = if named {
            let wrap = |test: &String| wrapped(test, name_width);
            self.tests.iter().map(wrap).collect()
        } else {
            (1..=self.tests.len())
                .map(|number| vec![number.to_string()])
                .collect()
        };
        let widths: Vec<_> = headings
            .iter()
            .map(|lines| {
                let lines = lines.iter().map(|line| line.chars().count());
                lines.max().unwrap_or(0).max(cell_width)
            })
            .collect();

        let mut output = String::new();
        let mut line = |text: String| {
            output.push_str(text.trim_end());
            output.push('\n');
        };
        let blocks = blocks(&widths, space);
        let legend = self.legend(screen, named);
        let shown = self.visible_rows(screen, &headings, blocks.len(), legend.len());
        for columns in blocks {
            let height = headings[columns.clone()].iter().map(Vec::len).max();
            let height = height.unwrap_or(1);
            for index in 0..height {
                let last = index + 1 == height;
                let mut text = format!("{:student_width$}", if last { "Student" } else { "" });
                for column in columns.clone() {
                    // Short names go next to the students, at the bottom of the heading.
                    let lines = &headings[column];
                    let part = (index + lines.len()).checked_sub(height);
                    let part = part.map_or("", |part| lines[part].as_str());
                    text.push_str(&format!(" {part:^width$}", width = widths[column]));
                }
                text.push_str(&format!(" {:>time_width$}", if last { "Min" } else { "" }));
                line(text);
            }
            let used: usize = widths[columns.clone()].iter().map(|width| width + 1).sum();
            let rule = if screen.utf8 { "─" } else { "-" };
            line(rule.repeat(student_width + used + time_width + 1));
            for index in shown.clone() {
                let row = &self.rows[index];
                let student = truncate(&row.student, student_width);
                let mut text = format!("{student:student_width$}");
                for column in columns.clone() {
                    let cell = row.cells[column].text(screen.utf8);
                    text.push_str(&format!(" {cell:^width$}", width = widths[column]));
                }
                text.push_str(&format!(" {:>time_width$}", minutes[index]));
                line(text);
            }
            if shown.len() < self.rows.len() {
                line(format!(
                    "Students {} to {} of {}; thot status shows all.",
                    shown.start + 1,
                    shown.end,
                    self.rows.len()
                ));
            }
            line(String::new());
        }
        legend.into_iter().for_each(line);
        output
    }

    /// Explain the cells, and the numbers of the columns when there is no space for names.
    fn legend(&self, screen: &Screen, named: bool) -> Vec<String> {
        let mut entries: Vec<_> = Cell::LEGEND
            .into_iter()
            .map(|(cell, meaning)| format!("{} {meaning}", cell.text(screen.utf8)))
            .collect();
        entries.push("Min minutes used by the tests".into());
        let mut lines = packed(&entries, screen.width);
        if !named {
            let names = self.tests.iter().enumerate();
            let names: Vec<_> = names
                .map(|(index, test)| format!("{} {test}", index + 1))
                .collect();
            lines.extend(packed(&names, screen.width));
        }
        lines
    }

    /// Choose the students that fit on the screen, around the first one that has not ended.
    fn visible_rows(
        &self,
        screen: &Screen,
        headings: &[Vec<String>],
        blocks: usize,
        legend: usize,
    ) -> std::ops::Range<usize> {
        let all = 0..self.rows.len();
        let Some(height) = screen.height else {
            return all;
        };
        // Besides its rows, each block has a heading, a rule and an empty line.
        let heading = headings.iter().map(Vec::len).max().unwrap_or(1);
        let rows = height.saturating_sub(legend) / blocks.max(1);
        if rows >= all.len() + heading + 2 {
            return all;
        }
        let rows = rows.saturating_sub(heading + 3).clamp(1, all.len().max(1));
        let current = self.rows.iter().position(|row| {
            row.cells
                .iter()
                .any(|cell| matches!(cell, Cell::Pending | Cell::Running))
        });
        let start = current
            .unwrap_or(all.end)
            .saturating_sub(rows / 2)
            .min(all.end.saturating_sub(rows));
        start..(start + rows).min(all.end)
    }
}

/// Describe the tests of one student.
fn row(student: &Student, tests: &[String], active: bool, now: DateTime<Utc>) -> Row {
    let mut time = chrono::TimeDelta::zero();
    let mut started = false;
    let cells = tests
        .iter()
        .map(|test| {
            // The end of an interrupted attempt is written when the run continues.
            for attempt in student.tests.get(test).into_iter().flatten() {
                started = true;
                if attempt.outcome != "interrupted" {
                    time += attempt.finished_at - attempt.started_at;
                }
            }
            let running = student
                .nodes
                .get(test)
                .filter(|node| active && node.attempt > student.last_number(test))
                .and_then(|node| node.started_at);
            if let Some(start) = running {
                started = true;
                time += (now - start).max(chrono::TimeDelta::zero());
                return Cell::Running;
            }
            match student.latest(test) {
                None => Cell::Pending,
                Some(attempt) if attempt.without_result() => Cell::Problem,
                Some(attempt) if attempt.exit_code == Some(0) => Cell::Ok,
                Some(_) => Cell::Ko,
            }
        })
        .collect();
    Row {
        student: student.student_id.clone(),
        cells,
        minutes: started.then(|| time.num_milliseconds() as f64 / 60_000.0),
    }
}

/// Divide the columns in groups that fit in `space`.
fn blocks(widths: &[usize], space: usize) -> Vec<std::ops::Range<usize>> {
    let mut blocks = Vec::new();
    let (mut start, mut used) = (0, 0);
    for (index, width) in widths.iter().enumerate() {
        if used + width + 1 > space && index > start {
            blocks.push(start..index);
            (start, used) = (index, 0);
        }
        used += width + 1;
    }
    blocks.push(start..widths.len());
    blocks
}

/// Write a test ID on lines of at most `width` characters, divided after `_` or `-` if possible.
fn wrapped(id: &str, width: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    for word in id.split_inclusive(['_', '-']) {
        let mut word = word;
        let line = lines.last_mut().unwrap();
        if !line.is_empty() && line.len() + word.len() > width {
            lines.push(String::new());
        }
        // IDs only have ASCII characters.
        while word.len() > width {
            let (part, rest) = word.split_at(width);
            lines.last_mut().unwrap().push_str(part);
            lines.push(String::new());
            word = rest;
        }
        lines.last_mut().unwrap().push_str(word);
    }
    lines
}

/// Join short texts on lines of at most `width` characters.
fn packed(entries: &[String], width: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for entry in entries {
        match lines.last_mut() {
            Some(line) if line.chars().count() + entry.chars().count() + 3 <= width => {
                line.push_str("   ");
                line.push_str(entry);
            }
            _ => lines.push(entry.clone()),
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn progress(tests: &[&str], students: usize) -> Progress {
        let cells = [
            Cell::Ok,
            Cell::Ko,
            Cell::Problem,
            Cell::Running,
            Cell::Pending,
        ];
        Progress {
            tests: tests.iter().map(|&test| test.to_owned()).collect(),
            rows: (0..students)
                .map(|index| Row {
                    student: format!("student-{index:02}"),
                    cells: (0..tests.len()).map(|test| cells[test % 5]).collect(),
                    minutes: (index > 0).then_some(index as f64 * 1.25),
                })
                .collect(),
        }
    }

    fn screen(width: usize, height: Option<usize>, utf8: bool) -> Screen {
        Screen {
            width,
            height,
            utf8,
        }
    }

    #[test]
    fn wide_terminal_shows_test_names_and_minutes() {
        let progress = progress(&["get", "send-work", "divide", "report", "end"], 2);
        assert_eq!(
            progress.render(&screen(80, None, false)),
            "\
Student    get send-work divide report end Min
----------------------------------------------
student-00 Ok     Ko       !      R     P    -
student-01 Ok     Ko       !      R     P  1.2

Ok exit code 0   Ko other exit code   ! infrastructure error   R running
P pending   Min minutes used by the tests
"
        );
        assert_eq!(progress.ended(), (6, 10));
    }

    #[test]
    fn names_are_wrapped_and_then_replaced_by_numbers() {
        let names = ["create_product_valid", "create_product_wrong", "list_all"];
        let table = progress(&names, 1);
        let wrapped = table.render(&screen(44, None, true));
        assert!(
            wrapped.starts_with(
                "           create_ create_\n           product_ product_ list_\nStudent     valid"
            ) || wrapped.lines().nth(2).unwrap().starts_with("Student"),
            "{wrapped}"
        );
        assert!(!wrapped.contains("1 create"), "{wrapped}");

        let many: Vec<_> = (0..30).map(|index| format!("long_test_{index}")).collect();
        let many: Vec<_> = many.iter().map(String::as_str).collect();
        let table = progress(&many, 3);
        for (width, blocks) in [(200, 1), (100, 1), (60, 2), (40, 4)] {
            let text = table.render(&screen(width, None, true));
            assert_eq!(text.matches("Student").count(), blocks, "{width}\n{text}");
            assert!(text.contains("30 long_test_29"), "{text}");
            assert!(
                text.lines().all(|line| line.chars().count() <= width),
                "{text}"
            );
        }
    }

    #[test]
    fn short_terminal_shows_the_students_in_progress() {
        let mut table = progress(&["get", "divide"], 40);
        for (index, row) in table.rows.iter_mut().enumerate() {
            row.cells = vec![if index < 30 { Cell::Ok } else { Cell::Pending }; 2];
        }
        let text = table.render(&screen(80, Some(20), true));
        assert!(text.lines().count() <= 20, "{text}");
        assert!(text.contains("student-30"), "{text}");
        assert!(text.contains(" of 40; thot status shows all."), "{text}");
        assert!(!text.contains("student-00"), "{text}");
    }
}
