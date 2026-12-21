fn main() {
    // Re-run when developer credentials change so `option_env!` picks them up.
    for var in [
        "DOWNLOADERR_GOOGLE_CLIENT_ID",
        "DOWNLOADERR_GOOGLE_CLIENT_SECRET",
        "DOWNLOADERR_GOOGLE_API_KEY",
        "DOWNLOADERR_MICROSOFT_CLIENT_ID",
        "DOWNLOADERR_MICROSOFT_TENANT",
    ] {
        println!("cargo:rerun-if-env-changed={var}");
    }
    tauri_build::build()
}
