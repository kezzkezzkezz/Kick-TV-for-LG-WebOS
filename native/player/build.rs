fn main() {
    // Only the TV build links the TV's own libraries (copied from the TV's /usr/lib into the sysroot).
    if std::env::var_os("CARGO_FEATURE_TV").is_none() {
        return;
    }
    let dir = std::env::var("KICK_TV_SYSROOT_LINK").unwrap_or_else(|_| "../sysroot/link".into());
    println!("cargo:rerun-if-env-changed=KICK_TV_SYSROOT_LINK");
    println!("cargo:rustc-link-search=native={dir}");
    println!("cargo:rustc-link-lib=dylib=SDL2");
    println!("cargo:rustc-link-lib=dylib=SDL2_ttf");
    println!("cargo:rustc-link-lib=dylib=NDL_directmedia");
    println!("cargo:rustc-link-arg=-Wl,--allow-shlib-undefined");
}
