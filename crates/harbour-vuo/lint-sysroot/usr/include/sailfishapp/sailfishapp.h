#pragma once
#include <QString>
#include <QUrl>
class QGuiApplication;
class QQuickView;
namespace SailfishApp {
QGuiApplication *application(int &argc, char **argv);
QQuickView *createView();
QUrl pathTo(const QString &filename);
}
