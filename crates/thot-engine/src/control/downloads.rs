//! Downloads that the local agent does in their own threads, so that it can answer other
//! commands meanwhile. The run is changed only by the thread that owns its writer.

use super::*;
use crate::sandbox_repository::on_demand::{AcquireRequest, Acquisition, Downloaded, RunWriter};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
};

/// What to do with the connection that asked for a delivery.
pub(super) enum Answer {
    Now(Value),
    /// The download with this number will answer when it ends.
    Later(usize),
}

/// Student, test, delivery and attempt of a download.
type Identity = (String, String, String, u32);

struct Download {
    identity: Identity,
    worker: Option<JoinHandle<Result<Downloaded>>>,
    waiting: Option<UnixStream>,
}

/// Downloads of one run. After a cancellation, the later ones stop at once.
#[derive(Default)]
pub(super) struct Downloads {
    cancel: Arc<AtomicBool>,
    active: Vec<Download>,
}

impl Downloads {
    /// Answer a request that needs no work, or start its download.
    ///
    /// # Parameters
    /// - `writer`: run that receives the delivery.
    /// - `request`: assigned delivery. Its `cancel` signal is replaced by the one of the run.
    pub(super) fn start(
        &mut self,
        writer: &mut RunWriter,
        mut request: AcquireRequest,
    ) -> Result<Answer> {
        let identity = (
            request.student.to_owned(),
            request.test.to_owned(),
            request.delivery.to_owned(),
            request.attempt,
        );
        // The engine repeats a request when it loses the connection.
        if let Some(index) = self
            .active
            .iter()
            .position(|download| download.identity == identity)
        {
            return Ok(Answer::Later(index));
        }
        request.cancel = self.cancel.clone();
        match writer.begin_acquisition(&request)? {
            Acquisition::Known(answer) => Ok(Answer::Now(answer)),
            Acquisition::Download(work) => {
                self.active.push(Download {
                    identity,
                    worker: Some(std::thread::spawn(move || work.run())),
                    waiting: None,
                });
                Ok(Answer::Later(self.active.len() - 1))
            }
        }
    }

    /// Keep the connection that receives the answer of a download.
    pub(super) fn answer_to(&mut self, index: usize, stream: UnixStream) {
        self.active[index].waiting = Some(stream);
    }

    /// Save the downloads that ended and answer their requests.
    ///
    /// # Parameters
    /// - `writer`: run that receives the deliveries.
    pub(super) fn collect(&mut self, writer: &mut RunWriter) {
        for download in &mut self.active {
            let Some(worker) = download.worker.take_if(|worker| worker.is_finished()) else {
                continue;
            };
            let answer = worker
                .join()
                .unwrap_or_else(|_| Err("the download stopped unexpectedly".into()))
                .and_then(|downloaded| writer.finish_acquisition(downloaded))
                .unwrap_or_else(|error| serde_json::json!({"error":error}));
            if let Some(stream) = download.waiting.take() {
                let _ = serde_json::to_writer(stream, &answer);
            }
        }
        self.active.retain(|download| download.worker.is_some());
    }

    /// Ask every download to stop, now and later in this run.
    pub(super) fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    /// Stop every download and wait for it, because nobody needs the answers any more.
    pub(super) fn stop(&mut self) {
        self.cancel();
        for download in self.active.drain(..) {
            if let Some(worker) = download.worker {
                let _ = worker.join();
            }
        }
    }
}

#[cfg(test)]
mod tests;
