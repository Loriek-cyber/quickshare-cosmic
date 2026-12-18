use crate::AppState;

#[tauri::command]
pub fn change_device_name(name: String, state: tauri::State<'_, AppState>) {
    info!("change_device_name: '{name}'");

    state.rqs.lock().unwrap().set_device_name(name);
}
