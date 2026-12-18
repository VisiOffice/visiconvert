//! Carrier-hosted voice fallbacks: forwards VisiConvert created at the carrier, and which
//! tracking number uses which. Only forwards recorded here are changed or deleted.
use crate::{Result, Store};
use sqlx::{PgPool, Row, postgres::PgRow};
use uuid::Uuid;

/// A forward is kept this long after it was last picked, even if no number uses it yet,
/// so a number being configured right now cannot lose its forward to cleanup.
const GRACE: &str = "1 hour";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Forward {
    pub id: Uuid,
    pub workspace: Uuid,
    pub provider: String,
    pub account: String,
    pub destination: String,
    pub carrier_sid: Option<String>,
    pub url: Option<String>,
    pub deleted: bool,
}

impl Forward {
    /// The carrier-side name. It carries the record ID so an interrupted creation can
    /// be found again instead of creating a duplicate.
    pub fn name(&self) -> String {
        name(self.id)
    }
}
pub fn name(id: Uuid) -> String {
    format!("VisiConvert fallback {id}")
}

fn forward(r: &PgRow) -> Forward {
    Forward {
        id: r.get("id"),
        workspace: r.get("workspace_id"),
        provider: r.get("provider"),
        account: r.get("account"),
        destination: r.get("destination"),
        carrier_sid: r.get("carrier_sid"),
        url: r.get("url"),
        deleted: r
            .get::<Option<chrono::DateTime<chrono::Utc>>, _>("deleted_at")
            .is_some(),
    }
}

/// A live tracking number that may need a fallback, across all workspaces.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub id: Uuid,
    pub workspace: Uuid,
    pub provider: String,
    pub phone_number: String,
    pub destination: String,
    pub carrier_sid: Option<String>,
    pub fallback_id: Option<Uuid>,
}

/// Every live, non-demo number, optionally in one workspace. Numbers whose carrier
/// release has started are left out: they are about to disappear.
pub async fn candidates(pool: &PgPool, workspace: Option<Uuid>) -> Result<Vec<Candidate>> {
    let rows = sqlx::query("SELECT id,workspace_id,provider,phone_number,destination,carrier_sid,fallback_id FROM tracking_numbers WHERE released_at IS NULL AND release_started_at IS NULL AND NOT is_demo AND ($1::uuid IS NULL OR workspace_id=$1) ORDER BY workspace_id,phone_number")
        .bind(workspace).fetch_all(pool).await?;
    Ok(rows
        .iter()
        .map(|r| Candidate {
            id: r.get("id"),
            workspace: r.get("workspace_id"),
            provider: r.get("provider"),
            phone_number: r.get("phone_number"),
            destination: r.get("destination"),
            carrier_sid: r.get("carrier_sid"),
            fallback_id: r.get("fallback_id"),
        })
        .collect())
}

/// Workspaces holding forwards that may need cleanup.
pub async fn workspaces_with_forwards(pool: &PgPool, workspace: Option<Uuid>) -> Result<Vec<Uuid>> {
    Ok(sqlx::query_scalar("SELECT DISTINCT workspace_id FROM carrier_fallbacks WHERE carrier_deleted_at IS NULL AND ($1::uuid IS NULL OR workspace_id=$1) ORDER BY workspace_id")
        .bind(workspace).fetch_all(pool).await?)
}

impl Store {
    /// The live forward for a destination, without changing anything.
    pub async fn live_forward(
        &self,
        provider: &str,
        account: &str,
        destination: &str,
    ) -> Result<Option<Forward>> {
        let row = sqlx::query("SELECT * FROM carrier_fallbacks WHERE workspace_id=$1 AND provider=$2 AND account=$3 AND destination=$4 AND deleted_at IS NULL")
            .bind(self.workspace).bind(provider).bind(account).bind(destination)
            .fetch_optional(&self.pool).await?;
        Ok(row.as_ref().map(forward))
    }

    /// Returns the live forward for a destination, recording a new intent if there is
    /// none. Picking a forward protects it from cleanup for the grace period.
    pub async fn claim_forward(
        &self,
        provider: &str,
        account: &str,
        destination: &str,
    ) -> Result<Forward> {
        convert_domain::us_number(destination)?;
        let row = sqlx::query("INSERT INTO carrier_fallbacks(id,workspace_id,provider,account,destination) VALUES($1,$2,$3,$4,$5) ON CONFLICT (workspace_id,provider,account,destination) WHERE deleted_at IS NULL DO UPDATE SET last_used_at=now() RETURNING *")
            .bind(Uuid::new_v4()).bind(self.workspace).bind(provider).bind(account).bind(destination)
            .fetch_one(&self.pool).await?;
        Ok(forward(&row))
    }

