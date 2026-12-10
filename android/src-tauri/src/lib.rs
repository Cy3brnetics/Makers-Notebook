#[cfg(target_os = "android")]
#[tauri::mobile_entry_point]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_barcode_scanner::init())
        .plugin(tauri_plugin_serialplugin::init())
        .run(tauri::generate_context!())
        .expect("failed to start Maker's Notebook");
}
