use serde::Serialize;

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