    /// Records the carrier's identifier for a forward. False if another writer already
    /// recorded a different one; the caller must then delete the forward it created.
    pub async fn record_forward(&self, id: Uuid, sid: &str, url: &str) -> Result<bool> {
        let result = sqlx::query("UPDATE carrier_fallbacks SET carrier_sid=$3,url=$4 WHERE workspace_id=$1 AND id=$2 AND (carrier_sid IS NULL OR (carrier_sid=$3 AND url=$4))")
            .bind(self.workspace).bind(id).bind(sid).bind(url).execute(&self.pool).await?;
        Ok(result.rows_affected() == 1)
    }

    pub async fn forward(&self, id: Uuid) -> Result<Option<Forward>> {
        let row = sqlx::query("SELECT * FROM carrier_fallbacks WHERE workspace_id=$1 AND id=$2")
            .bind(self.workspace)
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.as_ref().map(forward))
    }

    /// Whether a URL found on a carrier number is a forward VisiConvert created in this
    /// carrier account (live or already retired). Anything else belongs to someone else.
    pub async fn forward_by_url(
        &self,
        provider: &str,
        account: &str,
        url: &str,
    ) -> Result<Option<Forward>> {
        let row = sqlx::query("SELECT * FROM carrier_fallbacks WHERE provider=$1 AND account=$2 AND url=$3 ORDER BY deleted_at NULLS FIRST LIMIT 1")
            .bind(provider).bind(account).bind(url).fetch_optional(&self.pool).await?;
        Ok(row.as_ref().map(forward))
    }

    /// The carrier confirmed the number now falls back to this forward.
    pub async fn set_number_fallback(&self, number: Uuid, forward: Uuid) -> Result<()> {
        sqlx::query("UPDATE tracking_numbers SET fallback_id=$3,fallback_set_at=now(),fallback_custom=false WHERE workspace_id=$1 AND id=$2")
            .bind(self.workspace).bind(number).bind(forward).execute(&self.pool).await?;
        Ok(())
    }

    /// The carrier number has a fallback VisiConvert did not create. It is left alone.
    pub async fn set_number_fallback_custom(&self, number: Uuid) -> Result<()> {
        sqlx::query("UPDATE tracking_numbers SET fallback_id=NULL,fallback_set_at=NULL,fallback_custom=true WHERE workspace_id=$1 AND id=$2")
            .bind(self.workspace).bind(number).execute(&self.pool).await?;
        Ok(())
    }

    /// The carrier number has no fallback (for example, someone removed it).
    pub async fn clear_number_fallback(&self, number: Uuid) -> Result<()> {
        sqlx::query("UPDATE tracking_numbers SET fallback_id=NULL,fallback_set_at=NULL,fallback_custom=false WHERE workspace_id=$1 AND id=$2")
            .bind(self.workspace).bind(number).execute(&self.pool).await?;
        Ok(())
    }

    /// Forwards no live number uses and that were not picked recently. Read-only.
    pub async fn unused_forwards(&self) -> Result<Vec<Forward>> {
        let rows = sqlx::query("SELECT * FROM carrier_fallbacks f WHERE workspace_id=$1 AND carrier_deleted_at IS NULL AND (deleted_at IS NOT NULL OR (last_used_at < now()-$2::interval AND NOT EXISTS(SELECT 1 FROM tracking_numbers n WHERE n.workspace_id=f.workspace_id AND n.fallback_id=f.id AND n.released_at IS NULL))) ORDER BY created_at,id")
            .bind(self.workspace).bind(GRACE).fetch_all(&self.pool).await?;
        Ok(rows.iter().map(forward).collect())
    }

    /// Retires unused forwards so they are never reused, and returns every retired
    /// forward whose carrier deletion is still outstanding.
    pub async fn retire_unused_forwards(&self) -> Result<Vec<Forward>> {
        sqlx::query("UPDATE carrier_fallbacks f SET deleted_at=now() WHERE workspace_id=$1 AND deleted_at IS NULL AND last_used_at < now()-$2::interval AND NOT EXISTS(SELECT 1 FROM tracking_numbers n WHERE n.workspace_id=f.workspace_id AND n.fallback_id=f.id AND n.released_at IS NULL)")
            .bind(self.workspace).bind(GRACE).execute(&self.pool).await?;
        let rows = sqlx::query("SELECT * FROM carrier_fallbacks WHERE workspace_id=$1 AND deleted_at IS NOT NULL AND carrier_deleted_at IS NULL ORDER BY created_at,id")
            .bind(self.workspace).fetch_all(&self.pool).await?;
        Ok(rows.iter().map(forward).collect())
    }

    pub async fn confirm_forward_deleted(&self, id: Uuid) -> Result<()> {
        sqlx::query("UPDATE carrier_fallbacks SET carrier_deleted_at=now() WHERE workspace_id=$1 AND id=$2 AND deleted_at IS NOT NULL")
            .bind(self.workspace).bind(id).execute(&self.pool).await?;
        Ok(())
    }
}
