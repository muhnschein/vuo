import QtQuick 2.6
import Sailfish.Silica 1.0
import Vuo 1.0
import "../components"

Dialog {
    id: dialog

    signal configured()

    allowedOrientations: Orientation.All

    canAccept: serverField.text.trim().length > 0 && keyField.text.trim().length > 0

    acceptDestinationAction: PageStackAction.Replace

    Settings {
        id: settings
        onConnectionTested: {
            testResult.visible = true
            testResult.ok = ok
            testResult.detail = message
            testResult.oldVersion = oldVersion
        }
    }

    FailureText { id: failure }

    Timer {
        id: noticePoll
        interval: 400
        repeat: true
        running: false
        onTriggered: {
            if (settings.pollNotice()) {
                noticePoll.running = false
            }
        }
    }

    function forgetTest() {
        noticePoll.running = false
        testResult.visible = false
    }

    Component.onCompleted: settings.reload()

    onAccepted: {
        settings.serverUrl = serverField.text
        settings.apiKey = keyField.text
        settings.save()
        dialog.configured()
    }

    SilicaFlickable {
        anchors.fill: parent
        contentHeight: column.height

        Column {
            id: column
            width: dialog.width
            spacing: Theme.paddingMedium

            DialogHeader {
                //% "Your Miniflux server"
                title: qsTrId("vuo-setup-title")
                //% "Start reading"
                acceptText: qsTrId("vuo-setup-accept")
            }

            Label {
                x: Theme.horizontalPageMargin
                width: parent.width - Theme.horizontalPageMargin * 2
                wrapMode: Text.Wrap
                textFormat: Text.PlainText
                font.pixelSize: Theme.fontSizeExtraSmall
                color: Theme.secondaryColor
                //% "Your Miniflux server fetches your feeds, and Vuo shows them."
                text: qsTrId("vuo-setup-intro")
            }

            TextField {
                id: serverField
                width: parent.width
                //% "Server address"
                label: qsTrId("vuo-setup-server-label")
                //% "https://miniflux.example.com"
                placeholderText: qsTrId("vuo-setup-server-placeholder")
                inputMethodHints: Qt.ImhUrlCharactersOnly | Qt.ImhNoAutoUppercase
                onTextChanged: dialog.forgetTest()
            }

            TextField {
                id: keyField
                width: parent.width
                //% "API key"
                label: qsTrId("vuo-setup-key-label")
                echoMode: TextInput.Password
                inputMethodHints: Qt.ImhNoAutoUppercase | Qt.ImhNoPredictiveText
                onTextChanged: dialog.forgetTest()
            }

            Label {
                x: Theme.horizontalPageMargin
                width: parent.width - Theme.horizontalPageMargin * 2
                wrapMode: Text.Wrap
                textFormat: Text.PlainText
                font.pixelSize: Theme.fontSizeExtraSmall
                color: Theme.secondaryColor
                //% "Create a key in Miniflux under Settings → API Keys."
                text: qsTrId("vuo-setup-key-hint")
            }

            Button {
                anchors.horizontalCenter: parent.horizontalCenter
                //% "Test connection"
                text: qsTrId("vuo-setup-test-button")
                enabled: dialog.canAccept && !noticePoll.running
                onClicked: {
                    testResult.visible = false
                    settings.serverUrl = serverField.text
                    settings.apiKey = keyField.text
                    settings.testConnection()
                    noticePoll.running = true
                }
            }

            BusyIndicator {
                anchors.horizontalCenter: parent.horizontalCenter
                size: BusyIndicatorSize.Small
                running: noticePoll.running
                visible: running
            }

            Label {
                id: testResult
                objectName: "testResult"
                property bool ok: false
                property string detail: ""
                property string oldVersion: ""
                visible: false
                x: Theme.horizontalPageMargin
                width: parent.width - Theme.horizontalPageMargin * 2
                wrapMode: Text.Wrap
                textFormat: Text.PlainText
                font.pixelSize: Theme.fontSizeExtraSmall
                color: ok ? Theme.highlightColor : Theme.errorColor
                //% "Connected as %1"
                text: ok ? qsTrId("vuo-setup-test-ok").arg(detail)
                         //% "Test failed: %1"
                         : qsTrId("vuo-setup-test-failed").arg(failure.of(detail))
            }

            Label {
                visible: testResult.visible && testResult.ok && testResult.oldVersion.length > 0
                x: Theme.horizontalPageMargin
                width: parent.width - Theme.horizontalPageMargin * 2
                wrapMode: Text.Wrap
                textFormat: Text.PlainText
                font.pixelSize: Theme.fontSizeExtraSmall
                color: Theme.errorColor
                //% "Vuo can send favourites only to Miniflux 2.3.2 or later. This server runs Miniflux %1."
                text: qsTrId("vuo-setup-test-old-server").arg(testResult.oldVersion)
            }
        }

        VerticalScrollDecorator {}
    }
}
