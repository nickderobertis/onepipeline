//! Every plan-store request a backend did not answer, held for the run's one journal writer.
//!
//! The store tells an installed request gate what became of each HTTP request a source sends
//! (`onetaskgraph_plugin_api::RequestGate::request_reported`). [`gate`] is the gate
//! `Store::engine` installs on every engine this process builds: it admits every request at
//! once, so a source sends exactly what it sends without one, and keeps the report of each
//! request that was not answered.
//!
//! A store call is made on whichever thread asks — the write-back worker, the closure thread,
//! the loop itself — and none but the loop writes the journal, so a report is held here until
//! the loop [`take`]s it and emits its `store-request-unanswered`. A process driving no run
//! never takes: it holds a bounded number, writes nothing, and its failure is the store's own
//! error text.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use onetaskgraph_plugin_api::{
    GatedRequest, QuotaReading, RequestGate, RequestOutcome, RequestReport, SourceError,
};

/// How many reports a process holds untaken; past it the oldest are dropped, so a process
/// that drives no run cannot grow without bound.
const HELD: usize = 10_000;

static UNANSWERED: Mutex<VecDeque<RequestReport>> = Mutex::new(VecDeque::new());

fn unanswered() -> std::sync::MutexGuard<'static, VecDeque<RequestReport>> {
    UNANSWERED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The gate that keeps what was not answered and decides nothing.
struct Reporting;

#[async_trait::async_trait]
impl RequestGate for Reporting {
    async fn before_request(&self, _request: &GatedRequest) -> Result<(), SourceError> {
        Ok(())
    }

    fn after_response(&self, _readings: &[QuotaReading]) {}

    fn request_reported(&self, report: &RequestReport) {
        if report.outcome == RequestOutcome::Answered {
            return;
        }
        let mut held = unanswered();
        if held.len() >= HELD {
            held.pop_front();
        }
        held.push_back(report.clone());
    }
}

/// The gate every plan-store engine of this process is built with.
pub(crate) fn gate() -> Arc<dyn RequestGate> {
    Arc::new(Reporting)
}

/// Whether a report is held that the loop has not journalled: what its wait is woken by.
pub(crate) fn held() -> bool {
    !unanswered().is_empty()
}

/// Take every report held since this was last asked, oldest first.
pub(crate) fn take() -> Vec<RequestReport> {
    std::mem::take(&mut *unanswered()).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(outcome: &str, attempt: u32) -> RequestReport {
        serde_json::from_value(serde_json::json!({
            "source": "board", "sent_at": "2026-12-08T00:00:00Z",
            "operation": "updating an issue's body", "kind": "mutation", "attempt": attempt,
            "request_bytes": 0, "response_bytes": null, "idle_ms": null, "elapsed_ms": 0,
            "outcome": outcome, "http_status": null, "error": null,
        }))
        .expect("a report in the store's own shape")
    }

    /// Held on the sink itself rather than by a journey, for the bound alone: reaching it
    /// through the CLI needs a process failing more than ten thousand store requests with no
    /// loop to take them. The journeys of `tests/e2e/store_requests.rs` hold everything else —
    /// an answered request is not kept, an unanswered one is, and the loop journals it.
    #[test]
    fn untaken_reports_are_bounded_and_an_answered_one_is_never_held() {
        let gate = Reporting;
        gate.request_reported(&report("answered", 1));
        assert!(!held(), "an answered request was held");
        for attempt in 0..=u32::try_from(HELD).expect("the bound fits") {
            gate.request_reported(&report("refused", attempt));
        }
        let taken = take();
        assert_eq!(taken.len(), HELD);
        assert_eq!(taken.first().map(|report| report.attempt), Some(1));
        assert!(!held(), "a taken report stayed held");
    }
}
