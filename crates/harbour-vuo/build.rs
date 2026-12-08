//! Build script for app binary: compiles C++ glue in `src/main.rs` against
//! `sailfishapp` and Qt when `sailfishapp` feature on; links `--as-needed` so
//! unused Qt libs aren't recorded as needed.
#![allow(clippy::print_stdout)]

fn main() {
    #[cfg(feature = "sailfishapp")]
    {
        let sysroot = std::env::var("VUO_SYSROOT").unwrap_or_default();

        let mut config = cpp_build::Config::new();
        config.include(format!("{sysroot}/usr/include/sailfishapp"));
        let qt = std::env::var("QT_INCLUDE_PATH")
            .unwrap_or_else(|_| format!("{sysroot}/usr/include/qt5"));
        for module in ["", "/QtCore", "/QtGui", "/QtQml", "/QtQuick"] {
            config.include(format!("{qt}{module}"));
        }
        config.build("src/main.rs");

        println!("cargo:rustc-link-lib=sailfishapp");
        if !sysroot.is_empty() {
            println!("cargo:rustc-link-search=native={sysroot}/usr/lib64");
        }
    }
    println!("cargo:rustc-link-arg-bins=-Wl,--as-needed");

    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    println!("cargo:rustc-link-arg-bins=-Wl,--dynamic-list={dir}/main.dynlist");
    println!("cargo:rerun-if-changed=main.dynlist");

    println!("cargo:rerun-if-changed=src/main.rs");
    println!("cargo:rerun-if-env-changed=VUO_SYSROOT");
    println!("cargo:rerun-if-env-changed=QT_INCLUDE_PATH");
}
