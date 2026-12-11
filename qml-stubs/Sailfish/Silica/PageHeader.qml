import QtQuick 2.6
Item {
    implicitHeight: 120
    property string title
    property string description
    property Item _titleItem: Text {}
    property int horizontalAlignment: Text.AlignRight
}
