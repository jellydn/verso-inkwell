#[path = "../verso-core/i18n_build.rs"]
mod i18n_build;

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "android") {
        // Android runs the library from inside the APK. Without a name of its own, a tombstone calls it
        // "base.apk", and reports/tombstone.rs drops its frames as not a library's.
        println!("cargo:rustc-cdylib-link-arg=-Wl,-soname,libverso_mobile.so");
        // Tells which symbols fit a crash report's addresses (scripts/symbolicate-android.sh).
        println!("cargo:rustc-cdylib-link-arg=-Wl,--build-id=sha1");
        // They are only read from the archived library, which takes less than half the space like this.
        println!("cargo:rustc-cdylib-link-arg=-Wl,--compress-debug-sections=zlib");
    }
    println!("cargo:rerun-if-env-changed=CARGO_FEATURE_FIXTURE_LOCALE");
    if std::env::var_os("CARGO_FEATURE_FIXTURE_LOCALE").is_some() {
        let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/es.ftl");
        i18n_build::embed_locales_with(&[("es", fixture)]);
    } else {
        i18n_build::embed_locales();
    }
}
