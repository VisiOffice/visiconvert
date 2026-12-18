//! Twilio verification, plus the carrier-hosted voice fallback. Never purchases a number
//! or changes its primary voice URL; the only writes are the fallback (a Studio Flow
//! VisiConvert created, and a number's VoiceFallbackUrl), made by an explicit operator
//! backfill.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Twilio rejected the credentials. Check the Account SID and Auth Token.")]
    Credentials,
    #[error("Twilio is unavailable or rate limited. Try again shortly.")]
    Unavailable,
    #[error("Twilio returned an unexpected response.")]
    Response,
    #[error("That voice-capable number was not found in this Twilio account.")]
    Number,
    #[error("Twilio could not find that resource.")]
    Missing,
    #[error("Twilio rejected the request.")]
    Rejected,
}

/// How a carrier number answers calls today: the fields the fallback decision needs.
/// SignalWire's Compatibility API returns the same field names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Routing {
    pub sid: String,
    pub phone_number: String,
    pub voice_url: String,
    pub voice_fallback_url: String,
    /// A TwiML App, SIP trunk or similar overrides VoiceUrl; then VisiConvert is not in
    /// the call path and the fallback is not its business.
    pub overridden: bool,
}

impl Routing {
    pub fn from_value(v: &Value) -> Option<Self> {
        let text = |k: &str| v[k].as_str().unwrap_or("").to_string();
        Some(Self {
            sid: v["sid"].as_str()?.to_string(),
            phone_number: v["phone_number"].as_str()?.to_string(),
            voice_url: text("voice_url"),
            voice_fallback_url: text("voice_fallback_url"),
            overridden: ["voice_application_sid", "trunk_sid"]
                .iter()
                .any(|k| v[*k].as_str().is_some_and(|s| !s.is_empty())),
        })
    }
}

/// A carrier-hosted forward VisiConvert created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Forward {
    pub sid: String,
    pub url: String,
}

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    origin: String,
    studio: String,
}

#[derive(Deserialize, Serialize)]
pub struct Number {
    pub sid: String,
    pub phone_number: String,
    pub friendly_name: String,
}

#[derive(Serialize)]
pub struct Inventory {
    pub numbers: Vec<Number>,
    pub has_more: bool,
}

