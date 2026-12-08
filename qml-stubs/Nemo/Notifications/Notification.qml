import QtQuick 2.6

QtObject {
    property string category
    property string appName
    property string appIcon
    property string summary
    property string body
    property string previewSummary
    property string previewBody
    property int itemCount: 1
    property int replacesId: 0
    property int expireTimeout: -1
    property bool isTransient: false
    property var remoteActions: []

    signal clicked()
    signal closed(int reason)

    function publish() {}
    function close() {}
    function notifications() { return [] }
}
