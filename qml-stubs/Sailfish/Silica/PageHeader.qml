import QtQuick 2.6
Item {
    implicitHeight: 80
    property string title
    property string description
    property Item _titleItem: Text {}
    property int horizontalAlignment: Text.AlignRight
}
