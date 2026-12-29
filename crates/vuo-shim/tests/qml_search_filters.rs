#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use qmetaobject::{QByteArray, QMetaType, QString, QVariant, QmlEngine};

const PROBE_QML: &str = r#"
    import QtQuick 2.0
    import Sailfish.Silica 1.0
    Item {
        ListModel {
            id: fake
            property bool ready: true
            property bool syncing: false
            property bool searchBusy: false
            property int titleMatches: 0
            property int feedMatches: 0
            property int textMatches: 0
            property int titleShown: 0
            property int feedShown: 0
            property int textShown: 0
            property int titleNextLoad: 0
            property int feedNextLoad: 0
            property int textNextLoad: 0
            function loadMoreIn(kind) {}
            function setSearch(text) {}
            property string filter: "never set"
            property int since: -1
            function setSearchFilter(feed, unread, favourite, since) {
                fake.since = since
                fake.filter = feed + "|" + unread + "|" + favourite + "|" + (since > 0)
            }
            function setScope(kind, id) {}
            function requestSync() {}
        }
        id: probe
        property bool gone: false
        function itemGone() { gone = true; Qt.quit() }
        Item {
            id: host
            property int status: 0
            property bool isPortrait: true
            property bool isLandscape: false
        }
        Item {
            id: headingSlot
            width: 540
        }
        Loader { id: loader }
        Timer {
            id: hangGuard
            interval: 10000
            onTriggered: Qt.quit()
        }
        function findAll(node, name, out) {
            if (!node) { return out }
            if (node.objectName === name) { out.push(node) }
            if (node.searchHeading) { findAll(node.searchHeading, name, out) }
            var kids = node.data !== undefined ? node.data : node.children
            for (var i = 0; kids && i < kids.length; i++) { findAll(kids[i], name, out) }
            return out
        }
        function load(url, searching, feedId, feedName) {
            loader.source = ""
            fake.filter = "never set"
            loader.setSource(url, { width: 540, height: 960, searching: searching,
                                    entryModel: fake, hostPage: host,
                                    headingHost: headingSlot,
                                    originFeedId: feedId, originFeedName: feedName })
            return loader.status === Loader.Ready ? fake.filter : 'load-failed'
        }
        function click(name, index) {
            var found = findAll(loader.item, name, [])
            if (index >= found.length) { return 'no ' + name + ' ' + index }
            found[index].clicked()
            return fake.filter
        }
        function pill(name) {
            var found = findAll(loader.item, name, [])
            if (found.length !== 1) { return 'pills: ' + found.length }
            return found[0].text + '|' + found[0].checked
        }
        function offered() {
            var item = findAll(loader.item, 'offeredFeed', [])[0]
            return item.visible + '|' + item.text
        }
        function picked(feedId, name) {
            loader.item.searchInFeed(feedId, name)
            return fake.filter
        }
        function sinceOf(preset) {
            var now = new Date(2026, 11, 11, 15, 30, 0)
            var got = loader.item.searchSince(preset, now)
            return got === 0 ? 'none' : String((now.getTime() / 1000 - got) / 3600)
        }
        function sinceStartsLocalDay(preset, month, day) {
            var got = new Date(loader.item.searchSince(preset, new Date(2026, 11, 11, 15, 30, 0)) * 1000)
            return got.getFullYear() === 2026 && got.getMonth() === month
                   && got.getDate() === day && got.getHours() === 0 && got.getMinutes() === 0
                   ? 'yes' : 'no: ' + got
        }
        function marked(name) {
            var found = findAll(loader.item, name, [])
            var out = []
            for (var i = 0; i < found.length; i++) {
                out.push(found[i].current && Qt.colorEqual(found[i].color, '#80c0ff') ? 'x' : '-')
            }
            return out.join('')
        }
        function typed(text) { loader.item.searchedText = text; return hint() }
        function feedPillFits(name) {
            loader.item.searchInFeed(9, name)
            var names = ['feedPill', 'unreadPill', 'favouritePill', 'datePill']
            var total = 2 * 24 + 3 * 8
            for (var i = 0; i < names.length; i++) {
                total += findAll(loader.item, names[i], [])[0].width
            }
            return total <= 540 ? 'fits' : 'too wide: ' + total
        }
        function feedPillInNarrowRow(landscape, feedName) {
            var was = Theme.itemSizeSmall
            Theme.itemSizeSmall = 10
            headingSlot.width = 100
            host.isLandscape = landscape
            host.isPortrait = !landscape
            loader.item.searchInFeed(feedName.length > 0 ? 9 : 0, feedName)
            var pill = findAll(loader.item, 'feedPill', [])[0]
            var label = findAll(pill, 'pillLabel', [])[0]
            var strip = findAll(loader.item, 'filterPills', [])[0]
            var out = label.text + '|' + (label.implicitWidth <= 10 ? 'too short to tell'
                    : label.width >= label.implicitWidth ? 'whole' : 'cut to ' + label.width)
                    + '|' + (strip.contentWidth > strip.width ? 'scrolls' : 'fits')
            Theme.itemSizeSmall = was
            headingSlot.width = 540
            host.isLandscape = false
            host.isPortrait = true
            loader.item.searchInFeed(0, '')
            return out
        }
        function hint() { return findAll(loader.item, 'placeholder', [])[0].hintText }
        function drop(windowHeight, ownHeight, headerBottom, headingHeight) {
            return '' + loader.item.placeholderDrop(windowHeight, ownHeight, headerBottom,
                                                    headingHeight)
        }
        function headingIsFixed() {
            var heading = loader.item.searchHeading
            var strip = findAll(loader.item, 'filterPills', [])[0]
            return (heading.parent.parent === headingSlot) + '|' + (heading.height > 0)
                    + '|' + (loader.item.headingHeight === heading.height)
                    + '|' + (loader.item.headerItem.height === 0)
                    + '|' + findAll(loader.item.contentItem, 'filterPills', []).length
                    + '|' + (strip.width === 540)
                    + '|' + findAll(loader.item.contentItem, 'listTitle', [])[0].visible
        }
        function placeholderKeepsPlace(portrait, shrunkPageHeight) {
            var was = [Screen.height, Screen.width]
            Screen.height = 30
            Screen.width = 60
            host.isPortrait = portrait
            host.height = shrunkPageHeight
            var holder = findAll(loader.item, 'placeholder', [])[0]
            var heading = loader.item.searchHeading.height
            var want = Math.max(-heading, loader.item.headerItem.height + 16
                                - ((portrait ? 30 : 60) / 3 - holder.height / 2))
            var got = holder.verticalOffset
            Screen.height = was[0]
            Screen.width = was[1]
            return heading > 16 && want === 16 - (portrait ? 10 : 20) && got === want
                    ? 'kept' : 'offset ' + got + ', want ' + want + ', heading ' + heading
        }
        Loader { id: pageLoader }
        function pageLayout(listUrl) {
            var url = ('' + listUrl).replace('components/EntryListView.qml',
                                             'pages/EntryListPage.qml')
            pageLoader.setSource(url, { width: 540, height: 960, model: fake,
                                        searchModel: fake, scopeKind: 5, searching: true })
            if (pageLoader.status !== Loader.Ready) { return 'load-failed' }
            var slot = findAll(pageLoader.item, 'headingHost', [])[0]
            var viewport = findAll(pageLoader.item, 'viewport', [])[0]
            var out = findAll(slot, 'searchField', []).length + '|' + (slot.height > 0)
                    + '|' + (viewport.y === slot.height)
                    + '|' + (viewport.height === 960 - slot.height)
                    + '|' + (findAll(viewport, 'placeholder', [])[0].parent.parent.height
                             === 960 - slot.height)
            pageLoader.source = ""
            return out
        }
        function listHeaderCleared() {
            var was = Screen.height
            Screen.height = 30
            host.isPortrait = true
            loader.item.title = 'Harbour Gazette'
            var holder = findAll(loader.item, 'placeholder', [])[0]
            var header = loader.item.headerItem.height
            var want = header + 16 - (10 - holder.height / 2)
            var got = holder.verticalOffset
            Screen.height = was
            return header > 0 && got === want
                    && findAll(loader.item.contentItem, 'listTitle', [])[0].visible
                    ? 'clear' : 'offset ' + got + ', want ' + want + ', header ' + header
        }
        function headingLayout(landscape, feedName, width) {
            headingSlot.width = width
            host.isLandscape = landscape
            host.isPortrait = !landscape
            loader.item.searchInFeed(feedName.length > 0 ? 9 : 0, feedName)
            var field = findAll(loader.item, 'searchField', [])[0]
            var strip = findAll(loader.item, 'filterPills', [])[0]
            var title = findAll(loader.item, 'searchTitle', [])[0]
            var heading = loader.item.searchHeading
            var rows = strip.parent.y === field.y ? 'one row'
                     : strip.parent.y === field.y + field.height ? 'two rows' : 'apart'
            var side = field.width + strip.width === width && strip.x === field.width ? 'beside'
                     : field.width === width && strip.width === width && strip.x === 0 ? 'below'
                     : 'off ' + field.width + ',' + strip.x + ',' + strip.width
            var tall = heading.height === field.y + field.height ? 'field high'
                     : heading.height === field.y + field.height + strip.height ? 'field and pills high'
                     : 'height ' + heading.height
            var pills = findAll(loader.item, 'feedPill', [])[0].parent
            var room = width * 0.68
            var fits = (strip.contentWidth <= room && strip.width === strip.contentWidth ? 'fits' : strip.width === room ? 'scrolls' : 'wide')
                    + ' ' + pills.x + ' ' + (strip.contentWidth - pills.width - pills.x)
            var shown = title.visible
            var titleRoom = title.height === (landscape ? 0 : 120) && field.y === title.height
            host.isLandscape = false
            host.isPortrait = true
            headingSlot.width = 540
            return [shown, titleRoom, rows, side, tall,
                    landscape ? fits : '- ' + pills.x + ' ' + (strip.contentWidth - pills.width - pills.x), field.height > 0 && strip.height > 0].join('|')
        }
        function feedChangeShowsFirstPill() {
            headingSlot.width = 200
            loader.item.searchInFeed(9, 'A feed with a very long name')
            var strip = findAll(loader.item, 'filterPills', [])[0]
            strip.contentX = 40
            loader.item.searchFeedId = 0
            var out = '' + strip.contentX
            headingSlot.width = 540
            loader.item.searchInFeed(0, '')
            return out
        }
        function hold(name) {
            findAll(findAll(loader.item, name, [])[0], 'pillTouch', [])[0].pressAndHold(null)
            return menus()
        }
        function tap(name) {
            findAll(findAll(loader.item, name, [])[0], 'pillTouch', [])[0].clicked(null)
            return menus()
        }
        function menus() {
            return findAll(loader.item, 'feedMenu', [])[0].active + '|'
                    + findAll(loader.item, 'dateMenu', [])[0].active
        }
        function unload() {
            gone = false
            Qt.createQmlObject('import QtQuick 2.0; QtObject { '
                               + 'Component.onDestruction: probe.itemGone() }',
                               loader.item)
            hangGuard.start()
            loader.source = ""
            return gone ? 'gone' : 'pending'
        }
        function left() { hangGuard.stop(); return gone + '|' + fake.filter }
    }
