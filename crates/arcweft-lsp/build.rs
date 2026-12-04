fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    // Project analysis needs the same main-thread stack reserve as arcw when
    // checking a manifest-backed document from the editor.
    let linker_arg = match std::env::var("CARGO_CFG_TARGET_ENV").as_deref() {
        Ok("msvc") => "/STACK:2097152",
        Ok("gnu") => "-Wl,--stack,2097152",
        _ => return,
    };
    println!("cargo::rustc-link-arg-bin=arcweft-lsp={linker_arg}");
}
