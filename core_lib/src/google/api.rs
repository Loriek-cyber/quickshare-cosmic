//! Google Account OAuth 2.0 + Nearby Sharing v1 REST/Protobuf API client
//! (`https://nearbysharing-pa.googleapis.com/v1/`).
//!
//! Endpoints match Chromium's `chrome/browser/nearby_sharing/client/nearby_share_client_impl.cc`
//! and `chromeos/ash/components/nearby/common/client/nearby_api_call_flow_impl.cc`:
//! - `PATCH /v1/users/me/devices/{device_id}?alt=proto` (`UpdateDeviceRequest` / `UpdateDeviceResponse`)
//! - `GET   /v1/users/me/devices/{device_id}/publicCertificates?alt=proto` (`ListPublicCertificatesResponse`)
//! - `GET   /v1/contactRecords?alt=proto` (`ListContactPeopleResponse`)

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, Context};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use prost::Message;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use ts_rs::TS;

use crate::google::certs::{CertificateManager, PersonalDeviceSummary};
use crate::nearby_sharing_proto::{
    Device, FieldMask, ListPublicCertificatesResponse, UpdateDeviceRequest, UpdateDeviceResponse,
};

pub const NEARBY_SHARING_API_BASE: &str = "https://nearbysharing-pa.googleapis.com/v1";
pub const GOOGLE_OAUTH_AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
pub const GOOGLE_OAUTH_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
pub const GOOGLE_USERINFO_URL: &str = "https://www.googleapis.com/oauth2/v3/userinfo";
pub const NEARBY_SHARING_SCOPE: &str = "https://www.googleapis.com/auth/nearbysharing-pa";
pub const NEARBY_SHARING_SDK_SCOPE: &str = "https://www.googleapis.com/auth/nearbysharingsdk";
pub const PROFILE_SCOPES: &str = "openid email profile";

