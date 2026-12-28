use super::*;
use crate::sandbox_repository::on_demand::{Acquisition, NodeProgress};
use std::{
    io::Seek,
    time::{Duration, Instant},
};

const STUDENT: &str = "student-01";
/// So large that reading it takes much longer than any test.
const SLOW: u64 = 1 << 36;

struct Class {
    folder: tempfile::TempDir,
    writer: RunWriter,
}

impl Class {
    /// Prepare a running run whose student delivered a file of `bytes` bytes.
    fn new(bytes: u64) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("instances/demo/deliveries/work.bin");
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        // The file has no content on the disk, only a length.
        File::create(&source).unwrap().set_len(bytes).unwrap();
        let mut writer =
            crate::sandbox_repository::on_demand::running_for_test(folder.path(), STUDENT);
        progress(&mut writer);
        Self { folder, writer }
    }

    fn partial_files(&self) -> usize {
        fn count(folder: &Path) -> usize {
            fs::read_dir(folder).map_or(0, |entries| {
                entries
                    .map(|entry| entry.unwrap().path())
                    .map(|path| {
                        if path.is_dir() {
                            count(&path)
                        } else {
                            usize::from(path.to_string_lossy().contains(".partial-"))
                        }
                    })
                    .sum()
            })
        }
        count(&self.writer.path().join("runtime/staging"))
    }
}

/// Save the start of the acquisition, as the engine does before asking for the delivery.
fn progress(writer: &mut RunWriter) {
    writer
        .node(
            STUDENT,
            "get",
            NodeProgress {
                started_at: None,
                attempt: 1,
                eligible: true,
                reason: None,
            },
        )
        .unwrap();
}

fn request() -> AcquireRequest<'static> {
    AcquireRequest {
        student: STUDENT,
        test: "get",
        delivery: "work",
        source: "submissions",
        attempt: 1,
        timeout_ms: 60_000,
        cancel: Default::default(),
    }
}

/// Start the download and return the engine's side of the connection.
fn ask(downloads: &mut Downloads, writer: &mut RunWriter) -> UnixStream {
    let (engine, agent) = UnixStream::pair().unwrap();
    engine
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let Answer::Later(index) = downloads.start(writer, request()).unwrap() else {
        panic!("the delivery was not downloaded yet");
    };
    downloads.answer_to(index, agent);
    engine
}

fn finish(downloads: &mut Downloads, writer: &mut RunWriter) {
    let limit = Instant::now() + Duration::from_secs(10);
    while !downloads.active.is_empty() {
        assert!(Instant::now() < limit, "the download did not stop");
        downloads.collect(writer);
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn cancel_interrupts_a_slow_download_and_removes_partial_files() {
    let mut class = Class::new(SLOW);
    let mut downloads = Downloads::default();
    let engine = ask(&mut downloads, &mut class.writer);
    let limit = Instant::now() + Duration::from_secs(10);
    while class.partial_files() == 0 {
        assert!(Instant::now() < limit, "the download did not start");
        std::thread::sleep(Duration::from_millis(1));
    }
    // The agent still answers other commands.
    progress(&mut class.writer);
    downloads.cancel();
    finish(&mut downloads, &mut class.writer);
    let answer: Value = serde_json::from_reader(engine).unwrap();
    assert_eq!(answer["outcome"], "cancelled");
    assert_eq!(class.partial_files(), 0);

    // A request that arrives after the cancellation stops too, and nothing was saved.
    let engine = ask(&mut downloads, &mut class.writer);
    finish(&mut downloads, &mut class.writer);
    let answer: Value = serde_json::from_reader(engine).unwrap();
    assert_eq!(answer["outcome"], "cancelled");
    assert!(matches!(
        class.writer.begin_acquisition(&request()),
        Ok(Acquisition::Download(_))
    ));
}

#[test]
fn a_repeated_request_waits_for_the_same_download_and_a_later_one_gets_the_saved_answer() {
    let mut class = Class::new(3);
    let mut downloads = Downloads::default();
    let lost = ask(&mut downloads, &mut class.writer);
    let engine = ask(&mut downloads, &mut class.writer);
    assert_eq!(downloads.active.len(), 1);
    drop(lost);
    finish(&mut downloads, &mut class.writer);
    let answer: Value = serde_json::from_reader(engine).unwrap();
    assert_eq!(answer["available"], true, "{answer}");
    let mut copy = File::open(answer["path"].as_str().unwrap()).unwrap();
    assert_eq!(copy.seek(std::io::SeekFrom::End(0)).unwrap(), 3);
    assert!(copy.metadata().unwrap().len() == 3 && class.folder.path().exists());
    match downloads.start(&mut class.writer, request()).unwrap() {
        Answer::Now(saved) => assert_eq!(saved, answer),
        Answer::Later(_) => panic!("the delivery was downloaded twice"),
    }
}

#[test]
fn stopping_waits_for_the_threads_of_a_finished_engine() {
    let mut class = Class::new(SLOW);
    let mut downloads = Downloads::default();
    let _engine = ask(&mut downloads, &mut class.writer);
    downloads.stop();
    assert!(downloads.active.is_empty());
    assert_eq!(class.partial_files(), 0);
}
