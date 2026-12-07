//! `meetings.dismiss` and `meetings.auto.status` handlers (Linux additions).

use dettivo_proto::error::JsonRpcError;
use dettivo_proto::methods::meetings_auto::{DismissParams, DismissResult};
use serde_json::Value;

use super::{json, params};
use crate::daemon::Daemon;

/// `meetings.dismiss`: dismisses an active call offer and snoozes that call.
pub fn dismiss(daemon: &Daemon, params_value: Value) -> Result<Value, JsonRpcError> {
    let p: DismissParams = params(params_value)?;
    let dismissed = daemon.call_detect().dismiss(&p.offer_id);
    json(DismissResult {
        offer_id: p.offer_id,
        dismissed,
    })
}

/// `meetings.auto.status`: current call-detection state and any open offer.
pub fn status(daemon: &Daemon) -> Result<Value, JsonRpcError> {
    json(daemon.call_detect().status(daemon))
}

/// Redacted `meetings.auto.status` for `system.diagnostics` / `dettivo doctor`.
pub fn status_for_diagnostics(daemon: &Daemon) -> Result<Value, JsonRpcError> {
    json(daemon.call_detect().status_for_diagnostics(daemon))
}
