import QtQuick 2.6
import Sailfish.Silica 1.0
import "../components"

Page {
    id: page

    signal continued()

    allowedOrientations: Orientation.All

    TextArt {
        id: art
        objectName: "textArt"
        anchors.fill: parent
        source: "../art/onboarding.png"
        ink: 0.6
        clearX: page.width / 2
        clearY: page.height * 0.45
        clearRadius: Math.min(page.width, page.height) * 0.22
        clearFeather: Math.min(page.width, page.height) * 0.16
    }

    Column {
        anchors {
            horizontalCenter: parent.horizontalCenter
            verticalCenter: parent.verticalCenter
            verticalCenterOffset: -page.height * 0.05
        }
        width: parent.width - Theme.horizontalPageMargin * 2
        spacing: Theme.paddingMedium

        Label {
            objectName: "title"
            width: parent.width
            horizontalAlignment: Text.AlignHCenter
            textFormat: Text.PlainText
            text: "Vuo"
            font.family: Theme.fontFamilyHeading
            font.pixelSize: Theme.fontSizeHuge
            color: Theme.highlightColor
        }

        Label {
            objectName: "tagline"
            width: parent.width
            horizontalAlignment: Text.AlignHCenter
            wrapMode: Text.Wrap
            textFormat: Text.PlainText
            //% "Focus on what matters."
            text: qsTrId("vuo-onboarding-tagline")
            font.pixelSize: Theme.fontSizeLarge
            color: Theme.primaryColor
        }

        Item { width: 1; height: Theme.paddingLarge * 2 }

        Button {
            objectName: "continueButton"
            anchors.horizontalCenter: parent.horizontalCenter
            //% "Continue"
            text: qsTrId("vuo-onboarding-continue")
            onClicked: page.continued()
        }
    }
}
