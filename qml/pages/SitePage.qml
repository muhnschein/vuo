import QtQuick 2.6
import Sailfish.Silica 1.0
import Sailfish.WebView 1.0

WebViewPage {
    id: page

    property string url: ""

    property bool _visited: false

    readonly property url addressShown:
        site.item && /^https?:/i.test(site.item.webView.url) ? site.item.webView.url : page.url

    allowedOrientations: Orientation.All

    onStatusChanged: if (status === PageStatus.Active) {
        page._visited = true
    }

    PageHeader {
        visible: !site.active
        //% "Website"
        title: qsTrId("vuo-site-title")
    }

    Loader {
        id: site
        anchors.fill: parent
        active: page._visited && page.url.length > 0

        sourceComponent: WebViewFlickable {
            id: flickable

            //% "Website"
            header: PageHeader { title: qsTrId("vuo-site-title") }

            Component.onCompleted: flickable.webView.url = page.url

            PullDownMenu {
                MenuItem {
                    //% "Back"
                    text: qsTrId("vuo-site-menu-back")
                    visible: flickable.webView.canGoBack
                    onClicked: flickable.webView.goBack()
                }
                MenuItem {
                    //% "Open in browser"
                    text: qsTrId("vuo-site-menu-browser")
                    onClicked: Qt.openUrlExternally(page.addressShown)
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
