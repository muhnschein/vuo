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

#![cfg_attr(
    not(test),
    deny(
        clippy::string_slice,
        clippy::arithmetic_side_effects,
        clippy::let_underscore_must_use,
        clippy::panic_in_result_fn,
        clippy::unwrap_in_result,
        clippy::get_unwrap
    )
)]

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
fn run() {
    use cpp::cpp;

    cpp! {{
        #include <sailfishapp.h>
        #include <QtQuick>
        #include <QGuiApplication>
        #include <QQuickView>
        #include <QLocale>
        #include <QTranslator>
    }}

    unsafe {
        cpp!([] {
            int argc = 1;
            char name[] = "harbour-vuo";
            char *argv[] = { name, nullptr };
            QGuiApplication *app = SailfishApp::application(argc, argv);

            QTranslator *translator = new QTranslator(app);
            if (translator->load(QLocale(), QStringLiteral("harbour-vuo"),
                                 QStringLiteral("-"),
                                 SailfishApp::pathTo(QStringLiteral("translations"))
                                     .toLocalFile())) {
                app->installTranslator(translator);
            }

            QQuickView *view = SailfishApp::createView();
            view->setSource(SailfishApp::pathTo("qml/harbour-vuo.qml"));
            view->show();
            app->exec();
        });
    }
}

#[cfg(not(feature = "sailfishapp"))]
fn run() {
    let root = std::env::var("VUO_QML_ROOT").unwrap_or_else(|_| "qml".to_owned());
    let stubs = std::env::var("VUO_QML_STUBS").unwrap_or_else(|_| "qml-stubs".to_owned());

    let mut engine = QmlEngine::new();
    engine.add_import_path(QString::from(stubs));
    engine.add_import_path(QString::from(root.clone()));
    engine.load_file(QString::from(format!("{root}/harbour-vuo.qml")));
    engine.exec();
}
