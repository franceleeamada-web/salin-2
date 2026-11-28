// [Claude] 1.0.0: ONNX Runtime's Windows build (used by VoiceID) links DirectML.dll,
// which Salin never uses (VoiceID runs on the CPU). Delay-loading it means
// Windows only looks for the DLL if it is actually called, so salin.exe starts
// without a DirectML.dll beside it.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rustc-link-arg=/DELAYLOAD:DirectML.dll");
        println!("cargo:rustc-link-lib=delayimp");
    }
}
