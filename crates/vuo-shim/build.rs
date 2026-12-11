//! Build script: compiles C++ glue in `src/translations.rs` against Qt found by `qttypes`.

fn main() {
    let include = std::env::var("DEP_QT_INCLUDE_PATH").unwrap_or_default();
    let mut config = cpp_build::Config::new();
    for flag in std::env::var("DEP_QT_COMPILE_FLAGS")
        .unwrap_or_default()
        .split_terminator(';')
    {
        config.flag(flag);
    }
    config.include(&include).build("src/lib.rs");
    println!("cargo:rerun-if-changed=src/translations.rs");
}
