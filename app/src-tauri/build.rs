fn main() {
    // Only these commands exist, and each window must be given its own.
    let manifest = tauri_build::AppManifest::new().commands(&[
        "bar_state",
        "run",
        "pick",
        "stop",
        "hide_bar",
        "open_settings",
        "set_private",
        "give_consent",
        "question",
        "answer",
        "answer_text",
        "settings",
        "set_hotkey",
        "save_key",
        "test_key",
        "delete_key",
        "local_status",
        "history",
        "history_delete",
        "history_clear",
        "voice_ready",
        "voice_download",
        "voice_delete",
        "voice_finish",
        "listen",
    ]);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(manifest))
        .expect("the Tauri build files are not right");
}
