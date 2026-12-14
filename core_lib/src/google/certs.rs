//! Cryptographic implementation of Google Quick Share / Nearby Share
//! certificates (`PrivateCertificate`, `PublicCertificate`,
//! `EncryptedMetadata`, `PairedKeyVerification`) matching `google/nearby`
//! (`sharing/certificates/*` and `sharing/paired_key_verification_runner.cc`).

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use aes::Aes256;
use aes_gcm::aead::{Aead, KeyInit as AeadKeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use anyhow::{anyhow, Context};
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use ctr::cipher::{KeyIvInit, StreamCipher};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use once_cell::sync::Lazy;
use p256::ecdsa::signature::{Signer, Verifier};
use p256::ecdsa::{DerSignature, SigningKey, VerifyingKey};
use p256::pkcs8::{DecodePrivateKey, DecodePublicKey, EncodePrivateKey, EncodePublicKey};
use p256::{PublicKey, SecretKey};
use prost::Message;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use ts_rs::TS;

use crate::nearby_sharing_proto::{EncryptedMetadata, PublicCertificate as RpcPublicCertificate, Timestamp};
use crate::sharing_nearby::PublicCertificate as WirePublicCertificate;

type Aes256Ctr = ctr::Ctr128BE<Aes256>;
type HmacSha256 = Hmac<Sha256>;

pub const CERT_VALIDITY_SECS: i64 = 72 * 3600; // 72 hours (Google spec)
pub const NUM_PRIVATE_CERTIFICATES: usize = 3;
pub const SECRET_KEY_LEN: usize = 32;
pub const CERT_ID_LEN: usize = 32;
pub const METADATA_ENCRYPTION_KEY_LEN: usize = 14;
pub const METADATA_SALT_LEN: usize = 2;
pub const METADATA_KEY_TAG_LEN: usize = 32;
pub const AUTH_TOKEN_HASH_LEN: usize = 6;
pub const AES_GCM_KEY_LEN: usize = 32;
pub const AES_GCM_IV_LEN: usize = 12;
pub const AES_CTR_IV_LEN: usize = 16;
pub const PUBLIC_CERT_TOLERANCE_SECS: i64 = 30 * 60; // 30 min clock-skew tolerance

pub const SENDER_VERIFICATION_PREFIX: u8 = 0x01;
pub const RECEIVER_VERIFICATION_PREFIX: u8 = 0x02;

/// Global certificate & Google personal-device manager shared across BLE, mDNS,
/// inbound, outbound, and Tauri commands.
pub static GLOBAL_CERT_MANAGER: Lazy<Arc<CertificateManager>> =
    Lazy::new(|| Arc::new(CertificateManager::load_or_default()));

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn gen_random_bytes(len: usize) -> Vec<u8> {
    let mut out = vec![0u8; len];
    rand::rng().fill_bytes(&mut out);
    out
}

/// `DeriveNearbyShareKey`: HKDF-SHA256 with empty salt & empty info.
pub fn derive_nearby_share_key(key: &[u8], out_len: usize) -> Result<Vec<u8>, anyhow::Error> {
    let hkdf = Hkdf::<Sha256>::new(None, key);
    let mut okm = vec![0u8; out_len];
    hkdf.expand(&[], &mut okm)
        .map_err(|e| anyhow!("HKDF expand failed: {e}"))?;
    Ok(okm)
}

/// `ComputeAuthenticationTokenHash`: HKDF-SHA256(ikm=auth_token, salt=secret_key, info="", len=6).
pub fn compute_auth_token_hash(
    authentication_token: &[u8],
    secret_key: &[u8],
) -> Result<Vec<u8>, anyhow::Error> {
    let hkdf = Hkdf::<Sha256>::new(Some(secret_key), authentication_token);
    let mut okm = vec![0u8; AUTH_TOKEN_HASH_LEN];
    hkdf.expand(&[], &mut okm)
        .map_err(|e| anyhow!("HKDF auth token hash failed: {e}"))?;
    Ok(okm)
}

/// `CreateMetadataEncryptionKeyTag`: HMAC-SHA256(key=0x00*32, msg=metadata_encryption_key).
pub fn create_metadata_encryption_key_tag(metadata_encryption_key: &[u8]) -> Vec<u8> {
    let zero_key = [0u8; METADATA_KEY_TAG_LEN];
    let mut mac = <HmacSha256 as Mac>::new_from_slice(&zero_key).expect("32-byte key valid");
    mac.update(metadata_encryption_key);
    mac.finalize().into_bytes().to_vec()
}

/// AES-256-CTR encrypt/decrypt for the 14-byte metadata encryption key.
fn aes_ctr_transform(secret_key: &[u8], salt: &[u8], input: &[u8]) -> Result<Vec<u8>, anyhow::Error> {
    if secret_key.len() != SECRET_KEY_LEN {
        return Err(anyhow!("invalid secret_key length {}", secret_key.len()));
    }
    if salt.len() != METADATA_SALT_LEN {
        return Err(anyhow!("invalid salt length {}", salt.len()));
    }
    let iv = derive_nearby_share_key(salt, AES_CTR_IV_LEN)?;
    let mut cipher = Aes256Ctr::new_from_slices(secret_key, &iv)
        .map_err(|e| anyhow!("AES-CTR init failed: {e}"))?;
    let mut buf = input.to_vec();
    cipher.apply_keystream(&mut buf);
    Ok(buf)
}

/// Encrypts serialized `EncryptedMetadata` with AES-256-GCM matching `google/nearby`.
fn encrypt_metadata_payload(
    plaintext: &[u8],
    metadata_encryption_key: &[u8],
    secret_key: &[u8],
) -> Result<Vec<u8>, anyhow::Error> {
    let derived_key = derive_nearby_share_key(metadata_encryption_key, AES_GCM_KEY_LEN)?;
    let nonce_bytes = derive_nearby_share_key(secret_key, AES_GCM_IV_LEN)?;
    let cipher = Aes256Gcm::new_from_slice(&derived_key)
        .map_err(|e| anyhow!("AES-GCM key init failed: {e}"))?;
    let nonce = Nonce::from_slice(&nonce_bytes);
    cipher
        .encrypt(nonce, plaintext)
        .map_err(|e| anyhow!("AES-GCM encrypt failed: {e}"))
}

/// Decrypts `encrypted_metadata_bytes` with AES-256-GCM matching `google/nearby`.
fn decrypt_metadata_payload(
    ciphertext: &[u8],
    metadata_encryption_key: &[u8],
    secret_key: &[u8],
) -> Result<Vec<u8>, anyhow::Error> {
    let derived_key = derive_nearby_share_key(metadata_encryption_key, AES_GCM_KEY_LEN)?;
    let nonce_bytes = derive_nearby_share_key(secret_key, AES_GCM_IV_LEN)?;
    let cipher = Aes256Gcm::new_from_slice(&derived_key)
        .map_err(|e| anyhow!("AES-GCM key init failed: {e}"))?;
    let nonce = Nonce::from_slice(&nonce_bytes);
    cipher
        .decrypt(nonce, ciphertext)
        .map_err(|e| anyhow!("AES-GCM decrypt failed: {e}"))
}

/// Local device private certificate (persisted in app config).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrivateCertificate {
    pub id: Vec<u8>,
    pub not_before: i64,
    pub not_after: i64,
    pub pkcs8_private_key: Vec<u8>,
    pub spki_public_key: Vec<u8>,
    pub secret_key: Vec<u8>,
    pub metadata_encryption_key: Vec<u8>,
    pub device_name: String,
    pub full_name: String,
    pub account_name: String,
    pub obfuscated_gaia_id: String,
    pub icon_url: String,
    pub bluetooth_mac_address: Vec<u8>,
    pub for_self_share: bool,
    #[serde(default)]
    pub consumed_salts: Vec<[u8; 2]>,
}

