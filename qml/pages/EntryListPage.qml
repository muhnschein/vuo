import QtQuick 2.6
import Sailfish.Silica 1.0
import "../components"

Page {
    id: page

    property var model
    property var feedModel
    //% "Unread"
    property string scopeLabel: qsTrId("vuo-tab-unread")
    property string title: ""
    property int scopeKind: 0
    property int scopeId: 0

    property var scopeTabKinds: [0, 1, 2]
    property bool selecting: false

    property bool showScopeTabs: !page.selecting
                                 && page.scopeTabKinds.indexOf(page.scopeKind) >= 0

    property var scopeModels: []

    property var browseModel: null

    property var searchModel: null

    property bool searching: false
    property int searchFeedId: 0
    property string searchFeedName: ""

    property var noticeModel: page.currentModel

    Component.onCompleted: page.applyScope()

    onStatusChanged: if (status === PageStatus.Activating) page.applyScope()

    function applyScope() {
        if (page.model && !page.showScopeTabs && !page.selecting) {
            page.model.setScope(page.scopeKind, page.scopeId)
        }
    }

    function selectTab(index) {
        if (index === pager.currentIndex) {
            if (pager.currentItem) {
                pager.currentItem.scrollToTop()
            }
            return
        }
        pager.moveTo(index)
    }

    property real yOffset: pager.currentItem ? pager.currentItem.yOffset : 0

    property var currentModel: page.showScopeTabs
                               ? (page.scopeModels[pager.currentIndex] || null)
                               : page.model

    allowedOrientations: Orientation.All

    readonly property real stripBand: page.showScopeTabs ? scopeTabs.height : 0
    readonly property real headingBand: pager.currentItem ? pager.currentItem.headingHeight : 0

    ScopeTabBar {
        id: scopeTabs

        anchors { left: parent.left; right: parent.right }
        y: Math.max(0, -page.yOffset)
        visible: page.showScopeTabs
        height: page.showScopeTabs ? scopeTabs.implicitHeight : 0
        z: page.yOffset < 0 ? -1 : 1

        hostPage: page
        titles: [
            //% "Unread"
            qsTrId("vuo-tab-unread"),
            //% "Favourites"
            qsTrId("vuo-tab-favourites"),
            //% "All"
            qsTrId("vuo-tab-all")
        ]
        currentIndex: pager.currentIndex
        onTabClicked: page.selectTab(index)
    }

    Item {
        id: headingSlot

        objectName: "headingHost"
        width: page.width
        height: page.headingBand
    }

    Item {
        id: viewport

        objectName: "viewport"
        x: 0
        width: page.width
        y: page.stripBand + page.headingBand
        height: page.height - page.stripBand - page.headingBand
        clip: page.yOffset > 0

        PagedView {
            id: pager

            x: 0
            y: -page.stripBand
            width: viewport.width
            height: page.height - page.headingBand

        model: page.showScopeTabs ? page.scopeTabKinds.length : 1
        interactive: page.showScopeTabs
        cacheSize: page.showScopeTabs ? page.scopeTabKinds.length : 1

        Component.onCompleted: {
            var index = page.scopeTabKinds.indexOf(page.scopeKind)
            if (page.showScopeTabs && index > 0) {
                pager.currentIndex = index
            }
        }

        onCurrentIndexChanged: {
            if (page.showScopeTabs) {
                page.scopeKind = page.scopeTabKinds[pager.currentIndex]
            }
        }

        delegate: EntryListView {
            width: pager.width
            height: pager.height

            hostPage: page
            headingHost: headingSlot
            entryModel: page.showScopeTabs ? page.scopeModels[index] : page.model
            current: pager.currentIndex === index
            scopeKind: page.showScopeTabs ? page.scopeTabKinds[index] : page.scopeKind
            scopeId: page.showScopeTabs ? 0 : page.scopeId
            showScopeTabs: page.showScopeTabs
            tabIndex: page.showScopeTabs ? index : -1
            tabStripHeight: page.stripBand
            scopeLabel: page.scopeLabel
            title: page.title
            selecting: page.selecting
            searching: page.searching
            originFeedId: page.searchFeedId
            originFeedName: page.searchFeedName
            }
        }
    }

    FailureText { id: failure }

    NoticeBanner {
        id: notice

        anchors.bottom: parent.bottom
        onActionTriggered: pageStack.push(Qt.resolvedUrl("SettingsPage.qml"))
    }

    property string _failureToken: page.noticeModel
                                  && (page.noticeModel.syncErrorIsAuth
                                      || page.noticeModel.syncError.length > 0)
                                  ? "failure " + page.noticeModel.syncErrorSerial : ""

    on_FailureTokenChanged: {
        if (page._failureToken.length === 0) {
            notice.dismiss()
        } else if (page.noticeModel.syncErrorIsAuth) {
            //% "The server rejected the API key."
            notice.post(qsTrId("vuo-list-notice-key-rejected"), true,
                        //% "Open settings"
                        qsTrId("vuo-list-notice-open-settings"))
        } else {
            //% "Refresh failed: %1"
            notice.post(qsTrId("vuo-list-notice-refresh-failed").arg(failure.of(page.noticeModel.syncError)),
                        true, "")
        }
    }
}
