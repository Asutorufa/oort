//! Autonomous runs: schedules (#53), event triggers (#205) and what they did to sessions.

mod schedules;
mod sessions;
#[cfg(test)]
mod tests;
mod triggers;

use chrono::{DateTime, SecondsFormat, Utc};

pub use schedules::{Schedule, ScheduleInput, ScheduleRun, ScheduleStore};
pub use sessions::{AutomationStart, SessionAutomation, SessionAutomationStore};
pub use triggers::{NewDelivery, Trigger, TriggerDelivery, TriggerInput, TriggerStore};

/// Timestamps of these tables: fixed-width UTC RFC 3339, so that they also sort as text.
pub fn timestamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub(crate) fn now() -> String {
    timestamp(Utc::now())
}
