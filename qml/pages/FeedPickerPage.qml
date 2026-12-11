import QtQuick 2.6
import Sailfish.Silica 1.0

Page {
    id: page

    property var model

    signal picked(int feedId, string name)

    allowedOrientations: Orientation.All

    SilicaListView {
        objectName: "feedPicker"
        anchors.fill: parent
        model: page.model

        header: PageHeader { title: qsTr("Feeds") }

        ViewPlaceholder {
            enabled: page.model ? page.model.count === 0 : true
            text: qsTr("No feeds")
        }

        delegate: BackgroundItem {
            id: feedRow

            objectName: "pickFeed"
            width: parent ? parent.width : 0
            height: Theme.itemSizeSmall
            onClicked: {
                page.picked(feedId, title)
                pageStack.pop()
            }

            Image {
                id: favicon

                x: Theme.horizontalPageMargin
                anchors.verticalCenter: parent.verticalCenter
                width: Theme.fontSizeMedium
                height: Theme.fontSizeMedium
                sourceSize.width: Theme.fontSizeMedium
                sourceSize.height: Theme.fontSizeMedium
                fillMode: Image.PreserveAspectFit
                source: feedIcon
                asynchronous: true
                visible: feedIcon.length > 0 && status === Image.Ready
            }

            Label {
                anchors {
                    left: favicon.right
                    leftMargin: Theme.paddingMedium
                    right: parent.right
                    rightMargin: Theme.horizontalPageMargin
                    verticalCenter: parent.verticalCenter
                }
                textFormat: Text.PlainText
                text: title
                truncationMode: TruncationMode.Fade
                color: feedRow.highlighted ? Theme.highlightColor : Theme.primaryColor
            }
        }

        VerticalScrollDecorator {}
    }
}
