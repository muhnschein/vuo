import QtQuick 2.6
import Sailfish.Silica 1.0

Item {
    id: root

    property var titles: []
    property int currentIndex: 0
    property Item hostPage: null

    signal tabClicked(int index)

    property bool _portrait: root.hostPage ? root.hostPage.isPortrait : true
    property Item _currentButton: root.currentIndex >= 0 && root.currentIndex < tabs.count
                                  ? (row.children, tabs.itemAt(root.currentIndex))
                                  : null
    property real _topMargin: root._portrait && Screen.topCutout.height > 0
                              ? Math.max(0, Screen.topCutout.height - Theme.paddingLarge)
                              : 0
    property bool _animate: false

    implicitHeight: root._topMargin + row.height

    Flickable {
        id: strip

        y: root._topMargin
        width: root.width
        height: row.height
        contentWidth: row.width
        boundsBehavior: Flickable.StopAtBounds
        interactive: strip.contentWidth > strip.width

        contentX: {
            var button = root._currentButton
            if (!button) {
                return 0
            }
            return Math.max(0, Math.min(strip.contentWidth - strip.width,
                                        button.x + (button.width - strip.width) / 2))
        }

        Row {
            id: row

            property real extraMargin: {
                var total = 0
                for (var i = 0; i < row.children.length; ++i) {
                    total += row.children[i].tabContentWidth || 0
                }
                return Math.max(0, strip.width - total) / 2
            }

            property int titleFontSize: {
                var total = 0
                for (var i = 0; i < root.titles.length; ++i) {
                    total += largeMetrics.advanceWidth(root.titles[i]) + Theme.paddingLarge * 2
                }
                return total > root.width ? Theme.fontSizeMedium : Theme.fontSizeLarge
            }

            Repeater {
                id: tabs

                model: root.titles.length

                ScopeTabButton {
                    title: root.titles[index]
                    tabIndex: index
                    tabCount: tabs.count
                    current: index === root.currentIndex
                    portrait: root._portrait
                    titleFontSize: row.titleFontSize
                    extraMargin: row.extraMargin
                    onClicked: {
                        root._animate = true
                        root.tabClicked(index)
                    }
                }
            }
        }

        Rectangle {
            id: underline

            property Item _label: root._currentButton ? root._currentButton.labelItem : null

            x: underline._label ? root._currentButton.x + underline._label.x : 0
            y: underline._label
               ? underline._label.y + underline._label.height + Theme.paddingMedium
               : 0
            width: underline._label ? underline._label.width : 0
            height: Theme._lineWidth
            color: Theme.highlightColor

            Behavior on x {
                enabled: root._animate
                SmoothedAnimation { duration: 200; easing.type: Easing.InOutQuad }
            }
            Behavior on width {
                enabled: root._animate
                SmoothedAnimation { duration: 200; easing.type: Easing.InOutQuad }
            }
        }
    }

    FontMetrics {
        id: largeMetrics
        font.pixelSize: Theme.fontSizeLarge
    }
}
