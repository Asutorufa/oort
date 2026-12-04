//! Requests from the agent that Oort answers later: each handle carries the request and its
//! responder. Dropping one unanswered answers it (an error, `cancelled` or `cancel`).

use agent_client_protocol::v1::Responder;

use crate::protocol::{
    CreateElicitationRequest, CreateElicitationResponse, CreateTerminalRequest,
    CreateTerminalResponse, ElicitationAction, KillTerminalRequest, KillTerminalResponse,
    ReadTextFileRequest, ReadTextFileResponse, ReleaseTerminalRequest, ReleaseTerminalResponse,
    RequestPermissionOutcome, RequestPermissionRequest, RequestPermissionResponse,
    TerminalOutputRequest, TerminalOutputResponse, WaitForTerminalExitRequest,
    WaitForTerminalExitResponse, WriteTextFileRequest, WriteTextFileResponse,
};

macro_rules! terminal_request_handle {
    ($name:ident, $req:ty, $resp:ty) => {
        pub struct $name {
            pub request: $req,
            pub(crate) responder: Option<Responder<$resp>>,
        }

        impl std::fmt::Debug for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.debug_struct(stringify!($name))
                    .field("request", &self.request)
                    .finish_non_exhaustive()
            }
        }

        impl $name {
            pub fn respond(mut self, response: $resp) {
                if let Some(r) = self.responder.take() {
                    let _ = r.respond(response);
                }
            }

            pub fn fail(mut self, message: impl Into<String>) {
                if let Some(r) = self.responder.take() {
                    let _ = r.respond_with_error(
                        agent_client_protocol::Error::internal_error().data(message.into()),
                    );
                }
            }
        }

        impl Drop for $name {
            fn drop(&mut self) {
                if let Some(r) = self.responder.take() {
                    let _ = r.respond_with_error(
                        agent_client_protocol::Error::internal_error()
                            .data("request dropped without response"),
                    );
                }
            }
        }
    };
}

terminal_request_handle!(
    TerminalCreateRequestHandle,
    CreateTerminalRequest,
    CreateTerminalResponse
);
terminal_request_handle!(
    TerminalOutputRequestHandle,
    TerminalOutputRequest,
    TerminalOutputResponse
);
terminal_request_handle!(
    TerminalWaitForExitRequestHandle,
    WaitForTerminalExitRequest,
    WaitForTerminalExitResponse
);
terminal_request_handle!(
    TerminalKillRequestHandle,
    KillTerminalRequest,
    KillTerminalResponse
);
terminal_request_handle!(
    TerminalReleaseRequestHandle,
    ReleaseTerminalRequest,
    ReleaseTerminalResponse
);
terminal_request_handle!(
    FsReadRequestHandle,
    ReadTextFileRequest,
    ReadTextFileResponse
);
terminal_request_handle!(
    FsWriteRequestHandle,
    WriteTextFileRequest,
    WriteTextFileResponse
);

/// An `elicitation/create` waiting for an answer. Dropping it answers `cancel`.
pub struct ElicitationRequest {
    pub request: CreateElicitationRequest,
    pub(crate) responder: Option<Responder<CreateElicitationResponse>>,
}

impl std::fmt::Debug for ElicitationRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ElicitationRequest")
            .field("request", &self.request)
            .finish_non_exhaustive()
    }
}

impl ElicitationRequest {
    pub fn respond(mut self, action: ElicitationAction) {
        self.answer(action);
    }

    fn answer(&mut self, action: ElicitationAction) {
        if let Some(r) = self.responder.take() {
            let _ = r.respond(CreateElicitationResponse::new(action));
        }
    }
}

impl Drop for ElicitationRequest {
    fn drop(&mut self) {
        self.answer(ElicitationAction::Cancel);
    }
}

/// A `session/request_permission` waiting for an answer. Dropping it answers `cancelled`.
pub struct PermissionRequest {
    pub request: RequestPermissionRequest,
    pub(crate) responder: Option<Responder<RequestPermissionResponse>>,
}

impl std::fmt::Debug for PermissionRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PermissionRequest")
            .field("request", &self.request)
            .finish_non_exhaustive()
    }
}

impl PermissionRequest {
    pub fn respond(mut self, outcome: RequestPermissionOutcome) {
        self.answer(outcome);
    }

    fn answer(&mut self, outcome: RequestPermissionOutcome) {
        if let Some(r) = self.responder.take() {
            let _ = r.respond(RequestPermissionResponse::new(outcome));
        }
    }
}

impl Drop for PermissionRequest {
    fn drop(&mut self) {
        self.answer(RequestPermissionOutcome::Cancelled);
    }
}