impl PrivateCertificate {
    pub fn generate(
        not_before: i64,
        device_name: String,
        full_name: String,
        account_name: String,
        obfuscated_gaia_id: String,
        icon_url: String,
        bluetooth_mac_address: Vec<u8>,
        for_self_share: bool,
    ) -> Result<Self, anyhow::Error> {
        let secret = SecretKey::random(&mut p256::elliptic_curve::rand_core::OsRng);
        let public = secret.public_key();
        let pkcs8_private_key = secret
            .to_pkcs8_der()
            .map_err(|e| anyhow!("PKCS#8 encode failed: {e}"))?
            .as_bytes()
            .to_vec();
        let spki_public_key = public
            .to_public_key_der()
            .map_err(|e| anyhow!("SPKI encode failed: {e}"))?
            .as_bytes()
            .to_vec();

        let secret_key = gen_random_bytes(SECRET_KEY_LEN);
        let id = Sha256::digest(&secret_key).to_vec();
        let metadata_encryption_key = gen_random_bytes(METADATA_ENCRYPTION_KEY_LEN);

        Ok(Self {
            id,
            not_before,
            not_after: not_before + CERT_VALIDITY_SECS,
            pkcs8_private_key,
            spki_public_key,
            secret_key,
            metadata_encryption_key,
            device_name,
            full_name,
            account_name,
            obfuscated_gaia_id,
            icon_url,
            bluetooth_mac_address,
            for_self_share,
            consumed_salts: Vec::new(),
        })
    }

    pub fn is_valid_at(&self, now: i64) -> bool {
        now >= self.not_before && now < self.not_after
    }

    pub fn unencrypted_metadata(&self) -> EncryptedMetadata {
        EncryptedMetadata {
            device_name: self.device_name.clone(),
            full_name: self.full_name.clone(),
            icon_url: self.icon_url.clone(),
            bluetooth_mac_address: self.bluetooth_mac_address.clone(),
            obfuscated_gaia_id: self.obfuscated_gaia_id.clone(),
            account_name: self.account_name.clone(),
            model_name: "Linux".to_string(),
            vendor_id: 0,
            icon_token: String::new(),
        }
    }

    /// Exports this private certificate to a Google Nearby Sharing RPC `PublicCertificate`.
    pub fn to_rpc_public_certificate(&self) -> Result<RpcPublicCertificate, anyhow::Error> {
        let meta_bytes = self.unencrypted_metadata().encode_to_vec();
        let encrypted_metadata_bytes =
            encrypt_metadata_payload(&meta_bytes, &self.metadata_encryption_key, &self.secret_key)?;
        let tag = create_metadata_encryption_key_tag(&self.metadata_encryption_key);

        Ok(RpcPublicCertificate {
            secret_id: self.id.clone(),
            secret_key: self.secret_key.clone(),
            public_key: self.spki_public_key.clone(),
            start_time: Some(Timestamp {
                seconds: self.not_before,
                nanos: 0,
            }),
            end_time: Some(Timestamp {
                seconds: self.not_after,
                nanos: 0,
            }),
            for_selected_contacts: false,
            metadata_encryption_key: self.metadata_encryption_key.clone(),
            encrypted_metadata_bytes,
            metadata_encryption_key_tag: tag,
            for_self_share: self.for_self_share,
            binding_id: String::new(),
        })
    }

