import QtQuick 2.6
Item {
    property bool busy: false
    property bool quickSelect: false
    property bool active: false
    default property alias __content: __p.data
    Item { id: __p }
}
