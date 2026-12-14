//! Postgres adapter for agent wallets: `wallets` (sealed keys),
//! `wallet_requests`, `wallet_grants`, `wallet_signatures`.

use task_rs::StoreError;
use task_rs::wallet::{
    Decoded, GrantLimits, NewWalletRequest, RequestStatus, Scope, WalletGrantRow, WalletRequestRow, WalletRow,
    WalletSignatureRow,
};

use super::Store;

fn decoded_of(s: &str) -> Decoded {
    serde_json::from_str(s).unwrap_or_default()
}

fn limits_of(s: &str) -> GrantLimits {
    serde_json::from_str(s).unwrap_or_default()
}

macro_rules! request_row {
    ($r:expr) => {
        WalletRequestRow {
            id: $r.id,
            agent: $r.agent,
            scope: $r.scope,
            card_id: $r.card_id,
            chain: $r.chain,
            kind: $r.kind,
            payload: $r.payload,
            payload_hash: $r.payload_hash,
            send: $r.send,
            reason: $r.reason,
            origin: $r.origin,
            decoded: decoded_of(&$r.decoded),
            status: $r.status,
            result: $r.result,
            error: $r.error,
            grant_id: $r.grant_id,
            decided_by: $r.decided_by,
            created_at: $r.created_at,
            decided_at: $r.decided_at,
        }
    };
}

macro_rules! grant_row {
    ($r:expr) => {
        WalletGrantRow {
            id: $r.id,
            agent: $r.agent,
            scope: $r.scope,
            card_id: $r.card_id,
            chain: $r.chain,
            limits: limits_of(&$r.limits),
            uses: $r.uses,
            revoked: $r.revoked,
            request_id: $r.request_id,
            created_by: $r.created_by,
            created_at: $r.created_at,
            revoked_at: $r.revoked_at,
        }
    };
}

/// One finished signature to log.
pub struct NewSignature<'a> {
    pub request: &'a WalletRequestRow,
    pub grant_id: Option<i64>,
    pub tx_ref: Option<&'a str>,
}

impl Store {
    // ── wallets ──

