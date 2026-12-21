//! First-run installer. Keeps the shipped installer tiny (~20 MB) by fetching
//! Ollama and the voice model on first launch, with visible progress — rather
//! than bundling 1.5 GB of runtimes nobody may need.

use futures_util::StreamExt;
use serde::Serialize;
use std::io::Write;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Emitter};

const OLLAMA_URL: &str = "https://ollama.com/download/OllamaSetup.exe";
const WHISPER_BIN_URL: &str =
    "https://github.com/ggml-org/whisper.cpp/releases/download/v1.9.1/whisper-bin-x64.zip";
const WHISPER_MODEL_URL: &str =
    "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.en.bin";

#[derive(Serialize, Clone)]
pub struct SetupProgress {
    pub step: String,
    pub detail: String,
    pub done_bytes: u64,
    pub total_bytes: u64,
}

fn emit(app: &AppHandle, step: &str, detail: &str, done: u64, total: u64) {
    app.emit(
        "setup-progress",
        SetupProgress {
            step: step.to_string(),
            detail: detail.to_string(),
            done_bytes: done,
            total_bytes: total,
        },
    )
    .ok();
}

/// Download with progress events. Resumes nothing — kept simple and restartable.
async fn download(app: &AppHandle, url: &str, dest: &Path, step: &str, label: &str) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(1800))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("Couldn't reach the download server: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("Download failed ({}) for {label}", resp.status()));
    }
    let total = resp.content_length().unwrap_or(0);
    let tmp = dest.with_extension("part");
    let mut file = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
    let mut stream = resp.bytes_stream();
    let mut done: u64 = 0;
    let mut last_emit = std::time::Instant::now();

    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| format!("Download interrupted: {e}"))?;
        file.write_all(&chunk).map_err(|e| e.to_string())?;
        done += chunk.len() as u64;
        // Throttle events so the UI isn't flooded.
        if last_emit.elapsed().as_millis() > 200 {
            emit(app, step, label, done, total);
            last_emit = std::time::Instant::now();
        }
    }
    file.flush().map_err(|e| e.to_string())?;
    drop(file);
    std::fs::rename(&tmp, dest).map_err(|e| e.to_string())?;
    emit(app, step, label, done, total.max(done));
    Ok(())
}

// ---------------- Ollama ----------------

/// Where Ollama is: its own install folder first, then PATH. On a Mac the
/// app bundle carries the binary, and Homebrew puts it in its own bin folder.
pub fn ollama_exe() -> Option<PathBuf> {
    #[cfg(windows)]
    let (name, fixed): (&str, Vec<PathBuf>) = (
        "ollama.exe",
        std::env::var("LOCALAPPDATA").map(|l| vec![PathBuf::from(l).join("Programs").join("Ollama").join("ollama.exe")]).unwrap_or_default(),
    );
    #[cfg(not(windows))]
    let (name, fixed): (&str, Vec<PathBuf>) = (
        "ollama",
        vec![
            PathBuf::from("/Applications/Ollama.app/Contents/Resources/ollama"),
            PathBuf::from("/opt/homebrew/bin/ollama"),
            PathBuf::from("/usr/local/bin/ollama"),
        ],
    );
    if let Some(p) = fixed.into_iter().find(|p| p.exists()) {
        return Some(p);
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let p = dir.join(name);
            if p.exists() {
                return Some(p);
            }
        }
    }
    None
}

pub fn ollama_installed() -> bool {
    ollama_exe().is_some()
}

/// Download and silently install Ollama. Requires no admin rights.
pub async fn install_ollama(app: &AppHandle) -> Result<(), String> {
    if ollama_installed() {
        return Ok(());
    }
    // Ollama's silent installer is Windows only. On a Mac it is a normal app
    // the person installs from ollama.com; BotBun finds it afterwards.
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("open").arg("https://ollama.com/download").spawn();
        return Err("Install Ollama from the page that just opened (ollama.com/download), start it once, then come back and press this again.".into());
    }
    #[cfg(windows)]
    {
    let tmp = std::env::temp_dir().join("BotBun_OllamaSetup.exe");
    emit(app, "ollama", "Downloading the AI engine", 0, 0);
    download(app, OLLAMA_URL, &tmp, "ollama", "Downloading the AI engine").await?;

    emit(app, "ollama", "Installing the AI engine — this takes a minute", 0, 0);
    let path = tmp.clone();
    let status = tauri::async_runtime::spawn_blocking(move || {
        let mut cmd = std::process::Command::new(&path);
        cmd.args(["/VERYSILENT", "/NORESTART", "/SUPPRESSMSGBOXES"]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        cmd.status()
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("Could not run the installer: {e}"))?;

    let _ = std::fs::remove_file(&tmp);
    if !status.success() {
        return Err("The AI engine installer did not finish.".into());
    }
    // The installer drops the exe a moment after it exits.
    for _ in 0..40 {
        if ollama_installed() {
            return Ok(());
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    Err("The AI engine installed but couldn't be found. Try restarting BotBun.".into())
    }
}

// ---------------- Whisper (voice) ----------------

pub fn whisper_dir(app_data: &Path) -> PathBuf {
    app_data.join("whisper")
}

pub fn whisper_installed(app_data: &Path) -> bool {
    let d = whisper_dir(app_data);
    d.join("whisper-cli.exe").exists() && d.join("ggml-base.en.bin").exists()
}

/// Fetch the whisper CLI + English model so voice works offline.
pub async fn install_whisper(app: &AppHandle, app_data: &Path) -> Result<(), String> {
    let dir = whisper_dir(app_data);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;

    if !dir.join("whisper-cli.exe").exists() {
        let zip_path = std::env::temp_dir().join("BotBun_whisper.zip");
        download(app, WHISPER_BIN_URL, &zip_path, "voice", "Downloading speech recognition").await?;

        emit(app, "voice", "Unpacking speech recognition", 0, 0);
        let d = dir.clone();
        let z = zip_path.clone();
        tauri::async_runtime::spawn_blocking(move || extract_whisper(&z, &d))
            .await
            .map_err(|e| e.to_string())??;
        let _ = std::fs::remove_file(&zip_path);
    }

    if !dir.join("ggml-base.en.bin").exists() {
        download(
            app,
            WHISPER_MODEL_URL,
            &dir.join("ggml-base.en.bin"),
            "voice",
            "Downloading the speech model",
        )
        .await?;
    }
    Ok(())
}

/// Pull just the CLI and the ggml DLLs it needs out of the release zip.
fn extract_whisper(zip_path: &Path, dest: &Path) -> Result<(), String> {
    let file = std::fs::File::open(zip_path).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("Bad download: {e}"))?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
        let Some(name) = entry.enclosed_name().map(|p| p.to_path_buf()) else { continue };
        let Some(fname) = name.file_name().and_then(|s| s.to_str()) else { continue };
        let keep = fname == "whisper-cli.exe" || fname.ends_with(".dll");
        if !keep || entry.is_dir() {
            continue;
        }
        let out = dest.join(fname);
        let mut w = std::fs::File::create(&out).map_err(|e| e.to_string())?;
        std::io::copy(&mut entry, &mut w).map_err(|e| e.to_string())?;
    }
    if !dest.join("whisper-cli.exe").exists() {
        return Err("The speech package didn't contain the expected files.".into());
    }
    Ok(())
}
