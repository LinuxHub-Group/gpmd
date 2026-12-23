fn main() {
    // Check target OS (not host OS) so cross-compiles don't silently misbehave.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    println!("cargo:rerun-if-changed=assets/icon.ico");

    // `Cargo.toml` restricts `winresource` to `[target.'cfg(windows)'.build-dependencies]`,
    // which Cargo evaluates against the host triple for build scripts.
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        if let Err(err) = res.compile() {
            println!("cargo:warning=failed to embed Windows icon resource: {err}");
        }
    }

    #[cfg(not(windows))]
    {
        println!(
            "cargo:warning=skipping Windows icon resource embedding on non-Windows host; \
             build on Windows (or move winresource out of [target.'cfg(windows)'.build-dependencies])"
        );
    }
}