    /// Exports to the wire-format `CertificateInfoFrame::PublicCertificate` (millis timestamps).
    pub fn to_wire_public_certificate(&self) -> Result<WirePublicCertificate, anyhow::Error> {
        let rpc = self.to_rpc_public_certificate()?;
        Ok(WirePublicCertificate {
            secret_id: Some(rpc.secret_id),
            authenticity_key: Some(rpc.secret_key),
            public_key: Some(rpc.public_key),
            start_time: Some(self.not_before * 1000),
            end_time: Some(self.not_after * 1000),
            encrypted_metadata_bytes: Some(rpc.encrypted_metadata_bytes),
            metadata_encryption_key_tag: Some(rpc.metadata_encryption_key_tag),
        })
    }

    /// Encrypts the 14-byte `metadata_encryption_key` with a fresh 2-byte salt
    /// for inclusion in a BLE/mDNS Self-Share advertisement.
    pub fn encrypt_metadata_key(&mut self) -> Result<([u8; 2], [u8; 14]), anyhow::Error> {
        let mut salt = [0u8; 2];
        for _ in 0..128 {
            rand::rng().fill_bytes(&mut salt);
            if !self.consumed_salts.contains(&salt) {
                break;
            }
        }
        if self.consumed_salts.len() < 32768 {
            self.consumed_salts.push(salt);
        }
        let enc = aes_ctr_transform(&self.secret_key, &salt, &self.metadata_encryption_key)?;
        let enc_arr: [u8; 14] = enc
            .try_into()
            .map_err(|_| anyhow!("encrypted metadata key length mismatch"))?;
        Ok((salt, enc_arr))
    }

    /// Signs `payload` with ECDSA-SHA256 returning ASN.1 DER signature bytes.
    pub fn sign(&self, payload: &[u8]) -> Result<Vec<u8>, anyhow::Error> {
        let sk = SecretKey::from_pkcs8_der(&self.pkcs8_private_key)
            .map_err(|e| anyhow!("PKCS#8 decode failed: {e}"))?;
        let signing_key = SigningKey::from(sk);
        let sig: DerSignature = signing_key.sign(payload);
        Ok(sig.as_bytes().to_vec())
    }

    pub fn hash_authentication_token(&self, raw_auth_token: &[u8]) -> Result<Vec<u8>, anyhow::Error> {
        compute_auth_token_hash(raw_auth_token, &self.secret_key)
    }
}

/// Stored remote public certificate (from Google `ListPublicCertificates`,
/// offline `CertificateInfoFrame`, or manual personal-device import).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredPublicCertificate {
    pub secret_id: Vec<u8>,
    pub secret_key: Vec<u8>,
    pub public_key: Vec<u8>,
    pub start_time_secs: i64,
    pub end_time_secs: i64,
    pub encrypted_metadata_bytes: Vec<u8>,
    pub metadata_encryption_key_tag: Vec<u8>,
    pub for_self_share: bool,
    #[serde(default)]
    pub binding_id: String,
    /// Optional human label if imported manually or already resolved once.
    #[serde(default)]
    pub known_device_name: Option<String>,
    #[serde(default)]
    pub known_account_name: Option<String>,
    #[serde(default)]
    pub known_full_name: Option<String>,
    #[serde(default)]
    pub source: String, // "google" | "offline" | "manual"
}

impl StoredPublicCertificate {
    pub fn from_rpc(c: &RpcPublicCertificate, source: &str) -> Self {
        let mut s = Self {
            secret_id: c.secret_id.clone(),
            secret_key: c.secret_key.clone(),
            public_key: c.public_key.clone(),
            start_time_secs: c.start_time.as_ref().map(|t| t.seconds).unwrap_or(0),
            end_time_secs: c.end_time.as_ref().map(|t| t.seconds).unwrap_or(0),
            encrypted_metadata_bytes: c.encrypted_metadata_bytes.clone(),
            metadata_encryption_key_tag: c.metadata_encryption_key_tag.clone(),
            for_self_share: c.for_self_share,
            binding_id: c.binding_id.clone(),
            known_device_name: None,
            known_account_name: None,
            known_full_name: None,
            source: source.to_string(),
        };
        // If metadata_encryption_key was included (e.g., local export bundle), pre-resolve metadata.
        if c.metadata_encryption_key.len() == METADATA_ENCRYPTION_KEY_LEN {
            if let Ok(plain) = decrypt_metadata_payload(
                &c.encrypted_metadata_bytes,
                &c.metadata_encryption_key,
                &c.secret_key,
            ) {
                if let Ok(meta) = EncryptedMetadata::decode(&*plain) {
                    if !meta.device_name.is_empty() {
                        s.known_device_name = Some(meta.device_name);
                    }
                    if !meta.account_name.is_empty() {
                        s.known_account_name = Some(meta.account_name);
                    }
                    if !meta.full_name.is_empty() {
                        s.known_full_name = Some(meta.full_name);
                    }
                }
            }
        }
        s
    }

    pub fn from_wire(c: &WirePublicCertificate, for_self_share: bool) -> Option<Self> {
        Some(Self {
            secret_id: c.secret_id.clone()?,
            secret_key: c.authenticity_key.clone()?,
            public_key: c.public_key.clone()?,
            start_time_secs: c.start_time.unwrap_or(0) / 1000,
            end_time_secs: c.end_time.unwrap_or(0) / 1000,
            encrypted_metadata_bytes: c.encrypted_metadata_bytes.clone()?,
            metadata_encryption_key_tag: c.metadata_encryption_key_tag.clone()?,
            for_self_share,
            binding_id: String::new(),
            known_device_name: None,
            known_account_name: None,
            known_full_name: None,
            source: "offline".to_string(),
        })
    }

    pub fn is_valid_at(&self, now: i64) -> bool {
        self.start_time_secs < self.end_time_secs
            && now >= self.start_time_secs - PUBLIC_CERT_TOLERANCE_SECS
            && now < self.end_time_secs + PUBLIC_CERT_TOLERANCE_SECS
    }
}

