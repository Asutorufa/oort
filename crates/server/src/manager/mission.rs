//! What Mission Control (#199) reads from the manager's in-memory runtime state.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::api::LoopError;
use crate::hub::LiveTurn;
use crate::mission_control::MissionTap;

use super::SessionManager;

/// In-memory runtime facts about sessions, taken in one go.
pub struct RuntimeView {
    /// Sessions whose loop is running.
    pub active: BTreeSet<String>,
    /// Why a session's last loop failed.
    pub errors: BTreeMap<String, LoopError>,
    /// The in-progress turn of each session that has a hub.
    pub live: BTreeMap<String, LiveTurn>,
}

impl SessionManager {
    pub fn mission(&self) -> &Arc<MissionTap> {
        &self.mission
    }

    /// Runtime state of `ids` (sessions without a hub have no live turn).
    pub async fn runtime_view(&self, ids: &[String]) -> RuntimeView {
        let active = {
            let a = self.active.lock().await;
            ids.iter()
                .filter(|id| a.contains_key(*id))
                .cloned()
                .collect()
        };
        let errors = {
            let e = self.errors.lock().await;
            ids.iter()
                .filter_map(|id| e.get(id).map(|err| (id.clone(), err.clone())))
                .collect()
        };
        let hubs: Vec<(String, Arc<crate::hub::Hub>)> = {
            let h = self.hubs.lock().await;
            ids.iter()
                .filter_map(|id| h.get(id).map(|hub| (id.clone(), Arc::clone(hub))))
                .collect()
        };
        let live = hubs.into_iter().map(|(id, hub)| (id, hub.live())).collect();
        RuntimeView {
            active,
            errors,
            live,
        }
    }
}
