import QtQuick 2.6
import Sailfish.Silica 1.0
import Vuo 1.0
import "../components"

Page {
    id: page
    allowedOrientations: Orientation.All

    property bool ready: false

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

    Component.onCompleted: {
        settings.reload()
        serverField.text = settings.serverUrl
        keyField.text = settings.apiKey
        imagesCombo.currentIndex = settings.mediaPolicy
        refreshCombo.currentIndex = settings.syncIntervalIndex
        markReadCombo.currentIndex = settings.markReadDelayIndex
        retentionCombo.currentIndex = settings.retentionIndex
        wifiOnlySwitch.checked = settings.wifiOnly
        notifySwitch.checked = settings.notifyNewArticles
        caSwitch.checked = settings.useCustomCa
        page.ready = true
    }

    Component.onDestruction: if (page.ready) settings.save()

    SilicaFlickable {
        anchors.fill: parent
        contentHeight: column.height

        Column {
            id: column
            width: page.width
            spacing: Theme.paddingMedium

            //% "Settings"
            PageHeader { title: qsTrId("vuo-settings-title") }

            //% "Account"
            SectionHeader { text: qsTrId("vuo-settings-header-account") }

            TextField {
                id: serverField
                width: parent.width
                //% "Server address"
                label: qsTrId("vuo-settings-server-label")
                //% "https://miniflux.example.com"
                placeholderText: qsTrId("vuo-settings-server-placeholder")
                inputMethodHints: Qt.ImhUrlCharactersOnly | Qt.ImhNoAutoUppercase
                onTextChanged: {
                    page.forgetTest()
                    if (page.ready) {
                        settings.serverUrl = text
                    }
                }
            }

            TextField {
                id: keyField
                width: parent.width
                //% "API key"
                label: qsTrId("vuo-settings-key-label")
                echoMode: TextInput.Password
                inputMethodHints: Qt.ImhNoAutoUppercase | Qt.ImhNoPredictiveText
                onTextChanged: {
                    page.forgetTest()
                    if (page.ready) {
                        settings.apiKey = text
                    }
                }
            }

            Label {
                x: Theme.horizontalPageMargin
                width: parent.width - Theme.horizontalPageMargin * 2
                wrapMode: Text.Wrap
                textFormat: Text.PlainText
                font.pixelSize: Theme.fontSizeExtraSmall
                color: Theme.secondaryColor
                //% "Create a key in Miniflux under Settings → API Keys."
                text: qsTrId("vuo-settings-key-hint")
            }

            Button {
                anchors.horizontalCenter: parent.horizontalCenter
                //% "Test connection"
                text: qsTrId("vuo-settings-test-button")
                enabled: !noticePoll.running
                onClicked: {
                    testResult.visible = false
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
                text: ok ? qsTrId("vuo-settings-test-ok").arg(detail)
                         //% "Test failed: %1"
                         : qsTrId("vuo-settings-test-failed").arg(failure.of(detail))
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
                text: qsTrId("vuo-settings-test-old-server").arg(testResult.oldVersion)
            }

            //% "Reading"
            SectionHeader { text: qsTrId("vuo-settings-header-reading") }

            ComboBox {
                id: markReadCombo
                width: parent.width
                //% "Mark as read when opened"
                label: qsTrId("vuo-settings-mark-read-label")
                menu: ContextMenu {
                    //% "Never"
                    MenuItem { text: qsTrId("vuo-settings-mark-read-never") }
                    //% "Immediately"
                    MenuItem { text: qsTrId("vuo-settings-mark-read-immediately") }
                    //% "After 5 seconds"
                    MenuItem { text: qsTrId("vuo-settings-mark-read-5s") }
                    //% "After 15 seconds"
                    MenuItem { text: qsTrId("vuo-settings-mark-read-15s") }
                    //% "After 30 seconds"
                    MenuItem { text: qsTrId("vuo-settings-mark-read-30s") }
                }
                onCurrentIndexChanged: {
                    if (page.ready) {
                        settings.markReadDelayIndex = currentIndex
                        settings.savePreferences()
                    }
                }
            }

            //% "Images"
            SectionHeader { text: qsTrId("vuo-settings-header-images") }

            ComboBox {
                id: imagesCombo
                width: parent.width
                //% "Images not proxied by your server"
                label: qsTrId("vuo-settings-images-label")
                menu: ContextMenu {
                    //% "Never load"
                    MenuItem { text: qsTrId("vuo-settings-images-never") }
                    //% "Ask each site"
                    MenuItem { text: qsTrId("vuo-settings-images-ask") }
                    //% "Always load"
                    MenuItem { text: qsTrId("vuo-settings-images-always") }
                }
                onCurrentIndexChanged: {
                    if (page.ready) {
                        settings.mediaPolicy = currentIndex
                        settings.savePreferences()
                    }
                }
            }

            Label {
                x: Theme.horizontalPageMargin
                width: parent.width - Theme.horizontalPageMargin * 2
                wrapMode: Text.Wrap
                textFormat: Text.PlainText
                font.pixelSize: Theme.fontSizeExtraSmall
                color: Theme.secondaryColor
                //% "By default, Miniflux proxies only http:// images. Loading an image directly tells its website your IP address and when you read the article."
                text: qsTrId("vuo-settings-images-description")
            }

            //% "Synchronisation"
            SectionHeader { text: qsTrId("vuo-settings-header-sync") }

            ComboBox {
                id: refreshCombo
                width: parent.width
                //% "Sync with server"
                label: qsTrId("vuo-settings-sync-label")
                menu: ContextMenu {
                    //% "Manual only"
                    MenuItem { text: qsTrId("vuo-settings-sync-manual") }
                    //% "Every 15 minutes"
                    MenuItem { text: qsTrId("vuo-settings-sync-15m") }
                    //% "Every 30 minutes"
                    MenuItem { text: qsTrId("vuo-settings-sync-30m") }
                    //% "Hourly"
                    MenuItem { text: qsTrId("vuo-settings-sync-hourly") }
                    //% "Every 6 hours"
                    MenuItem { text: qsTrId("vuo-settings-sync-6h") }
                }
                onCurrentIndexChanged: {
                    if (page.ready) {
                        settings.syncIntervalIndex = currentIndex
                        settings.savePreferences()
                    }
                }
            }

            Label {
                x: Theme.horizontalPageMargin
                width: parent.width - Theme.horizontalPageMargin * 2
                wrapMode: Text.Wrap
                textFormat: Text.PlainText
                font.pixelSize: Theme.fontSizeExtraSmall
                color: Theme.secondaryColor
                //% "Vuo syncs only while it is open or on the cover. How often Miniflux checks your feeds is set on the server."
                text: qsTrId("vuo-settings-sync-description")
            }

            TextSwitch {
                id: wifiOnlySwitch
                //% "Only sync on Wi-Fi"
                text: qsTrId("vuo-settings-wifi")
                //% "Automatic syncs wait for Wi-Fi. A refresh that you start yourself runs on any connection."
                description: qsTrId("vuo-settings-wifi-description")
                onClicked: {
                    settings.wifiOnly = checked
                    settings.savePreferences()
                }
            }

            TextSwitch {
                id: notifySwitch
                //% "Notify about new articles"
                text: qsTrId("vuo-settings-notify")
                onClicked: {
                    settings.notifyNewArticles = checked
                    settings.savePreferences()
                }
            }

            ComboBox {
                id: retentionCombo
                width: parent.width
                //% "Keep read articles"
                label: qsTrId("vuo-settings-keep-label")
                menu: ContextMenu {
                    //% "Forever"
                    MenuItem { text: qsTrId("vuo-settings-keep-forever") }
                    //% "For a month"
                    MenuItem { text: qsTrId("vuo-settings-keep-month") }
                    //% "For three months"
                    MenuItem { text: qsTrId("vuo-settings-keep-3months") }
                    //% "For six months"
                    MenuItem { text: qsTrId("vuo-settings-keep-6months") }
                    //% "For a year"
                    MenuItem { text: qsTrId("vuo-settings-keep-year") }
                }
                onCurrentIndexChanged: {
                    if (page.ready) {
                        settings.retentionIndex = currentIndex
                        settings.savePreferences()
                    }
                }
            }

            Label {
                x: Theme.horizontalPageMargin
                width: parent.width - Theme.horizontalPageMargin * 2
                wrapMode: Text.Wrap
                textFormat: Text.PlainText
                font.pixelSize: Theme.fontSizeExtraSmall
                color: Theme.secondaryColor
                //% "Read articles older than this are deleted from this phone, but not from your Miniflux server. Favourites and unread articles are always kept."
                text: qsTrId("vuo-settings-keep-description")
            }


            //% "Advanced"
            SectionHeader { text: qsTrId("vuo-settings-header-advanced") }

            TextSwitch {
                id: caSwitch
                //% "Use a custom CA certificate"
                text: qsTrId("vuo-settings-ca")
                enabled: !/^\s*http:/i.test(serverField.text)
                description: enabled
                    //% "Copy the certificate to ~/.local/share/harbour-vuo/harbour-vuo/ca.pem."
                    ? qsTrId("vuo-settings-ca-description")
                    //% "A certificate is used only with an https:// server address."
                    : qsTrId("vuo-settings-ca-https-only")
                onClicked: {
                    settings.useCustomCa = checked
                    settings.savePreferences()
                }
            }

            Label {
                visible: settings.pendingActions > 0
                x: Theme.horizontalPageMargin
                width: parent.width - Theme.horizontalPageMargin * 2
                wrapMode: Text.Wrap
                textFormat: Text.PlainText
                font.pixelSize: Theme.fontSizeExtraSmall
                color: Theme.highlightColor
                //% "%n change(s) are waiting to be sent to the server."
                text: qsTrId("vuo-settings-pending", settings.pendingActions)
            }
        }

        VerticalScrollDecorator {}
    }
}
