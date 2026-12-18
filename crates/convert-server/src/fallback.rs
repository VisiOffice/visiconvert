//! Carrier voice fallback: when VisiConvert is unreachable, the carrier fetches the
//! number's VoiceFallbackUrl instead, which points at a carrier-hosted forward to the
//! destination (a SignalWire cXML Script / LaML Bin, or a Twilio Studio Flow). Nothing
//! here depends on a VisiConvert host at call time.
//!
//! Rules: only numbers whose carrier voice URL points at this workspace's VisiConvert
//! webhook are touched; only the fallback URL is written, never the voice URL; a
//! fallback URL VisiConvert did not create is left alone; only forwards recorded in
//! `carrier_fallbacks` are ever deleted.
use super::*;
use convert_adapters::twilio_api::{Forward, Routing};
use convert_store::fallback::{self as records, Candidate};

pub enum Carrier {
    SignalWire {
        space: String,
        project: String,
        token: String,
    },
    Twilio {
        account: String,
        token: String,
    },
}

/// A workspace's carrier connection for one provider, and the voice URL that means a
/// number is routed through VisiConvert.
pub struct Connection {
    pub carrier: Carrier,
    pub voice_url: String,
}

impl Carrier {
    fn provider(&self) -> &'static str {
        match self {
            Carrier::SignalWire { .. } => "signalwire",
            Carrier::Twilio { .. } => "twilio",
        }
    }
    fn account(&self) -> &str {
        match self {
            Carrier::SignalWire { project, .. } => project,
            Carrier::Twilio { account, .. } => account,
        }
    }
    async fn routing(&self, a: &App, phone: &str) -> anyhow::Result<Option<Routing>> {
        Ok(match self {
            Carrier::SignalWire {
                space,
                project,
                token,
            } => {
                a.signalwire_client
                    .routing(space, project, token, phone)
                    .await?
            }
            Carrier::Twilio { account, token } => {
                a.twilio_client.routing(account, token, phone).await?
            }
        })
    }
    async fn set_fallback(&self, a: &App, sid: &str, url: &str) -> anyhow::Result<()> {
        match self {
            Carrier::SignalWire {
                space,
                project,
                token,
            } => {
                a.signalwire_client
                    .set_voice_fallback(space, project, token, sid, url)
                    .await?
            }
            Carrier::Twilio { account, token } => {
                a.twilio_client
                    .set_voice_fallback(account, token, sid, url)
                    .await?
            }
        }
        Ok(())
    }
    async fn create(&self, a: &App, name: &str, destination: &str) -> anyhow::Result<Forward> {
        Ok(match self {
            Carrier::SignalWire {
                space,
                project,
                token,
            } => {
                a.signalwire_client
                    .create_forward(space, project, token, name, destination)
                    .await?
            }
            Carrier::Twilio { account, token } => {
                a.twilio_client
                    .create_forward(account, token, name, destination)
                    .await?
            }
        })
    }
    async fn find(&self, a: &App, name: &str) -> anyhow::Result<Option<Forward>> {
        Ok(match self {
            Carrier::SignalWire {
                space,
                project,
                token,
            } => {
                a.signalwire_client
                    .find_forward(space, project, token, name)
                    .await?
            }
            Carrier::Twilio { account, token } => {
                a.twilio_client.find_forward(account, token, name).await?
            }
        })
    }
    async fn delete(&self, a: &App, sid: &str) -> anyhow::Result<()> {
        match self {
            Carrier::SignalWire {
                space,
                project,
                token,
            } => {
                a.signalwire_client
                    .delete_forward(space, project, token, sid)
                    .await?
            }
            Carrier::Twilio { account, token } => {
                a.twilio_client.delete_forward(account, token, sid).await?
            }
        }
        Ok(())
    }
}

