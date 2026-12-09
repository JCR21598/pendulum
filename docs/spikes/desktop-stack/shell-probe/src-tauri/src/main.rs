// Minimal Tauri host for the probe: prints probe events to stdout, exits on "done", and serves the
// save/compile/PDF commands used by the edit-to-PDF and project-switch traces (same as electron/main.cjs).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
use serde_json::{json, Value};
use std::io::Write;
use std::path::PathBuf;
use std::process::Command;
use std::time::Instant;

const MAIN: &str = "main-bibtex.tex";
const PDF: &str = "build/main-bibtex.pdf";

#[tauri::command]
fn report(app: tauri::AppHandle, msg: String) {
    println!("PROBE {msg}");
    let _ = std::io::stdout().flush();
    let kind = serde_json::from_str::<Value>(&msg)
        .ok()
        .and_then(|v| v.get("kind").and_then(|k| k.as_str()).map(String::from));
    if matches!(kind.as_deref(), Some("done") | Some("error")) {
        app.exit(0);
    }
}

fn project_dir(name: &str) -> Result<PathBuf, String> {
    let work = std::env::var("PROBE_WORK").map_err(|_| "PROBE_WORK unset".to_string())?;
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_lowercase()) {
        return Err("bad project".into());
    }
    Ok(PathBuf::from(work).join(name))
}

fn manifest(dir: &PathBuf) -> Result<Value, String> {
    let s = std::fs::read_to_string(dir.join("fixture.json")).map_err(|e| e.to_string())?;
    serde_json::from_str(&s).map_err(|e| e.to_string())
}

fn texbin() -> String {
    std::env::var("PROBE_TEXBIN").unwrap_or_else(|_| "/opt/homebrew/bin".into())
}

fn tex_cmd(prog: &str, dir: &PathBuf) -> Command {
    let bin = texbin();
    let mut c = Command::new(format!("{bin}/{prog}"));
    c.current_dir(dir)
        .env_clear()
        .env("PATH", format!("{bin}:/usr/bin:/bin:/usr/sbin:/sbin"))
        .env("HOME", std::env::var("HOME").unwrap_or_default())
        .env("shell_escape", "f");
    c
}

#[tauri::command]
async fn project_open(name: String) -> Result<Value, String> {
    let dir = project_dir(&name)?;
    let ef = manifest(&dir)?["edit_file"].as_str().ok_or("no edit_file")?.to_string();
    let text = std::fs::read_to_string(dir.join(&ef)).map_err(|e| e.to_string())?;
    Ok(json!({ "editFile": ef, "text": text }))
}

#[tauri::command]
async fn project_pdf(name: String) -> Result<tauri::ipc::Response, String> {
    let bytes = std::fs::read(project_dir(&name)?.join(PDF)).map_err(|e| e.to_string())?;
    Ok(tauri::ipc::Response::new(bytes))
}

#[tauri::command]
async fn save_compile(name: String, text: String) -> Result<Value, String> {
    let dir = project_dir(&name)?;
    let m = manifest(&dir)?;
    let target = dir.join(m["edit_file"].as_str().ok_or("no edit_file")?);
    let line = m["synctex_probe"]["line"].as_u64().unwrap_or(1);
    let t0 = Instant::now();
    let tmp = PathBuf::from(format!("{}.tmp", target.display())); // atomic save: temp file then rename
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &target).map_err(|e| e.to_string())?;
    let t1 = Instant::now();
    let c = tex_cmd("latexmk", &dir)
        .args(["-norc", "-pdf", "-synctex=1", "-interaction=nonstopmode", "-halt-on-error",
               "-file-line-error", "-outdir=build", MAIN])
        .output()
        .map_err(|e| e.to_string())?;
    let t2 = Instant::now();
    let s = tex_cmd("synctex", &dir)
        .args(["view", "-i", &format!("{line}:1:{}", target.display()),
               "-o", &dir.join(PDF).display().to_string(), "-d", &dir.join("build").display().to_string()])
        .output()
        .map_err(|e| e.to_string())?;
    let t3 = Instant::now();
    let out = String::from_utf8_lossy(&s.stdout);
    let page = out.lines().find_map(|l| l.strip_prefix("Page:").and_then(|p| p.trim().parse::<u64>().ok()));
    let ms = |a: Instant, b: Instant| (b - a).as_secs_f64() * 1000.0;
    Ok(json!({ "rc": c.status.code().unwrap_or(-1), "page": page,
               "saveMs": ms(t0, t1), "compileMs": ms(t1, t2), "synctexMs": ms(t2, t3) }))
}

fn main() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![report, project_open, project_pdf, save_compile])
        .on_page_load(|w, payload| {
            if std::env::var("PROBE_DEBUG").is_ok() {
                println!("DEBUG pageload {:?} {}", payload.event(), payload.url());
                let _ = w.eval("setTimeout(()=>{try{var R=function(o){window.__TAURI__.core.invoke('report',{msg:JSON.stringify(Object.assign({kind:'dbg',t:0},o))})};R({tauri:typeof window.__TAURI__,ready:document.readyState,scripts:document.scripts.length});R({vis:document.visibilityState,hidden:document.hidden,focus:document.hasFocus()});var raf=0;requestAnimationFrame(function(){raf=1;R({raf:'fired'})});setTimeout(function(){R({raf_after_2s:raf})},2000)}catch(e){document.title='ERR '+e}},3000)");
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
