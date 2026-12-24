import QtQuick 2.6
import Sailfish.Silica 1.0
import Nemo.Notifications 1.0
import Vuo 1.0
import "pages"
import "cover"

ApplicationWindow {
    id: app

    EntryModel { id: entries }
    EntryModel { id: starredEntries }
    EntryModel { id: allEntries }
    EntryModel { id: browseEntries }
    EntryModel { id: searchEntries }
    FeedModel { id: feeds }
    Settings { id: accountSettings }

    Arrivals { id: arrivals }

    readonly property int announceNothing: 0
    readonly property int announceBanner: 1
    readonly property int announceQuiet: 2
    readonly property int announceWithdraw: 3

    Notification {
        id: arrivalNotice
        appName: "Vuo"
        appIcon: "/usr/share/icons/hicolor/172x172/apps/harbour-vuo.png"
        remoteActions: [ { "name": "default" } ]
        onClicked: app.activate()
        onClosed: arrivals.dismissed()
    }

    function announceArrivals() {
        var action = arrivals.review(Qt.application.active,
                                     accountSettings.notifyNewArticles)
        if (action === app.announceWithdraw) {
            arrivalNotice.close()
            return
        }
        if (action !== app.announceBanner && action !== app.announceQuiet) {
            return
        }
        var count = arrivals.articleCount()
        var total = arrivals.unreadTotal()
        //% "%n new article(s)"
        var summary = qsTrId("vuo-notification-new", count)
        if (total > count) {
            //% "%n unread"
            summary += " \u00b7 " + qsTrId("vuo-notification-unread", total)
        }
        arrivalNotice.summary = summary
        var banner = action === app.announceBanner
        arrivalNotice.previewSummary = banner ? arrivalNotice.summary : ""
        arrivalNotice.publish()
    }

    function pollModels() {
        var changed = entries.pollSync()
        changed = starredEntries.pollSync() || changed
        changed = allEntries.pollSync() || changed
        changed = browseEntries.pollSync() || changed
        changed = searchEntries.pollSync() || changed
        if (changed) {
            feeds.pollSync()
        }
        return changed
    }

    property bool _watchingCoverRefresh: false

    readonly property bool _watching: Qt.application.active
                                      || app._watchingCoverRefresh

    Timer {
        id: mirrorPoll
        interval: app._watching ? 1500 : accountSettings.coverPollMs
        repeat: true
        running: app._watching || accountSettings.coverPollMs > 0
        onTriggered: {
            if (app.pollModels()) {
                app.announceArrivals()
            }
            if (app._watchingCoverRefresh && !entries.syncing) {
                app._watchingCoverRefresh = false
            }
        }
    }

    Timer {
        interval: 50
        repeat: true
        running: searchEntries.searchPending
        onTriggered: searchEntries.pollSearch()
    }

    property bool _active: Qt.application.active

    on_ActiveChanged: {
        accountSettings.reload()
        if (app._active) {
            app.pollModels()
        }
        app.announceArrivals()
    }

    Component.onCompleted: {
        accountSettings.reload()
        entries.setScope(0, 0)
        starredEntries.setScope(1, 0)
        allEntries.setScope(2, 0)
        feeds.refresh()
        var stale = arrivalNotice.notifications()
        for (var i = 0; i < stale.length; i++) {
            stale[i].close()
        }
    }

    Component {
        id: entryList

        EntryListPage {
            scopeModels: [entries, starredEntries, allEntries]
            model: entries
            browseModel: browseEntries
            searchModel: searchEntries
            feedModel: feeds
            noticeModel: entries
            scopeKind: 0
        }
    }

    function firstRun() {
        var welcome = Qt.createComponent(Qt.resolvedUrl("pages/OnboardingPage.qml"))
                        .createObject(app)
        welcome.continued.connect(function() {
            var setup = pageStack.replace(Qt.resolvedUrl("pages/SetupDialog.qml"), {
                acceptDestination: entryList
            })
            setup.configured.connect(function() { entries.requestSync() })
        })
        return welcome
    }

    initialPage: accountSettings.configured ? entryList : app.firstRun()

    cover: Component {
        CoverPage {
            unreadCount: entries.unreadTotal
            syncing: entries.syncing
            syncError: entries.syncError
            syncErrorIsAuth: entries.syncErrorIsAuth
            syncErrorSerial: entries.syncErrorSerial
            onRefresh: {
                entries.requestSync()
                app._watchingCoverRefresh = true
            }
        }
    }
    allowedOrientations: defaultAllowedOrientations
}
