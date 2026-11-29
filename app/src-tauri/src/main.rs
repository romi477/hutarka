fn main() {
    // The speech recognition worker: this binary re-launched by the engine
    // supervisor. It never starts Tauri.
    hutarka_speech::run_worker_if_asked();
    hutarka_app_lib::run()
}
