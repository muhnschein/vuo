pragma Singleton
import QtQuick 2.6

QtObject {
    property var clock: ({ elapsed: "" })
    function formatDate(date, format) { return clock.elapsed }
    function formatFileSize(bytes, precision) { return bytes + " bytes" }
}
