//! Vuo application binary.
//!
//! Two entry paths, by `sailfishapp` feature:
//!
//! - **Device (`--features sailfishapp`).** `SailfishApp::application()` and
//!   `SailfishApp::createView()`. `QmlEngine::new()` builds a **`QtWidgets`**
//!   `QApplication`; Silica app needs Sailfish's application object for Wayland
//!   surfaces, booster, theme.
//!
//! - **Desktop (default).** Plain `QmlEngine` on Silica stubs. Bring-up and
//!   debugging on laptop. Not shippable: stubs are geometry-free placeholders.
//!
//! Binary thin on purpose: register types, open mirror, load QML, run event
//! loop. Rest in `vuo-core`, testable without Qt.

#[cfg(not(feature = "sailfishapp"))]
use qmetaobject::{QString, QmlEngine};

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("VUO_LOG").unwrap_or_else(|_| {
                tracing_subscriber::EnvFilter::new(
                    "warn,vuo_core=info,vuo_shim=info,harbour_vuo=info",
                )
            }),
        )
        .init();

    vuo_shim::register_qml_types();

    vuo_shim::context::start_worker();

    if let Err(e) = install_context() {
        tracing::info!(error = %e, "starting without a configured account");
    }

    run();
}

fn install_context() -> vuo_core::Result<()> {
    let paths = vuo_shim::worker::AppPaths::resolve().ok_or_else(|| {
        vuo_core::Error::Config("could not resolve the data directory".to_owned())
    })?;
    vuo_shim::context::refresh(&paths)?;
    Ok(())
}

#[cfg(feature = "sailfishapp")]
#[allow(unsafe_code)]
fn run() {
    use cpp::cpp;
    use qmetaobject::QString;

    cpp! {{
        #include <sailfishapp.h>
        #include <QtQuick>
        #include <QGuiApplication>
        #include <QQuickView>
    }}

    // SAFETY: `main` calls this once, on its own thread; the arguments are static.
    unsafe {
        cpp!([] {
            static int argc = 1;
            static char name[] = "harbour-vuo";
            static char *argv[] = { name, nullptr };
            SailfishApp::application(argc, argv);
        });
    }

    // SAFETY: the application object exists; the string returned is owned.
    let translations = unsafe {
        cpp!([] -> QString as "QString" {
            return SailfishApp::pathTo(QStringLiteral("translations")).toLocalFile();
        })
    };
    if !vuo_shim::translations::install(&translations.to_string()) {
        tracing::warn!(%translations, "no English catalogue: screens show string ids");
    }

    // SAFETY: the application object exists, and this is the thread that made it.
    unsafe {
        cpp!([] {
            QQuickView *view = SailfishApp::createView();
            view->setSource(SailfishApp::pathTo("qml/harbour-vuo.qml"));
            view->show();
            QGuiApplication::exec();
        });
    }
}

#[cfg(not(feature = "sailfishapp"))]
fn run() {
    let root = std::env::var("VUO_QML_ROOT").unwrap_or_else(|_| "qml".to_owned());
    let stubs = std::env::var("VUO_QML_STUBS").unwrap_or_else(|_| "qml-stubs".to_owned());

    let translations =
        std::env::var("VUO_TRANSLATIONS").unwrap_or_else(|_| "translations".to_owned());

    let mut engine = QmlEngine::new();
    if !vuo_shim::translations::install(&translations) {
        tracing::warn!(%translations, "no English catalogue: screens show string ids");
    }
    engine.add_import_path(QString::from(stubs));
    engine.add_import_path(QString::from(root.clone()));
    engine.load_file(QString::from(format!("{root}/harbour-vuo.qml")));
    engine.exec();
}
