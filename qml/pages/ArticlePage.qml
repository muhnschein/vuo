import QtQuick 2.6
import Sailfish.Silica 1.0
import Vuo 1.0
import "../components"

Page {
    id: page

    property int entryId: 0
    property string entryTitle: ""

    allowedOrientations: Orientation.All

    ArticleModel { id: article }

    property bool autoMarkArmed: false

    Component.onCompleted: {
        article.load(page.entryId)
        page.autoMarkArmed = article.markReadDelayMs >= 0 && !article.isRead
    }
    Component.onDestruction: article.clear()

    property bool _siteAttached: false

    onStatusChanged: if (status === PageStatus.Active && !page._siteAttached
                         && article.articleUrl.length > 0) {
        page._siteAttached = true
        pageStack.pushAttached(Qt.resolvedUrl("SitePage.qml"), { url: article.articleUrl })
    }

    Timer {
        id: autoMarkRead
        interval: Math.max(1, article.markReadDelayMs)
        repeat: false
        running: page.autoMarkArmed
                 && article.markReadDelayMs >= 0
                 && page.status === PageStatus.Active
                 && Qt.application.active
        onTriggered: {
            if (page.autoMarkArmed) {
                article.markRead()
                page.autoMarkArmed = false
            }
        }
    }

    Timer {
        interval: 1000
        repeat: true
        running: article.fetching
                 && page.status === PageStatus.Active
                 && Qt.application.active
        onTriggered: article.pollSync()
    }

    SilicaListView {
        id: blocks
        objectName: "blocks"
        anchors.fill: parent
        model: article

        cacheBuffer: Math.round(blocks.height)

        header: Column {
            width: blocks.width

            PageHeader { title: qsTr("Article") }

            Label {
                x: Theme.horizontalPageMargin
                width: parent.width - Theme.horizontalPageMargin * 2
                wrapMode: Text.Wrap
                textFormat: Text.PlainText
                text: page.entryTitle
                font.pixelSize: Theme.fontSizeLarge
                color: Theme.highlightColor
            }

            Row {
                x: Theme.horizontalPageMargin
                spacing: Theme.paddingMedium

                Label {
                    text: article.isRead
                          ? qsTr("Read")
                          : qsTr("Unread")
                    textFormat: Text.PlainText
                    font.pixelSize: Theme.fontSizeExtraSmall
                    color: article.isRead ? Theme.secondaryColor : Theme.highlightColor
                }
                Label {
                    visible: article.isStarred
                    text: qsTr("★ Favourite")
                    textFormat: Text.PlainText
                    font.pixelSize: Theme.fontSizeExtraSmall
                    color: Theme.highlightColor
                }
            }

            Label {
                visible: article.blockedImages > 0
                x: Theme.horizontalPageMargin
                width: parent.width - Theme.horizontalPageMargin * 2
                wrapMode: Text.Wrap
                textFormat: Text.PlainText
                font.pixelSize: Theme.fontSizeExtraSmall
                color: Theme.secondaryHighlightColor
                text: qsTr("%n image(s) are not proxied by your server and were not loaded.",
                           "", article.blockedImages)
            }
        }

        footer: Label {
            visible: article.truncated
            x: Theme.horizontalPageMargin
            width: blocks.width - Theme.horizontalPageMargin * 2
            wrapMode: Text.Wrap
            textFormat: Text.PlainText
            font.pixelSize: Theme.fontSizeExtraSmall
            color: Theme.secondaryHighlightColor
            text: qsTr("This article was too large to display in full.")
        }

        PullDownMenu {
            MenuItem {
                text: article.isRead ? qsTr("Mark as unread") : qsTr("Mark as read")
                onClicked: {
                    page.autoMarkArmed = false
                    article.toggleRead()
                }
            }
            MenuItem {
                text: article.isStarred ? qsTr("Remove favourite")
                                        : qsTr("Add favourite")
                onClicked: article.toggleStarred()
            }
            MenuItem {
                text: qsTr("Open in browser")
                onClicked: {
                    var target = article.openInBrowser()
                    if (target.length > 0) {
                        Qt.openUrlExternally(target)
                    }
                }
            }
            MenuItem {
                text: qsTr("Fetch original content")
                onClicked: {
                    article.fetchOriginal()
                    if (article.fetching) {
                        notice.post(qsTr("Fetching the original article…"),
                                    false, "")
                    }
                }
            }
        }

        delegate: Item {
            id: block
            width: blocks.width
            height: body.height

            Loader {
                id: body
                sourceComponent: blockKind === "heading" ? heading
                                 : blockKind === "paragraph" ? paragraph
                                 : blockKind === "list_item" ? listItem
                                 : (blockKind === "code" || blockKind === "table") ? code
                                 : blockKind === "image" ? image
                                 : blockKind === "rule" ? rule
                                 : null
            }

            Component {
                id: heading

                Label {
                    height: implicitHeight + Theme.paddingLarge
                    x: Theme.horizontalPageMargin + quoteDepth * Theme.paddingLarge
                    width: block.width - x - Theme.horizontalPageMargin
                    wrapMode: Text.Wrap
                    textFormat: Text.StyledText
                    text: styledText
                    color: Theme.highlightColor
                    font.pixelSize: level <= 2 ? Theme.fontSizeLarge : Theme.fontSizeMedium
                    font.bold: true
                }
            }

            Component {
                id: paragraph

                Label {
                    height: implicitHeight + Theme.paddingMedium
                    x: Theme.horizontalPageMargin + quoteDepth * Theme.paddingLarge
                    width: block.width - x - Theme.horizontalPageMargin
                    wrapMode: Text.Wrap
                    textFormat: Text.StyledText
                    text: styledText
                    color: quoteDepth > 0 ? Theme.secondaryColor : Theme.primaryColor
                    font.pixelSize: Theme.fontSizeSmall
                    linkColor: Theme.highlightColor
                    onLinkActivated: Qt.openUrlExternally(link)
                }
            }

            Component {
                id: listItem

                Row {
                    height: itemText.implicitHeight + Theme.paddingSmall
                    x: Theme.horizontalPageMargin + (quoteDepth + indent) * Theme.paddingLarge
                    width: block.width - x - Theme.horizontalPageMargin
                    spacing: Theme.paddingSmall

                    Label {
                        textFormat: Text.PlainText
                        text: marker
                        color: Theme.secondaryColor
                        font.pixelSize: Theme.fontSizeSmall
                    }
                    Label {
                        id: itemText
                        width: parent.width - Theme.paddingLarge
                        wrapMode: Text.Wrap
                        textFormat: Text.StyledText
                        text: styledText
                        color: Theme.primaryColor
                        font.pixelSize: Theme.fontSizeSmall
                        linkColor: Theme.highlightColor
                        onLinkActivated: Qt.openUrlExternally(link)
                    }
                }
            }

            Component {
                id: code

                Rectangle {
                    height: codeText.implicitHeight + Theme.paddingMedium * 2
                    x: Theme.horizontalPageMargin
                    width: block.width - Theme.horizontalPageMargin * 2
                    color: Theme.rgba(Theme.highlightBackgroundColor, 0.1)
                    radius: Theme.paddingSmall

                    Label {
                        id: codeText
                        x: Theme.paddingMedium
                        y: Theme.paddingMedium
                        width: parent.width - Theme.paddingMedium * 2
                        textFormat: Text.PlainText
                        text: styledText
                        wrapMode: Text.WrapAnywhere
                        font.family: "monospace"
                        font.pixelSize: Theme.fontSizeExtraSmall
                        color: Theme.primaryColor
                    }
                }
            }

            Component {
                id: image

                Column {
                    x: Theme.horizontalPageMargin
                    width: block.width - Theme.horizontalPageMargin * 2
                    spacing: Theme.paddingSmall

                    BackgroundItem {
                        visible: needsConsent
                        width: parent.width
                        height: needsConsent ? Theme.itemSizeLarge : 0
                        onClicked: article.allowImagesFrom(index)

                        Rectangle {
                            anchors.fill: parent
                            color: Theme.rgba(Theme.highlightBackgroundColor, 0.15)
                            radius: Theme.paddingSmall
                        }
                        Label {
                            anchors.centerIn: parent
                            width: parent.width - Theme.paddingLarge * 2
                            horizontalAlignment: Text.AlignHCenter
                            wrapMode: Text.Wrap
                            textFormat: Text.PlainText
                            font.pixelSize: Theme.fontSizeExtraSmall
                            color: Theme.secondaryHighlightColor
                            text: needsConsent
                                  ? qsTr("Tap to load images from %1").arg(imageHost)
                                  : ""
                        }
                    }

                    Image {
                        id: picture
                        visible: !needsConsent && status !== Image.Error
                        width: parent.width
                        height: {
                            if (status === Image.Ready && implicitWidth > 0) {
                                return width * (implicitHeight / implicitWidth)
                            }
                            return width * (imageRatio > 0 ? imageRatio : 1)
                        }
                        fillMode: Image.PreserveAspectFit
                        asynchronous: true
                        cache: true
                        sourceSize.width: block.width
                        sourceSize.height: block.width * 4
                        source: needsConsent ? "" : imageSource

                        MouseArea {
                            anchors.fill: parent
                            enabled: picture.status === Image.Ready
                            onClicked: {
                                if (imageLink.length > 0) {
                                    Qt.openUrlExternally(imageLink)
                                } else {
                                    page._siteAttached = false
                                    pageStack.push(Qt.resolvedUrl("ImageViewerPage.qml"),
                                                   { source: imageSource, alt: imageAlt,
                                                     previewWidth: block.width })
                                }
                            }
                        }
                    }

                    Label {
                        visible: imageAlt.length > 0
                        width: parent.width
                        horizontalAlignment: Text.AlignHCenter
                        textFormat: Text.PlainText
                        text: imageAlt
                        wrapMode: Text.Wrap
                        font.pixelSize: Theme.fontSizeExtraSmall
                        color: Theme.secondaryColor
                    }
                }
            }

            Component {
                id: rule

                Separator {
                    height: Theme.paddingLarge
                    x: Theme.horizontalPageMargin
                    width: block.width - Theme.horizontalPageMargin * 2
                    color: Theme.secondaryColor
                    horizontalAlignment: Qt.AlignHCenter
                }
            }
        }

        VerticalScrollDecorator {}
    }

    NoticeBanner {
        id: notice
        anchors.bottom: parent.bottom
    }

    readonly property int fetchIdle: 0
    readonly property int fetchOk: 1
    readonly property int fetchEmpty: 2
    readonly property int fetchUnchanged: 3
    readonly property int fetchFailed: 4
    readonly property int fetchAuth: 5

    property int fetchStatus: article.fetchStatus

    onFetchStatusChanged: {
        if (page.fetchStatus === page.fetchIdle) {
            return
        }
        if (page.fetchStatus === page.fetchOk) {
            notice.post(qsTr("The original article was loaded."), false, "")
        } else if (page.fetchStatus === page.fetchEmpty) {
            notice.post(qsTr("The server could not extract the original article."),
                        true, "")
        } else if (page.fetchStatus === page.fetchUnchanged) {
            notice.post(qsTr("This feed already contains the full article."), false, "")
        } else if (page.fetchStatus === page.fetchAuth) {
            notice.post(qsTr("The server rejected the API key."), true, "")
        } else {
            notice.post(qsTr("Could not fetch the original article: %1")
                            .arg(article.fetchMessage), true, "")
        }
        article.clearFetchStatus()
    }
}
