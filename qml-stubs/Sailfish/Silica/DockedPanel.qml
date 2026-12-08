import QtQuick 2.6
Item {
    property bool open: false
    readonly property bool expanded: open
    property int dock: 0
    property bool modal: false
    property Component background: null
    property int animationDuration: 500
    readonly property real visibleSize: 0
    default property alias _data: holder.data
    function show(immediate) { open = true }
    function hide(immediate) { open = false }
    Item { id: holder; anchors.fill: parent }
}
