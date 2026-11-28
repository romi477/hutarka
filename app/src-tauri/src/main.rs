fn main() {
    // The speech recognition worker: this binary re-launched by the engine
    // supervisor. It never starts Tauri.
    if hutarka_app_lib::engine_supervisor::is_worker_invocation() {
        std::process::exit(hutarka_app_lib::engine_supervisor::run_worker());
    }
    hutarka_app_lib::run()
}