/// A remote `PublicCertificate` successfully decrypted against an observed
/// advertisement `(salt, encrypted_metadata_key)`.
#[derive(Debug, Clone)]
pub struct DecryptedPublicCertificate {
    pub secret_id: Vec<u8>,
    pub secret_key: Vec<u8>,
    pub public_key: Vec<u8>,
    pub metadata: EncryptedMetadata,
    pub for_self_share: bool,
    pub binding_id: String,
}

impl DecryptedPublicCertificate {
    pub fn decrypt_from(
        cert: &StoredPublicCertificate,
        salt: &[u8; 2],
        encrypted_metadata_key: &[u8; 14],
    ) -> Option<Self> {
        if cert.secret_key.len() != SECRET_KEY_LEN
            || cert.secret_id.len() != CERT_ID_LEN
            || cert.metadata_encryption_key_tag.len() != METADATA_KEY_TAG_LEN
            || cert.encrypted_metadata_bytes.is_empty()
            || cert.public_key.is_empty()
        {
            return None;
        }

        // 1. Decrypt the 14-byte metadata encryption key with AES-256-CTR.
        let decrypted_key =
            aes_ctr_transform(&cert.secret_key, salt, encrypted_metadata_key).ok()?;

        // 2. Verify commitment tag: HMAC-SHA256(0x00*32, decrypted_key) == tag.
        let expected_tag = create_metadata_encryption_key_tag(&decrypted_key);
        if expected_tag != cert.metadata_encryption_key_tag {
            return None;
        }

        // 3. Decrypt EncryptedMetadata protobuf with AES-256-GCM.
        let decrypted_meta = decrypt_metadata_payload(
            &cert.encrypted_metadata_bytes,
            &decrypted_key,
            &cert.secret_key,
        )
        .ok()?;
        let metadata = EncryptedMetadata::decode(&*decrypted_meta).ok()?;

        Some(Self {
            secret_id: cert.secret_id.clone(),
            secret_key: cert.secret_key.clone(),
            public_key: cert.public_key.clone(),
            metadata,
            for_self_share: cert.for_self_share,
            binding_id: cert.binding_id.clone(),
        })
    }

    pub fn verify_signature(&self, payload: &[u8], signature_der: &[u8]) -> bool {
        let Ok(pk) = PublicKey::from_public_key_der(&self.public_key) else {
            return false;
        };
        let verifying_key = VerifyingKey::from(&pk);
        let Ok(sig) = DerSignature::from_bytes(signature_der) else {
            return false;
        };
        verifying_key.verify(payload, &sig).is_ok()
    }

    pub fn hash_authentication_token(&self, raw_auth_token: &[u8]) -> Result<Vec<u8>, anyhow::Error> {
        compute_auth_token_hash(raw_auth_token, &self.secret_key)
    }
}