"#;

fn repo_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(std::path::Path::parent)
        .expect("repository root")
        .to_path_buf()
}

fn engine() -> (QmlEngine, QString) {
    let mut engine = QmlEngine::new();
    assert!(
        vuo_shim::translations::install(&repo_root().join("translations").to_string_lossy()),
        "English catalogue"
    );
    engine.add_import_path(QString::from(
        repo_root().join("qml-stubs").to_string_lossy().into_owned(),
    ));
    engine.load_data(QByteArray::from(PROBE_QML));
    let url = QString::from(format!(
        "file://{}",
        repo_root()
            .join("qml/components/EntryListView.qml")
            .display()
    ));
    (engine, url)
}

macro_rules! call {
    ($engine:expr, $name:expr $(, $arg:expr)*) => {{
        let result = $engine.invoke_method(
            $name.into(),
            &[$(QVariant::from($arg)),*],
        );
        QString::from_qvariant(result)
            .map(|value| value.to_string())
            .unwrap_or_default()
    }};
}

#[test]
fn filter_pills_set_the_models_filter_and_date_ranges_start_where_named() {
    let (mut engine, url) = engine();
    an_empty_search_blames_the_filter_only_once_something_is_typed(&mut engine, url.clone());
    the_heading_stays_above_the_list_and_fits_its_screen(&mut engine, url.clone());
    a_pills_menu_opens_alone_and_a_tap_closes_it(&mut engine);
    each_pill_changes_its_own_part_of_the_filter_and_shows_it(&mut engine);
    the_feed_pill_offers_the_feed_last_picked(&mut engine);
    a_search_opened_from_a_feed_starts_in_that_feed_and_a_closed_one_leaves_no_filter(
        &mut engine,
        url.clone(),
    );
    date_ranges_start_where_their_names_say(&mut engine, url);
}

