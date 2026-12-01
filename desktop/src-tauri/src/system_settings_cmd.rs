#[cfg(target_os = "macos")]
fn open_privacy_subpane(anchor: &str) -> Result<(), String> {
    let url = format!("x-apple.systempreferences:com.apple.preference.security?{anchor}");
    speedwave_runtime::api::binary::system_command("open")
        .arg(&url)
        .spawn()
        .map_err(|e| format!("Failed to open System Settings: {e}"))?;
    Ok(())
}

#[tauri::command]
pub fn open_files_folders_pane() -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        open_privacy_subpane("Privacy_FilesAndFolders")?;
    }
    Ok(())
}

#[tauri::command]
pub fn open_microphone_pane() -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        open_privacy_subpane("Privacy_Microphone")?;
    }
    Ok(())
}

#[tauri::command]
pub fn open_audio_capture_pane() -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        open_privacy_subpane("Privacy_AudioCapture")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "windows")]
    use super::*;

    #[test]
    fn pane_openers_return_ok_on_windows() {
        #[cfg(target_os = "windows")]
        {
            assert!(open_files_folders_pane().is_ok());
            assert!(open_microphone_pane().is_ok());
            assert!(open_audio_capture_pane().is_ok());
        }
        #[cfg(target_os = "macos")]
        {
            let source = include_str!("system_settings_cmd.rs");
            assert!(source.contains("x-apple.systempreferences"));
            assert!(source.contains("Privacy_FilesAndFolders"));
            assert!(source.contains("Privacy_Microphone"));
            assert!(source.contains("Privacy_AudioCapture"));
        }
    }
}
