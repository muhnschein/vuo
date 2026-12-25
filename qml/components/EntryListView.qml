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
            listView.applyFilter()
        }
        if (listView.searching) {
            listView.currentIndex = -1
        }
    }

    Component.onDestruction: {
        if (listView.searching && listView.entryModel) {
            listView.entryModel.setSearch("")
            listView.entryModel.setSearchFilter(0, false, false, 0)
        }
    }

    property bool _moved: false
    onMovementStarted: listView._moved = true

    onOriginYChanged: if (!listView._moved) {
        listView.contentY = listView.originY
    }
    property string scopeLabel: ""
    property string title: ""

    property bool appActive: Qt.application.active
    property int timesOpened: 0
    onAppActiveChanged: if (listView.appActive) {
        listView.timesOpened++
    }

    property bool selecting: false
    property var selectedIds: ({})
    property int selectedCount: 0

    property bool searching: false
    property string searchText: ""
    property string searchedText: ""

    property int originFeedId: 0
    property string originFeedName: ""
    property int offeredFeedId: listView.originFeedId
    property string offeredFeedName: listView.originFeedName
    property int searchFeedId: listView.originFeedId
    property bool searchUnread: false
    property bool searchFavourite: false
    property string searchDate: "any"
    readonly property bool filtered: listView.searchFeedId !== 0 || listView.searchUnread
                                     || listView.searchFavourite
                                     || listView.searchDate !== "any"
    readonly property var dateChoices: [
        //% "Any time"
        { value: "any", label: qsTrId("vuo-search-date-menu-any") },
        //% "Today"
        { value: "today", label: qsTrId("vuo-search-date-menu-today") },
        //% "Past week"
        { value: "week", label: qsTrId("vuo-search-date-menu-week") },
        //% "Past month"
        { value: "month", label: qsTrId("vuo-search-date-menu-month") },
        //% "This year"
        { value: "year", label: qsTrId("vuo-search-date-menu-year") }
    ]

    function dateLabel(value) {
        for (var i = 0; i < listView.dateChoices.length; i++) {
            if (listView.dateChoices[i].value === value) {
                return listView.dateChoices[i].label
            }
        }
        return ""
    }

    function searchSince(preset, now) {
        var day = 24 * 60 * 60 * 1000
        var from
        if (preset === "today") {
            from = new Date(now.getFullYear(), now.getMonth(), now.getDate())
        } else if (preset === "week") {
            from = new Date(now.getTime() - 7 * day)
        } else if (preset === "month") {
            from = new Date(now.getTime() - 30 * day)
        } else if (preset === "year") {
            from = new Date(now.getFullYear(), 0, 1)
        } else {
            return 0
        }
        return Math.floor(from.getTime() / 1000)
    }

    function applyFilter() {
        if (listView.searching && listView.entryModel) {
            listView.entryModel.setSearchFilter(
                        listView.searchFeedId, listView.searchUnread,
                        listView.searchFavourite,
                        listView.searchSince(listView.searchDate, new Date()))
        }
    }

    function searchInFeed(feedId, name) {
        listView.offeredFeedId = feedId
        listView.offeredFeedName = name
        listView.searchFeedId = feedId
    }

    function chooseFeed() {
        var picker = pageStack.push(Qt.resolvedUrl("../pages/FeedPickerPage.qml"), {
            model: listView.hostPage ? listView.hostPage.feedModel : null
        })
        picker.picked.connect(listView.searchInFeed)
    }

    onSearchFeedIdChanged: listView.applyFilter()
    onSearchUnreadChanged: listView.applyFilter()
    onSearchFavouriteChanged: listView.applyFilter()
    onSearchDateChanged: listView.applyFilter()

    function search(text) {
        if (listView.entryModel) {
            listView.searchedText = text
            listView.entryModel.setSearch(text)
        }
    }

    function searchNow() {
        searchDelay.stop()
        listView.search(listView.searchText)
    }

    property Item headingHost: null
    readonly property Item searchHeading: headingBox.item
    readonly property real headingHeight: listView.headingHost && headingBox.item
                                          ? headingBox.item.height : 0

    Loader {
        id: headingBox

        parent: listView.headingHost
        width: parent ? parent.width : 0
        active: listView.searching

        sourceComponent: SilicaFlickable {
            id: heading

            readonly property bool wide: listView.hostPage ? listView.hostPage.isLandscape : false

            width: parent ? parent.width : 0
            height: filters.y + filters.height
            contentWidth: width
            contentHeight: height

            PageHeader {
                id: pageTitle

                objectName: "searchTitle"
                width: heading.width
                visible: !heading.wide
                height: heading.wide ? 0 : implicitHeight
                title: listView.scopeLabel
                description: listView.entryModel && listView.entryModel.total > 0
                             //% "%n article(s)"
                             ? qsTrId("vuo-list-header-count", listView.entryModel.total)
                             : "\u00a0"
            }

            SearchField {
                id: searchField
                objectName: "searchField"

                y: pageTitle.height
                width: heading.wide ? heading.width - pillStrip.width : heading.width
                //% "Search articles"
                placeholderText: qsTrId("vuo-search-placeholder")
                inputMethodHints: Qt.ImhNoPredictiveText
                onTextChanged: listView.searchText = searchField.text
                Keys.onReturnPressed: searchField.submit()
                Keys.onEnterPressed: searchField.submit()

                property bool _focused: false

                function submit() {
                    listView.searchNow()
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

            Item {
                id: filters

                readonly property Item openMenu: feedMenu.active ? feedMenu
                                                 : dateMenu.active ? dateMenu : null

                function show(menu) {
                    if (filters.openMenu && filters.openMenu !== menu) {
                        filters.openMenu.close()
                    }
                    if (!menu.active) {
                        menu.open(filters)
                    }
                }

                function toggle(menu) {
                    var wasOpen = filters.openMenu
                    if (wasOpen) {
                        wasOpen.close()
                    }
                    if (wasOpen !== menu) {
                        menu.open(filters)
                    }
                }

                readonly property real stripRoom: heading.wide ? heading.width * 0.68 : heading.width

                y: heading.wide ? searchField.y : searchField.y + searchField.height
                width: heading.width
                height: (heading.wide ? searchField.height : pillStrip.height)
                        + feedMenu.height + dateMenu.height

                Flickable {
                    id: pillStrip

                    objectName: "filterPills"
                    x: heading.wide ? heading.width - pillStrip.width : 0
                    y: heading.wide ? (searchField.height - pills.height) / 2 : 0
                    width: heading.wide ? Math.min(pillStrip.contentWidth, filters.stripRoom)
                                        : filters.stripRoom
                    height: pills.height + Theme.paddingMedium
                    contentWidth: pills.x + pills.width + Theme.horizontalPageMargin
                    flickableDirection: Flickable.HorizontalFlick
                    onContentWidthChanged: pillStrip.contentX = Math.max(
                                               0, Math.min(pillStrip.contentX,
                                                           pillStrip.contentWidth - pillStrip.width))
                    boundsBehavior: Flickable.StopAtBounds
                    clip: true

                    Row {
                        id: pills

                        x: heading.wide ? Theme.paddingMedium : Theme.horizontalPageMargin
                        spacing: Theme.paddingMedium

                        FilterPill {
                            objectName: "feedPill"
                            maxLabelWidth: listView.searchFeedId === 0
                                           ? Infinity
                                           : Math.max(
                                                 Theme.itemSizeSmall,
                                                 filters.stripRoom - 2 * Theme.horizontalPageMargin
                                                 - unreadPill.width - favouritePill.width
                                                 - datePill.width - 3 * pills.spacing
                                                 - 2 * Theme.paddingLarge)
                            text: listView.searchFeedId !== 0 ? listView.offeredFeedName
                                                              //% "Feed"
                                                              : qsTrId("vuo-search-pill-feed")
                            checked: listView.searchFeedId !== 0
                            open: feedMenu.active
                            onClicked: filters.toggle(feedMenu)
                            onPressAndHold: filters.show(feedMenu)
                            onTextChanged: pillStrip.contentX = 0
                        }
                        FilterPill {
                            id: unreadPill

                            objectName: "unreadPill"
                            //% "Unread"
                            text: qsTrId("vuo-search-pill-unread")
                            checked: listView.searchUnread
                            onClicked: listView.searchUnread = !listView.searchUnread
                        }
                        FilterPill {
                            id: favouritePill

                            objectName: "favouritePill"
                            //% "Favourite"
                            text: qsTrId("vuo-search-pill-favourite")
                            checked: listView.searchFavourite
                            onClicked: listView.searchFavourite = !listView.searchFavourite
                        }
                        FilterPill {
                            id: datePill

                            objectName: "datePill"
                            text: listView.searchDate !== "any"
                                  //% "Date"
                                  ? listView.dateLabel(listView.searchDate) : qsTrId("vuo-search-pill-date")
                            checked: listView.searchDate !== "any"
                            open: dateMenu.active
                            onClicked: filters.toggle(dateMenu)
                            onPressAndHold: filters.show(dateMenu)
                        }
                    }
                }

                ContextMenu {
                    id: feedMenu

                    objectName: "feedMenu"

                    MenuItem {
                        objectName: "allFeeds"
                        readonly property bool current: listView.searchFeedId === 0

                        //% "All feeds"
                        text: qsTrId("vuo-search-feed-menu-all")
                        color: current || down ? Theme.highlightColor : Theme.primaryColor
                        onClicked: listView.searchFeedId = 0
                    }
                    MenuItem {
                        objectName: "offeredFeed"
                        visible: listView.offeredFeedId !== 0
                        readonly property bool current: listView.searchFeedId !== 0

                        text: listView.offeredFeedName
                        color: current || down ? Theme.highlightColor : Theme.primaryColor
                        onClicked: listView.searchFeedId = listView.offeredFeedId
                    }
                    MenuItem {
                        objectName: "chooseFeed"
                        //% "Choose a feed…"
                        text: qsTrId("vuo-search-feed-menu-choose")
                        onClicked: listView.chooseFeed()
                    }
                }

                ContextMenu {
                    id: dateMenu

                    objectName: "dateMenu"

                    Repeater {
                        model: listView.dateChoices

                        MenuItem {
                            objectName: "dateChoice"
                            readonly property bool current: modelData.value === listView.searchDate

                            text: modelData.label
                            color: current || down ? Theme.highlightColor : Theme.primaryColor
                            onClicked: listView.searchDate = modelData.value
                        }
                    }
                }
            }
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
            var ids = listView.entryModel.allIds()
            for (var i = 0; i < ids.length; i++) {
                next[ids[i]] = true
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
        height: nameLabel.y + (listView.title.length > 0 ? nameLabel.height : 0)

        Item {
            id: stripSpace

            width: 1
            height: listView.tabStripHeight
        }

        PageHeader {
            id: pageTitle

            objectName: "listTitle"
            y: stripSpace.height
            width: parent.width
            visible: !listView.showScopeTabs && !listView.searching
            height: listView.showScopeTabs || listView.searching ? 0 : implicitHeight
            title: listView.scopeLabel
            description: listView.selecting
                         //% "%n selected"
                         ? qsTrId("vuo-list-header-selected", listView.selectedCount)
                         : (!listView.showScopeTabs && !listView.searching
                            && listView.entryModel && listView.entryModel.total > 0
                            //% "%n article(s)"
                            ? qsTrId("vuo-list-header-count", listView.entryModel.total) : "")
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
    }

    PullDownMenu {
        id: pulley
        objectName: "pulley"

        visible: !listView.searching

        property bool refreshPending: false

        readonly property bool allSelected: listView.selecting && !!listView.entryModel
                                            && listView.selectedCount >= listView.entryModel.total

        onActiveChanged: {
            if (!pulley.active && pulley.refreshPending) {
                pulley.refreshPending = false
                listView.entryModel.requestSync()
            }
        }

        MenuItem {
            visible: listView.selecting
            //% "Select all"
            text: !pulley.allSelected ? qsTrId("vuo-list-menu-select-all")
                                      //% "Deselect all"
                                      : qsTrId("vuo-list-menu-deselect-all")
            onClicked: listView.selectAll(!pulley.allSelected)
        }
        MenuItem {
            visible: listView.selecting && listView.selectedCount > 0
            //% "Mark as unread"
            text: qsTrId("vuo-list-menu-selected-unread")
            onClicked: listView.applyRead(false)
        }
        MenuItem {
            visible: listView.selecting && listView.selectedCount > 0
            //% "Mark as read"
            text: qsTrId("vuo-list-menu-selected-read")
            onClicked: listView.applyRead(true)
        }

        MenuItem {
            visible: !listView.selecting && !listView.searching
            //% "Settings"
            text: qsTrId("vuo-list-menu-settings")
            onClicked: pageStack.push(Qt.resolvedUrl("../pages/SettingsPage.qml"))
        }
        MenuItem {
            visible: !listView.selecting && !listView.searching
            //% "Feeds"
            text: qsTrId("vuo-list-menu-feeds")
            onClicked: pageStack.push(Qt.resolvedUrl("../pages/FeedListPage.qml"),
                                      { model: listView.hostPage ? listView.hostPage.feedModel : null,
                                        searchModel: listView.hostPage ? listView.hostPage.searchModel : null,
                                        entryModel: listView.hostPage ? listView.hostPage.browseModel : null,
                                        noticeModel: listView.hostPage ? listView.hostPage.noticeModel : null })
        }
        MenuItem {
            visible: !listView.selecting && !listView.searching && listView.count > 0
            //% "Select articles"
            text: qsTrId("vuo-list-menu-select")
            onClicked: pageStack.push(Qt.resolvedUrl("../pages/EntryListPage.qml"), {
                model: listView.entryModel,
                feedModel: listView.hostPage ? listView.hostPage.feedModel : null,
                noticeModel: listView.hostPage ? listView.hostPage.noticeModel : null,
                scopeKind: listView.scopeKind,
                scopeId: listView.scopeId,
                //% "Select articles"
                scopeLabel: qsTrId("vuo-list-select-title"),
                selecting: true
            })
        }
        MenuItem {
            //% "Mark all as read"
            text: qsTrId("vuo-list-menu-all-read")
            visible: !listView.selecting && !listView.searching
                     && listView.scopeKind !== 2
            onClicked: {
                var kind = listView.scopeKind
                var id = listView.scopeId
                var model = listView.entryModel
                //% "Marking all as read"
                remorse.execute(qsTrId("vuo-list-remorse-all-read"), function() {
                    model.markAllReadIn(kind, id)
                })
            }
        }
        MenuItem {
            visible: !listView.selecting && !listView.searching
                     && (listView.showScopeTabs || listView.scopeKind === 3)
                     && listView.hostPage && listView.hostPage.searchModel
            //% "Search"
            text: qsTrId("vuo-list-menu-search")
            onClicked: pageStack.push(Qt.resolvedUrl("../pages/EntryListPage.qml"), {
                model: listView.hostPage ? listView.hostPage.searchModel : null,
                searchModel: listView.hostPage ? listView.hostPage.searchModel : null,
                browseModel: listView.hostPage ? listView.hostPage.browseModel : null,
                feedModel: listView.hostPage ? listView.hostPage.feedModel : null,
                noticeModel: listView.hostPage ? listView.hostPage.noticeModel : null,
                scopeKind: 5,
                //% "Search"
                scopeLabel: qsTrId("vuo-search-title"),
                searchFeedId: listView.scopeKind === 3 ? listView.scopeId : 0,
                searchFeedName: listView.scopeKind === 3 ? listView.title : "",
                searching: true
            })
        }
        MenuItem {
            visible: !listView.selecting && !listView.searching
            //% "Refresh"
            text: qsTrId("vuo-list-menu-refresh")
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
        verticalOffset: listView.placeholderDrop(
                            !listView.hostPage || listView.hostPage.isPortrait ? Screen.height : Screen.width,
                            height,
                            listView.headerItem ? listView.headerItem.height : 0,
                            listView.headingHeight)
        enabled: listView.entryModel
                 ? (listView.entryModel.ready
                    && listView.entryModel.count === 0
                    && !listView.entryModel.syncing
                    && !listView.entryModel.searchBusy)
                 : false
        text: listView.searching
              ? (listView.searchedText.trim().length === 0
                 || (listView.entryModel && listView.entryModel.count > 0)
                 //% "No articles found"
                 ? "" : qsTrId("vuo-search-empty"))
              //% "No favourites"
              : (listView.scopeKind === 1 ? qsTrId("vuo-list-empty-favourites")
                                          //% "Nothing to read"
                                          : qsTrId("vuo-list-empty-unread"))
        hintText: listView.searching
                  ? (listView.filtered && listView.searchedText.trim().length > 0
                     //% "Remove a filter to search more articles."
                     ? qsTrId("vuo-search-empty-filtered-hint")
                     //% "Vuo searches the title and text of every article on this device, and the names of your feeds."
                     : qsTrId("vuo-search-empty-hint"))
                  : (listView.scopeKind === 1
                     //% "Articles you add to favourites appear here"
                     ? qsTrId("vuo-list-empty-favourites-hint")
                     //% "Pull down to refresh"
                     : qsTrId("vuo-list-empty-hint"))
    }

    section.property: listView.searching ? "matchKind" : ""
    section.delegate: SectionHeader {
        objectName: "sectionHeader"
        text: listView.sectionTitle(section)
    }

    function placeholderDrop(windowHeight, ownHeight, headerBottom, headingHeight) {
        return Math.max(-headingHeight, headerBottom + Theme.paddingLarge
                        - (windowHeight / 3 - ownHeight / 2))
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
            //% "Load all results"
            return qsTrId("vuo-search-load-all")
        }
        var left = listView.groupTotal(kind) - listView.groupShown(kind)
        //% "Load %n more"
        return qsTrId("vuo-search-load-more", Math.min(next, left))
    }

    function sectionTitle(kind) {
        var total = listView.groupTotal(kind)
        var shown = listView.groupShown(kind)
        if (shown < total) {
            if (kind === "title") {
                //% "In titles (%1 of %2)"
                return qsTrId("vuo-search-section-titles-some").arg(shown).arg(total)
            }
            if (kind === "feed") {
                //% "Feeds (%1 of %2)"
                return qsTrId("vuo-search-section-feeds-some").arg(shown).arg(total)
            }
            //% "In article text (%1 of %2)"
            return qsTrId("vuo-search-section-text-some").arg(shown).arg(total)
        }
        if (kind === "title") {
            //% "In titles (%1)"
            return qsTrId("vuo-search-section-titles").arg(total)
        }
        if (kind === "feed") {
            //% "Feeds (%1)"
            return qsTrId("vuo-search-section-feeds").arg(total)
        }
        //% "In article text (%1)"
        return qsTrId("vuo-search-section-text").arg(total)
    }

    function openFeed(feedId, name) {
        var host = listView.hostPage
        pageStack.push(Qt.resolvedUrl("../pages/EntryListPage.qml"), {
            model: host ? host.browseModel : null,
            browseModel: host ? host.browseModel : null,
            feedModel: host ? host.feedModel : null,
            noticeModel: host ? host.noticeModel : null,
            //% "Feed"
            scopeLabel: qsTrId("vuo-feed-title"),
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

                        function build(timesOpened) {
                            var date = published > 0 ? new Date(published * 1000) : null
                            var age = date ? Format.formatDate(date, Formatter.DurationElapsed) : ""
                            var shortAge = date ? Format.formatDate(date, Formatter.DurationElapsedShort)
                                                : ""
                            //% "%n min read"
                            var readLong = readingTime > 0 ? qsTrId("vuo-list-row-read-time", readingTime) : ""
                            //% "%n min"
                            var readShort = readingTime > 0 ? qsTrId("vuo-list-row-read-time-short", readingTime) : ""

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
                              : (listView.searching
                                 ? detailLabel.styled(detailLabel.build(listView.timesOpened))
                                 : detailLabel.build(listView.timesOpened))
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
                        text: unread
                              //% "Mark as read"
                              ? qsTrId("vuo-list-row-menu-read")
                              //% "Mark as unread"
                              : qsTrId("vuo-list-row-menu-unread")
                        onClicked: listView.entryModel.setRead(index, unread)
                    }
                    MenuItem {
                        text: starred
                              //% "Remove favourite"
                              ? qsTrId("vuo-list-row-menu-unfavourite")
                              //% "Add favourite"
                              : qsTrId("vuo-list-row-menu-favourite")
                        onClicked: listView.entryModel.setStarred(index, !starred)
                    }
                    MenuItem {
                        //% "Open in browser"
                        text: qsTrId("vuo-list-row-menu-browser")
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