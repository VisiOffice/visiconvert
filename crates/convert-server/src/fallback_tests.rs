use super::connection_tests::{api, bearer};
use super::signalwire_tests::{PROJECT, SIGNING, TOKEN};
use super::*;
use axum::{extract::OriginalUri, http::Method};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

const SPACE: &str = "fixture.signalwire.com";
// Fictional identifiers, split so they never look like real credentials.
const TW_ACCOUNT: &str = concat!("AC", "7777777777777777", "7777777777777777");
const TW_TOKEN: &str = concat!("cccccccccccccccc", "cccccccccccccccc");
const CUSTOMER_BIN: &str = "00000000-0000-4000-8000-0000000000cb";

static SW_NUMBERS: Mutex<Vec<Value>> = Mutex::new(Vec::new());
static SW_BINS: Mutex<Vec<Value>> = Mutex::new(Vec::new());
static TW_NUMBERS: Mutex<Vec<Value>> = Mutex::new(Vec::new());
static TW_FLOWS: Mutex<Vec<Value>> = Mutex::new(Vec::new());
/// Every carrier request: (method, path, form body).
static LOG: Mutex<Vec<(String, String, String)>> = Mutex::new(Vec::new());
static BAD_BIN_URL: AtomicBool = AtomicBool::new(false);

fn form(body: &str) -> std::collections::HashMap<String, String> {
    url::form_urlencoded::parse(body.as_bytes())
        .into_owned()
        .collect()
}
fn query(uri: &axum::http::Uri, key: &str) -> Option<String> {
    url::form_urlencoded::parse(uri.query().unwrap_or("").as_bytes())
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}

