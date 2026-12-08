import QtQuick 2.6
Item {
    property real dimmedOpacity: 0.4
    property int status: Cover.Active
    default property alias __content: __p.data
    Item { id: __p; anchors.fill: parent }
}
