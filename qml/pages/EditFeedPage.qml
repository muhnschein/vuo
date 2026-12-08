import QtQuick 2.6
import Sailfish.Silica 1.0
import Vuo 1.0
import "../components"

Page {
    id: page

    property var model
    property int row: -1

    property string feedTitle: ""
    property bool crawler: false
    property bool feedDisabled: false
    property bool hideGlobally: false

    property bool ready: false
    property bool saving: false
    property int sentSerial: -1

    allowedOrientations: Orientation.All

    Component.onCompleted: page.ready = true

    function save() {
        if (!page.ready || !page.model) {
            return
        }
        page.sentSerial = page.model.updateSerial
        if (page.model.updateFeed(page.row, titleField.text, 0,
                                  page.crawler, page.feedDisabled,
                                  page.hideGlobally)) {
            page.saving = true
        }
    }

    Timer {
        id: typingSettled
        interval: 900
        onTriggered: page.save()
    }

    onStatusChanged: if (status === PageStatus.Deactivating) {
        typingSettled.stop()
        page.save()
    }

    Timer {
        interval: 500
        repeat: true
        running: page.saving && page.status === PageStatus.Active
        onTriggered: if (page.model) page.model.pollSync()
    }

    property int updateSerial: page.model ? page.model.updateSerial : 0

    onUpdateSerialChanged: {
        if (!page.saving || page.updateSerial === page.sentSerial) {
            return
        }
        page.saving = false
        if (page.model.updateOk) {
            return
        } else {
            notice.post(qsTr("Could not save: %1").arg(page.model.updateError), true, "")
        }
    }

    SilicaFlickable {
        anchors.fill: parent
        contentHeight: form.height + Theme.paddingLarge

        Column {
            id: form
            width: parent.width

            PageHeader { title: qsTr("Feed settings") }

            TextField {
                id: titleField
                width: parent.width
                label: qsTr("Name")
                placeholderText: qsTr("Name")
                text: page.feedTitle
                inputMethodHints: Qt.ImhNoPredictiveText
                Keys.onReturnPressed: titleField.focus = false
                onTextChanged: if (page.ready && text.trim().length > 0) {
                    typingSettled.restart()
                }
            }

            TextSwitch {
                text: qsTr("Fetch original content")
                description: qsTr("The server downloads each article from its "
                                  + "website instead of using the text in the feed.")
                checked: page.crawler
                onCheckedChanged: if (page.ready && page.crawler !== checked) {
                    page.crawler = checked
                    page.save()
                }
            }

            TextSwitch {
                text: qsTr("Hide from Unread and All")
                checked: page.hideGlobally
                onCheckedChanged: if (page.ready && page.hideGlobally !== checked) {
                    page.hideGlobally = checked
                    page.save()
                }
            }

            TextSwitch {
                text: qsTr("Do not refresh this feed")
                checked: page.feedDisabled
                onCheckedChanged: if (page.ready && page.feedDisabled !== checked) {
                    page.feedDisabled = checked
                    page.save()
                }
            }

            Item { width: 1; height: Theme.paddingLarge }
        }

        VerticalScrollDecorator {}
    }

    NoticeBanner {
        id: notice
        anchors.bottom: parent.bottom
    }
}