async fn mock_carrier(
    method: Method,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let auth = headers
        .get("authorization")
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    let sw_auth = format!("Basic {}", STANDARD.encode(format!("{PROJECT}:{TOKEN}")));
    let tw_auth = format!(
        "Basic {}",
        STANDARD.encode(format!("{TW_ACCOUNT}:{TW_TOKEN}"))
    );
    let body = String::from_utf8(body.to_vec()).unwrap();
    let path = uri.path().to_string();
    LOG.lock()
        .unwrap()
        .push((method.to_string(), path.clone(), body.clone()));
    let fields = form(&body);
    let sw = format!("/api/laml/2010-04-01/Accounts/{PROJECT}");
    let tw = format!("/2010-04-01/Accounts/{TW_ACCOUNT}");
    if let Some(rest) = path.strip_prefix(&sw) {
        if auth != sw_auth {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        return match (method.as_str(), rest) {
            ("GET", "/IncomingPhoneNumbers") => {
                let phone = query(&uri, "PhoneNumber");
                let rows: Vec<Value> = SW_NUMBERS
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|n| phone.as_ref().is_none_or(|p| n["phone_number"] == *p))
                    .cloned()
                    .collect();
                Json(json!({"incoming_phone_numbers": rows, "next_page_uri": null})).into_response()
            }
            ("POST", "/IncomingPhoneNumbers") => {
                let n = json!({"sid": Uuid::new_v4(), "account_sid": PROJECT, "phone_number": fields["PhoneNumber"],
                    "friendly_name": fields["FriendlyName"], "voice_url": fields["VoiceUrl"],
                    "voice_fallback_url": fields.get("VoiceFallbackUrl"), "capabilities": {"voice": true}});
                SW_NUMBERS.lock().unwrap().push(n.clone());
                (StatusCode::CREATED, Json(n)).into_response()
            }
            ("POST", p) if p.starts_with("/IncomingPhoneNumbers/") => {
                let sid = p.trim_start_matches("/IncomingPhoneNumbers/");
                let mut numbers = SW_NUMBERS.lock().unwrap();
                let Some(n) = numbers.iter_mut().find(|n| n["sid"] == sid) else {
                    return StatusCode::NOT_FOUND.into_response();
                };
                assert!(
                    !fields.contains_key("VoiceUrl"),
                    "voice URL is never changed"
                );
                n["voice_fallback_url"] = json!(fields["VoiceFallbackUrl"]);
                assert_eq!(fields["VoiceFallbackMethod"], "POST");
                Json(n.clone()).into_response()
            }
            ("DELETE", p) if p.starts_with("/IncomingPhoneNumbers/") => {
                let sid = p.trim_start_matches("/IncomingPhoneNumbers/");
                SW_NUMBERS.lock().unwrap().retain(|n| n["sid"] != sid);
                StatusCode::NO_CONTENT.into_response()
            }
            ("POST", "/LamlBins") => {
                assert!(fields["Contents"].contains("timeout=\"25\""));
                let sid = Uuid::new_v4();
                let url = if BAD_BIN_URL.load(Ordering::SeqCst) {
                    "http://evil.test/bin".to_string()
                } else {
                    format!("https://{SPACE}/laml-bins/{sid}")
                };
                let bin = json!({"sid": sid, "account_sid": PROJECT, "name": fields["Name"],
                    "contents": fields["Contents"], "request_url": url});
                SW_BINS.lock().unwrap().push(bin.clone());
                (StatusCode::CREATED, Json(bin)).into_response()
            }
            ("GET", "/LamlBins") => {
                let name = query(&uri, "Name");
                let rows: Vec<Value> = SW_BINS
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|b| name.as_ref().is_none_or(|n| b["name"] == *n))
                    .cloned()
                    .collect();
                Json(json!({"laml_bins": rows, "next_page_uri": null})).into_response()
            }
            ("DELETE", p) if p.starts_with("/LamlBins/") => {
                let sid = p.trim_start_matches("/LamlBins/");
                SW_BINS.lock().unwrap().retain(|b| b["sid"] != sid);
                StatusCode::NO_CONTENT.into_response()
            }
            _ => StatusCode::NOT_FOUND.into_response(),
        };
    }
    if auth != tw_auth {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if let Some(rest) = path.strip_prefix(&tw) {
        return match (method.as_str(), rest) {
            ("GET", "/IncomingPhoneNumbers.json") => {
                let phone = query(&uri, "PhoneNumber");
                let rows: Vec<Value> = TW_NUMBERS
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|n| phone.as_ref().is_none_or(|p| n["phone_number"] == *p))
                    .cloned()
                    .collect();
                Json(json!({"incoming_phone_numbers": rows, "next_page_uri": null})).into_response()
            }
            ("POST", p) if p.starts_with("/IncomingPhoneNumbers/") => {
                let sid = p
                    .trim_start_matches("/IncomingPhoneNumbers/")
                    .trim_end_matches(".json");
                let mut numbers = TW_NUMBERS.lock().unwrap();
                let Some(n) = numbers.iter_mut().find(|n| n["sid"] == sid) else {
                    return StatusCode::NOT_FOUND.into_response();
                };
                assert!(
                    !fields.contains_key("VoiceUrl"),
                    "voice URL is never changed"
                );
                n["voice_fallback_url"] = json!(fields["VoiceFallbackUrl"]);
                Json(n.clone()).into_response()
            }
            _ => StatusCode::NOT_FOUND.into_response(),
        };
    }
    match (method.as_str(), path.as_str()) {
        ("POST", "/v2/Flows") => {
            assert_eq!(fields["Status"], "published");
            let definition: Value = serde_json::from_str(&fields["Definition"]).unwrap();
            assert_eq!(definition["states"][1]["properties"]["timeout"], 25);
            let sid = format!("FW{}", Uuid::new_v4().simple());
            let flow = json!({"sid": sid, "account_sid": TW_ACCOUNT, "friendly_name": fields["FriendlyName"],
                "webhook_url": format!("https://webhooks.twilio.com/v1/Accounts/{TW_ACCOUNT}/Flows/{sid}")});
            TW_FLOWS.lock().unwrap().push(flow.clone());
            (StatusCode::CREATED, Json(flow)).into_response()
        }
        ("GET", "/v2/Flows") => Json(
            json!({"flows": TW_FLOWS.lock().unwrap().clone(), "meta": {"next_page_url": null}}),
        )
        .into_response(),
        ("DELETE", p) if p.starts_with("/v2/Flows/") => {
            let sid = p.trim_start_matches("/v2/Flows/");
            TW_FLOWS.lock().unwrap().retain(|f| f["sid"] != sid);
            StatusCode::NO_CONTENT.into_response()
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

/// Carrier requests other than reads.
fn writes() -> Vec<(String, String, String)> {
    LOG.lock()
        .unwrap()
        .iter()
        .filter(|(m, _, _)| m != "GET")
        .cloned()
        .collect()
}
fn sw_number(phone: &str) -> Value {
    SW_NUMBERS
        .lock()
        .unwrap()
        .iter()
        .find(|n| n["phone_number"] == phone)
        .cloned()
        .unwrap()
}

async fn mock_app(store: &Store) -> Shared {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async {
        axum::serve(listener, Router::new().fallback(mock_carrier))
            .await
            .unwrap()
    });
    Arc::new(App {
        store: store.clone(),
        api_key: Uuid::new_v4().to_string(),
        public_url: "https://engine.example.com".into(),
        twilio_account: None,
        twilio_token: None,
        cloud: Some(hosted::Config {
            service_key: "d".repeat(64),
            cloud_origin: "https://cloud.example.com".into(),
            app_origin: None,
        }),
        vault: Some(secrets::Vault::from_hex(&"e".repeat(64)).unwrap()),
        twilio_client: convert_adapters::twilio_api::Client::for_test(origin.clone()),
        signalwire_client: convert_adapters::signalwire_api::Client::for_test(origin),
        google: None,
        google_client: convert_adapters::google_api::Client::new().unwrap(),
        microsoft: Default::default(),
        meta: Default::default(),
    })
}

async fn backfill(app: &App, workspace: Uuid, apply: bool) -> (String, Value) {
    let mut out = Vec::new();
    let summary = fallback::backfill(app, Some(workspace), apply, &mut out)
        .await
        .unwrap();
    (String::from_utf8(out).unwrap(), summary)
}

async fn statuses(app: Shared, session: &str) -> std::collections::HashMap<String, String> {
    let (status, numbers) = api(app, "GET", "/api/numbers", session, json!(null)).await;
    assert_eq!(status, StatusCode::OK);
    numbers
        .as_array()
        .unwrap()
        .iter()
        .map(|n| {
            (
                n["phone_number"].as_str().unwrap().to_string(),
                n["fallback"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

fn line<'a>(out: &'a str, phone: &str) -> &'a str {
    out.lines().find(|l| l.contains(phone)).unwrap_or("")
}

#[tokio::test]
async fn signalwire_rejects_a_bin_not_served_by_signalwire() {
    BAD_BIN_URL.store(true, Ordering::SeqCst);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async {
        axum::serve(listener, Router::new().fallback(mock_carrier))
            .await
            .unwrap()
    });
    let client = convert_adapters::signalwire_api::Client::for_test(origin);
    let result = client
        .create_forward(
            SPACE,
            PROJECT,
            TOKEN,
            "VisiConvert fallback x",
            "+12025550700",
        )
        .await;
    BAD_BIN_URL.store(false, Ordering::SeqCst);
    assert!(result.is_err());
    assert!(
        client
            .create_forward(SPACE, PROJECT, TOKEN, "x", "not a number")
            .await
            .is_err()
    );
}

#[tokio::test]
#[ignore = "requires disposable Postgres"]
async fn carrier_fallback_purchase_backfill_and_cleanup() {
    for list in [&SW_NUMBERS, &SW_BINS, &TW_NUMBERS, &TW_FLOWS] {
        list.lock().unwrap().clear();
    }
    LOG.lock().unwrap().clear();
    let store = Store::connect(
        &std::env::var("VISICONVERT_TEST_DATABASE_URL").unwrap(),
        Uuid::new_v4(),
    )
    .await
    .unwrap();
    store.migrate().await.unwrap();
    let app = mock_app(&store).await;
    let workspace = Uuid::new_v4();
    let session = bearer(&store, workspace).await;
    let tenant = Store {
        pool: store.pool.clone(),
        workspace,
    };
    let vault = app.vault.as_ref().unwrap();
    let project = Uuid::parse_str(PROJECT).unwrap();
    tenant
        .save_signalwire_connection(
            SPACE,
            project,
            &vault
                .seal_signalwire(workspace, SPACE, project, "signing-key", SIGNING)
                .unwrap(),
            &vault
                .seal_signalwire(workspace, SPACE, project, "api-token", TOKEN)
                .unwrap(),
            0,
        )
        .await
        .unwrap();
    tenant
        .save_twilio_connection(
            TW_ACCOUNT,
            &vault.seal(workspace, TW_ACCOUNT, TW_TOKEN).unwrap(),
            0,
        )
        .await
        .unwrap();
    let sw_voice =
        format!("https://engine.example.com/webhooks/signalwire/workspaces/{workspace}/voice");
    let tw_voice =
        format!("https://engine.example.com/webhooks/twilio/workspaces/{workspace}/voice");
    // A bin the customer made themselves. VisiConvert must never touch it.
    SW_BINS.lock().unwrap().push(
        json!({"sid": CUSTOMER_BIN, "account_sid": PROJECT, "name": "Customer IVR",
        "request_url": format!("https://{SPACE}/laml-bins/{CUSTOMER_BIN}")}),
    );

    // Buying sets the fallback in the purchase itself, sharing one bin per destination.
    for phone in ["+12025550611", "+12025550612"] {
        let (status, body) = api(app.clone(), "POST", "/api/numbers/purchase", &session,
            json!({"request_id": Uuid::new_v4(), "phone_number": phone, "destination": "+12025550700",
                "label": "Bought", "source": "Google Ads", "campaign": "Spring"})).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let bins: Vec<_> = writes()
        .into_iter()
        .filter(|(m, p, _)| m == "POST" && p.ends_with("/LamlBins"))
        .collect();
    assert_eq!(bins.len(), 1, "one bin per destination");
    let bin_500 = sw_number("+12025550611")["voice_fallback_url"].clone();
    assert!(
        bin_500
            .as_str()
            .unwrap()
            .starts_with("https://fixture.signalwire.com/laml-bins/")
    );
    assert_eq!(sw_number("+12025550612")["voice_fallback_url"], bin_500);
    let s = statuses(app.clone(), &session).await;
    assert_eq!(s["+12025550611"], "active");

    // Existing numbers: routed through VisiConvert, a customer's own fallback, routed
    // elsewhere, and a Twilio number.
    let revision = tenant
        .signalwire_connection()
        .await
        .unwrap()
        .unwrap()
        .revision;
    for (phone, destination, voice, fallback) in [
        ("+12025550621", "+12025550701", sw_voice.as_str(), ""),
        (
            "+12025550622",
            "+12025550701",
            sw_voice.as_str(),
            "https://customer.example.com/backup",
        ),
        (
            "+12025550623",
            "+12025550702",
            "https://other.example.com/voice",
            "",
        ),
    ] {
        SW_NUMBERS.lock().unwrap().push(
            json!({"sid": Uuid::new_v4(), "account_sid": PROJECT, "phone_number": phone,
            "voice_url": voice, "voice_fallback_url": fallback, "capabilities": {"voice": true}}),
        );
        tenant
            .add_number_with_connection(
                &NewNumber {
                    provider: PhoneProvider::Signalwire,
                    label: "Existing".into(),
                    phone_number: phone.into(),
                    destination: destination.into(),
                    source: "Yard signs".into(),
                    campaign: "Spring".into(),
                },
                Some(revision),
            )
            .await
            .unwrap();
    }
    TW_NUMBERS.lock().unwrap().push(json!({"sid": format!("PN{}", Uuid::new_v4().simple()), "account_sid": TW_ACCOUNT,
        "phone_number": "+12025550631", "voice_url": tw_voice, "voice_fallback_url": "", "capabilities": {"voice": true}}));
    tenant
        .add_number_with_connection(
            &NewNumber {
                provider: PhoneProvider::Twilio,
                label: "Twilio".into(),
                phone_number: "+12025550631".into(),
                destination: "+12025550701".into(),
                source: "Radio".into(),
                campaign: "Spring".into(),
            },
            Some(tenant.twilio_connection().await.unwrap().unwrap().revision),
        )
        .await
        .unwrap();
    let s = statuses(app.clone(), &session).await;
    assert_eq!(s["+12025550621"], "none");

    // Dry run lists every number and changes nothing at the carrier.
    let before = writes().len();
    let (out, summary) = backfill(&app, workspace, false).await;
    assert_eq!(
        writes().len(),
        before,
        "dry run made a carrier change: {out}"
    );
    assert_eq!(summary["dry_run"], true);
    assert_eq!(summary["numbers"], 6);
    assert_eq!(summary["would_change"], 2, "{out}");
    assert!(line(&out, "+12025550621").ends_with("create forward and set fallback"));
    assert!(line(&out, "+12025550631").ends_with("create forward and set fallback"));
    assert!(line(&out, "+12025550622").contains("keeps its own fallback URL"));
    assert!(line(&out, "+12025550623").contains("does not point at VisiConvert"));
    assert!(line(&out, "+12025550611").ends_with("up to date"));
    assert_eq!(tenant.unused_forwards().await.unwrap(), vec![]);
    assert_eq!(
        statuses(app.clone(), &session).await["+12025550621"],
        "none"
    );

    // Apply, then apply again: the second run changes nothing.
    let (out, summary) = backfill(&app, workspace, true).await;
    assert_eq!(summary["changed"], 2, "{out}");
    assert_eq!(summary["errors"], 0, "{out}");
    let bin_501 = sw_number("+12025550621")["voice_fallback_url"].clone();
    assert_ne!(bin_501, bin_500);
    assert_eq!(
        sw_number("+12025550622")["voice_fallback_url"],
        "https://customer.example.com/backup"
    );
    assert_eq!(sw_number("+12025550623")["voice_fallback_url"], "");
    let flow = TW_NUMBERS.lock().unwrap()[0]["voice_fallback_url"].clone();
    assert!(flow.as_str().unwrap().starts_with(&format!(
        "https://webhooks.twilio.com/v1/Accounts/{TW_ACCOUNT}/Flows/FW"
    )));
    let s = statuses(app.clone(), &session).await;
    assert_eq!(s["+12025550621"], "active");
    assert_eq!(s["+12025550622"], "custom");
    assert_eq!(s["+12025550623"], "none");
    assert_eq!(s["+12025550631"], "active");
    let before = writes().len();
    let (out, summary) = backfill(&app, workspace, true).await;
    assert_eq!(summary["changed"], 0, "{out}");
    assert_eq!(writes().len(), before, "second run is a no-op");

    // A destination change: the number gets a forward to the new destination, and the
    // old forward is deleted once unused past the grace period.
    sqlx::query("UPDATE tracking_numbers SET destination='+12025550703' WHERE workspace_id=$1 AND phone_number='+12025550621'")
        .bind(workspace).execute(&store.pool).await.unwrap();
    assert_eq!(
        statuses(app.clone(), &session).await["+12025550621"],
        "out_of_date"
    );
    let (out, summary) = backfill(&app, workspace, true).await;
    assert_eq!(summary["changed"], 1, "{out}");
    assert!(
        line(&out, "+12025550621")
            .ends_with("create forward and replace earlier VisiConvert fallback")
    );
    assert_ne!(sw_number("+12025550621")["voice_fallback_url"], bin_501);
    assert_eq!(
        statuses(app.clone(), &session).await["+12025550621"],
        "active"
    );
    let old_bin = bin_501
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_string();
    assert!(
        SW_BINS.lock().unwrap().iter().any(|b| b["sid"] == old_bin),
        "grace period"
    );
    sqlx::query(
        "UPDATE carrier_fallbacks SET last_used_at=now()-interval '2 hours' WHERE workspace_id=$1",
    )
    .bind(workspace)
    .execute(&store.pool)
    .await
    .unwrap();
    let (out, _) = backfill(&app, workspace, false).await;
    assert!(out.contains("delete (no number uses it)"), "{out}");
    assert!(SW_BINS.lock().unwrap().iter().any(|b| b["sid"] == old_bin));
    let (out, summary) = backfill(&app, workspace, true).await;
    assert_eq!(summary["forward_cleanup"], 1, "{out}");
    assert!(!SW_BINS.lock().unwrap().iter().any(|b| b["sid"] == old_bin));
    let confirmed: i64 = sqlx::query_scalar("SELECT count(*) FROM carrier_fallbacks WHERE workspace_id=$1 AND carrier_deleted_at IS NOT NULL")
        .bind(workspace).fetch_one(&store.pool).await.unwrap();
    assert_eq!(confirmed, 1);

    // An interrupted creation is found by its name, not created twice.
    let intent = tenant
        .claim_forward("signalwire", PROJECT, "+12025550704")
        .await
        .unwrap();
    let lost = Uuid::new_v4();
    SW_BINS.lock().unwrap().push(
        json!({"sid": lost, "account_sid": PROJECT, "name": intent.name(),
        "request_url": format!("https://{SPACE}/laml-bins/{lost}")}),
    );
    SW_NUMBERS.lock().unwrap().push(
        json!({"sid": Uuid::new_v4(), "account_sid": PROJECT, "phone_number": "+12025550624",
        "voice_url": sw_voice, "voice_fallback_url": null, "capabilities": {"voice": true}}),
    );
    tenant
        .add_number_with_connection(
            &NewNumber {
                provider: PhoneProvider::Signalwire,
                label: "Recovered".into(),
                phone_number: "+12025550624".into(),
                destination: "+12025550704".into(),
                source: "Yard signs".into(),
                campaign: "Fall".into(),
            },
            Some(revision),
        )
        .await
        .unwrap();
    let created = writes()
        .iter()
        .filter(|(m, p, _)| m == "POST" && p.ends_with("/LamlBins"))
        .count();
    backfill(&app, workspace, true).await;
    assert_eq!(
        writes()
            .iter()
            .filter(|(m, p, _)| m == "POST" && p.ends_with("/LamlBins"))
            .count(),
        created
    );
    assert_eq!(
        sw_number("+12025550624")["voice_fallback_url"],
        format!("https://{SPACE}/laml-bins/{lost}")
    );

    // Releasing the bought numbers deletes their now-unused forward.
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM tracking_numbers WHERE workspace_id=$1 AND carrier_sid IS NOT NULL",
    )
    .bind(workspace)
    .fetch_all(&store.pool)
    .await
    .unwrap();
    assert_eq!(ids.len(), 2);
    for id in &ids {
        let (status, _) = api(
            app.clone(),
            "POST",
            &format!("/api/numbers/{id}/release"),
            &session,
            json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }
    sqlx::query("UPDATE tracking_numbers SET release_requested_at=now()-interval '400 days' WHERE workspace_id=$1 AND carrier_sid IS NOT NULL")
        .bind(workspace).execute(&store.pool).await.unwrap();
    sqlx::query(
        "UPDATE carrier_fallbacks SET last_used_at=now()-interval '2 hours' WHERE workspace_id=$1",
    )
    .bind(workspace)
    .execute(&store.pool)
    .await
    .unwrap();
    assert_eq!(managed::release_due(&app).await.unwrap(), 2);
    let bin_500_sid = bin_500
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_string();
    assert!(
        !SW_BINS
            .lock()
            .unwrap()
            .iter()
            .any(|b| b["sid"] == bin_500_sid)
    );
    // Forwards still in use, and the customer's own bin, remain.
    let remaining: Vec<String> = SW_BINS
        .lock()
        .unwrap()
        .iter()
        .map(|b| b["sid"].as_str().unwrap().to_string())
        .collect();
    assert!(remaining.contains(&CUSTOMER_BIN.to_string()));
    assert!(remaining.contains(&lost.to_string()));
    assert!(
        !writes()
            .iter()
            .any(|(m, p, _)| m == "DELETE" && p.contains(CUSTOMER_BIN))
    );
    assert_eq!(TW_FLOWS.lock().unwrap().len(), 1);
}
