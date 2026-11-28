#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    #[cfg(target_os = "linux")]
    if std::path::Path::new("/proc/driver/nvidia").exists()
        && std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none()
        && std::env::var_os("WEBKIT_DMABUF_RENDERER_FORCE_SHM").is_none()
    {
        // WebKitGTK's DMA-BUF renderer draws blank windows on the NVIDIA driver. Disabling it is no fix:
        // from 2.54 that renderer paints only what changed, so transparent HUD panels lose everything else.
        std::env::set_var("WEBKIT_DMABUF_RENDERER_FORCE_SHM", "1");
    }
    let args: Vec<String> = std::env::args().collect();
    let mock = args.iter().position(|a| a == "--mock-draft-image").and_then(|i| args.get(i + 1)).map(Into::into);
    lowrank_lib::run(mock);
}
