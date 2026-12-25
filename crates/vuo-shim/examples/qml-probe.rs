//! Load QML file in real engine; let it print what it finds.
//!
//! Inspects UI against `SailfishOS` target's OWN Qt 5.6 and OWN Silica under
//! qemu, no phone. Answers what stubs can't (e.g. control's `checked` when page
//! first appears); see `docs/status.md` for standing gaps.
//!
//! Invocation: docs/sdk-build.md. `QT_LOGGING_TO_CONSOLE=1` required:
//! Sailfish's Qt sends qDebug to journald otherwise; console.log vanishes.

fn main() {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("usage: qml-probe <file.qml>");
        std::process::exit(2);
    };
    if std::env::var_os("VUO_PROBE_CONTEXT").is_some() {
        match vuo_shim::context::refresh_current() {
            Ok(_) => eprintln!("qml-probe: context built from $HOME"),
            Err(e) => eprintln!("qml-probe: NO context -- is there an account.json? {e}"),
        }
    }
    vuo_shim::register_qml_types();
    let mut engine = qmetaobject::QmlEngine::new();
    engine.load_file(qmetaobject::QString::from(path));

    if std::env::var_os("VUO_PROBE_EXEC").is_some() {
        engine.exec();
    }
}
