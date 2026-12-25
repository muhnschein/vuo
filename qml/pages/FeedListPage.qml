import QtQuick 2.6
import Sailfish.Silica 1.0
import "../components"

Page {
    id: page
    property var model: null
    property var entryModel
    property var searchModel: null
    property var noticeModel: null

    onStatusChanged: {
        if (status === PageStatus.Activating && page.model) {
            page.model.refresh()
        }
        page.showFailure()
    }

    Connections {
        target: page.model
        ignoreUnknownSignals: true
        onFailureChanged: page.showFailure()
    }

    function showFailure() {
        if (page.status !== PageStatus.Active || !page.model || !page.model.failedAction) {
            return
        }
        var texts = {
            //% "Could not add the feed: %1"
            subscribe: qsTrId("vuo-feeds-notice-add-failed"),
            //% "Could not find a feed at %1"
            find: qsTrId("vuo-feeds-notice-none-found"),
            //% "Could not unsubscribe: %1"
            unsubscribe: qsTrId("vuo-feeds-notice-unsubscribe-failed"),
            //% "Could not save: %1"
            save: qsTrId("vuo-feeds-notice-save-failed")
        }
        notice.post(texts[page.model.failedAction].arg(failure.of(page.model.failedReason)), true, "")
        page.model.failureShown()
    }

    Timer {
        interval: 1
        running: page.status === PageStatus.Active && !pageStack.busy
                 && !!page.model && page.model.foundFeeds.length > 0
        onTriggered: {
            pageStack.push(Qt.resolvedUrl("ChooseFeedPage.qml"),
                           { model: page.model, feeds: page.model.foundFeeds })
            page.model.foundFeedsShown()
        }
    }

    allowedOrientations: Orientation.All

    SilicaListView {
        anchors.fill: parent
        model: page.model

        //% "Feeds"
        header: PageHeader { title: qsTrId("vuo-feeds-title") }

        PullDownMenu {
            MenuItem {
                //% "Add feed"
                text: qsTrId("vuo-feeds-menu-add")
                onClicked: pageStack.push(Qt.resolvedUrl("AddFeedPage.qml"),
                                          { model: page.model })
            }
        }

        ViewPlaceholder {
            enabled: page.model ? page.model.count === 0 : true
            //% "No feeds"
            text: qsTrId("vuo-feeds-empty")
            //% "Pull down to add a feed"
            hintText: qsTrId("vuo-feeds-empty-hint")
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
                //% "Feed"
                scopeLabel: qsTrId("vuo-feed-title"),
                title: title,
                scopeKind: 3,
                scopeId: feedId
            })

            menu: Component {
                ContextMenu {
                    MenuItem {
                        //% "Feed settings"
                        text: qsTrId("vuo-feeds-row-menu-settings")
                        onClicked: pageStack.push(Qt.resolvedUrl("EditFeedPage.qml"), {
                            model: page.model,
                            feedId: feedId,
                            feedTitle: title,
                            categoryId: categoryId,
                            crawler: crawler,
                            feedDisabled: feedDisabled,
                            hideGlobally: hideGlobally
                        })
                    }
                    MenuItem {
                        //% "Mark feed as read"
                        text: qsTrId("vuo-feeds-row-menu-read")
                        onClicked: page.model.markFeedRead(index)
                    }
                    MenuItem {
                        //% "Unsubscribe"
                        text: qsTrId("vuo-feeds-row-menu-unsubscribe")
                        onClicked: {
                            var model = page.model
                            var id = feedId
                            //% "Unsubscribing"
                            feedRow.remorseAction(qsTrId("vuo-feeds-remorse-unsubscribe"), function() {
                                model.unsubscribe(id)
                            })
                        }
                    }
                }
            }
        }

        VerticalScrollDecorator {}
    }

    FailureText { id: failure }

    NoticeBanner {
        id: notice
        anchors.bottom: parent.bottom
    }
}
