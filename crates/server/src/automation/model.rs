//! The model a schedule or trigger names for its sessions.

use super::nonempty;
use crate::api::ApiError;
use crate::config::SessionConfig;
use crate::manager::SessionManager;
use crate::registry::Registry;

/// Without a provider, the preset or the project decides.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct ModelChoice {
    pub provider_id: Option<String>,
    pub model: Option<String>,
}

impl ModelChoice {
    pub fn new(provider_id: Option<String>, model: Option<String>) -> Self {
        Self {
            provider_id: nonempty(provider_id),
            model: nonempty(model),
        }
    }

    /// A provider alone means its default model, never the one a preset names for another
    /// provider.
    pub async fn resolve(&self, reg: &Registry) -> Result<Self, ApiError> {
        let mut out = self.clone();
        if let Some(id) = &self.provider_id {
            let p = reg.config.get_provider(id).await?;
            if out.model.is_none() {
                out.model = nonempty(Some(p.default_model));
            }
            if out.model.is_none() {
                return Err(ApiError::BadRequest(format!(
                    "provider `{}` has no default model: choose a model",
                    p.name
                )));
            }
        }
        Ok(out)
    }

    /// Whether a run can go on in this session. A session may change its model but not its
    /// provider, so another provider needs another session.
    pub async fn fits(&self, m: &SessionManager, session: &str) -> bool {
        let Ok(stored) = m.store().load_state(session).await else {
            return false;
        };
        let Some(wanted) = &self.provider_id else {
            return true;
        };
        serde_json::from_value::<SessionConfig>(stored.meta.config)
            .is_ok_and(|c| c.provider_id.as_ref() == Some(wanted))
    }
}
