import QtQuick 2.6
import Sailfish.Silica 1.0
import Sailfish.WebView 1.0

WebViewPage {
    id: page

    property string url: ""

    property bool _visited: false

    allowedOrientations: Orientation.All

    onStatusChanged: if (status === PageStatus.Active) {
        page._visited = true
    }

    PageHeader {
        visible: !site.active
        title: qsTr("Website")
    }

    Loader {
        id: site
        anchors.fill: parent
        active: page._visited && page.url.length > 0

        sourceComponent: WebViewFlickable {
            id: flickable

            header: PageHeader { title: qsTr("Website") }

            Component.onCompleted: flickable.webView.url = page.url

            PullDownMenu {
                MenuItem {
                    text: qsTr("Back")
                    visible: flickable.webView.canGoBack
                    onClicked: flickable.webView.goBack()
                }
                MenuItem {
                    text: qsTr("Open in browser")
                    onClicked: Qt.openUrlExternally(page.url)
                }
            }

            Rectangle {
                anchors.top: flickable.headerItem ? flickable.headerItem.bottom : flickable.top
                anchors.left: flickable.left
                height: Theme.paddingSmall / 2
                width: flickable.width * flickable.webView.loadProgress / 100
                visible: flickable.webView.loading
                color: Theme.highlightColor
            }
        }
    }
}
