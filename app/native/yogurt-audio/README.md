# yogurt-audio

The meeting recorder: microphone to `me.m4a`, the computer's sound (a Core Audio process tap) to `them.m4a`. `main.swift` is Yogurt's helper (MIT), copied unchanged; its protocol is documented at the top of the file. `Info.plist` is Hutarka's, embedded in the binary.

`app/src-tauri/build.rs` compiles it with `swiftc` (Command Line Tools) into `app/src-tauri/binaries/yogurt-audio-aarch64-apple-darwin`, which Tauri bundles next to the app's binary in `Contents/MacOS/`.
