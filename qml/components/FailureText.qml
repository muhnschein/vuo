import QtQuick 2.6

QtObject {
    function of(message) {
        switch (message.split("|")[0]) {
        case "key":
            //% "The server rejected the API key."
            return qsTrId("vuo-failure-key-rejected")
        case "proxy":
            //% "The request was refused before it reached Miniflux. Check the proxy in front of your server."
            return qsTrId("vuo-failure-proxy-refused")
        default:
            return message
        }
    }
}
