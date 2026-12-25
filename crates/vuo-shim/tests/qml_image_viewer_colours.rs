//! Image viewer: words on its black page stay light whatever the ambience.
//!
//! Run under `QT_QPA_PLATFORM=offscreen`; `make check` sets it.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use qmetaobject::{QByteArray, QMetaType, QString, QVariant, QmlEngine};

const PROBE_QML: &str = r"
    import QtQuick 2.6
    import Sailfish.Silica 1.0
    Item {
        Loader { id: loader }
        function shades(url) {
            Theme.colorScheme = Theme.DarkOnLight
            Theme.secondaryColor = '#99000000'
            Theme.secondaryHighlightColor = '#99002040'
            loader.setSource(url, { width: 540, height: 960, alt: 'A harbour' })
            var found = []
            var kids = loader.item.children
            for (var i = 0; i < kids.length; i++) {
                if (kids[i].text) {
                    found.push(kids[i].text + (kids[i].color.hslLightness > 0.5 ? ' light' : ' dark'))
                }
            }
            return found.join(', ')
        }
    }
";

#[test]
fn caption_and_error_are_light_on_black_in_a_light_ambience() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let mut engine = QmlEngine::new();
    engine.add_import_path(QString::from(format!("{root}/qml-stubs")));
    engine.load_data(QByteArray::from(PROBE_QML));
    let page = QString::from(format!("file://{root}/qml/pages/ImageViewerPage.qml"));
    let shades = engine.invoke_method("shades".into(), &[QVariant::from(page)]);
    assert_eq!(
        QString::from_qvariant(shades)
            .expect("a string")
            .to_string(),
        "vuo-image-failed light, A harbour light"
    );
}
