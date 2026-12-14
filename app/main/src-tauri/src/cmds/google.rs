use rqs_lib::google::certs::GLOBAL_CERT_MANAGER;
use rqs_lib::{
    GoogleAccountInfo, GoogleAuthConfig, GoogleOAuthResult, GoogleSyncReport,
    NearbySharingApiClient,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter};

#[derive(Debug, Clone, Serialize)]
pub struct BluetoothStatus {
    pub available: bool,
    pub powered: bool,
    pub adapter_name: Option<String>,
    pub address: Option<String>,
    pub error: Option<String>,
}

#[tauri::command]
pub async fn bluetooth_status() -> BluetoothStatus {
    #[cfg(target_os = "linux")]
    {
        match std::fs::read_dir("/sys/class/bluetooth") {
            Ok(entries) => {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    if name.starts_with("hci") {
                        let addr = std::fs::read_to_string(entry.path().join("address"))
                            .ok()
                            .map(|s| s.trim().to_uppercase());
                        return BluetoothStatus {
                            available: true,
                            powered: true,
                            adapter_name: Some(name),
                            address: addr,
                            error: None,
                        };
                    }
                }
                BluetoothStatus {
                    available: false,
                    powered: false,
                    adapter_name: None,
                    address: None,
                    error: Some("Nessun adattatore Bluetooth trovato".to_string()),
                }
            }
            Err(e) => BluetoothStatus {
                available: false,
                powered: false,
                adapter_name: None,
                address: None,
                error: Some(format!("Errore lettura Bluetooth: {e}")),
            },
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        BluetoothStatus {
            available: false,
            powered: false,
            adapter_name: None,
            address: None,
            error: Some("Bluetooth Quick Share completo supportato su Linux".to_string()),
        }
    }
}

#[tauri::command]
pub fn google_get_status() -> Result<GoogleAccountInfo, String> {
    let client = NearbySharingApiClient::new(GLOBAL_CERT_MANAGER.clone())
        .map_err(|e| format!("client init error: {e}"))?;
    Ok(client.account_status())
}

#[tauri::command]
pub async fn google_start_oauth(
    config: GoogleAuthConfig,
    app_handle: AppHandle,
) -> Result<String, String> {
    let client = NearbySharingApiClient::new(GLOBAL_CERT_MANAGER.clone())
        .map_err(|e| format!("client init error: {e}"))?;
    let (auth_url, handle) = client
        .start_browser_oauth(config)
        .await
        .map_err(|e| format!("{e}"))?;

    // Open system browser on Linux
    let _ = std::process::Command::new("xdg-open")
        .arg(&auth_url)
        .spawn();

    tokio::spawn(async move {
        match handle.await {
            Ok(Ok(res)) => {
                info!("Google OAuth completed for {:?}", res.email);
                // Auto-sync personal devices right after sign-in (mirrors Windows Quick Share).
                if let Ok(sync_client) = NearbySharingApiClient::new(GLOBAL_CERT_MANAGER.clone()) {
                    if sync_client.account_status().has_nearby_scope {
                        let _ = sync_client.sync_personal_devices().await;
                    }
                }
                let _ = app_handle.emit("google_account_updated", &res);
            }
            Ok(Err(e)) => {
                error!("Google OAuth failed: {e}");
                let _ = app_handle.emit("google_oauth_error", e.to_string());
            }
            Err(e) => {
                error!("Google OAuth task join error: {e}");
            }
        }
    });

    Ok(auth_url)
}

#[tauri::command]
pub async fn google_connect_token(token: String) -> Result<GoogleOAuthResult, String> {
    let client = NearbySharingApiClient::new(GLOBAL_CERT_MANAGER.clone())
        .map_err(|e| format!("client init error: {e}"))?;
    let res = client
        .connect_with_bearer_token(&token)
        .await
        .map_err(|e| format!("{e}"))?;
    // Immediately attempt registration + public certificate download (non-fatal
    // if the token lacks the nearbysharing-pa scope; the note is persisted).
    let _ = client.sync_personal_devices().await;
    Ok(res)
}

#[tauri::command]
pub async fn google_sync_devices() -> Result<GoogleSyncReport, String> {
    let client = NearbySharingApiClient::new(GLOBAL_CERT_MANAGER.clone())
        .map_err(|e| format!("client init error: {e}"))?;
    client
        .sync_personal_devices()
        .await
        .map_err(|e| format!("{e}"))
}

#[tauri::command]
pub fn google_sign_out() -> Result<(), String> {
    let client = NearbySharingApiClient::new(GLOBAL_CERT_MANAGER.clone())
        .map_err(|e| format!("client init error: {e}"))?;
    client.sign_out().map_err(|e| format!("{e}"))
}

#[tauri::command]
pub fn google_export_cert_bundle() -> Result<String, String> {
    GLOBAL_CERT_MANAGER
        .export_offline_bundle()
        .map_err(|e| format!("{e}"))
}

#[tauri::command]
pub fn google_import_cert_bundle(bundle: String) -> Result<usize, String> {
    GLOBAL_CERT_MANAGER
        .import_offline_bundle(&bundle)
        .map_err(|e| format!("{e}"))
}

#[tauri::command]
pub fn google_remove_personal_device(secret_id_hex: String) -> Result<bool, String> {
    GLOBAL_CERT_MANAGER
        .remove_public_certificate(&secret_id_hex)
        .map_err(|e| format!("{e}"))
}
