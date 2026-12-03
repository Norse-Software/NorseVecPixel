//! Puts the build day into the program (`NVP_BUILD_DAY`, days since 1970-01-01 UTC), so it can tell how old this version is
//! (`remind.rs`). With `SOURCE_DATE_EPOCH` set (reproducible builds; the release container sets it to the commit time) the day comes
//! from there; otherwise from the clock of the build machine. Anything unreadable gives 0, which the program treats as unknown.

fn main() {
    println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");
    println!("cargo:rerun-if-changed=build.rs");
    // A new version (the workspace Cargo.toml) gets a new day even with a kept target folder.
    println!("cargo:rerun-if-changed=../../Cargo.toml");
    let secs: i64 = match std::env::var("SOURCE_DATE_EPOCH") {
        Ok(v) => v.trim().parse().unwrap_or(0),
        Err(_) => std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| i64::try_from(d.as_secs()).unwrap_or(0))
            .unwrap_or(0),
    };
    let day = if secs > 0 { secs / 86_400 } else { 0 };
    println!("cargo:rustc-env=NVP_BUILD_DAY={day}");
}