impl Client {
    pub fn new() -> Result<Self, Error> {
        Ok(Self {
            http: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(5))
                .timeout(Duration::from_secs(15))
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .user_agent("VisiConvert/0.1")
                .build()
                .map_err(|_| Error::Unavailable)?,
            origin: "https://api.twilio.com".into(),
            studio: "https://studio.twilio.com".into(),
        })
    }

    #[cfg(feature = "test-support")]
    pub fn for_test(origin: String) -> Self {
        let mut client = Self::new().unwrap();
        client.studio = origin.clone();
        client.origin = origin;
        client
    }

    async fn get(
        &self,
        account: &str,
        token: &str,
        suffix: &str,
        query: &[(&str, &str)],
    ) -> Result<Value, Error> {
        if !super::twilio::valid_sid(account, "AC") {
            return Err(Error::Credentials);
        }
        let mut response = self
            .http
            .get(format!(
                "{}/2010-04-01/Accounts/{account}{suffix}",
                self.origin
            ))
            .basic_auth(account, Some(token))
            .query(query)
            .send()
            .await
            .map_err(|_| Error::Unavailable)?;
        match response.status().as_u16() {
            200 => {}
            401 | 403 => return Err(Error::Credentials),
            429 | 500..=599 => return Err(Error::Unavailable),
            _ => return Err(Error::Response),
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| Error::Unavailable)? {
            if body.len() + chunk.len() > 1_048_576 {
                return Err(Error::Response);
            }
            body.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&body).map_err(|_| Error::Response)
    }

    pub async fn verify_account(&self, account: &str, token: &str) -> Result<(), Error> {
        let value = self.get(account, token, ".json", &[]).await?;
        if value["sid"].as_str() != Some(account) || value["status"].as_str() != Some("active") {
            return Err(Error::Credentials);
        }
        Ok(())
    }

    pub async fn numbers(
        &self,
        account: &str,
        token: &str,
        phone: Option<&str>,
    ) -> Result<Inventory, Error> {
        let mut query = vec![("PageSize", "100")];
        if let Some(phone) = phone {
            query.push(("PhoneNumber", phone));
        }
        let value = self
            .get(account, token, "/IncomingPhoneNumbers.json", &query)
            .await?;
        let entries = value["incoming_phone_numbers"]
            .as_array()
            .ok_or(Error::Response)?;
        let mut numbers = Vec::new();
        for entry in entries {
            if entry["account_sid"].as_str() != Some(account) {
                return Err(Error::Response);
            }
            if entry["capabilities"]["voice"].as_bool() != Some(true) {
                continue;
            }
            let number: Number =
                serde_json::from_value(entry.clone()).map_err(|_| Error::Response)?;
            if !super::twilio::valid_sid(&number.sid, "PN") {
                return Err(Error::Response);
            }
            if convert_domain::us_number(&number.phone_number).is_ok() {
                numbers.push(number);
            }
        }
        Ok(Inventory {
            numbers,
            has_more: value["next_page_uri"]
                .as_str()
                .is_some_and(|v| !v.is_empty()),
        })
    }

    pub async fn verify_number(
        &self,
        account: &str,
        token: &str,
        phone: &str,
    ) -> Result<(), Error> {
        let inventory = self.numbers(account, token, Some(phone)).await?;
        if !inventory.numbers.iter().any(|n| n.phone_number == phone) {
            return Err(Error::Number);
        }
        Ok(())
    }

    async fn send(
        &self,
        method: reqwest::Method,
        url: String,
        (account, token): (&str, &str),
        query: &[(&str, &str)],
        form: Option<&[(&str, &str)]>,
    ) -> Result<Value, Error> {
        if !super::twilio::valid_sid(account, "AC") {
            return Err(Error::Credentials);
        }
        let mut request = self
            .http
            .request(method, url)
            .basic_auth(account, Some(token))
            .query(query);
        if let Some(form) = form {
            request = request
                .header("content-type", "application/x-www-form-urlencoded")
                .body(serde_urlencoded::to_string(form).map_err(|_| Error::Response)?);
        }
        let mut response = request.send().await.map_err(|_| Error::Unavailable)?;
        match response.status().as_u16() {
            200 | 201 => {}
            204 => return Ok(Value::Null),
            400 => return Err(Error::Rejected),
            401 | 403 => return Err(Error::Credentials),
            404 => return Err(Error::Missing),
            429 | 500..=599 => return Err(Error::Unavailable),
            _ => return Err(Error::Response),
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| Error::Unavailable)? {
            if body.len() + chunk.len() > 1_048_576 {
                return Err(Error::Response);
            }
            body.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&body).map_err(|_| Error::Response)
    }

    /// The routing of one number in this account, by exact phone number.
    pub async fn routing(
        &self,
        account: &str,
        token: &str,
        phone: &str,
    ) -> Result<Option<Routing>, Error> {
        let value = self
            .get(
                account,
                token,
                "/IncomingPhoneNumbers.json",
                &[("PhoneNumber", phone)],
            )
            .await?;
        let entries = value["incoming_phone_numbers"]
            .as_array()
            .ok_or(Error::Response)?;
        for entry in entries {
            if entry["account_sid"].as_str() != Some(account) {
                return Err(Error::Response);
            }
            let routing = Routing::from_value(entry).ok_or(Error::Response)?;
            if routing.phone_number == phone {
                if !super::twilio::valid_sid(&routing.sid, "PN") {
                    return Err(Error::Response);
                }
                return Ok(Some(routing));
            }
        }
        Ok(None)
    }

    /// Sets only the number's voice fallback URL (POST). Its voice URL is untouched.
    pub async fn set_voice_fallback(
        &self,
        account: &str,
        token: &str,
        sid: &str,
        url: &str,
    ) -> Result<(), Error> {
        if !super::twilio::valid_sid(sid, "PN") {
            return Err(Error::Response);
        }
        let value = self
            .send(
                reqwest::Method::POST,
                format!(
                    "{}/2010-04-01/Accounts/{account}/IncomingPhoneNumbers/{sid}.json",
                    self.origin
                ),
                (account, token),
                &[],
                Some(&[("VoiceFallbackUrl", url), ("VoiceFallbackMethod", "POST")]),
            )
            .await?;
        if value["sid"] != sid || value["account_sid"] != account {
            return Err(Error::Response);
        }
        Ok(())
    }

    /// Creates a published Studio Flow that forwards incoming calls to the destination
    /// and returns its webhook URL. Studio is Twilio-hosted and has a public API; TwiML
    /// Bins do not.
    pub async fn create_forward(
        &self,
        account: &str,
        token: &str,
        name: &str,
        destination: &str,
    ) -> Result<Forward, Error> {
        let definition = studio_forward(destination).map_err(|_| Error::Rejected)?;
        let value = self
            .send(
                reqwest::Method::POST,
                format!("{}/v2/Flows", self.studio),
                (account, token),
                &[],
                Some(&[
                    ("FriendlyName", name),
                    ("Status", "published"),
                    ("Definition", &definition),
                    ("CommitMessage", "VisiConvert carrier fallback"),
                ]),
            )
            .await?;
        flow(&value, account)
    }

    /// Finds a Flow VisiConvert created, by its exact name. Bounded pagination; only the
    /// page token is taken from the carrier's next-page URL.
    pub async fn find_forward(
        &self,
        account: &str,
        token: &str,
        name: &str,
    ) -> Result<Option<Forward>, Error> {
        let mut page_token: Option<String> = None;
        for _ in 0..20 {
            let mut query = vec![("PageSize", "50")];
            if let Some(t) = &page_token {
                query.push(("PageToken", t));
            }
            let value = self
                .send(
                    reqwest::Method::GET,
                    format!("{}/v2/Flows", self.studio),
                    (account, token),
                    &query,
                    None,
                )
                .await?;
            let flows = value["flows"].as_array().ok_or(Error::Response)?;
            if let Some(f) = flows.iter().find(|f| f["friendly_name"] == name) {
                return flow(f, account).map(Some);
            }
            let Some(next) = value["meta"]["next_page_url"].as_str() else {
                return Ok(None);
            };
            let url = reqwest::Url::parse(next).map_err(|_| Error::Response)?;
            page_token = url
                .query_pairs()
                .find(|(k, _)| k == "PageToken")
                .map(|(_, v)| v.into_owned());
            if page_token.is_none() {
                return Err(Error::Response);
            }
        }
        Err(Error::Response)
    }

    /// Deletes a Flow VisiConvert created. One that is already gone succeeds.
    pub async fn delete_forward(&self, account: &str, token: &str, sid: &str) -> Result<(), Error> {
        if !super::twilio::valid_sid(sid, "FW") {
            return Err(Error::Response);
        }
        match self
            .send(
                reqwest::Method::DELETE,
                format!("{}/v2/Flows/{sid}", self.studio),
                (account, token),
                &[],
                None,
            )
            .await
        {
            Ok(_) | Err(Error::Missing) => Ok(()),
            Err(error) => Err(error),
        }
    }
}