fn an_empty_search_blames_the_filter_only_once_something_is_typed(
    engine: &mut QmlEngine,
    url: QString,
) {
    assert_eq!(
        call!(engine, "load", url, true, 0, QString::from("")),
        "0|false|false|false",
        "a search list opens with no filter and says so to the model"
    );
    assert_eq!(
        call!(engine, "pill", QString::from("feedPill")),
        "Feed|false"
    );
    assert_eq!(
        call!(engine, "pill", QString::from("datePill")),
        "Date|false"
    );
    assert_eq!(
        call!(engine, "hint"),
        "Vuo searches the title and text of every article on this device, and the names of your feeds."
    );

    assert_eq!(
        call!(engine, "click", QString::from("unreadPill"), 0),
        "0|true|false|false"
    );
    assert_eq!(
        call!(engine, "pill", QString::from("unreadPill")),
        "Unread|true"
    );
    assert_eq!(
        call!(engine, "hint"),
        "Vuo searches the title and text of every article on this device, and the names of your feeds.",
        "nothing typed yet: the filter is not why the list is empty"
    );
    assert_eq!(
        call!(engine, "typed", QString::from("harbour")),
        "Remove a filter to search more articles."
    );
}

fn the_heading_stays_above_the_list_and_fits_its_screen(engine: &mut QmlEngine, page_url: QString) {
    assert_eq!(call!(engine, "drop", 1080, 140, 444, 0), "170");
    assert_eq!(call!(engine, "drop", 2280, 140, 444, 0), "0");
    assert_eq!(call!(engine, "drop", 2280, 140, 0, 444), "-444");
    assert_eq!(call!(engine, "drop", 1080, 140, 0, 444), "-274");
    assert_eq!(
        call!(engine, "headingIsFixed"),
        "true|true|true|true|0|true|false",
        "field and pills sit above the list, not in its header"
    );
    assert_eq!(
        call!(engine, "placeholderKeepsPlace", true, 3),
        "kept",
        "a page the keyboard has shrunk leaves the text where it was"
    );
    assert_eq!(call!(engine, "placeholderKeepsPlace", false, 3), "kept");
    assert_eq!(
        call!(engine, "pageLayout", page_url),
        "1|true|true|true|true",
        "the page holds the heading above a list that starts below it"
    );
    assert_eq!(
        call!(engine, "headingLayout", false, QString::from(""), 540),
        "true|true|two rows|below|field and pills high|- 24 24|true",
        "portrait: title, then the field, then the pills"
    );
    assert_eq!(
        call!(engine, "headingLayout", true, QString::from(""), 540),
        "false|true|one row|beside|field high|scrolls 8 24|true",
        "landscape: no title, the pills beside the field"
    );
    assert_eq!(
        call!(
            engine,
            "headingLayout",
            true,
            QString::from("A feed with a very long name that would not fit the row at all"),
            540
        ),
        "false|true|one row|beside|field high|scrolls 8 24|true",
        "landscape: however long the feed name, the field keeps its share"
    );
    assert_eq!(
        call!(engine, "headingLayout", false, QString::from(""), 540),
        "true|true|two rows|below|field and pills high|- 24 24|true",
        "and back"
    );
    assert_eq!(
        call!(engine, "headingLayout", true, QString::from(""), 2000),
        "false|true|one row|beside|field high|fits 8 24|true",
        "landscape on a wide screen: the pills take what they need, the field the rest"
    );
    assert_eq!(
        call!(engine, "feedChangeShowsFirstPill"),
        "0",
        "a new feed label brings the strip back to its first pill"
    );
    for landscape in [false, true] {
        assert_eq!(
            call!(engine, "feedPillInNarrowRow", landscape, QString::from("")),
            "Feed|whole|scrolls",
            "no feed chosen: the pill's own word is never cut, landscape: {landscape}"
        );
        assert_eq!(
            call!(
                engine,
                "feedPillInNarrowRow",
                landscape,
                QString::from("Harbour Times")
            ),
            "Harbour Times|cut to 10|scrolls",
            "a chosen feed's name still gives way to the other pills, landscape: {landscape}"
        );
    }
}

