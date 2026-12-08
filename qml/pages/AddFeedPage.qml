import QtQuick 2.6
import Sailfish.Silica 1.0

Dialog {
    id: dialog
    property var model
    property string feedUrl: ""

    canAccept: feedUrl.trim().length > 0

    Column {
        width: parent.width

        DialogHeader { acceptText: qsTr("Subscribe") }

        TextField {
            width: parent.width
            label: qsTr("Feed or site address")
            placeholderText: qsTr("https://example.com/feed.xml")
            inputMethodHints: Qt.ImhUrlCharactersOnly | Qt.ImhNoAutoUppercase
            text: dialog.feedUrl
            onTextChanged: dialog.feedUrl = text
            Keys.onReturnPressed: dialog.accept()
        }
    }

    onAccepted: model.subscribe(feedUrl.trim())
}