fn flow(value: &Value, account: &str) -> Result<Forward, Error> {
    let sid = value["sid"].as_str().unwrap_or("");
    let url = value["webhook_url"].as_str().unwrap_or("");
    if !super::twilio::valid_sid(sid, "FW")
        || value["account_sid"] != account
        || url != format!("https://webhooks.twilio.com/v1/Accounts/{account}/Flows/{sid}")
    {
        return Err(Error::Response);
    }
    Ok(Forward {
        sid: sid.into(),
        url: url.into(),
    })
}

/// A Studio Flow definition: on an incoming call, ring the destination for 25 seconds,
/// passing the caller's number through as caller ID, like the engine's own Dial.
pub fn studio_forward(destination: &str) -> Result<String, convert_domain::ValidationError> {
    convert_domain::us_number(destination)?;
    Ok(serde_json::json!({
        "description": "VisiConvert carrier fallback",
        "initial_state": "Trigger",
        "flags": {"allow_concurrent_calls": true},
        "states": [
            {"name": "Trigger", "type": "trigger", "properties": {"offset": {"x": 0, "y": 0}},
             "transitions": [{"event": "incomingMessage"}, {"event": "incomingCall", "next": "forward"},
                             {"event": "incomingConversationMessage"}, {"event": "incomingRequest"},
                             {"event": "incomingParent"}]},
            {"name": "forward", "type": "connect-call-to",
             "properties": {"noun": "number", "to": destination, "caller_id": "{{contact.channel.address}}",
                            "timeout": 25, "record": false, "offset": {"x": 0, "y": 200}},
             "transitions": [{"event": "callCompleted"}, {"event": "hangup"}]}
        ]
    })
    .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn studio_forward_rings_only_the_destination() {
        let definition: Value =
            serde_json::from_str(&studio_forward("+12025550143").unwrap()).unwrap();
        let forward = &definition["states"][1];
        assert_eq!(forward["type"], "connect-call-to");
        assert_eq!(forward["properties"]["to"], "+12025550143");
        assert_eq!(forward["properties"]["timeout"], 25);
        assert_eq!(definition["states"][0]["transitions"][1]["next"], "forward");
        assert!(studio_forward("+1202555014\"").is_err());
        assert!(studio_forward("https://evil.test").is_err());
    }
    #[test]
    fn routing_flags_overrides() {
        let base = serde_json::json!({"sid":concat!("PN", "1111111111111111", "1111111111111111"),"phone_number":"+12025550142",
            "voice_url":"https://engine.test/voice","voice_fallback_url":null,"voice_application_sid":""});
        let r = Routing::from_value(&base).unwrap();
        assert!(!r.overridden);
        assert_eq!(r.voice_fallback_url, "");
        let mut app = base.clone();
        app["voice_application_sid"] = concat!("AP", "2222222222222222", "2222222222222222").into();
        assert!(Routing::from_value(&app).unwrap().overridden);
        let mut trunk = base;
        trunk["trunk_sid"] = concat!("TK", "3333333333333333", "3333333333333333").into();
        assert!(Routing::from_value(&trunk).unwrap().overridden);
    }
}