fn a_pills_menu_opens_alone_and_a_tap_closes_it(engine: &mut QmlEngine) {
    assert_eq!(call!(engine, "menus"), "false|false");
    assert_eq!(
        call!(engine, "hold", QString::from("datePill")),
        "false|true"
    );
    assert_eq!(
        call!(engine, "hold", QString::from("datePill")),
        "false|true",
        "holding an open menu's pill leaves it open"
    );
    assert_eq!(
        call!(engine, "hold", QString::from("feedPill")),
        "true|false"
    );
    assert_eq!(
        call!(engine, "hold", QString::from("feedPill")),
        "true|false"
    );
    assert_eq!(
        call!(engine, "tap", QString::from("datePill")),
        "false|true"
    );
    assert_eq!(
        call!(engine, "tap", QString::from("datePill")),
        "false|false"
    );
}

fn each_pill_changes_its_own_part_of_the_filter_and_shows_it(engine: &mut QmlEngine) {
    assert_eq!(
        call!(engine, "marked", QString::from("dateChoice")),
        "x----"
    );
    assert_eq!(
        call!(engine, "click", QString::from("favouritePill"), 0),
        "0|true|true|false"
    );
    assert_eq!(
        call!(engine, "click", QString::from("unreadPill"), 0),
        "0|false|true|false",
        "a second tap takes the filter off again"
    );
    assert_eq!(
        call!(engine, "click", QString::from("dateChoice"), 2),
        "0|false|true|true"
    );
    assert_eq!(
        call!(engine, "pill", QString::from("datePill")),
        "Past week|true",
        "the pill names the chosen range"
    );
    assert_eq!(
        call!(engine, "marked", QString::from("dateChoice")),
        "--x--",
        "the menu marks the chosen range, also after a tap on it"
    );
    assert_eq!(
        call!(engine, "click", QString::from("dateChoice"), 0),
        "0|false|true|false",
        "\"Any time\" takes the date filter off"
    );
    assert_eq!(
        call!(engine, "pill", QString::from("datePill")),
        "Date|false"
    );
}

