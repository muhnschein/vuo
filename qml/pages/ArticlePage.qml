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
    property Item _site: null
    readonly property bool _reading: page.status === PageStatus.Active
                                     || (page._site !== null
                                         && page._site.status === PageStatus.Active)

    onStatusChanged: if (status === PageStatus.Active && !page._siteAttached
                         && article.articleUrl.length > 0) {
        page._siteAttached = true
        page._site = pageStack.pushAttached(Qt.resolvedUrl("SitePage.qml"),
                                            { url: article.articleUrl })
    }

    Timer {
        id: autoMarkRead
        interval: Math.max(1, article.markReadDelayMs)
        repeat: false
        running: page.autoMarkArmed
                 && article.markReadDelayMs >= 0
                 && page._reading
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
        running: (article.fetching || article.refreshing)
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

            //% "Article"
            PageHeader { title: qsTrId("vuo-article-title") }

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
                          //% "Read"
                          ? qsTrId("vuo-article-state-read")
                          //% "Unread"
                          : qsTrId("vuo-article-state-unread")
                    textFormat: Text.PlainText
                    font.pixelSize: Theme.fontSizeExtraSmall
                    color: article.isRead ? Theme.secondaryColor : Theme.highlightColor
                }
                Label {
                    visible: article.isStarred
                    //% "★ Favourite"
                    text: qsTrId("vuo-article-state-favourite")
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
                //% "%n image(s) are not proxied by your server and were not loaded."
                text: qsTrId("vuo-article-images-blocked", article.blockedImages)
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
            //% "This article was too large to display in full."
            text: qsTrId("vuo-article-too-large")
        }

        PullDownMenu {
            MenuItem {
                text: article.isRead
                      //% "Mark as unread"
                      ? qsTrId("vuo-article-menu-unread")
                      //% "Mark as read"
                      : qsTrId("vuo-article-menu-read")
                onClicked: {
                    page.autoMarkArmed = false
                    article.toggleRead()
                }
            }
            MenuItem {
                //% "Remove favourite"
                text: article.isStarred ? qsTrId("vuo-article-menu-unfavourite")
                                        //% "Add favourite"
                                        : qsTrId("vuo-article-menu-favourite")
                onClicked: article.toggleStarred()
            }
            MenuItem {
                //% "Open in browser"
                text: qsTrId("vuo-article-menu-browser")
                onClicked: {
                    var target = article.openInBrowser()
                    if (target.length > 0) {
                        Qt.openUrlExternally(target)
                    }
                }
            }
            MenuItem {
                //% "Fetch original content"
                text: qsTrId("vuo-article-menu-original")
                onClicked: {
                    article.fetchOriginal()
                    if (article.fetching) {
                        //% "Fetching the original article…"
                        notice.post(qsTrId("vuo-article-notice-fetching"),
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
                                 : blockKind === "media" ? media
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
                    linkColor: Theme.highlightColor
                    onLinkActivated: Qt.openUrlExternally(link)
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
                        width: Math.max(implicitWidth, Theme.paddingLarge)
                        textFormat: Text.PlainText
                        text: marker
                        color: Theme.secondaryColor
                        font.pixelSize: Theme.fontSizeSmall
                    }
                    Label {
                        id: itemText
                        width: parent.width - x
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
                        textFormat: blockKind === "table" ? Text.StyledText : Text.PlainText
                        text: styledText
                        wrapMode: Text.WrapAnywhere
                        font.family: "monospace"
                        font.pixelSize: Theme.fontSizeExtraSmall
                        color: Theme.primaryColor
                        linkColor: Theme.highlightColor
                        onLinkActivated: Qt.openUrlExternally(link)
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
                        id: placeholder

                        readonly property bool failed: !needsConsent
                                                       && picture.status === Image.Error

                        visible: needsConsent || failed
                        width: parent.width
                        height: Math.max(Theme.itemSizeLarge,
                                         offer.implicitHeight + Theme.paddingMedium * 2)
                        onClicked: {
                            if (needsConsent) {
                                article.allowImagesFrom(index)
                            } else {
                                picture.loadAgain()
                            }
                        }

                        Rectangle {
                            anchors.fill: parent
                            color: Theme.rgba(Theme.highlightBackgroundColor, 0.15)
                            radius: Theme.paddingSmall
                        }
                        Label {
                            id: offer
                            anchors.centerIn: parent
                            width: parent.width - Theme.paddingLarge * 2
                            horizontalAlignment: Text.AlignHCenter
                            wrapMode: Text.Wrap
                            textFormat: Text.PlainText
                            font.pixelSize: Theme.fontSizeExtraSmall
                            color: Theme.secondaryHighlightColor
                            text: {
                                if (!needsConsent && !placeholder.failed) {
                                    return ""
                                }
                                //% "Tap to load images from %1"
                                var load = qsTrId("vuo-article-image-tap-to-load").arg(imageHost)
                                return needsConsent
                                        ? load
                                        //% "The image could not be loaded."
                                        : qsTrId("vuo-image-failed") + "\n" + load
                            }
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

                        function loadAgain() {
                            picture.source = ""
                            picture.source = Qt.binding(function() {
                                return needsConsent ? "" : imageSource
                            })
                        }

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
                id: media

                BackgroundItem {
                    id: mediaRow
                    width: block.width
                    height: Math.max(Theme.itemSizeSmall,
                                     mediaTexts.height + Theme.paddingMedium * 2)
                    onClicked: Qt.openUrlExternally(linkTarget)

                    Image {
                        id: mediaIcon
                        x: Theme.horizontalPageMargin + quoteDepth * Theme.paddingLarge
                        anchors.verticalCenter: parent.verticalCenter
                        width: Theme.iconSizeMedium
                        height: width
                        source: "image://theme/icon-m-"
                                + (medium === "audio" ? "file-audio"
                                   : medium === "video" ? "file-video" : "attach") + "?"
                                + (mediaRow.highlighted ? Theme.highlightColor
                                                        : Theme.primaryColor)
                    }
                    Column {
                        id: mediaTexts
                        x: mediaIcon.x + mediaIcon.width + Theme.paddingMedium
                        width: parent.width - x - Theme.horizontalPageMargin
                        anchors.verticalCenter: parent.verticalCenter

                        Label {
                            width: parent.width
                            wrapMode: Text.Wrap
                            textFormat: Text.PlainText
                            font.pixelSize: Theme.fontSizeSmall
                            color: mediaRow.highlighted ? Theme.highlightColor
                                                        : Theme.primaryColor
                            text: (medium === "audio"
                                   //% "Audio on %1"
                                   ? qsTrId("vuo-article-media-audio")
                                   : medium === "video"
                                   //% "Video on %1"
                                   ? qsTrId("vuo-article-media-video")
                                   //% "File on %1"
                                   : qsTrId("vuo-article-media-file")).arg(linkSite)
                        }
                        Label {
                            visible: linkSize > 0
                            width: parent.width
                            textFormat: Text.PlainText
                            font.pixelSize: Theme.fontSizeExtraSmall
                            color: mediaRow.highlighted ? Theme.secondaryHighlightColor
                                                        : Theme.secondaryColor
                            text: linkSize > 0 ? Format.formatFileSize(linkSize) : ""
                        }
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

    FailureText { id: failure }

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
            //% "The original article was loaded."
            notice.post(qsTrId("vuo-article-notice-original-loaded"), false, "")
        } else if (page.fetchStatus === page.fetchEmpty) {
            //% "The server could not extract the original article."
            notice.post(qsTrId("vuo-article-notice-original-failed"),
                        true, "")
        } else if (page.fetchStatus === page.fetchUnchanged) {
            //% "This feed already contains the full article."
            notice.post(qsTrId("vuo-article-notice-already-full"), false, "")
        } else if (page.fetchStatus === page.fetchAuth) {
            //% "The server rejected the API key."
            notice.post(qsTrId("vuo-article-notice-key-rejected"), true, "")
        } else {
            //% "Could not fetch the original article: %1"
            notice.post(qsTrId("vuo-article-notice-fetch-error")
                            .arg(failure.of(article.fetchMessage)), true, "")
        }
        article.clearFetchStatus()
    }
}