/// The workspace's connection for a provider, if it has usable credentials.
pub async fn connection(a: &App, store: &Store, provider: &str) -> Option<Connection> {
    match provider {
        "signalwire" => {
            let (c, token) = signalwire::credentials(a, store).await.ok()?;
            Some(Connection {
                voice_url: format!("{}/voice", signalwire::webhook_prefix(a, store.workspace)),
                carrier: Carrier::SignalWire {
                    space: c.space_host,
                    project: c.project_id.to_string(),
                    token,
                },
            })
        }
        "twilio" => {
            if let Some(c) = store.twilio_connection().await.ok()? {
                let token = connections::decrypt(a, store, &c).ok()?;
                return Some(Connection {
                    voice_url: format!(
                        "{}/webhooks/twilio/workspaces/{}/voice",
                        a.public_url, store.workspace
                    ),
                    carrier: Carrier::Twilio {
                        account: c.account_sid,
                        token,
                    },
                });
            }
            // Legacy single-workspace installations keep Twilio credentials in the environment.
            match (&a.twilio_account, &a.twilio_token) {
                (Some(account), Some(token)) if store.workspace == a.store.workspace => {
                    Some(Connection {
                        voice_url: format!("{}/webhooks/twilio/voice", a.public_url),
                        carrier: Carrier::Twilio {
                            account: account.clone(),
                            token: token.clone(),
                        },
                    })
                }
                _ => None,
            }
        }
        _ => None,
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Plan {
    /// The carrier voice URL is not this workspace's VisiConvert webhook (or a TwiML App
    /// or trunk overrides it). VisiConvert is not in the call path: leave it alone.
    NotRouted,
    /// The number has a fallback URL VisiConvert did not create: leave it alone.
    Custom,
    UpToDate,
    Set,
}

/// What to do with one number. `desired` is the forward URL for its destination, if one
/// exists yet; `ours` says whether its current fallback URL is one VisiConvert created.
pub fn plan(routing: &Routing, voice_url: &str, desired: Option<&str>, ours: bool) -> Plan {
    let trim = |s: &str| s.trim().trim_end_matches('/').to_string();
    if routing.overridden || trim(&routing.voice_url) != trim(voice_url) {
        Plan::NotRouted
    } else if !routing.voice_fallback_url.is_empty() && !ours {
        Plan::Custom
    } else if desired.is_some_and(|d| d == routing.voice_fallback_url) {
        Plan::UpToDate
    } else {
        Plan::Set
    }
}

/// The recorded forward to a destination, created at the carrier if needed. A forward
/// whose creation was interrupted is found again by its name, never duplicated.
pub async fn ensure_forward(
    a: &App,
    store: &Store,
    carrier: &Carrier,
    destination: &str,
) -> anyhow::Result<records::Forward> {
    let forward = store
        .claim_forward(carrier.provider(), carrier.account(), destination)
        .await?;
    if forward.url.is_some() {
        return Ok(forward);
    }
    let name = forward.name();
    let found = carrier.find(a, &name).await?;
    let created = match &found {
        Some(f) => f.clone(),
        None => carrier.create(a, &name, destination).await?,
    };
    if !store
        .record_forward(forward.id, &created.sid, &created.url)
        .await?
    {
        // Another writer recorded its own forward first. Remove the one we just made.
        if found.is_none() {
            carrier.delete(a, &created.sid).await?;
        }
    }
    store
        .forward(forward.id)
        .await?
        .filter(|f| f.url.is_some())
        .ok_or_else(|| anyhow::anyhow!("Fallback forward was not recorded"))
}

/// Applies or previews the fallback for one number. Returns a description of the
/// change and whether it is (or would be) a carrier change.
pub async fn sync_number(
    a: &App,
    store: &Store,
    c: &Connection,
    n: &Candidate,
    apply: bool,
) -> anyhow::Result<(String, bool)> {
    let carrier = &c.carrier;
    let Some(routing) = carrier.routing(a, &n.phone_number).await? else {
        return Ok((
            "skip: number not found in the carrier account".into(),
            false,
        ));
    };
    let current = routing.voice_fallback_url.clone();
    let ours = current.is_empty()
        || store
            .forward_by_url(carrier.provider(), carrier.account(), &current)
            .await?
            .is_some();
    let existing = store
        .live_forward(carrier.provider(), carrier.account(), &n.destination)
        .await?;
    let desired = existing.as_ref().and_then(|f| f.url.as_deref());
    match plan(&routing, &c.voice_url, desired, ours) {
        Plan::NotRouted => Ok((
            "skip: carrier voice URL does not point at VisiConvert".into(),
            false,
        )),
        Plan::Custom => {
            if apply {
                store.set_number_fallback_custom(n.id).await?;
            }
            Ok((
                "skip: keeps its own fallback URL (not created by VisiConvert)".into(),
                false,
            ))
        }
        Plan::UpToDate => {
            if apply && let Some(f) = &existing {
                store.set_number_fallback(n.id, f.id).await?;
            }
            Ok(("up to date".into(), false))
        }
        Plan::Set => {
            let what = match (desired, current.is_empty()) {
                (None, true) => "create forward and set fallback",
                (None, false) => "create forward and replace earlier VisiConvert fallback",
                (Some(_), true) => "set fallback to existing forward",
                (Some(_), false) => "replace earlier VisiConvert fallback with existing forward",
            };
            if apply {
                let forward = ensure_forward(a, store, carrier, &n.destination).await?;
                let url = forward.url.as_deref().unwrap_or_default();
                if url != current {
                    carrier.set_fallback(a, &routing.sid, url).await?;
                }
                store.set_number_fallback(n.id, forward.id).await?;
            }
            Ok((what.into(), true))
        }
    }
}

/// Deletes forwards no live number uses any more (after an hour's grace). With
/// `apply` false, only lists them.
pub async fn cleanup(a: &App, store: &Store, apply: bool) -> anyhow::Result<Vec<String>> {
    let forwards = if apply {
        store.retire_unused_forwards().await?
    } else {
        store.unused_forwards().await?
    };
    let mut lines = Vec::new();
    for f in forwards {
        let label = format!(
            "{} {} forward {} to {}",
            store.workspace,
            f.provider,
            f.carrier_sid.as_deref().unwrap_or("(unconfirmed)"),
            f.destination
        );
        let Some(c) = connection(a, store, &f.provider)
            .await
            .filter(|c| c.carrier.account() == f.account)
        else {
            lines.push(format!(
                "{label}: skip delete, no connection to that carrier account"
            ));
            continue;
        };
        if !apply {
            lines.push(format!("{label}: delete (no number uses it)"));
            continue;
        }
        let result: anyhow::Result<()> = async {
            let sid = match f.carrier_sid.clone() {
                Some(sid) => Some(sid),
                None => c.carrier.find(a, &f.name()).await?.map(|x| x.sid),
            };
            if let Some(sid) = sid {
                c.carrier.delete(a, &sid).await?;
            }
            store.confirm_forward_deleted(f.id).await?;
            Ok(())
        }
        .await;
        match result {
            Ok(()) => lines.push(format!("{label}: deleted")),
            Err(error) => lines.push(format!("{label}: error, will retry: {error}")),
        }
    }
    Ok(lines)
}

/// Forward for a number about to be bought, so it is set in the purchase request
/// itself. Best effort: the purchase proceeds without a fallback if this fails.
pub async fn purchase_forward(
    a: &App,
    store: &Store,
    c: &convert_store::signalwire::SignalWireConnection,
    token: &str,
    destination: &str,
) -> anyhow::Result<records::Forward> {
    let carrier = Carrier::SignalWire {
        space: c.space_host.clone(),
        project: c.project_id.to_string(),
        token: token.to_string(),
    };
    ensure_forward(a, store, &carrier, destination).await
}

/// The operator backfill. Never runs on its own: only the explicit
/// `backfill-carrier-fallback` command calls it.
pub async fn backfill(
    a: &App,
    workspace: Option<Uuid>,
    apply: bool,
    out: &mut impl std::io::Write,
) -> anyhow::Result<Value> {
    let (mut changes, mut unchanged, mut errors) = (0, 0, 0);
    let numbers = records::candidates(&a.store.pool, workspace).await?;
    let mut connections: std::collections::HashMap<(Uuid, String), Option<Connection>> =
        Default::default();
    for n in &numbers {
        let store = Store {
            pool: a.store.pool.clone(),
            workspace: n.workspace,
        };
        let key = (n.workspace, n.provider.clone());
        if !connections.contains_key(&key) {
            connections.insert(key.clone(), connection(a, &store, &n.provider).await);
        }
        let label = format!(
            "{} {} {} -> {}",
            n.workspace, n.provider, n.phone_number, n.destination
        );
        let Some(c) = connections[&key].as_ref() else {
            unchanged += 1;
            writeln!(out, "{label}: skip: no usable carrier connection")?;
            continue;
        };
        match sync_number(a, &store, c, n, apply).await {
            Ok((action, change)) => {
                if change {
                    changes += 1;
                } else {
                    unchanged += 1;
                }
                writeln!(out, "{label}: {action}")?;
            }
            Err(error) => {
                errors += 1;
                writeln!(out, "{label}: error: {error}")?;
            }
        }
    }
    let mut deletions = 0;
    for w in records::workspaces_with_forwards(&a.store.pool, workspace).await? {
        let store = Store {
            pool: a.store.pool.clone(),
            workspace: w,
        };
        for line in cleanup(a, &store, apply).await? {
            deletions += 1;
            writeln!(out, "{line}")?;
        }
    }
    let mut summary = json!({
        "dry_run": !apply,
        "numbers": numbers.len(),
        "unchanged_or_skipped": unchanged,
        "errors": errors,
        "forward_cleanup": deletions,
    });
    summary[if apply { "changed" } else { "would_change" }] = json!(changes);
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn routing(voice: &str, fallback: &str) -> Routing {
        Routing {
            sid: "00000000-0000-4000-8000-000000000009".into(),
            phone_number: "+12025550142".into(),
            voice_url: voice.into(),
            voice_fallback_url: fallback.into(),
            overridden: false,
        }
    }
    const VOICE: &str = "https://engine.test/webhooks/signalwire/workspaces/w/voice";
    const BIN: &str = "https://space.signalwire.com/laml-bins/b";

    #[test]
    fn plans_only_change_numbers_routed_through_visiconvert() {
        assert_eq!(
            plan(
                &routing("https://elsewhere.test/voice", ""),
                VOICE,
                Some(BIN),
                true
            ),
            Plan::NotRouted
        );
        let mut app = routing(VOICE, "");
        app.overridden = true;
        assert_eq!(plan(&app, VOICE, None, true), Plan::NotRouted);
        assert_eq!(
            plan(&routing(&format!("{VOICE}/"), ""), VOICE, None, true),
            Plan::Set
        );
    }

    #[test]
    fn plans_never_replace_someone_elses_fallback() {
        assert_eq!(
            plan(
                &routing(VOICE, "https://customer.test/backup"),
                VOICE,
                Some(BIN),
                false
            ),
            Plan::Custom
        );
        assert_eq!(
            plan(&routing(VOICE, BIN), VOICE, Some(BIN), true),
            Plan::UpToDate
        );
        // Our earlier forward (destination changed) is replaced.
        assert_eq!(
            plan(
                &routing(VOICE, "https://space.signalwire.com/laml-bins/old"),
                VOICE,
                Some(BIN),
                true
            ),
            Plan::Set
        );
        assert_eq!(plan(&routing(VOICE, ""), VOICE, None, true), Plan::Set);
    }
}