fn the_feed_pill_offers_the_feed_last_picked(engine: &mut QmlEngine) {
    assert_eq!(call!(engine, "offered"), "false|");
    assert_eq!(
        call!(engine, "picked", 7, QString::from("Harbour Times")),
        "7|false|true|false",
        "a feed chosen on the picker page is searched at once"
    );
    assert_eq!(
        call!(engine, "pill", QString::from("feedPill")),
        "Harbour Times|true"
    );
    assert_eq!(
        call!(engine, "click", QString::from("allFeeds"), 0),
        "0|false|true|false"
    );
    assert_eq!(
        call!(engine, "pill", QString::from("feedPill")),
        "Feed|false"
    );
    assert_eq!(
        call!(engine, "marked", QString::from("allFeeds"))
            + &call!(engine, "marked", QString::from("offeredFeed")),
        "x-"
    );
    assert_eq!(
        call!(engine, "offered"),
        "true|Harbour Times",
        "the feed stays on the menu"
    );
    assert_eq!(
        call!(engine, "click", QString::from("offeredFeed"), 0),
        "7|false|true|false"
    );
    assert_eq!(
        call!(engine, "marked", QString::from("allFeeds"))
            + &call!(engine, "marked", QString::from("offeredFeed")),
        "-x",
        "the feed menu marks the feed searched, also after taps on both rows"
    );
    assert_eq!(
        call!(
            engine,
            "feedPillFits",
            QString::from("A feed with a very long name that cannot fit beside three pills")
        ),
        "fits",
        "a long feed name is cut, the other pills stay on screen"
    );
}

