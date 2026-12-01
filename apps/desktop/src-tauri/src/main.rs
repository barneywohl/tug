// Prevents an extra console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // Hugging Bay Runtime child process (local server); never opens a window.
    if std::env::args().nth(1).as_deref() == Some(hugging_bay_desktop_lib::runtime_server::CHILD_ARG) {
        std::process::exit(hugging_bay_desktop_lib::runtime_server::child_main());
    }
    #[cfg(not(target_os = "macos"))]
    if std::env::args().nth(1).as_deref() == Some("--headless") {
        std::process::exit(hugging_bay_desktop_lib::headless::main(std::env::args().skip(2).collect()));
    }
    #[cfg(target_os = "linux")]
    {
        // Answer --help/--version and "no display" before GTK starts: GTK
        // aborts the process without a display (servers, SSH, agent VMs).
        use hugging_bay_desktop_lib::gui_preflight as pre;
        let first = std::env::args().nth(1);
        if let pre::Preflight::Exit { code, stdout, stderr } =
            pre::decide(first.as_deref(), &pre::DisplayEnv::from_process(), pre::reachable)
        {
            if !stdout.is_empty() {
                println!("{stdout}");
            }
            if !stderr.is_empty() {
                eprintln!("{stderr}");
            }
            std::process::exit(code);
        }
        pre::install_gtk_panic_hint();
        hugging_bay_desktop_lib::linux_identity::prime_before_webview();
    }
    hugging_bay_desktop_lib::run()
}
