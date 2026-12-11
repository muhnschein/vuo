import QtQuick 2.6
import Sailfish.Silica 1.0

Item {
    id: pill

    property alias text: label.text
    property bool checked: false
    property bool open: false
    property real maxLabelWidth: Theme.itemSizeExtraLarge * 2
    readonly property bool down: mouse.pressed && mouse.containsMouse
    readonly property bool lit: pill.checked || pill.open || pill.down

    signal clicked()
    signal pressAndHold()

    width: Math.min(label.implicitWidth, pill.maxLabelWidth) + 2 * Theme.paddingLarge
    height: label.height + 2 * Theme.paddingMedium

    Rectangle {
        anchors.fill: parent
        radius: height / 2
        color: pill.lit
               ? Theme.rgba(Theme.highlightBackgroundColor,
                            pill.down ? Theme.highlightBackgroundOpacity * 1.5
                                      : Theme.highlightBackgroundOpacity)
               : Theme.rgba(Theme.primaryColor, 0.1)
    }

    Label {
        id: label

        objectName: "pillLabel"
        x: Theme.paddingLarge
        width: pill.width - 2 * Theme.paddingLarge
        anchors.verticalCenter: parent.verticalCenter
        textFormat: Text.PlainText
        truncationMode: TruncationMode.Fade
        color: pill.lit ? Theme.highlightColor : Theme.primaryColor
    }

    MouseArea {
        id: mouse

        objectName: "pillTouch"
        anchors.fill: parent
        anchors.margins: -Theme.paddingSmall
        onClicked: pill.clicked()
        onPressAndHold: pill.pressAndHold()
    }
}
