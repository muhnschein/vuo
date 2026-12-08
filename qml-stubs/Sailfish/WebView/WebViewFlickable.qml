import QtQuick 2.6
import Sailfish.Silica 1.0
SilicaFlickable {
    property alias webView: webView
    property alias header: headerLoader.sourceComponent
    property alias headerItem: headerLoader.item
    WebView { id: webView }
    Loader { id: headerLoader }
}
