import QtQuick 2.6
Item {
    default property alias __content: __p.data
    property bool active: false
    Item { id: __p }
    function hide() {}
    function show(p) {}
    function open(p) { active = true }
    function close() { active = false }
}
