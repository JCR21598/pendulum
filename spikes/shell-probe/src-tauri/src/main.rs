// Minimal Tauri host for the probe: prints probe events to stdout and exits on "done".
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
use std::io::Write;

#[tauri::command]
fn report(app: tauri::AppHandle, msg: String) {
    println!("PROBE {msg}");
    let _ = std::io::stdout().flush();
    let kind = serde_json::from_str::<serde_json::Value>(&msg)
        .ok()
        .and_then(|v| v.get("kind").and_then(|k| k.as_str()).map(String::from));
    if matches!(kind.as_deref(), Some("done") | Some("error")) {
        app.exit(0);
    }
}

fn main() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![report])
        .on_page_load(|w, payload| {
            if std::env::var("PROBE_DEBUG").is_ok() {
                println!("DEBUG pageload {:?} {}", payload.event(), payload.url());
                let _ = w.eval("setTimeout(()=>{try{var R=function(o){window.__TAURI__.core.invoke('report',{msg:JSON.stringify(Object.assign({kind:'dbg',t:0},o))})};R({tauri:typeof window.__TAURI__,ready:document.readyState,scripts:document.scripts.length});R({vis:document.visibilityState,hidden:document.hidden,focus:document.hasFocus()});var raf=0;requestAnimationFrame(function(){raf=1;R({raf:'fired'})});setTimeout(function(){R({raf_after_2s:raf})},2000)}catch(e){document.title='ERR '+e}},3000)");
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
