import QtQuick 2.6
import Sailfish.Silica 1.0

Page {
    id: page

    property var model: null
    property var feeds: []

    allowedOrientations: Orientation.All

    SilicaListView {
        anchors.fill: parent
        model: page.feeds

        //% "Choose a feed"
        header: PageHeader { title: qsTrId("vuo-choosefeed-title") }

        delegate: BackgroundItem {
            id: feedRow

            objectName: "foundFeed"
            width: parent ? parent.width : 0
            height: names.height + Theme.paddingMedium * 2
            onClicked: {
                page.model.subscribe(modelData.url)
                pageStack.pop()
            }

            Column {
                id: names

                x: Theme.horizontalPageMargin
                y: Theme.paddingMedium
                width: parent.width - Theme.horizontalPageMargin * 2

                Label {
                    width: parent.width
                    textFormat: Text.PlainText
                    text: modelData.title
                    truncationMode: TruncationMode.Fade
                    color: feedRow.highlighted ? Theme.highlightColor : Theme.primaryColor
                }
                Label {
                    width: parent.width
                    textFormat: Text.PlainText
                    text: modelData.url
                    wrapMode: Text.WrapAnywhere
                    font.pixelSize: Theme.fontSizeExtraSmall
                    color: feedRow.highlighted ? Theme.secondaryHighlightColor : Theme.secondaryColor
                }
            }
        }

        VerticalScrollDecorator {}
    }
}