#[derive(Debug, Clone)]
pub struct ResolvedPersonalDevice {
    pub device_name: String,
    pub full_name: Option<String>,
    pub account_name: Option<String>,
    pub bluetooth_mac: Option<[u8; 6]>,
    pub for_self_share: bool,
    pub certificate: DecryptedPublicCertificate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairedKeyVerificationOutcome {
    /// Both peer signature and auth-token hash verified against known personal certificate.
    VerifiedPersonal,
    /// Could not verify (unknown peer / "Everyone" mode) — fall back to PIN/manual consent.
    Unable,
    /// Known certificate failed cryptographic verification.
    Failed,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PersonalDeviceSummary {
    pub secret_id_hex: String,
    pub device_name: String,
    pub account_name: Option<String>,
    pub full_name: Option<String>,
    pub for_self_share: bool,
    pub valid_until_unix: i64,
    pub source: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PersistedGoogleState {
    pub device_id: String,
    pub account_email: Option<String>,
    pub account_name: Option<String>,
    pub account_gaia_id: Option<String>,
    pub account_avatar_url: Option<String>,
    pub oauth_client_id: Option<String>,
    pub oauth_client_secret: Option<String>,
    pub access_token: Option<String>,
    pub refresh_token: Option<String>,
    pub token_expires_at: i64,
    pub last_sync_unix: Option<i64>,
    pub last_sync_note: Option<String>,
    pub registered_with_google: bool,
    #[serde(default)]
    pub token_has_nearby_scope: bool,
    #[serde(default)]
    pub private_certs: Vec<PrivateCertificate>,
    #[serde(default)]
    pub public_certs: Vec<StoredPublicCertificate>,
}

/// Shareable offline personal-device certificate bundle (Base64-encoded JSON)
/// for pairing two devices without Google's restricted first-party OAuth scope.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfflineCertBundle {
    pub version: u8,
    pub device_name: String,
    pub account_name: Option<String>,
    pub public_certificates_b64: Vec<String>,
}

pub struct CertificateManager {
    state: RwLock<PersistedGoogleState>,
    storage_path: PathBuf,
}

impl CertificateManager {
    pub fn default_storage_path() -> PathBuf {
        let base = directories::ProjectDirs::from("dev", "mandre", "rquickshare")
            .map(|d| d.config_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("google_personal_devices.json")
    }

    pub fn load_or_default() -> Self {
        Self::load_from_path(Self::default_storage_path())
    }

    pub fn load_from_path(storage_path: PathBuf) -> Self {
        let mut state: PersistedGoogleState = fs::read_to_string(&storage_path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();

        if state.device_id.is_empty() {
            state.device_id = format!("rqs-{}", hex::encode(gen_random_bytes(8)));
        }

        let mgr = Self {
            state: RwLock::new(state),
            storage_path,
        };
        let _ = mgr.ensure_private_certificates();
        mgr
    }

    pub fn save(&self) -> Result<(), anyhow::Error> {
        if let Some(parent) = self.storage_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let guard = self.state.read().unwrap();
        let json = serde_json::to_string_pretty(&*guard)?;
        fs::write(&self.storage_path, json)?;
        Ok(())
    }

    pub fn snapshot(&self) -> PersistedGoogleState {
        self.state.read().unwrap().clone()
    }

    pub fn update_state<F>(&self, f: F) -> Result<(), anyhow::Error>
    where
        F: FnOnce(&mut PersistedGoogleState),
    {
        {
            let mut guard = self.state.write().unwrap();
            f(&mut guard);
        }
        self.save()
    }

    /// Ensures we always have `NUM_PRIVATE_CERTIFICATES` (3) valid staggered
    /// 72-hour `PrivateCertificate`s ready for Self-Share advertising & signing.
    pub fn ensure_private_certificates(&self) -> Result<(), anyhow::Error> {
        let now = now_unix_secs();
        let device_name = crate::get_device_name();
        let bt_mac = get_local_bt_mac_bytes().unwrap_or_default();

        let changed = {
            let mut guard = self.state.write().unwrap();
            guard.private_certs.retain(|c| c.not_after > now);

            let full_name = guard
                .account_name
                .clone()
                .unwrap_or_else(|| device_name.clone());
            let account_name = guard.account_email.clone().unwrap_or_default();
            let gaia_id = guard.account_gaia_id.clone().unwrap_or_default();
            let icon_url = guard.account_avatar_url.clone().unwrap_or_default();

            let mut added = false;
            while guard.private_certs.len() < NUM_PRIVATE_CERTIFICATES {
                let start = guard
                    .private_certs
                    .iter()
                    .map(|c| c.not_after)
                    .max()
                    .unwrap_or(now - 60);
                let cert = PrivateCertificate::generate(
                    start,
                    device_name.clone(),
                    full_name.clone(),
                    account_name.clone(),
                    gaia_id.clone(),
                    icon_url.clone(),
                    bt_mac.clone(),
                    true,
                )?;
                guard.private_certs.push(cert);
                added = true;
            }
            added
        };

        if changed {
            let _ = self.save();
        }
        Ok(())
    }

    /// Regenerates local private certificates (e.g. after Google account login
    /// or device name change) so metadata reflects the new identity.
    pub fn rotate_private_certificates(&self) -> Result<(), anyhow::Error> {
        {
            let mut guard = self.state.write().unwrap();
            guard.private_certs.clear();
        }
        self.ensure_private_certificates()
    }

    /// Exports local `PrivateCertificate`s as Google RPC `PublicCertificate`s
    /// for uploading via `UpdateDevice`.
    pub fn export_rpc_public_certificates(&self) -> Result<Vec<RpcPublicCertificate>, anyhow::Error> {
        self.ensure_private_certificates()?;
        let guard = self.state.read().unwrap();
        let mut out = Vec::with_capacity(guard.private_certs.len());
        for cert in &guard.private_certs {
            out.push(cert.to_rpc_public_certificate()?);
        }
        Ok(out)
    }

    /// Exports local `PrivateCertificate`s for offline `CertificateInfoFrame`.
    pub fn export_wire_public_certificates(&self) -> Result<Vec<WirePublicCertificate>, anyhow::Error> {
        self.ensure_private_certificates()?;
        let guard = self.state.read().unwrap();
        let mut out = Vec::with_capacity(guard.private_certs.len());
        for cert in &guard.private_certs {
            out.push(cert.to_wire_public_certificate()?);
        }
        Ok(out)
    }

    /// Produces a shareable Base64 bundle of this PC's public certificates for
    /// offline pairing with another personal device.
    pub fn export_offline_bundle(&self) -> Result<String, anyhow::Error> {
        let certs = self.export_rpc_public_certificates()?;
        let guard = self.state.read().unwrap();
        let bundle = OfflineCertBundle {
            version: 1,
            device_name: crate::get_device_name(),
            account_name: guard.account_email.clone(),
            public_certificates_b64: certs
                .iter()
                .map(|c| URL_SAFE_NO_PAD.encode(c.encode_to_vec()))
                .collect(),
        };
        let json = serde_json::to_vec(&bundle)?;
        Ok(STANDARD.encode(json))
    }

    /// Imports an offline certificate bundle from another personal device.
    pub fn import_offline_bundle(&self, encoded: &str) -> Result<usize, anyhow::Error> {
        let raw = STANDARD
            .decode(encoded.trim())
            .context("invalid Base64 certificate bundle")?;
        let bundle: OfflineCertBundle =
            serde_json::from_slice(&raw).context("invalid certificate bundle JSON")?;
        let mut rpc_certs = Vec::new();
        for b64 in &bundle.public_certificates_b64 {
            let bytes = URL_SAFE_NO_PAD
                .decode(b64)
                .or_else(|_| STANDARD.decode(b64))
                .context("invalid certificate protobuf base64")?;
            let cert = RpcPublicCertificate::decode(&*bytes)
                .context("invalid PublicCertificate protobuf")?;
            rpc_certs.push(cert);
        }
        let added = self.upsert_rpc_public_certificates(
            &rpc_certs,
            "manual",
            Some(bundle.device_name),
            bundle.account_name,
        )?;
        Ok(added)
    }

    /// Stores remote public certificates received from Google API or offline pairing.
    pub fn upsert_rpc_public_certificates(
        &self,
        certs: &[RpcPublicCertificate],
        source: &str,
        fallback_device_name: Option<String>,
        fallback_account_name: Option<String>,
    ) -> Result<usize, anyhow::Error> {
        let mut added = 0usize;
        {
            let mut guard = self.state.write().unwrap();
            let mut existing_ids: HashSet<Vec<u8>> = guard
                .public_certs
                .iter()
                .map(|c| c.secret_id.clone())
                .collect();

            for c in certs {
                if c.secret_id.len() != CERT_ID_LEN || c.secret_key.len() != SECRET_KEY_LEN {
                    continue;
                }
                let mut stored = StoredPublicCertificate::from_rpc(c, source);
                if stored.known_device_name.is_none() {
                    stored.known_device_name = fallback_device_name.clone();
                }
                if stored.known_account_name.is_none() {
                    stored.known_account_name = fallback_account_name.clone();
                }
                if existing_ids.insert(stored.secret_id.clone()) {
                    guard.public_certs.push(stored);
                    added += 1;
                } else if let Some(slot) = guard
                    .public_certs
                    .iter_mut()
                    .find(|p| p.secret_id == stored.secret_id)
                {
                    *slot = stored;
                }
            }
        }
        self.save()?;
        Ok(added)
    }

    /// Stores remote public certificates received offline via `CertificateInfoFrame`.
    pub fn upsert_wire_public_certificates(
        &self,
        certs: &[WirePublicCertificate],
        device_name: Option<String>,
        for_self_share: bool,
    ) -> Result<usize, anyhow::Error> {
        let mut added = 0usize;
        {
            let mut guard = self.state.write().unwrap();
            for wc in certs {
                let Some(mut stored) = StoredPublicCertificate::from_wire(wc, for_self_share) else {
                    continue;
                };
                if stored.known_device_name.is_none() {
                    stored.known_device_name = device_name.clone();
                }
                if let Some(slot) = guard
                    .public_certs
                    .iter_mut()
                    .find(|p| p.secret_id == stored.secret_id)
                {
                    *slot = stored;
                } else {
                    guard.public_certs.push(stored);
                    added += 1;
                }
            }
        }
        if added > 0 {
            let _ = self.save();
        }
        Ok(added)
    }

    pub fn remove_public_certificate(&self, secret_id_hex: &str) -> Result<bool, anyhow::Error> {
        let removed = {
            let mut guard = self.state.write().unwrap();
            let before = guard.public_certs.len();
            guard
                .public_certs
                .retain(|c| hex::encode(&c.secret_id) != secret_id_hex);
            guard.public_certs.len() != before
        };
        if removed {
            self.save()?;
        }
        Ok(removed)
    }

    /// Removes expired remote public certificates (mirrors Windows Nearby
    /// Sharing's `RemoveExpiredPublicCertificates` scheduler).
    pub fn remove_expired_public_certificates(&self) -> Result<usize, anyhow::Error> {
        let now = now_unix_secs();
        let removed = {
            let mut guard = self.state.write().unwrap();
            let before = guard.public_certs.len();
            guard.public_certs.retain(|c| c.is_valid_at(now));
            before.saturating_sub(guard.public_certs.len())
        };
        if removed > 0 {
            self.save()?;
        }
        Ok(removed)
    }

    /// Returns a fresh `(salt, encrypted_metadata_key)` for Self-Share BLE/mDNS advertising.
    pub fn next_self_share_advertisement_identity(&self) -> Option<[u8; 16]> {
        let _ = self.ensure_private_certificates();
        let now = now_unix_secs();
        let mut guard = self.state.write().unwrap();
        let idx = guard
            .private_certs
            .iter()
            .position(|c| c.for_self_share && c.is_valid_at(now))
            .unwrap_or(0);
        let cert = guard.private_certs.get_mut(idx)?;
        let (salt, enc_key) = cert.encrypt_metadata_key().ok()?;
        let mut identity = [0u8; 16];
        identity[..2].copy_from_slice(&salt);
        identity[2..].copy_from_slice(&enc_key);
        Some(identity)
    }

    /// Attempts to decrypt a hidden (`has_device_name == false`) Quick Share
    /// BLE or mDNS advertisement against all stored `PublicCertificate`s.
    pub fn resolve_encrypted_advertisement(
        &self,
        salt: &[u8; 2],
        encrypted_metadata_key: &[u8; 14],
    ) -> Option<ResolvedPersonalDevice> {
        let now = now_unix_secs();
        let mut matched_idx = None;
        let mut decrypted = None;

        {
            let guard = self.state.read().unwrap();
            for (idx, cert) in guard.public_certs.iter().enumerate() {
                if !cert.is_valid_at(now) {
                    continue;
                }
                if let Some(d) =
                    DecryptedPublicCertificate::decrypt_from(cert, salt, encrypted_metadata_key)
                {
                    matched_idx = Some(idx);
                    decrypted = Some(d);
                    break;
                }
            }
        }

        let dec = decrypted?;
        // Cache resolved human-readable names back onto the stored certificate.
        if let Some(idx) = matched_idx {
            let mut guard = self.state.write().unwrap();
            if let Some(slot) = guard.public_certs.get_mut(idx) {
                if !dec.metadata.device_name.is_empty() {
                    slot.known_device_name = Some(dec.metadata.device_name.clone());
                }
                if !dec.metadata.account_name.is_empty() {
                    slot.known_account_name = Some(dec.metadata.account_name.clone());
                }
                if !dec.metadata.full_name.is_empty() {
                    slot.known_full_name = Some(dec.metadata.full_name.clone());
                }
            }
            drop(guard);
            let _ = self.save();
        }

        let bluetooth_mac = if dec.metadata.bluetooth_mac_address.len() == 6 {
            let arr: [u8; 6] = dec.metadata.bluetooth_mac_address.as_slice().try_into().ok()?;
            arr.iter().any(|&b| b != 0).then_some(arr)
        } else {
            None
        };

        let device_name = if !dec.metadata.device_name.is_empty() {
            dec.metadata.device_name.clone()
        } else if !dec.metadata.full_name.is_empty() {
            dec.metadata.full_name.clone()
        } else {
            "Dispositivo personale".to_string()
        };

        Some(ResolvedPersonalDevice {
            device_name,
            full_name: (!dec.metadata.full_name.is_empty()).then(|| dec.metadata.full_name.clone()),
            account_name: (!dec.metadata.account_name.is_empty())
                .then(|| dec.metadata.account_name.clone()),
            bluetooth_mac,
            for_self_share: dec.for_self_share,
            certificate: dec,
        })
    }

    /// Signs the UKEY2 auth token for `PairedKeyEncryptionFrame.signed_data`.
    pub fn sign_paired_key_token(&self, is_incoming: bool, raw_auth_token: &[u8]) -> Option<Vec<u8>> {
        let _ = self.ensure_private_certificates();
        let now = now_unix_secs();
        let guard = self.state.read().unwrap();
        let cert = guard
            .private_certs
            .iter()
            .find(|c| c.is_valid_at(now))
            .or_else(|| guard.private_certs.first())?;
        let mut padded = Vec::with_capacity(1 + raw_auth_token.len());
        padded.push(if is_incoming {
            RECEIVER_VERIFICATION_PREFIX
        } else {
            SENDER_VERIFICATION_PREFIX
        });
        padded.extend_from_slice(raw_auth_token);
        cert.sign(&padded).ok()
    }

    /// Computes `PairedKeyEncryptionFrame.secret_id_hash` for a known remote
    /// personal device certificate.
    pub fn hash_auth_token_for_remote(
        &self,
        remote_cert: Option<&DecryptedPublicCertificate>,
        raw_auth_token: &[u8],
    ) -> Option<Vec<u8>> {
        remote_cert?.hash_authentication_token(raw_auth_token).ok()
    }

    /// Verifies a remote `PairedKeyEncryptionFrame`:
    /// 1. Checks `secret_id_hash` against our local `PrivateCertificate`s (proves peer knows our public cert).
    /// 2. Checks `signed_data` / `optional_signed_data` against `known_remote_cert` or all stored `PublicCertificate`s!
    pub fn verify_remote_paired_key(
        &self,
        is_incoming: bool,
        raw_auth_token: &[u8],
        signed_data: &[u8],
        optional_signed_data: Option<&[u8]>,
        secret_id_hash: &[u8],
        known_remote_cert: Option<&DecryptedPublicCertificate>,
    ) -> (PairedKeyVerificationOutcome, Option<String>) {
        let now = now_unix_secs();
        let mut remote_padded = Vec::with_capacity(1 + raw_auth_token.len());
        remote_padded.push(if is_incoming {
            SENDER_VERIFICATION_PREFIX
        } else {
            RECEIVER_VERIFICATION_PREFIX
        });
        remote_padded.extend_from_slice(raw_auth_token);

        // 1. Check whether the peer hashed the auth token with one of our private certs.
        let guard = self.state.read().unwrap();
        let peer_knows_us = guard.private_certs.iter().any(|pc| {
            pc.hash_authentication_token(raw_auth_token)
                .map(|h| h == secret_id_hash)
                .unwrap_or(false)
        });

        // 2. If we already decrypted the peer's certificate during discovery, verify directly.
        if let Some(rc) = known_remote_cert {
            let sig_ok = rc.verify_signature(&remote_padded, signed_data)
                || optional_signed_data
                    .map(|opt| rc.verify_signature(&remote_padded, opt))
                    .unwrap_or(false);
            if sig_ok {
                return (
                    PairedKeyVerificationOutcome::VerifiedPersonal,
                    (!rc.metadata.device_name.is_empty()).then(|| rc.metadata.device_name.clone()),
                );
            }
            return (PairedKeyVerificationOutcome::Failed, None);
        }

        // 3. Otherwise (e.g., inbound connection from a personal device), test against all
        // stored valid public certificates!
        for pub_cert in &guard.public_certs {
            if !pub_cert.is_valid_at(now) {
                continue;
            }
            let Ok(pk) = PublicKey::from_public_key_der(&pub_cert.public_key) else {
                continue;
            };
            let vk = VerifyingKey::from(&pk);
            let sig_ok = DerSignature::from_bytes(signed_data)
                .map(|s| vk.verify(&remote_padded, &s).is_ok())
                .unwrap_or(false)
                || optional_signed_data
                    .and_then(|opt| DerSignature::from_bytes(opt).ok())
                    .map(|s| vk.verify(&remote_padded, &s).is_ok())
                    .unwrap_or(false);
            if sig_ok {
                info!(
                    "CertificateManager: verified remote personal device via PairedKeyEncryption (peer_knows_us={peer_knows_us}, self_share={})",
                    pub_cert.for_self_share
                );
                return (
                    PairedKeyVerificationOutcome::VerifiedPersonal,
                    pub_cert.known_device_name.clone(),
                );
            }
        }

        let _ = peer_knows_us;
        (PairedKeyVerificationOutcome::Unable, None)
    }

    pub fn list_personal_devices(&self) -> Vec<PersonalDeviceSummary> {
        let guard = self.state.read().unwrap();
        guard
            .public_certs
            .iter()
            .map(|c| PersonalDeviceSummary {
                secret_id_hex: hex::encode(&c.secret_id),
                device_name: c
                    .known_device_name
                    .clone()
                    .unwrap_or_else(|| format!("Dispositivo {}", &hex::encode(&c.secret_id)[..8])),
                account_name: c.known_account_name.clone(),
                full_name: c.known_full_name.clone(),
                for_self_share: c.for_self_share,
                valid_until_unix: c.end_time_secs,
                source: c.source.clone(),
            })
            .collect()
    }
}

/// Best-effort read of the local default Bluetooth adapter MAC address (for
/// embedding in `EncryptedMetadata.bluetooth_mac_address`).
fn get_local_bt_mac_bytes() -> Option<Vec<u8>> {
    // Read from sysfs without requiring an async D-Bus round-trip.
    let raw = fs::read_to_string("/sys/class/bluetooth/hci0/address").ok()?;
    let bytes: Vec<u8> = raw
        .trim()
        .split(':')
        .filter_map(|p| u8::from_str_radix(p, 16).ok())
        .collect();
    if bytes.len() == 6 {
        Some(bytes)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_to_public_cert_and_encrypted_advert_roundtrip() {
        let now = now_unix_secs();
        let mut priv_cert = PrivateCertificate::generate(
            now - 60,
            "Pixel 9 Pro".to_string(),
            "Mario Rossi".to_string(),
            "mario@example.com".to_string(),
            "gaia123".to_string(),
            "https://example.com/avatar.png".to_string(),
            vec![0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF],
            true,
        )
        .unwrap();

        let rpc_pub = priv_cert.to_rpc_public_certificate().unwrap();
        assert_eq!(rpc_pub.secret_id.len(), 32);
        assert_eq!(rpc_pub.secret_key.len(), 32);
        assert_eq!(rpc_pub.metadata_encryption_key_tag.len(), 32);
        assert!(rpc_pub.for_self_share);

        // Simulate server stripping metadata_encryption_key before sending to remote device
        let mut server_pub = rpc_pub.clone();
        server_pub.metadata_encryption_key.clear();
        let stored = StoredPublicCertificate::from_rpc(&server_pub, "google");

        // Local device advertises encrypted (salt, metadata_encryption_key)
        let (salt, enc_key) = priv_cert.encrypt_metadata_key().unwrap();

        // Remote device decrypts advertisement using stored public certificate
        let dec = DecryptedPublicCertificate::decrypt_from(&stored, &salt, &enc_key)
            .expect("should decrypt personal device advertisement");
        assert_eq!(dec.metadata.device_name, "Pixel 9 Pro");
        assert_eq!(dec.metadata.full_name, "Mario Rossi");
        assert_eq!(dec.metadata.account_name, "mario@example.com");
        assert_eq!(
            dec.metadata.bluetooth_mac_address,
            vec![0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF]
        );
        assert!(dec.for_self_share);

        // Wrong salt must fail cleanly
        let bad_salt = [salt[0] ^ 0xFF, salt[1]];
        assert!(DecryptedPublicCertificate::decrypt_from(&stored, &bad_salt, &enc_key).is_none());
    }

    #[test]
    fn paired_key_signature_and_auth_token_hash_verify() {
        let now = now_unix_secs();
        let priv_cert = PrivateCertificate::generate(
            now - 60,
            "Linux PC".to_string(),
            "Mario Rossi".to_string(),
            "mario@example.com".to_string(),
            String::new(),
            String::new(),
            vec![],
            true,
        )
        .unwrap();

        let rpc_pub = priv_cert.to_rpc_public_certificate().unwrap();
        let stored = StoredPublicCertificate::from_rpc(&rpc_pub, "google");

        let auth_token = b"ukey2-32-byte-auth-token-example";
        let mut sender_payload = vec![SENDER_VERIFICATION_PREFIX];
        sender_payload.extend_from_slice(auth_token);

        let sig = priv_cert.sign(&sender_payload).unwrap();
        let mut pc_mut = priv_cert.clone();
        let (salt, enc_key) = pc_mut.encrypt_metadata_key().unwrap();
        let dec = DecryptedPublicCertificate::decrypt_from(&stored, &salt, &enc_key).unwrap();

        assert!(dec.verify_signature(&sender_payload, &sig));
        assert!(!dec.verify_signature(b"wrong-token", &sig));

        let hash_priv = priv_cert.hash_authentication_token(auth_token).unwrap();
        let hash_pub = dec.hash_authentication_token(auth_token).unwrap();
        assert_eq!(hash_priv.len(), AUTH_TOKEN_HASH_LEN);
        assert_eq!(hash_priv, hash_pub);
    }

    #[test]
    fn manager_offline_bundle_and_resolution_end_to_end() {
        let tmp_a = std::env::temp_dir().join(format!("rqs_test_a_{}.json", rand::random::<u64>()));
        let tmp_b = std::env::temp_dir().join(format!("rqs_test_b_{}.json", rand::random::<u64>()));
        let mgr_a = CertificateManager::load_from_path(tmp_a.clone());
        let mgr_b = CertificateManager::load_from_path(tmp_b.clone());

        let bundle_a = mgr_a.export_offline_bundle().unwrap();
        let imported = mgr_b.import_offline_bundle(&bundle_a).unwrap();
        assert_eq!(imported, NUM_PRIVATE_CERTIFICATES);

        // A creates a Self-Share encrypted advertisement identity
        let id_bytes = mgr_a.next_self_share_advertisement_identity().unwrap();
        let salt: [u8; 2] = id_bytes[..2].try_into().unwrap();
        let enc_key: [u8; 14] = id_bytes[2..].try_into().unwrap();

        // B resolves A's hidden advertisement
        let resolved = mgr_b
            .resolve_encrypted_advertisement(&salt, &enc_key)
            .expect("B should resolve A's encrypted advertisement");
        assert!(resolved.for_self_share);

        // A signs a UKEY2 auth token as sender; B verifies it as receiver
        let token = b"shared-ukey2-auth-secret-1234567";
        let sig = mgr_a.sign_paired_key_token(false, token).unwrap();
        let (outcome, _) =
            mgr_b.verify_remote_paired_key(true, token, &sig, None, &[], Some(&resolved.certificate));
        assert_eq!(outcome, PairedKeyVerificationOutcome::VerifiedPersonal);

        let _ = fs::remove_file(tmp_a);
        let _ = fs::remove_file(tmp_b);
    }
}
