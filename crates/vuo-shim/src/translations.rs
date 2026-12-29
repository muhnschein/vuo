//! Message catalogues: English under everything, reader's language over it.
//!
//! Every string is `qsTrId`: without a catalogue holding it, Qt shows its id.
//! English catalogue always loads first, so a language Vuo lacks, or a string
//! its catalogue lacks, falls back to English, not to an id.

use cpp::cpp;
use qmetaobject::QString;

cpp! {{
    #include <QtCore/QCoreApplication>
    #include <QtCore/QLocale>
    #include <QtCore/QTranslator>
}}

/// Install `harbour-vuo-en.qm`, then catalogue for system locale, from `directory`.
///
/// Call after application object exists, before QML loads. Returns whether
/// English catalogue loaded.
#[must_use]
pub fn install(directory: &str) -> bool {
    let directory = QString::from(directory);
    // SAFETY: Qt copies the path; both translators belong to the application object.
    cpp!(unsafe [directory as "QString"] -> bool as "bool" {
        QCoreApplication *app = QCoreApplication::instance();
        if (!app)
            return false;
        QTranslator *english = new QTranslator(app);
        const bool found = english->load(QStringLiteral("harbour-vuo-en"), directory);
        if (found)
            app->installTranslator(english);
        QTranslator *local = new QTranslator(app);
        if (local->load(QLocale(), QStringLiteral("harbour-vuo"), QStringLiteral("-"), directory))
            app->installTranslator(local);
        return found;
    })
}
