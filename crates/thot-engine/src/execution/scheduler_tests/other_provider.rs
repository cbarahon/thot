//! A platform that has nothing in common with KVM: no socket, no disk and its own records.
//!
//! It is written only here. The scheduler and the rest of the engine do not know about it.
use super::*;
use serde_json::json;
use std::{
    collections::VecDeque,
    io::{self, Read},
};

/// Connection with a guest that lives in this process.
#[derive(Default)]
struct Memory {
    student: String,
    run_id: String,
    sent: Vec<u8>,
    answers: VecDeque<u8>,
    closed: Arc<AtomicBool>,
}

impl Write for Memory {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.sent.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Read for Memory {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.closed.load(Ordering::SeqCst) {
            return Ok(0);
        }
        if !self.sent.is_empty() {
            let request = std::mem::take(&mut self.sent);
            let request: AgentRequest = read_frame(&mut request.as_slice()).unwrap();
            let AgentRequest::AcquireDelivery {
                task_id,
                delivery,
                source,
            } = request
            else {
                panic!("this guest only asks for deliveries");
            };
            let answer = AgentResponse::AcquisitionRequested {
                task_id,
                run_id: self.run_id.clone(),
                student_id: self.student.clone(),
                delivery,
                source,
            };
            write_frame(&mut self.answers, &answer).unwrap();
        }
        self.answers.read(buffer)
    }
}

struct Closer(Arc<AtomicBool>);
impl Disconnect for Closer {
    fn disconnect(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

impl Channel for Memory {
    fn set_deadline(&mut self, _: Instant) -> io::Result<()> {
        Ok(())
    }
    fn closer(&self) -> io::Result<Box<dyn Disconnect>> {
        Ok(Box::new(Closer(self.closed.clone())))
    }
}

/// What this platform prepares, which only it can read.
struct Template {
    greeting: &'static str,
}

struct MemoryProvider {
    events: Arc<Mutex<Vec<String>>>,
}

struct MemoryGuest {
    channel: Memory,
    record: OwnedResource,
    events: Arc<Mutex<Vec<String>>>,
}

impl SandboxProvider for MemoryProvider {
    fn preflight(&self, _: &ProviderConfiguration, _: &Path) -> Result<()> {
        Ok(())
    }
    fn prepare(
        &self,
        _: &ProviderConfiguration,
        _: &Path,
        _: &PreparationContext,
        _: &mut dyn Ownership,
    ) -> Result<Baseline> {
        Ok(Baseline::new(
            "memory".into(),
            Template { greeting: "hello" },
        ))
    }
    fn create_student(
        &self,
        _: &ProviderConfiguration,
        baseline: &Baseline,
        request: &StudentEnvironment,
        _: &mut dyn Ownership,
    ) -> StepResult<Box<dyn Guest>> {
        assert!(baseline.details::<PathBuf>().is_err());
        let template: &Template = baseline.details()?;
        let record = OwnedResource {
            run_id: request.run_id.clone(),
            project_id: request.project_id.clone(),
            platform_id: request.platform_id.clone(),
            provider: None,
            student_id: request.student_id.clone(),
            uuid: uuid::Uuid::new_v4().to_string(),
            state: "active".into(),
            details: OwnedResource::fields(&json!({"greeting":template.greeting}))?,
        };
        Ok(Box::new(MemoryGuest {
            channel: Memory {
                student: request.student_id.clone(),
                run_id: request.run_id.clone(),
                ..Memory::default()
            },
            record,
            events: self.events.clone(),
        }))
    }
}

impl Guest for MemoryGuest {
    fn channel(&mut self) -> &mut dyn Channel {
        &mut self.channel
    }
    fn capabilities(&self) -> &[PlatformCapability] {
        &[]
    }
    fn negotiate_modules(
        &mut self,
        _: ModuleOffer,
        _: &BTreeMap<String, Vec<u8>>,
        _: Instant,
    ) -> StepResult<()> {
        Err("this guest runs no program".into())
    }
    fn publish_input(&mut self, _: &VerifiedInput, _: Instant) -> StepResult<GuestInput> {
        Err("this guest shares no folder".into())
    }
    fn detach_inputs(&mut self, _: Instant) -> Result<()> {
        Ok(())
    }
    fn close(&mut self, _: &mut dyn Ownership) -> Result<()> {
        let saved = serde_json::to_value(&self.record).unwrap();
        let event = format!("{} {}", saved["student_id"], saved["greeting"]);
        self.events.lock().unwrap().push(event.replace('"', ""));
        Ok(())
    }
}

#[test]
fn platform_without_disks_or_sockets_runs_a_class() {
    let mut class = Class::new(&["acquire"]);
    let events = class.events.clone();
    let result = class.execute_with(Arc::new(MemoryProvider { events }));
    assert_eq!(result, Ok(RunOutcome::Completed));
    assert!(
        class
            .outcomes()
            .iter()
            .all(|outcome| outcome.2 == "completed")
    );
    assert_eq!(class.outcomes().len(), 5);
    let closed = class.events.lock().unwrap();
    assert_eq!(closed.len(), 5);
    assert_eq!(closed[0], "student-01 hello");
}

#[test]
fn stopping_a_run_closes_a_connection_that_is_not_a_socket() {
    let memory = Memory::default();
    let running = Running::default();
    *running.channel.lock().unwrap() = Some(memory.closer().unwrap());
    running.cancel();
    assert!(memory.closed.load(Ordering::SeqCst));
}