fn scope_grants_nearby(scope: Option<&str>) -> bool {
    let Some(s) = scope else {
        return false;
    };
    s.split_whitespace()
        .any(|tok| tok == NEARBY_SHARING_SCOPE || tok == NEARBY_SHARING_SDK_SCOPE)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct GoogleAuthConfig {
    pub client_id: String,
    pub client_secret: Option<String>,
    /// Whether to also request the `nearbysharing-pa` scope during browser OAuth.
    /// Note: Google restricts `nearbysharing-pa` to first-party OAuth clients;
    /// third-party Google Cloud OAuth clients should leave this false unless
    /// allowlisted, or supply a bearer token directly.
    #[serde(default)]
    pub request_nearby_scope: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct GoogleAccountInfo {
    pub connected: bool,
    pub device_id: String,
    pub email: Option<String>,
    pub name: Option<String>,
    pub avatar_url: Option<String>,
    pub registered_with_google: bool,
    pub has_nearby_scope: bool,
    pub local_cert_count: usize,
    pub personal_devices: Vec<PersonalDeviceSummary>,
    pub last_sync_unix: Option<i64>,
    pub last_sync_note: Option<String>,
    pub has_oauth_client: bool,
    pub oauth_client_id: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct GoogleOAuthResult {
    pub email: Option<String>,
    pub name: Option<String>,
    pub avatar_url: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct GoogleSyncReport {
    pub device_registered: bool,
    pub uploaded_certs: usize,
    pub downloaded_certs: usize,
    pub person_name: Option<String>,
    pub message: String,
}

#[derive(Debug, Deserialize)]
struct TokenResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    expires_in: i64,
    #[serde(default)]
    scope: Option<String>,
}

#[derive(Debug, Deserialize)]
struct UserInfoResponse {
    #[serde(default)]
    sub: Option<String>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    picture: Option<String>,
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub struct NearbySharingApiClient {
    http: reqwest::Client,
    certs: Arc<CertificateManager>,
}

impl NearbySharingApiClient {
    pub fn new(certs: Arc<CertificateManager>) -> Result<Self, anyhow::Error> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .user_agent("RQuickShare-Cosmic/1.0")
            .build()?;
        Ok(Self { http, certs })
    }

    pub fn account_status(&self) -> GoogleAccountInfo {
        let st = self.certs.snapshot();
        GoogleAccountInfo {
            connected: st.access_token.is_some() || st.account_email.is_some(),
            device_id: st.device_id,
            email: st.account_email,
            name: st.account_name,
            avatar_url: st.account_avatar_url,
            registered_with_google: st.registered_with_google,
            has_nearby_scope: st.token_has_nearby_scope,
            local_cert_count: st.private_certs.len(),
            personal_devices: self.certs.list_personal_devices(),
            last_sync_unix: st.last_sync_unix,
            last_sync_note: st.last_sync_note,
            has_oauth_client: st.oauth_client_id.as_ref().is_some_and(|s| !s.is_empty()),
            oauth_client_id: st.oauth_client_id,
        }
    }

    /// Runs a standard OAuth 2.0 Authorization Code + PKCE loopback flow,
    /// returning `(auth_url, wait_future)` so the UI can open the system browser.
    pub async fn start_browser_oauth(
        &self,
        config: GoogleAuthConfig,
    ) -> Result<(String, tokio::task::JoinHandle<Result<GoogleOAuthResult, anyhow::Error>>), anyhow::Error>
    {
        let client_id = config.client_id.trim().to_string();
        if client_id.is_empty() {
            return Err(anyhow!("OAuth Client ID mancante"));
        }

        // Save OAuth client config
        self.certs.update_state(|st| {
            st.oauth_client_id = Some(client_id.clone());
            st.oauth_client_secret = config
                .client_secret
                .as_ref()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
        })?;

        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        let redirect_uri = format!("http://127.0.0.1:{port}/callback");

        // PKCE verifier & challenge (S256)
        let mut verifier_raw = [0u8; 32];
        rand::rng().fill_bytes(&mut verifier_raw);
        let code_verifier = URL_SAFE_NO_PAD.encode(verifier_raw);
        let code_challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(code_verifier.as_bytes()));

        let mut state_raw = [0u8; 16];
        rand::rng().fill_bytes(&mut state_raw);
        let oauth_state = URL_SAFE_NO_PAD.encode(state_raw);

        let scope = if config.request_nearby_scope {
            format!("{PROFILE_SCOPES} {NEARBY_SHARING_SCOPE}")
        } else {
            PROFILE_SCOPES.to_string()
        };

        let auth_url = reqwest::Url::parse_with_params(
            GOOGLE_OAUTH_AUTH_URL,
            &[
                ("client_id", client_id.as_str()),
                ("redirect_uri", redirect_uri.as_str()),
                ("response_type", "code"),
                ("scope", scope.as_str()),
                ("access_type", "offline"),
                ("prompt", "consent"),
                ("code_challenge", code_challenge.as_str()),
                ("code_challenge_method", "S256"),
                ("state", oauth_state.as_str()),
            ],
        )?
        .to_string();

        let http = self.http.clone();
        let certs = self.certs.clone();
        let client_secret = config
            .client_secret
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let handle = tokio::spawn(async move {
            let code = wait_for_oauth_callback(listener, &oauth_state).await?;
            let mut form = vec![
                ("code", code),
                ("client_id", client_id),
                ("redirect_uri", redirect_uri),
                ("grant_type", "authorization_code".to_string()),
                ("code_verifier", code_verifier),
            ];
            if let Some(secret) = client_secret {
                form.push(("client_secret", secret));
            }

            let resp = http
                .post(GOOGLE_OAUTH_TOKEN_URL)
                .form(&form)
                .send()
                .await
                .context("errore scambio token OAuth Google")?;
            let status = resp.status();
            let body = resp.text().await?;
            if !status.is_success() {
                return Err(anyhow!("OAuth token exchange fallito ({status}): {body}"));
            }
            let tok: TokenResponse = serde_json::from_str(&body)?;
            let expires_at = now_unix_secs() + tok.expires_in.max(60);
            let has_nearby_scope = scope_grants_nearby(tok.scope.as_deref());
            if !has_nearby_scope {
                debug!("Google OAuth response does not contain nearbysharing-pa or nearbysharingsdk scope");
            }

            let user = fetch_userinfo(&http, &tok.access_token).await.ok();

            certs.update_state(|st| {
                st.access_token = Some(tok.access_token.clone());
                if tok.refresh_token.is_some() {
                    st.refresh_token = tok.refresh_token;
                }
                st.token_expires_at = expires_at;
                st.token_has_nearby_scope = has_nearby_scope;
                if let Some(ref u) = user {
                    st.account_email = u.email.clone();
                    st.account_name = u.name.clone();
                    st.account_gaia_id = u.sub.clone();
                    st.account_avatar_url = u.picture.clone();
                }
            })?;

            // Rotate local private certs so they embed the Google account metadata
            let _ = certs.rotate_private_certificates();

            Ok(GoogleOAuthResult {
                email: user.as_ref().and_then(|u| u.email.clone()),
                name: user.as_ref().and_then(|u| u.name.clone()),
                avatar_url: user.as_ref().and_then(|u| u.picture.clone()),
            })
        });

        Ok((auth_url, handle))
    }

    /// Connects using a user-supplied OAuth 2.0 Bearer access token directly
    /// (verifying profile info via Google UserInfo if possible).
    pub async fn connect_with_bearer_token(
        &self,
        raw_token: &str,
    ) -> Result<GoogleOAuthResult, anyhow::Error> {
        let token = raw_token
            .trim()
            .strip_prefix("Bearer ")
            .unwrap_or(raw_token.trim())
            .to_string();
        if token.is_empty() {
            return Err(anyhow!("Token vuoto"));
        }

        let user = fetch_userinfo(&self.http, &token).await.ok();
        self.certs.update_state(|st| {
            st.access_token = Some(token);
            st.token_expires_at = now_unix_secs() + 3600;
            if let Some(ref u) = user {
                st.account_email = u.email.clone();
                st.account_name = u.name.clone();
                st.account_gaia_id = u.sub.clone();
                st.account_avatar_url = u.picture.clone();
            }
        })?;
        let _ = self.certs.rotate_private_certificates();

        Ok(GoogleOAuthResult {
            email: user.as_ref().and_then(|u| u.email.clone()),
            name: user.as_ref().and_then(|u| u.name.clone()),
            avatar_url: user.as_ref().and_then(|u| u.picture.clone()),
        })
    }

    /// Refreshes the OAuth access token if expired and a refresh token is available.
    async fn ensure_valid_access_token(&self) -> Result<String, anyhow::Error> {
        let st = self.certs.snapshot();
        let now = now_unix_secs();
        if let Some(tok) = &st.access_token {
            if st.token_expires_at == 0 || st.token_expires_at > now + 60 {
                return Ok(tok.clone());
            }
        }

        let (Some(refresh_token), Some(client_id)) = (st.refresh_token, st.oauth_client_id) else {
            return st
                .access_token
                .ok_or_else(|| anyhow!("Account Google non connesso"));
        };

        let mut form = vec![
            ("grant_type", "refresh_token".to_string()),
            ("refresh_token", refresh_token),
            ("client_id", client_id),
        ];
        if let Some(secret) = st.oauth_client_secret {
            form.push(("client_secret", secret));
        }

        let resp = self
            .http
            .post(GOOGLE_OAUTH_TOKEN_URL)
            .form(&form)
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(anyhow!("Refresh token Google fallito ({})", resp.status()));
        }
        let tok: TokenResponse = resp.json().await?;
        let expires_at = now_unix_secs() + tok.expires_in.max(60);
        self.certs.update_state(|s| {
            s.access_token = Some(tok.access_token.clone());
            s.token_expires_at = expires_at;
        })?;
        Ok(tok.access_token)
    }

    /// Calls `PATCH https://nearbysharing-pa.googleapis.com/v1/users/me/devices/{device_id}?alt=proto`
    /// to register this Linux PC in the user's personal devices list and upload
    /// its `for_self_share = true` `PublicCertificate`s, then calls
    /// `GET .../publicCertificates?alt=proto` to download the user's other
    /// personal devices' certificates.
    pub async fn sync_personal_devices(&self) -> Result<GoogleSyncReport, anyhow::Error> {
        let access_token = self.ensure_valid_access_token().await?;
        let st = self.certs.snapshot();
        let device_resource_name = format!("users/me/devices/{}", st.device_id);
        let local_certs = self.certs.export_rpc_public_certificates()?;
        let uploaded_count = local_certs.len();

        // 1. UpdateDevice (PATCH) — registers this device + uploads public certificates
        let update_req = UpdateDeviceRequest {
            device: Some(Device {
                name: device_resource_name.clone(),
                display_name: crate::get_device_name(),
                contacts: Vec::new(),
                public_certificates: local_certs,
            }),
            update_mask: Some(FieldMask {
                paths: vec!["display_name".to_string(), "public_certificates".to_string()],
            }),
        };

        let update_url = format!("{NEARBY_SHARING_API_BASE}/{device_resource_name}?alt=proto");
        let update_resp = self
            .http
            .patch(&update_url)
            .bearer_auth(&access_token)
            .header("Content-Type", "application/x-protobuf")
            .header("X-Sharing-Platform-Type", "OSType.CHROME_OS")
            .body(update_req.encode_to_vec())
            .send()
            .await
            .context("richiesta UpdateDevice verso Google fallita")?;

        let update_status = update_resp.status();
        let update_bytes = update_resp.bytes().await?;
        if !update_status.is_success() {
            let note = if update_status.as_u16() == 401 || update_status.as_u16() == 403 {
                format!(
                    "Google Nearby Sharing API ha risposto {update_status}: lo scope '{}' è riservato ai client first-party Google (ChromeOS/Windows/Android). Puoi comunque usare l'abbinamento certificati offline nella stessa scheda.",
                    NEARBY_SHARING_SCOPE
                )
            } else {
                format!(
                    "UpdateDevice fallito ({update_status}): {}",
                    String::from_utf8_lossy(&update_bytes)
                )
            };
            let _ = self.certs.update_state(|s| {
                s.last_sync_unix = Some(now_unix_secs());
                s.last_sync_note = Some(note.clone());
            });
            return Ok(GoogleSyncReport {
                device_registered: false,
                uploaded_certs: 0,
                downloaded_certs: 0,
                person_name: st.account_name,
                message: note,
            });
        }

        let decoded_update = UpdateDeviceResponse::decode(&*update_bytes).ok();
        let person_name = decoded_update
            .as_ref()
            .map(|r| r.person_name.clone())
            .filter(|s| !s.is_empty());

        // 2. ListPublicCertificates (GET, paginated) — downloads personal devices' public certificates
        let mut total_downloaded = 0usize;
        let mut page_token = String::new();
        for _ in 0..10 {
            let mut url = reqwest::Url::parse(&format!(
                "{NEARBY_SHARING_API_BASE}/{device_resource_name}/publicCertificates"
            ))?;
            {
                let mut q = url.query_pairs_mut();
                q.append_pair("alt", "proto");
                q.append_pair("page_size", "100");
                if !page_token.is_empty() {
                    q.append_pair("page_token", &page_token);
                }
            }

            let list_resp = self
                .http
                .get(url)
                .bearer_auth(&access_token)
                .header("X-Sharing-Platform-Type", "OSType.CHROME_OS")
                .send()
                .await
                .context("richiesta ListPublicCertificates fallita")?;

            if !list_resp.status().is_success() {
                warn!(
                    "Google ListPublicCertificates returned {}",
                    list_resp.status()
                );
                break;
            }
            let list_bytes = list_resp.bytes().await?;
            let decoded = ListPublicCertificatesResponse::decode(&*list_bytes)
                .context("impossibile decodificare ListPublicCertificatesResponse")?;

            let added = self.certs.upsert_rpc_public_certificates(
                &decoded.public_certificates,
                "google",
                None,
                st.account_email.clone(),
            )?;
            total_downloaded += added;

            if decoded.next_page_token.is_empty() {
                break;
            }
            page_token = decoded.next_page_token;
        }

        let msg = format!(
            "Dispositivo registrato su Google ({uploaded_count} certificati caricati, {total_downloaded} certificati dispositivi personali scaricati)"
        );
        self.certs.update_state(|s| {
            s.registered_with_google = true;
            s.token_has_nearby_scope = true;
            s.last_sync_unix = Some(now_unix_secs());
            s.last_sync_note = Some(msg.clone());
            if let Some(ref pn) = person_name {
                s.account_name = Some(pn.clone());
            }
        })?;

        Ok(GoogleSyncReport {
            device_registered: true,
            uploaded_certs: uploaded_count,
            downloaded_certs: total_downloaded,
            person_name,
            message: msg,
        })
    }

    pub fn sign_out(&self) -> Result<(), anyhow::Error> {
        self.certs.update_state(|st| {
            st.account_email = None;
            st.account_name = None;
            st.account_gaia_id = None;
            st.account_avatar_url = None;
            st.access_token = None;
            st.refresh_token = None;
            st.token_expires_at = 0;
            st.registered_with_google = false;
            st.token_has_nearby_scope = false;
            st.last_sync_note = Some("Disconnesso".to_string());
        })
    }

    /// Periodic maintenance mirroring Windows Quick Share's three certificate
    /// schedulers (`private_certificate_expiration`,
    /// `public_certificate_expiration`, `download_public_certificates`).
    pub async fn run_maintenance_tick(&self) {
        if let Err(e) = self.certs.ensure_private_certificates() {
            warn!("Google cert scheduler: ensure_private_certificates failed: {e}");
        }
        match self.certs.remove_expired_public_certificates() {
            Ok(n) if n > 0 => info!("Google cert scheduler: pruned {n} expired public certificates"),
            Ok(_) => {}
            Err(e) => warn!("Google cert scheduler: prune expired certs failed: {e}"),
        }
        let st = self.certs.snapshot();
        if st.access_token.is_some() && (st.registered_with_google || st.token_has_nearby_scope) {
            if let Err(e) = self.sync_personal_devices().await {
                debug!("Google cert scheduler: periodic sync skipped/failed: {e}");
            }
        }
    }
}

async fn fetch_userinfo(
    http: &reqwest::Client,
    access_token: &str,
) -> Result<UserInfoResponse, anyhow::Error> {
    let resp = http
        .get(GOOGLE_USERINFO_URL)
        .bearer_auth(access_token)
        .send()
        .await?;
    if !resp.status().is_success() {
        return Err(anyhow!("userinfo failed: {}", resp.status()));
    }
    Ok(resp.json().await?)
}

async fn wait_for_oauth_callback(
    listener: TcpListener,
    expected_state: &str,
) -> Result<String, anyhow::Error> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(180);

    loop {
        let (mut stream, _) = tokio::time::timeout_at(deadline, listener.accept())
            .await
            .map_err(|_| anyhow!("Timeout attesa login Google nel browser"))??;

        let mut buf = [0u8; 4096];
        let n = stream.read(&mut buf).await?;
        if n == 0 {
            continue;
        }
        let req = String::from_utf8_lossy(&buf[..n]);
        let first_line = req.lines().next().unwrap_or_default();
        let path = first_line.split_whitespace().nth(1).unwrap_or("/");
        let Ok(parsed) = reqwest::Url::parse(&format!("http://127.0.0.1{path}")) else {
            continue;
        };

        // Ignore browser prefetch / favicon.ico requests (mirrors Windows OAuthHttpServer).
        if parsed.path() != "/callback" {
            let not_found = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(not_found.as_bytes()).await;
            let _ = stream.shutdown().await;
            continue;
        }

        let mut code = None;
        let mut state = None;
        let mut error = None;
        for (k, v) in parsed.query_pairs() {
            match k.as_ref() {
                "code" => code = Some(v.into_owned()),
                "state" => state = Some(v.into_owned()),
                "error" => error = Some(v.into_owned()),
                _ => {}
            }
        }

        let (ok, html) = if let Some(err) = error {
            (
                false,
                format!("<h2>Accesso Google annullato</h2><p>{err}</p>"),
            )
        } else if state.as_deref() != Some(expected_state) {
            (
                false,
                "<h2>Errore di sicurezza (state non valido)</h2>".to_string(),
            )
        } else if code.is_some() {
            (
                true,
                "<h2>Accesso Google completato!</h2><p>Puoi chiudere questa scheda e tornare su RQuickShare.</p>".to_string(),
            )
        } else {
            (false, "<h2>Codice OAuth mancante</h2>".to_string())
        };

        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\n\r\n<!doctype html><html><body style='font-family:sans-serif;padding:2rem;background:#111;color:#eee'>{html}</body></html>"
        );
        let _ = stream.write_all(response.as_bytes()).await;
        let _ = stream.shutdown().await;

        if !ok {
            return Err(anyhow!("Autenticazione Google non completata"));
        }
        return code.ok_or_else(|| anyhow!("Codice OAuth mancante"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_grants_nearby_recognizes_both_google_scopes() {
        assert!(scope_grants_nearby(Some(
            "openid email https://www.googleapis.com/auth/nearbysharing-pa"
        )));
        assert!(scope_grants_nearby(Some(
            "https://www.googleapis.com/auth/nearbysharingsdk profile"
        )));
        assert!(!scope_grants_nearby(Some("openid email profile")));
        assert!(!scope_grants_nearby(None));
    }

    #[tokio::test]
    async fn oauth_callback_ignores_favicon_before_real_callback() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let srv = tokio::spawn(async move { wait_for_oauth_callback(listener, "st123").await });

        // First: browser requests /favicon.ico (must be ignored with 404, not fail OAuth).
        let mut s1 = tokio::net::TcpStream::connect(addr).await.unwrap();
        s1.write_all(b"GET /favicon.ico HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
            .await
            .unwrap();
        let mut r1 = vec![0u8; 256];
        let n1 = s1.read(&mut r1).await.unwrap();
        assert!(String::from_utf8_lossy(&r1[..n1]).starts_with("HTTP/1.1 404"));

        // Second: real /callback?code=abc&state=st123 arrives.
        let mut s2 = tokio::net::TcpStream::connect(addr).await.unwrap();
        s2.write_all(b"GET /callback?code=abc999&state=st123 HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
            .await
            .unwrap();
        let mut r2 = vec![0u8; 512];
        let n2 = s2.read(&mut r2).await.unwrap();
        assert!(String::from_utf8_lossy(&r2[..n2]).starts_with("HTTP/1.1 200"));

        let code = srv.await.unwrap().unwrap();
        assert_eq!(code, "abc999");
    }
}
