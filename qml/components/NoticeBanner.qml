import QtQuick 2.6
import Sailfish.Silica 1.0

DockedPanel {
    id: banner

    property string message: ""
    property bool isError: false
    property string actionText: ""
    property int autoHideMs: 6000

    signal actionTriggered()

    width: parent ? parent.width : 0
    height: content.height + Theme.paddingLarge

    background: Rectangle {
        color: Theme.overlayBackgroundColor

        Rectangle {
            anchors { top: parent.top; left: parent.left; right: parent.right }
            height: Theme._lineWidth
            color: banner.isError ? Theme.errorColor
                                  : Theme.rgba(Theme.highlightColor, 0.4)
        }
    }

    function post(text, error, action) {
        banner.message = text
        banner.isError = error === true
        banner.actionText = action === undefined ? "" : action
        hideTimer.interval = banner.isError && banner.actionText.length > 0
                             ? 0
                             : banner.autoHideMs
        hideTimer.restart()
        banner.show()
    }

    function dismiss() {
        hideTimer.stop()
        banner.hide()
    }

    Timer {
        id: hideTimer
        repeat: false
        running: false
        onTriggered: if (hideTimer.interval > 0) banner.hide()
    }

    Column {
        id: content

        x: Theme.horizontalPageMargin
        width: parent.width - Theme.horizontalPageMargin * 2
        y: Theme.paddingMedium
        spacing: Theme.paddingMedium

        Label {
            width: parent.width
            textFormat: Text.PlainText
            text: banner.message
            wrapMode: Text.Wrap
            maximumLineCount: 4
            elide: Text.ElideRight
            font.pixelSize: Theme.fontSizeSmall
            color: banner.isError ? Theme.errorColor : Theme.primaryColor
        }

        Button {
            anchors.horizontalCenter: parent.horizontalCenter
            visible: banner.actionText.length > 0
            text: banner.actionText
            onClicked: {
                banner.dismiss()
                banner.actionTriggered()
            }
        }
    }

    MouseArea {
        anchors.fill: parent
        z: -1
        onClicked: banner.dismiss()
    }
}
