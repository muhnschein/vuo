import QtQuick 2.6
import Sailfish.Silica 1.0

Dialog {
    id: dialog
    property var model
    property string feedUrl: ""

    canAccept: feedUrl.trim().length > 0

    Column {
        width: parent.width

        //% "Subscribe"
        DialogHeader { acceptText: qsTrId("vuo-addfeed-accept") }

        TextField {
            width: parent.width
            //% "Feed or site address"
            label: qsTrId("vuo-addfeed-url-label")
            //% "https://example.com/feed.xml"
            placeholderText: qsTrId("vuo-addfeed-url-placeholder")
            inputMethodHints: Qt.ImhUrlCharactersOnly | Qt.ImhNoAutoUppercase
            text: dialog.feedUrl
            onTextChanged: dialog.feedUrl = text
            Keys.onReturnPressed: dialog.accept()
        }
    }

    onAccepted: model.subscribe(feedUrl.trim())
}
