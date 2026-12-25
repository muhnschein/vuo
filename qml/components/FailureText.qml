import QtQuick 2.6

QtObject {
    function of(message) {
        var cut = message.indexOf("|")
        var detail = message.substring(cut + 1)
        switch (message.substring(0, cut)) {
        case "key":
            //% "The server rejected the API key."
            return qsTrId("vuo-failure-key-rejected")
        case "proxy":
            //% "The request was refused before it reached Miniflux. Check the proxy in front of your server."
            return qsTrId("vuo-failure-proxy-refused")
        case "connect":
            //% "The server could not be reached."
            return qsTrId("vuo-failure-unreachable")
        case "timeout":
            //% "The server did not answer in time."
            return qsTrId("vuo-failure-timeout")
        case "interrupted":
            //% "The connection to the server was interrupted."
            return qsTrId("vuo-failure-interrupted")
        case "tls":
            //% "The server does not use https, or its certificate could not be verified. Your own CA certificate can be added in the settings."
            return qsTrId("vuo-failure-certificate-untrusted")
        case "moved":
            //% "The server redirects to %1. Use that address."
            return qsTrId("vuo-failure-moved").arg(detail)
        case "redirect":
            //% "The server redirects to another page. Check the server address."
            return qsTrId("vuo-failure-redirected")
        case "status":
            //% "The server answered with error %1."
            return qsTrId("vuo-failure-status").arg(detail)
        case "server":
            //% "The server answered: %1"
            return qsTrId("vuo-failure-server-words").arg(detail)
        case "answer":
            //% "The answer of the server could not be read. Check the server address."
            return qsTrId("vuo-failure-answer-unreadable")
        case "address":
            //% "The server address must look like https://miniflux.example.com/."
            return qsTrId("vuo-failure-address-invalid")
        case "certificate":
            //% "Your own CA certificate is missing or damaged."
            return qsTrId("vuo-failure-ca-unusable")
        case "account":
            //% "This still belongs to the previous account. Refresh first."
            return qsTrId("vuo-failure-previous-account")
        case "incomplete":
            //% "Enter the server address and the API key first."
            return qsTrId("vuo-failure-field-missing")
        case "storage":
            //% "The articles stored on this phone could not be read or changed: %1"
            return qsTrId("vuo-failure-storage").arg(detail)
        case "other":
            return detail
        default:
            return message
        }
    }
}
