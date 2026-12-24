import QtQuick 2.6
import Sailfish.Silica 1.0
import "../components"

CoverBackground {
    id: cover

    property int unreadCount: 0
    property bool syncing: false
    property string syncError: ""
    property bool syncErrorIsAuth: false
    property int syncErrorSerial: 0

    readonly property string countKey:
        cover.unreadCount > 99 ? "99+" : "" + Math.max(0, cover.unreadCount)

    readonly property string maskKey: cover.unreadCount > 0 ? cover.countKey : "none"

    property bool _showFailure: false

    property string _errorToken: cover.syncErrorIsAuth || cover.syncError.length > 0
                                 ? "failure " + cover.syncErrorSerial : ""

    readonly property bool hasStatus: cover.syncing || cover._showFailure

    readonly property real statusBaseline:
        Theme.itemSizeSmall + Theme.paddingLarge

    on_ErrorTokenChanged: {
        if (cover._errorToken.length > 0) {
            cover._showFailure = true
            failureTimer.restart()
        } else {
            cover._showFailure = false
            failureTimer.stop()
        }
    }

    onSyncingChanged: if (cover.syncing) {
        cover._showFailure = false
        failureTimer.stop()
    }

    Timer {
        id: failureTimer
        interval: 5000
        onTriggered: cover._showFailure = false
    }

    TextArt {
        id: art
        objectName: "textArt"
        anchors.fill: parent
        source: "../art/cover/" + cover.maskKey + ".png"
        edgeSource: cover.maskKey === "none"
                    ? ""
                    : "../art/cover/" + cover.maskKey + "-edge.png"
        edgeColour: Theme.highlightColor
        ink: 1.5

        fadeOutFrom: cover.hasStatus
                     ? cover.height - (cover.statusBaseline + status.height) * 2
                     : 0
        fadeOutTo: cover.hasStatus ? cover.height : 0
    }

    Label {
        objectName: "unreadTotal"
        visible: false
        textFormat: Text.PlainText
        text: cover.countKey
    }

    Row {
        id: status
        objectName: "syncStatus"
        anchors {
            horizontalCenter: parent.horizontalCenter
            bottom: parent.bottom
            bottomMargin: cover.statusBaseline
        }
        spacing: Theme.paddingSmall
        visible: cover.hasStatus

        Item {
            id: statusSlot
            width: Theme.iconSizeSmall
            height: statusLabel.height
            anchors.verticalCenter: parent.verticalCenter

            BusyIndicator {
                anchors.centerIn: parent
                running: cover.syncing && !cover._showFailure
                size: BusyIndicatorSize.ExtraSmall
                _forceAnimation: cover.status === Cover.Active
            }

            Image {
                anchors.centerIn: parent
                source: "image://theme/icon-s-warning"
                visible: cover._showFailure
            }
        }

        Label {
            id: statusLabel
            objectName: "syncStatusLabel"
            anchors.verticalCenter: parent.verticalCenter
            textFormat: Text.PlainText
            text: cover._showFailure
                  ? (cover.syncErrorIsAuth
                     //% "Sign-in failed"
                     ? qsTrId("vuo-cover-sign-in-failed")
                     //% "Refresh failed"
                     : qsTrId("vuo-cover-refresh-failed"))
                  //% "Refreshing"
                  : (cover.syncing ? qsTrId("vuo-cover-refreshing") : "")
            font.pixelSize: Theme.fontSizeExtraSmall
            color: cover._showFailure ? Theme.errorColor : Theme.secondaryHighlightColor

            width: Math.min(implicitWidth, cover.width
                            - Theme.paddingMedium * 2
                            - statusSlot.width - status.spacing)
            wrapMode: Text.Wrap
            horizontalAlignment: Text.AlignHCenter
            maximumLineCount: 3
            elide: Text.ElideRight
        }
    }

    CoverActionList {
        CoverAction {
            objectName: "refreshAction"
            iconSource: "image://theme/icon-cover-refresh"
            onTriggered: cover.refresh()
        }
    }

    signal refresh()
}
