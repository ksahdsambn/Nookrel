//! Live revocation propagation across sessions, Agent tokens, project grants,
//! and pre-read / pre-commit rechecks for queued/claimed background jobs (T025).

use crate::authz::{Action, AuthzDecision, ProjectAuthzService, evaluate_policy};
use crate::credentials::{CredentialService, TokenChannel};
use crate::db::{DbError, DbPool};
use crate::observability::record_denied_audit;
use crate::queue::{ClaimedJob, JobQueue, QueueError};
use crate::session::SessionService;
use rusqlite::params;
use std::sync::Arc;
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum RevocationError {
    #[error("access revoked or unauthorized: {0}")]
    Revoked(&'static str),
    #[error("revoked between job claim and commit; zero side effects published")]
    RevokedBeforeCommit,
    #[error("queue error: {0}")]
    Queue(String),
    #[error("database error: {0}")]
    Db(String),
}

impl From<DbError> for RevocationError {
    fn from(e: DbError) -> Self {
        Self::Db(e.to_string())
    }
}

impl From<QueueError> for RevocationError {
    fn from(e: QueueError) -> Self {
        Self::Queue(e.to_string())
    }
}

#[derive(Clone)]
pub struct RevocationGuard {
    pool: Arc<DbPool>,
    authz: ProjectAuthzService,
    sessions: SessionService,
    creds: CredentialService,
}

impl RevocationGuard {
    pub fn new(
        pool: Arc<DbPool>,
        authz: ProjectAuthzService,
        sessions: SessionService,
        creds: CredentialService,
    ) -> Self {
        Self {
            pool,
            authz,
            sessions,
            creds,
        }
    }

    /// Re-verify a human session + live project permission before reading or committing.
    pub async fn verify_human_session_access(
        &self,
        raw_session_token: &str,
        project_id: i64,
        action: Action,
        now_ms: i64,
    ) -> Result<(), RevocationError> {
        let ses = self
            .sessions
            .validate_session(raw_session_token, now_ms)
            .await
            .map_err(|_| RevocationError::Revoked("session_revoked_or_expired"))?;
        let ctx = self
            .authz
            .load_human_context(ses.user_id, Some(project_id))
            .await
            .map_err(|_| RevocationError::Revoked("subject_unavailable"))?;
        match evaluate_policy(&ctx, action) {
            AuthzDecision::Allow => Ok(()),
            AuthzDecision::Deny(reason) => Err(RevocationError::Revoked(reason)),
        }
    }

    /// Re-verify an Agent token + active status + project scope before reading or committing.
    pub async fn verify_agent_token_access(
        &self,
        raw_token: &str,
        channel: TokenChannel,
        expected_project_uid: &str,
        now_ms: i64,
    ) -> Result<(), RevocationError> {
        let verified = self
            .creds
            .verify_agent_token(raw_token, channel, now_ms)
            .await
            .map_err(|_| RevocationError::Revoked("agent_token_revoked_or_invalid"))?;
        if verified.project_uid.as_deref() != Some(expected_project_uid) {
            return Err(RevocationError::Revoked("agent_project_scope_mismatch"));
        }
        Ok(())
    }

    /// Revoke a subject's membership on `project_id`, append to `revocation_log`,
    /// and immediately cancel any pending/waiting jobs belonging to that subject.
    pub async fn revoke_project_membership(
        &self,
        project_id: i64,
        subject_uid: &str,
        actor_uid: &str,
        reason: &str,
        now_ms: i64,
    ) -> Result<(), RevocationError> {
        let suid = subject_uid.to_owned();
        let actor = actor_uid.to_owned();
        let rsn = reason.to_owned();
        self.pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "DELETE FROM project_memberships WHERE project_id = ?1 AND subject_uid = ?2",
                    params![project_id, suid],
                )?;
                let gen_val: i64 = tx.query_row(
                    "SELECT auth_generation FROM auth_state WHERE id = 1",
                    [],
                    |r| r.get(0),
                )?;
                tx.execute(
                    "INSERT INTO revocation_log (subject_type, subject_id, reason, auth_generation, actor_id, revoked_at_ms)
                     VALUES ('project_member', ?1, ?2, ?3, ?4, ?5)",
                    params![format!("prj#{project_id}:{suid}"), rsn, gen_val, actor, now_ms],
                )?;
                // Cancel any pending/waiting jobs in job_queue tagged with this subject_uid in payload.
                let pattern = format!("%\"{suid}\"%");
                tx.execute(
                    "UPDATE job_queue
                     SET status = 'canceled', lease_owner = NULL, lease_token = NULL,
                         lease_expires_at_ms = NULL, updated_at_ms = ?1
                     WHERE status IN ('pending', 'waiting') AND payload_json LIKE ?2",
                    params![now_ms, pattern],
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;
        Ok(())
    }

    /// Execute and commit a claimed background job ONLY AFTER re-checking the initiating
    /// user's live authorization on `project_id`. If revoked after claim, cancels the job,
    /// writes a denied audit entry, and guarantees ZERO side effects from `publish_fn`.
    #[allow(clippy::too_many_arguments)]
    pub async fn commit_claimed_job_with_recheck<T, F>(
        &self,
        queue: &JobQueue,
        claimed: &ClaimedJob,
        request_id: &str,
        initiator_user_id: i64,
        project_id: i64,
        required_action: Action,
        now_ms: i64,
        publish_fn: F,
    ) -> Result<T, RevocationError>
    where
        F: FnOnce() -> T,
    {
        let allowed = match self
            .authz
            .load_human_context(initiator_user_id, Some(project_id))
            .await
        {
            Ok(ctx) => evaluate_policy(&ctx, required_action) == AuthzDecision::Allow,
            Err(_) => false,
        };

        if !allowed {
            let _ = queue.cancel_job(&claimed.job_id, now_ms).await;
            let rid = request_id.to_owned();
            let jid = claimed.job_id.clone();
            let _ = self
                .pool
                .write(move |conn| {
                    record_denied_audit(
                        conn,
                        &rid,
                        &format!("user#{initiator_user_id}"),
                        "job.commit_recheck",
                        &format!("revoked before commit for job {jid}"),
                    )?;
                    Ok(())
                })
                .await;
            return Err(RevocationError::RevokedBeforeCommit);
        }

        let out = publish_fn();
        queue
            .complete_job(&claimed.job_id, &claimed.lease_token, now_ms)
            .await?;
        Ok(out)
    }
}
