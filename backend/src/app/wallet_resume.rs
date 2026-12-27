//! Go on with a card once the owner approved its wallet request.
//!
//! An agent that asks for a signature stops ("waiting for the owner") and its
//! run ends. Without this the owner's approval changed nothing on the card:
//! somebody had to tell the agent, and a plain "run now" made it repeat its
//! old report instead of asking again.

use std::sync::Arc;
use std::time::Duration;

use task_rs::StoreError;
use task_rs::wallet::{RequestStatus, WalletRequestRow};

use super::card_run::{
    RUN_EVENT_ALLOWED, RunClaim, RunInput, WorkTree, last_message, log_person, pending_approval,
    prior_context, run_claimed_detached,
};
use crate::infra::postgres::Store;
use crate::port::outbound::{Inference, ModelEngines};

/// How often a card that is still running is looked at again.
const CLAIM_POLL: Duration = Duration::from_secs(1);
/// Opens every resume message; what was before it is the card's own task.
const APPROVED_PREFIX: &str = "The owner approved wallet request #";

/// What the resumed run is told to do.
pub fn resume_message(request_id: i64, earlier: Option<&str>) -> String {
    let note = format!(
        "{APPROVED_PREFIX}{request_id}. Run the exact same wallet command (or page action) that made \
         that request again now, once, with nothing changed: this time it returns the signature. \
         Then go on with the task."
    );
    // an earlier follow-up message is still the task; an earlier note is not
    let task = earlier
        .map(|m| m.split(APPROVED_PREFIX).next().unwrap_or_default().trim())
        .filter(|m| !m.is_empty());
    match task {
        Some(task) => format!("{task}\n\n{note}"),
        None => note,
    }
}

/// Start the next run of the card that made `request_id`, once its current
/// run (if any) is over. `false` when there is nothing to go on with: the
/// request came from a chat, the live run already got its signature, or the
/// card waits for an answer on another call.
pub async fn resume_card(
    store: Arc<Store>,
    engine: Option<Arc<dyn Inference>>,
    engines: Option<Arc<dyn ModelEngines>>,
    wt: Option<Arc<WorkTree>>,
    request_id: i64,
) -> Result<bool, StoreError> {
    let Some(card_id) = approved(&store, request_id).await?.and_then(|r| r.card_id) else {
        return Ok(false);
    };
    let claim = loop {
        if let Some(claim) = RunClaim::take(card_id) {
            break claim;
        }
        tokio::time::sleep(CLAIM_POLL).await;
    };
    // looked at again: the run that just ended may have collected it
    let Some(request) = approved(&store, request_id).await? else {
        return Ok(false);
    };
    let Some(card) = store.get(card_id).await? else {
        return Ok(false);
    };
    if pending_approval(&card).is_some() {
        // a new run would drop that question; answering it starts the run
        return Ok(false);
    }
    let app = super::task::build(store.clone());
    let input = RunInput {
        context: prior_context(&app, card_id).await,
        message: Some(resume_message(request_id, last_message(&card).as_deref())),
    };
    let what = format!("wallet request #{request_id}: {}", request.decoded.summary);
    log_person(&app, card_id, RUN_EVENT_ALLOWED, &what).await;
    run_claimed_detached(store, engine, engines, claim, task_rs::TRIGGER_MANUAL, wt, input).await?;
    Ok(true)
}

/// The request while it is approved and its signature not collected yet.
async fn approved(store: &Store, id: i64) -> Result<Option<WalletRequestRow>, StoreError> {
    let row = store.wallet_request_get(id).await?;
    Ok(row.filter(|r| r.status() == Some(RequestStatus::Approved)))
}
