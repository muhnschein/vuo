import QtQuick 2.6
import Sailfish.Silica 1.0

SilicaListView {
    id: listView

    property Item hostPage: null
    property var entryModel
    property int scopeKind: 0
    property int scopeId: 0
    property bool current: true
    property bool showScopeTabs: false
    property int tabIndex: -1
    property real tabStripHeight: 0

    readonly property real yOffset: listView.contentY - listView.originY

    Component.onCompleted: {
        if (listView.showScopeTabs && listView.entryModel) {
            listView.entryModel.setScope(listView.scopeKind, listView.scopeId)
        }
        if (listView.searching) {
            listView.search("")
        }
        if (listView.searching) {
            listView.currentIndex = -1
        }
    }

    property bool _moved: false
    onMovementStarted: listView._moved = true

    onOriginYChanged: if (!listView._moved) {
        listView.contentY = listView.originY
    }
    property string scopeLabel: ""
    property string title: ""

    property bool selecting: false
    property var selectedIds: ({})
    property int selectedCount: 0

    property bool searching: false
    property string searchText: ""
    property string searchedText: ""

    function search(text) {
        if (listView.entryModel) {
            listView.searchedText = text
            listView.entryModel.setSearch(text)
        }
    }

    Timer {
        id: searchDelay
        objectName: "searchDelay"
        interval: 300
        onTriggered: listView.search(listView.searchText)
    }
    onSearchTextChanged: searchDelay.restart()

    function toggleSelected(id) {
        var next = {}
        var n = 0
        for (var k in listView.selectedIds) {
            if (Number(k) !== id) {
                next[k] = true
                n++
            }
        }
        if (listView.selectedIds[id] !== true) {
            next[id] = true
            n++
        }
        listView.selectedIds = next
        listView.selectedCount = n
    }

    function selectAll(on) {
        var next = {}
        var n = 0
        if (on && listView.entryModel) {
            for (var row = 0; row < listView.count; row++) {
                next[listView.entryModel.entryIdAt(row)] = true
                n++
            }
        }
        listView.selectedIds = next
        listView.selectedCount = n
    }

    function applyRead(read) {
        var ids = []
        for (var k in listView.selectedIds) {
            ids.push(Number(k))
        }
        if (ids.length > 0 && listView.entryModel) {
            listView.entryModel.setReadMany(ids, read)
        }
        pageStack.pop()
    }

    clip: true
    model: listView.entryModel

    onAtYEndChanged: if (listView.atYEnd && listView.entryModel
                         && listView.entryModel.hasMore) {
        listView.entryModel.loadMore()
    }

    header: Item {
        id: head

        width: listView.width
        height: searchBox.y + searchBox.height

        Item {
            id: stripSpace

            width: 1
            height: listView.tabStripHeight
        }

        PageHeader {
            id: pageTitle

            y: stripSpace.height
            width: parent.width
            visible: !listView.showScopeTabs
            height: listView.showScopeTabs ? 0 : implicitHeight
            title: listView.scopeLabel
            description: listView.selecting
                         ? qsTr("%n selected", "", listView.selectedCount)
                         : (listView.entryModel && listView.entryModel.count > 0
                            ? qsTr("%n article(s)", "", listView.entryModel.count)
                            : "")
        }

        Label {
            id: nameLabel

            y: pageTitle.y + pageTitle.height
            visible: listView.title.length > 0
            x: Theme.horizontalPageMargin
            width: parent.width - Theme.horizontalPageMargin * 2
            textFormat: Text.PlainText
            text: listView.title
            wrapMode: Text.Wrap
            maximumLineCount: 2
            elide: Text.ElideRight
            font.pixelSize: Theme.fontSizeLarge
            color: Theme.highlightColor
        }

        Loader {
            id: searchBox

            y: nameLabel.y + (listView.title.length > 0 ? nameLabel.height : 0)
            width: parent.width
            active: listView.searching

            sourceComponent: SearchField {
                id: searchField
                objectName: "searchField"

                width: parent.width
                placeholderText: qsTr("Search articles")
                inputMethodHints: Qt.ImhNoPredictiveText
                onTextChanged: listView.searchText = searchField.text
                Keys.onReturnPressed: searchField.submit()
                Keys.onEnterPressed: searchField.submit()

                property bool _focused: false

                function submit() {
                    searchDelay.stop()
                    listView.search(listView.searchText)
                    searchField.focus = false
                }

                function raiseKeyboard() {
                    if (listView.searching && !searchField._focused && listView.hostPage
                            && listView.hostPage.status === PageStatus.Active
                            && Qt.application.active) {
                        searchField._focused = true
                        searchField.forceActiveFocus()
                    }
                }

                Connections {
                    target: listView.hostPage
                    onStatusChanged: searchField.raiseKeyboard()
                }
                Connections {
                    target: Qt.application
                    onActiveChanged: searchField.raiseKeyboard()
                }
            }
        }
    }

    PullDownMenu {
        id: pulley
        objectName: "pulley"

        visible: !listView.searching

        property bool refreshPending: false

        onActiveChanged: {
            if (!pulley.active && pulley.refreshPending) {
                pulley.refreshPending = false
                listView.entryModel.requestSync()
            }
        }

        MenuItem {
            visible: listView.selecting
            text: listView.selectedCount < listView.count ? qsTr("Select all")
                                                          : qsTr("Deselect all")
            onClicked: listView.selectAll(listView.selectedCount < listView.count)
        }
        MenuItem {
            visible: listView.selecting && listView.selectedCount > 0
            text: qsTr("Mark as unread")
            onClicked: listView.applyRead(false)
        }
        MenuItem {
            visible: listView.selecting && listView.selectedCount > 0
            text: qsTr("Mark as read")
            onClicked: listView.applyRead(true)
        }

        MenuItem {
            visible: !listView.selecting && !listView.searching
            text: qsTr("Settings")
            onClicked: pageStack.push(Qt.resolvedUrl("../pages/SettingsPage.qml"))
        }
        MenuItem {
            visible: !listView.selecting && !listView.searching
            text: qsTr("Feeds")
            onClicked: pageStack.push(Qt.resolvedUrl("../pages/FeedListPage.qml"),
                                      { model: listView.hostPage ? listView.hostPage.feedModel : null,
                                        entryModel: listView.hostPage ? listView.hostPage.browseModel : null,
                                        noticeModel: listView.hostPage ? listView.hostPage.noticeModel : null })
        }
        MenuItem {
            visible: !listView.selecting && !listView.searching && listView.count > 0
            text: qsTr("Select articles")
            onClicked: pageStack.push(Qt.resolvedUrl("../pages/EntryListPage.qml"), {
                model: listView.entryModel,
                feedModel: listView.hostPage ? listView.hostPage.feedModel : null,
                noticeModel: listView.hostPage ? listView.hostPage.noticeModel : null,
                scopeKind: listView.scopeKind,
                scopeId: listView.scopeId,
                scopeLabel: qsTr("Select articles"),
                selecting: true
            })
        }
        MenuItem {
            text: qsTr("Mark all as read")
            visible: !listView.selecting && !listView.searching
                     && listView.scopeKind !== 2
            onClicked: {
                var kind = listView.scopeKind
                var id = listView.scopeId
                var model = listView.entryModel
                remorse.execute(qsTr("Marking all as read"), function() {
                    model.markAllReadIn(kind, id)
                })
            }
        }
        MenuItem {
            visible: !listView.selecting && !listView.searching
                     && listView.showScopeTabs
            text: qsTr("Search", "menu item")
            onClicked: pageStack.push(Qt.resolvedUrl("../pages/EntryListPage.qml"), {
                model: listView.hostPage ? listView.hostPage.searchModel : null,
                searchModel: listView.hostPage ? listView.hostPage.searchModel : null,
                browseModel: listView.hostPage ? listView.hostPage.browseModel : null,
                feedModel: listView.hostPage ? listView.hostPage.feedModel : null,
                noticeModel: listView.hostPage ? listView.hostPage.noticeModel : null,
                scopeKind: 5,
                scopeLabel: qsTr("Search", "page title"),
                searching: true
            })
        }
        MenuItem {
            visible: !listView.selecting && !listView.searching
            text: qsTr("Refresh")
            onClicked: pulley.refreshPending = true
        }
    }

    RemorsePopup { id: remorse }

    BusyIndicator {
        objectName: "busy"
        anchors.centerIn: parent
        size: BusyIndicatorSize.Large
        running: listView.entryModel
                 ? (listView.entryModel.syncing || listView.entryModel.searchBusy)
                 : false
    }

    ViewPlaceholder {
        objectName: "placeholder"
        enabled: listView.entryModel
                 ? (listView.entryModel.ready
                    && listView.entryModel.count === 0
                    && !listView.entryModel.syncing
                    && !listView.entryModel.searchBusy)
                 : false
        text: listView.searching
              ? (listView.searchedText.trim().length === 0
                 || (listView.entryModel && listView.entryModel.count > 0)
                 ? "" : qsTr("No articles found"))
              : (listView.scopeKind === 1 ? qsTr("No favourites")
                                          : qsTr("Nothing to read"))
        hintText: listView.searching
                  ? qsTr("Vuo searches the title and text of every article on this device, and the names of your feeds.")
                  : (listView.scopeKind === 1
                     ? qsTr("Articles you add to favourites appear here")
                     : qsTr("Pull down to refresh"))
    }

    section.property: listView.searching ? "matchKind" : ""
    section.delegate: SectionHeader {
        objectName: "sectionHeader"
        text: listView.sectionTitle(section)
    }

    function groupTotal(kind) {
        if (!listView.entryModel) {
            return 0
        }
        if (kind === "title") {
            return listView.entryModel.titleMatches
        }
        return kind === "feed" ? listView.entryModel.feedMatches
                               : listView.entryModel.textMatches
    }

    function groupShown(kind) {
        if (!listView.entryModel) {
            return 0
        }
        if (kind === "title") {
            return listView.entryModel.titleShown
        }
        return kind === "feed" ? listView.entryModel.feedShown
                               : listView.entryModel.textShown
    }

    function groupNextLoad(kind) {
        if (!listView.entryModel) {
            return 0
        }
        if (kind === "title") {
            return listView.entryModel.titleNextLoad
        }
        return kind === "feed" ? listView.entryModel.feedNextLoad
                               : listView.entryModel.textNextLoad
    }

    function loadMoreText(kind) {
        var next = listView.groupNextLoad(kind)
        if (next <= 0) {
            return qsTr("Load all results")
        }
        var left = listView.groupTotal(kind) - listView.groupShown(kind)
        return qsTr("Load %n more", "", Math.min(next, left))
    }

    function sectionTitle(kind) {
        var total = listView.groupTotal(kind)
        var shown = listView.groupShown(kind)
        if (shown < total) {
            if (kind === "title") {
                return qsTr("In titles (%1 of %2)").arg(shown).arg(total)
            }
            if (kind === "feed") {
                return qsTr("Feeds (%1 of %2)").arg(shown).arg(total)
            }
            return qsTr("In article text (%1 of %2)").arg(shown).arg(total)
        }
        if (kind === "title") {
            return qsTr("In titles (%1)").arg(total)
        }
        if (kind === "feed") {
            return qsTr("Feeds (%1)").arg(total)
        }
        return qsTr("In article text (%1)").arg(total)
    }

    function openFeed(feedId, name) {
        var host = listView.hostPage
        pageStack.push(Qt.resolvedUrl("../pages/EntryListPage.qml"), {
            model: host ? host.browseModel : null,
            browseModel: host ? host.browseModel : null,
            feedModel: host ? host.feedModel : null,
            noticeModel: host ? host.noticeModel : null,
            scopeLabel: qsTr("Feed"),
            title: name,
            scopeKind: 3,
            scopeId: feedId
        })
    }

    function marked(styled) {
        return styled.replace(/<b>/g, "<b><font color=\"" + Theme.highlightColor + "\">")
                     .replace(/<\/b>/g, "</font></b>")
    }

    function escaped(text) {
        return text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;")
    }

    FontMetrics {
        id: detailMetrics
        font.pixelSize: Theme.fontSizeExtraSmall
    }

    FontMetrics {
        id: titleMetrics
        font.pixelSize: Theme.fontSizeMedium
    }

    delegate: Item {
        id: row

        width: listView.width
        height: item.height + moreButton.height

        readonly property bool isFeed: listView.searching && matchKind === "feed"

        readonly property bool lastInGroup: listView.searching
                                            && row.ListView.nextSection !== row.ListView.section

        readonly property bool unreadShown: row.isFeed && unreadCount > 0

        readonly property bool moreShown: row.lastInGroup
                                          && listView.groupShown(matchKind)
                                             < listView.groupTotal(matchKind)

        ListItem {
            id: item
            objectName: "listItem"
            width: parent.width
            contentHeight: column.height + Theme.paddingMedium * 2
            showMenuOnPressAndHold: !listView.selecting && !row.isFeed

            readonly property bool selected: listView.selecting
                                             && listView.selectedIds[entryId] === true

            Rectangle {
                anchors.fill: parent
                visible: item.selected
                color: Theme.rgba(Theme.highlightBackgroundColor, Theme.highlightBackgroundOpacity)
            }

            readonly property real gutter: Theme.fontSizeMedium + Theme.paddingMedium

            Row {
                id: column

                x: Theme.horizontalPageMargin
                y: Theme.paddingMedium
                width: parent.width - Theme.horizontalPageMargin * 2
                spacing: 0
                opacity: unread ? 1.0 : Theme.opacityLow

                Item {
                    id: iconGutter

                    width: item.gutter
                    height: 1

                    Image {
                        y: Math.round((titleMetrics.height - height) / 2)
                        width: Theme.fontSizeMedium
                        height: Theme.fontSizeMedium
                        sourceSize.width: Theme.fontSizeMedium
                        sourceSize.height: Theme.fontSizeMedium
                        fillMode: Image.PreserveAspectFit
                        source: feedIcon
                        asynchronous: true
                        visible: feedIcon.length > 0 && status === Image.Ready
                    }
                }

                Column {
                    width: parent.width - item.gutter
                    spacing: Theme.paddingSmall

                    Label {
                        id: titleLabel
                        objectName: "titleLabel"

                        width: parent.width
                               - (feedUnread.item && row.unreadShown
                                  ? feedUnread.width + Theme.paddingMedium : 0)
                        textFormat: listView.searching ? Text.StyledText : Text.PlainText
                        text: listView.searching ? listView.marked(titleStyled) : title
                        wrapMode: Text.Wrap
                        maximumLineCount: 3
                        elide: Text.ElideRight
                        font.pixelSize: Theme.fontSizeMedium
                        color: unread ? Theme.primaryColor : Theme.secondaryColor
                    }

                    Label {
                        id: detailLabel
                        objectName: "detailLabel"

                        width: parent.width
                        visible: !row.isFeed
                        textFormat: listView.searching ? Text.StyledText : Text.PlainText
                        font.pixelSize: Theme.fontSizeExtraSmall
                        color: item.highlighted ? Theme.secondaryHighlightColor
                                                : Theme.secondaryColor
                        truncationMode: TruncationMode.Fade

                        function build() {
                            var date = published > 0 ? new Date(published * 1000) : null
                            var age = date ? Format.formatDate(date, Formatter.DurationElapsed) : ""
                            var shortAge = date ? Format.formatDate(date, Formatter.DurationElapsedShort)
                                                : ""
                            var readLong = readingTime > 0 ? qsTr("%n min read", "", readingTime) : ""
                            var readShort = readingTime > 0 ? qsTr("%n min", "", readingTime) : ""

                            var rungs = [
                                [age, readLong],
                                [age, readShort],
                                [shortAge, readShort],
                                [shortAge, ""]
                            ]

                            var minimumName = 14

                            for (var i = 0; i < rungs.length; ++i) {
                                var fitted = detailLabel.fitName(feedName, rungs[i], minimumName)
                                if (fitted !== null) {
                                    return fitted
                                }
                            }
                            return detailLabel.join([feedName.substring(0, minimumName),
                                                     shortAge, ""])
                        }

                        function fitName(name, rung, minimum) {
                            var candidate = detailLabel.join([name, rung[0], rung[1]])
                            if (detailMetrics.advanceWidth(candidate) <= detailLabel.width) {
                                return candidate
                            }
                            var trimmed = name
                            while (trimmed.length > minimum) {
                                trimmed = trimmed.substring(0, trimmed.length - 1)
                                candidate = detailLabel.join(
                                    [trimmed + "\u2026", rung[0], rung[1]])
                                if (detailMetrics.advanceWidth(candidate) <= detailLabel.width) {
                                    return candidate
                                }
                            }
                            return null
                        }

                        function join(parts) {
                            var kept = []
                            for (var i = 0; i < parts.length; ++i) {
                                if (parts[i] && parts[i].length > 0) {
                                    kept.push(parts[i])
                                }
                            }
                            if (starred) {
                                kept.push("\u2605")
                            }
                            return kept.join("  \u00b7  ")
                        }

                        function styled(line) {
                            if (feedName.length > 0 && line.indexOf(feedName) === 0) {
                                return listView.marked(feedNameStyled)
                                       + listView.escaped(line.substring(feedName.length))
                            }
                            return listView.escaped(line)
                        }

                        text: detailLabel.width <= 0 ? ""
                              : (listView.searching ? detailLabel.styled(detailLabel.build())
                                                    : detailLabel.build())
                    }

                    Loader {
                        width: parent.width
                        active: listView.searching

                        sourceComponent: Label {
                            objectName: "excerptLabel"
                            visible: excerpt.length > 0
                            height: excerpt.length > 0 ? implicitHeight : 0
                            textFormat: Text.StyledText
                            text: listView.marked(excerpt)
                            wrapMode: Text.Wrap
                            maximumLineCount: 3
                            elide: Text.ElideRight
                            font.pixelSize: Theme.fontSizeExtraSmall
                            color: item.highlighted ? Theme.secondaryHighlightColor
                                                    : Theme.secondaryColor
                        }
                    }
                }
            }

            Loader {
                id: feedUnread

                active: listView.searching
                anchors.right: parent.right
                anchors.rightMargin: Theme.horizontalPageMargin
                y: column.y + Math.round((titleMetrics.height - height) / 2)

                sourceComponent: Label {
                    objectName: "feedUnread"

                    visible: row.unreadShown
                    text: row.unreadShown ? unreadCount : ""
                    color: Theme.highlightColor
                    font.pixelSize: Theme.fontSizeSmall
                }
            }

            onClicked: {
                if (row.isFeed) {
                    listView.openFeed(feedId, title)
                } else if (listView.selecting) {
                    listView.toggleSelected(entryId)
                } else {
                    pageStack.push(Qt.resolvedUrl("../pages/ArticlePage.qml"), {
                        entryId: entryId,
                        entryTitle: title
                    })
                }
            }

            menu: Component {
                ContextMenu {
                    MenuItem {
                        text: unread ? qsTr("Mark as read") : qsTr("Mark as unread")
                        onClicked: listView.entryModel.setRead(index, unread)
                    }
                    MenuItem {
                        text: starred ? qsTr("Remove favourite") : qsTr("Add favourite")
                        onClicked: listView.entryModel.setStarred(index, !starred)
                    }
                    MenuItem {
                        text: qsTr("Open in browser")
                        visible: url.length > 0
                        onClicked: Qt.openUrlExternally(url)
                    }
                }
            }
        }

        Loader {
            id: moreButton

            y: item.height
            width: parent.width
            active: listView.searching

            sourceComponent: BackgroundItem {
                id: more
                objectName: "loadMore"

                visible: row.moreShown
                height: row.moreShown ? Theme.itemSizeSmall : 0

                Label {
                    objectName: "loadMoreLabel"
                    anchors.centerIn: parent
                    text: listView.loadMoreText(matchKind)
                    color: more.highlighted ? Theme.highlightColor : Theme.primaryColor
                }

                onClicked: listView.entryModel.loadMoreIn(matchKind)
            }
        }
    }

    VerticalScrollDecorator {}
}