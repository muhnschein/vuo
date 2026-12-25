import QtQuick 2.6
Item {
    width: ListView.view ? ListView.view.width : (parent ? parent.width : 0)
    property real contentHeight: 80
    height: contentHeight
    property var menu
    property bool down: false
    property bool highlighted: false
    property bool showMenuOnPressAndHold: true
    default property alias __content: __p.data
    Item { id: __p; width: parent.width; height: parent.contentHeight }
    signal clicked()
    property var remorse: null
    function remorseAction(text, action, timeout) { remorse = action }
    function remorseDelete(action) {}
    function showMenu() {}
}