    pub async fn wallet_list(&self) -> Result<Vec<WalletRow>, StoreError> {
        Ok(sqlx::query_as!(
            WalletRow,
            r#"SELECT id, agent, family, address,
                      to_char(created_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!"
               FROM wallets ORDER BY agent, family"#
        )
        .fetch_all(&self.pool)
        .await?)
    }

    /// The wallet and its sealed key.
    pub async fn wallet_key(&self, agent: &str, family: &str) -> Result<Option<(WalletRow, Vec<u8>)>, StoreError> {
        let r = sqlx::query!(
            r#"SELECT id, agent, family, address, sealed,
                      to_char(created_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!"
               FROM wallets WHERE agent = $1 AND family = $2"#,
            agent,
            family
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(r.map(|r| {
            (
                WalletRow { id: r.id, agent: r.agent, family: r.family, address: r.address, created_at: r.created_at },
                r.sealed,
            )
        }))
    }

    pub async fn wallet_get(&self, id: i64) -> Result<Option<WalletRow>, StoreError> {
        Ok(sqlx::query_as!(
            WalletRow,
            r#"SELECT id, agent, family, address,
                      to_char(created_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!"
               FROM wallets WHERE id = $1"#,
            id
        )
        .fetch_optional(&self.pool)
        .await?)
    }

    /// `None` when the agent already has a wallet of that family.
    pub async fn wallet_insert(
        &self,
        agent: &str,
        family: &str,
        address: &str,
        sealed: &[u8],
    ) -> Result<Option<i64>, StoreError> {
        let r = sqlx::query!(
            r#"INSERT INTO wallets (agent, family, address, sealed) VALUES ($1, $2, $3, $4)
               ON CONFLICT (agent, family) DO NOTHING RETURNING id AS "id!""#,
            agent,
            family,
            address,
            sealed
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(r.map(|r| r.id))
    }

    pub async fn wallet_delete(&self, id: i64) -> Result<bool, StoreError> {
        let r = sqlx::query!("DELETE FROM wallets WHERE id = $1", id).execute(&self.pool).await?;
        Ok(r.rows_affected() > 0)
    }

    // ── requests ──

    pub async fn wallet_request_insert(&self, n: &NewWalletRequest) -> Result<i64, StoreError> {
        let decoded = serde_json::to_string(&n.decoded).unwrap_or_default();
        let r = sqlx::query!(
            r#"INSERT INTO wallet_requests
                 (agent, scope, card_id, chain, kind, payload, payload_hash, send, reason, origin, decoded)
               VALUES ($1, $2, (SELECT id FROM task_cards WHERE id = $3), $4, $5, $6, $7, $8, $9, $10, $11)
               RETURNING id AS "id!""#,
            n.agent,
            n.scope.to_string(),
            n.scope.card_id(),
            n.req.chain.to_string(),
            n.req.kind.as_str(),
            n.req.payload.to_string(),
            n.req.payload_hash(),
            n.req.send,
            n.req.reason,
            n.req.origin,
            decoded,
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(r.id)
    }

    /// Newest request of this agent + scope with this payload.
    pub async fn wallet_request_latest(
        &self,
        agent: &str,
        scope: &Scope,
        hash: &str,
    ) -> Result<Option<WalletRequestRow>, StoreError> {
        let r = sqlx::query!(
            r#"SELECT id, agent, scope, card_id, chain, kind, payload, payload_hash, send, reason, origin,
                      decoded, status, result, error, grant_id, decided_by,
                      to_char(created_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
                      to_char(decided_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS decided_at
               FROM wallet_requests WHERE agent = $1 AND scope = $2 AND payload_hash = $3
               ORDER BY id DESC LIMIT 1"#,
            agent,
            scope.to_string(),
            hash
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(r.map(|r| request_row!(r)))
    }

    pub async fn wallet_request_get(&self, id: i64) -> Result<Option<WalletRequestRow>, StoreError> {
        let r = sqlx::query!(
            r#"SELECT id, agent, scope, card_id, chain, kind, payload, payload_hash, send, reason, origin,
                      decoded, status, result, error, grant_id, decided_by,
                      to_char(created_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
                      to_char(decided_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS decided_at
               FROM wallet_requests WHERE id = $1"#,
            id
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(r.map(|r| request_row!(r)))
    }

    /// Pending first, then newest.
    pub async fn wallet_request_list(
        &self,
        status: Option<RequestStatus>,
        limit: i64,
    ) -> Result<Vec<WalletRequestRow>, StoreError> {
        let rows = sqlx::query!(
            r#"SELECT id, agent, scope, card_id, chain, kind, payload, payload_hash, send, reason, origin,
                      decoded, status, result, error, grant_id, decided_by,
                      to_char(created_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
                      to_char(decided_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS decided_at
               FROM wallet_requests WHERE ($1::TEXT IS NULL OR status = $1)
               ORDER BY (status = 'pending') DESC, id DESC LIMIT $2"#,
            status.map(|s| s.as_str()),
            limit
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|r| request_row!(r)).collect())
    }

    /// Owner's answer: moves a *pending* request to `status`. False when it
    /// was not pending any more (answered twice, expired).
    pub async fn wallet_request_decide(
        &self,
        id: i64,
        status: RequestStatus,
        by: &str,
        grant_id: Option<i64>,
    ) -> Result<bool, StoreError> {
        let r = sqlx::query!(
            r#"UPDATE wallet_requests SET status = $2, decided_by = $3, grant_id = $4, decided_at = now()
               WHERE id = $1 AND status = 'pending'"#,
            id,
            status.as_str(),
            by,
            grant_id
        )
        .execute(&self.pool)
        .await?;
        Ok(r.rows_affected() > 0)
    }

    /// Signed or failed: keep the output for retries.
    pub async fn wallet_request_finish(
        &self,
        id: i64,
        status: RequestStatus,
        result: Option<&str>,
        error: Option<&str>,
        grant_id: Option<i64>,
    ) -> Result<(), StoreError> {
        sqlx::query!(
            r#"UPDATE wallet_requests
               SET status = $2, result = $3, error = $4, grant_id = COALESCE($5, grant_id),
                   decided_at = COALESCE(decided_at, now())
               WHERE id = $1"#,
            id,
            status.as_str(),
            result,
            error,
            grant_id
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Pending requests older than `hours` become expired; returns how many.
    pub async fn wallet_request_expire(&self, hours: i64) -> Result<u64, StoreError> {
        let r = sqlx::query!(
            r#"UPDATE wallet_requests SET status = 'expired', decided_at = now()
               WHERE status = 'pending' AND created_at < now() - make_interval(hours => $1::INT)"#,
            i32::try_from(hours).unwrap_or(i32::MAX)
        )
        .execute(&self.pool)
        .await?;
        Ok(r.rows_affected())
    }

    // ── grants ──

    pub async fn wallet_grant_insert(
        &self,
        agent: &str,
        scope: &Scope,
        chain: &str,
        limits: &GrantLimits,
        request_id: Option<i64>,
        by: &str,
    ) -> Result<i64, StoreError> {
        let r = sqlx::query!(
            r#"INSERT INTO wallet_grants (agent, scope, card_id, chain, limits, request_id, created_by)
               VALUES ($1, $2, (SELECT id FROM task_cards WHERE id = $3), $4, $5, $6, $7)
               RETURNING id AS "id!""#,
            agent,
            scope.to_string(),
            scope.card_id(),
            chain,
            serde_json::to_string(limits).unwrap_or_default(),
            request_id,
            by
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(r.id)
    }

    /// Newest first.
    pub async fn wallet_grant_list(&self, limit: i64) -> Result<Vec<WalletGrantRow>, StoreError> {
        let rows = sqlx::query!(
            r#"SELECT id, agent, scope, card_id, chain, limits, uses, revoked, request_id, created_by,
                      to_char(created_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
                      to_char(revoked_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS revoked_at
               FROM wallet_grants ORDER BY revoked, id DESC LIMIT $1"#,
            limit
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|r| grant_row!(r)).collect())
    }

    /// Unrevoked grants of this agent + scope + chain, newest first.
    pub async fn wallet_grants_for(
        &self,
        agent: &str,
        scope: &Scope,
        chain: &str,
    ) -> Result<Vec<WalletGrantRow>, StoreError> {
        let rows = sqlx::query!(
            r#"SELECT id, agent, scope, card_id, chain, limits, uses, revoked, request_id, created_by,
                      to_char(created_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
                      to_char(revoked_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS revoked_at
               FROM wallet_grants
               WHERE agent = $1 AND scope = $2 AND chain = $3 AND NOT revoked ORDER BY id DESC"#,
            agent,
            scope.to_string(),
            chain
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|r| grant_row!(r)).collect())
    }

    pub async fn wallet_grant_revoke(&self, id: i64) -> Result<bool, StoreError> {
        let r = sqlx::query!(
            "UPDATE wallet_grants SET revoked = TRUE, revoked_at = now() WHERE id = $1 AND NOT revoked",
            id
        )
        .execute(&self.pool)
        .await?;
        Ok(r.rows_affected() > 0)
    }

    pub async fn wallet_grant_use(&self, id: i64) -> Result<(), StoreError> {
        sqlx::query!("UPDATE wallet_grants SET uses = uses + 1 WHERE id = $1", id).execute(&self.pool).await?;
        Ok(())
    }

    /// Native amounts signed under a grant in the last 24 h.
    pub async fn wallet_grant_spent_today(&self, grant_id: i64) -> Result<u128, StoreError> {
        let rows = sqlx::query!(
            r#"SELECT native FROM wallet_signatures
               WHERE grant_id = $1 AND created_at > now() - interval '24 hours'"#,
            grant_id
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.iter().filter_map(|r| r.native.parse::<u128>().ok()).fold(0u128, u128::saturating_add))
    }

    // ── signatures ──

    pub async fn wallet_signature_insert(&self, s: &NewSignature<'_>) -> Result<i64, StoreError> {
        let r = sqlx::query!(
            r#"INSERT INTO wallet_signatures
                 (request_id, grant_id, agent, scope, card_id, chain, kind, native, summary, tx_ref)
               VALUES ($1, $2, $3, $4, (SELECT id FROM task_cards WHERE id = $5), $6, $7, $8, $9, $10)
               RETURNING id AS "id!""#,
            s.request.id,
            s.grant_id,
            s.request.agent,
            s.request.scope,
            s.request.card_id,
            s.request.chain,
            s.request.kind,
            s.request.decoded.native.to_string(),
            s.request.decoded.summary,
            s.tx_ref
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(r.id)
    }

    /// Newest first; `card_id` narrows to one task.
    pub async fn wallet_signature_list(
        &self,
        card_id: Option<i64>,
        limit: i64,
    ) -> Result<Vec<WalletSignatureRow>, StoreError> {
        Ok(sqlx::query_as!(
            WalletSignatureRow,
            r#"SELECT id, request_id, grant_id, agent, scope, card_id, chain, kind, native, summary, tx_ref,
                      to_char(created_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!"
               FROM wallet_signatures WHERE ($1::BIGINT IS NULL OR card_id = $1)
               ORDER BY id DESC LIMIT $2"#,
            card_id,
            limit
        )
        .fetch_all(&self.pool)
        .await?)
    }
}
