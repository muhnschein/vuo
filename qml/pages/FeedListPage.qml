import QtQuick 2.6
import Sailfish.Silica 1.0

Page {
    id: page
    property var model
    property var entryModel
    property var searchModel: null
    property var noticeModel: null

    onStatusChanged: if (status === PageStatus.Activating && page.model) {
        page.model.refresh()
    }

    allowedOrientations: Orientation.All

    SilicaListView {
        anchors.fill: parent
        model: page.model

        header: PageHeader { title: qsTr("Feeds") }

        PullDownMenu {
            MenuItem {
                text: qsTr("Add feed")
                onClicked: pageStack.push(Qt.resolvedUrl("AddFeedPage.qml"),
                                          { model: page.model })
            }
        }

        ViewPlaceholder {
            enabled: page.model ? page.model.count === 0 : true
            text: qsTr("No feeds")
            hintText: qsTr("Pull down to add a feed")
        }

        delegate: ListItem {
            id: feedRow

            contentHeight: col.height + Theme.paddingMedium * 2

            Column {
                id: col
                x: Theme.horizontalPageMargin
                y: Theme.paddingMedium
                width: parent.width - Theme.horizontalPageMargin * 2

                Item {
                    width: parent.width
                    height: feedTitle.height

                    Label {
                        id: unreadBadge
                        anchors.right: parent.right
                        anchors.verticalCenter: feedTitle.verticalCenter
                        text: unreadCount > 0 ? unreadCount : ""
                        color: Theme.highlightColor
                        font.pixelSize: Theme.fontSizeSmall
                    }
                    Image {
                        id: favicon

                        anchors.left: parent.left
                        anchors.verticalCenter: feedTitle.verticalCenter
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
                        id: feedTitle
                        anchors.left: parent.left
                        anchors.leftMargin: favicon.width + Theme.paddingMedium
                        anchors.right: unreadBadge.left
                        anchors.rightMargin: unreadBadge.width > 0 ? Theme.paddingMedium : 0
                        textFormat: Text.PlainText
                        text: title
                        truncationMode: TruncationMode.Fade
                        color: Theme.primaryColor
                    }
                }
                Label {
                    visible: errorMessage.length > 0
                    x: favicon.width + Theme.paddingMedium
                    width: parent.width - x
                    textFormat: Text.PlainText
                    text: errorMessage
                    wrapMode: Text.Wrap
                    maximumLineCount: 2
                    elide: Text.ElideRight
                    font.pixelSize: Theme.fontSizeExtraSmall
                    color: Theme.errorColor
                }
            }

            onClicked: pageStack.push(Qt.resolvedUrl("EntryListPage.qml"), {
                model: page.entryModel,
                browseModel: page.entryModel,
                searchModel: page.searchModel,
                feedModel: page.model,
                noticeModel: page.noticeModel,
                scopeLabel: qsTr("Feed"),
                title: title,
                scopeKind: 3,
                scopeId: feedId
            })

            menu: Component {
                ContextMenu {
                    MenuItem {
                        text: qsTr("Feed settings")
                        onClicked: pageStack.push(Qt.resolvedUrl("EditFeedPage.qml"), {
                            model: page.model,
                            row: index,
                            feedTitle: title,
                            categoryId: categoryId,
                            crawler: crawler,
                            feedDisabled: feedDisabled,
                            hideGlobally: hideGlobally
                        })
                    }
                    MenuItem {
                        text: qsTr("Mark feed as read")
                        onClicked: page.model.markFeedRead(index)
                    }
                    MenuItem {
                        text: qsTr("Unsubscribe")
                        onClicked: feedRow.remorseAction(qsTr("Unsubscribing"), function() {
                            page.model.unsubscribe(index)
                        })
                    }
                }
            }
        }

        VerticalScrollDecorator {}
    }
}
