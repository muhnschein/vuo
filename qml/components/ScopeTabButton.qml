import QtQuick 2.6
import Sailfish.Silica 1.0

BackgroundItem {
    id: button

    property string title
    property bool current: false
    property bool portrait: true
    property int titleFontSize: Theme.fontSizeLarge
    property real extraMargin: 0
    property int tabIndex: 0
    property int tabCount: 1

    property Item labelItem: label

    property real tabContentWidth: 2 * Theme.paddingLarge + label.implicitWidth

    width: button.tabContentWidth
           + (button.tabIndex === 0 ? button.extraMargin : 0)
           + (button.tabIndex === button.tabCount - 1 ? button.extraMargin : 0)

    height: Math.max(button.portrait ? Theme.itemSizeLarge : Theme.itemSizeSmall,
                     label.implicitHeight
                     + 2 * (button.portrait ? Theme.paddingLarge : Theme.paddingMedium))

    Label {
        id: label

        x: {
            if (button.tabCount > 1 && button.tabIndex === 0) {
                return button.width - label.width - Theme.paddingMedium
            }
            if (button.tabCount > 1 && button.tabIndex === button.tabCount - 1) {
                return Theme.paddingMedium
            }
            return (button.width - label.width) / 2
        }
        y: (button.height - label.height) / 2

        text: button.title
        textFormat: Text.PlainText
        font.pixelSize: button.titleFontSize
        color: button.highlighted || button.current ? Theme.highlightColor
                                                    : Theme.primaryColor
    }
}