fn a_search_opened_from_a_feed_starts_in_that_feed_and_a_closed_one_leaves_no_filter(
    engine: &mut QmlEngine,
    url: QString,
) {
    assert_eq!(
        call!(
            engine,
            "load",
            url.clone(),
            true,
            7,
            QString::from("Harbour Times")
        ),
        "7|false|false|false"
    );
    assert_eq!(
        call!(engine, "pill", QString::from("feedPill")),
        "Harbour Times|true"
    );
    assert_eq!(
        call!(engine, "click", QString::from("unreadPill"), 0),
        "7|true|false|false"
    );
    if call!(engine, "unload") == "pending" {
        engine.exec();
    }
    assert_eq!(
        call!(engine, "left"),
        "true|0|false|false|false",
        "closed, the search list leaves the app's search model unfiltered"
    );

    assert_eq!(
        call!(engine, "load", url, false, 0, QString::from("")),
        "never set",
        "a list that is not searching sets no filter"
    );
    assert_eq!(
        call!(engine, "pill", QString::from("feedPill")),
        "pills: 0",
        "and has no pills"
    );
    assert_eq!(
        call!(engine, "listHeaderCleared"),
        "clear",
        "an empty list's text stays below its title and feed name"
    );
    if call!(engine, "unload") == "pending" {
        engine.exec();
    }
    assert_eq!(call!(engine, "left"), "true|never set");
}

fn date_ranges_start_where_their_names_say(engine: &mut QmlEngine, url: QString) {
    assert_eq!(
        call!(engine, "load", url, true, 0, QString::from("")),
        "0|false|false|false"
    );
    assert_eq!(call!(engine, "sinceOf", QString::from("any")), "none");
    assert_eq!(call!(engine, "sinceOf", QString::from("week")), "168");
    assert_eq!(call!(engine, "sinceOf", QString::from("month")), "720");
    assert_eq!(
        call!(
            engine,
            "sinceStartsLocalDay",
            QString::from("today"),
            11,
            11
        ),
        "yes"
    );
    assert_eq!(
        call!(engine, "sinceStartsLocalDay", QString::from("year"), 0, 1),
        "yes"
    );
}
