pragma Singleton
import QtQuick 2.6

QtObject {
    function formatDate(date, format) { return "" }
    function formatFileSize(bytes, precision) { return bytes + " bytes" }
}
