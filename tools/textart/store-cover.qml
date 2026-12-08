import QtQuick 2.6
import QtQuick.Window 2.2

Window {
    id: win

    width: 1080
    height: 540
    visible: true
    color: "#0e1417"

    FontLoader { id: light; source: "FiraSans-Light.ttf" }
    FontLoader { id: book; source: "FiraSans-Regular.ttf" }

    Item {
        id: frame
        anchors.fill: parent

        Rectangle {
            anchors.fill: parent
            color: win.color
        }

        TextArtPainter {
            anchors.fill: parent
            glyphsAcross: 96
            ink: 0.52
            colour: "#ffffff"
            strokes: [
                { x: 0.08, y: 0.30, x2: 0.20, y2: 0.10 },
                { x: 0.37, y: 1.06, x2: 0.26, y2: 0.86 },
                { x: 0.63, y: -0.06, x2: 0.74, y2: 0.14 },
                { x: 0.94, y: 0.86, x2: 0.82, y2: 0.66 },
                { x: 1.04, y: 0.24, x2: 0.96, y2: 0.40 }
            ]
            clearX: win.width / 2
            clearY: win.height * 0.47
            clearRadius: win.height * 0.44
            clearFeather: win.height * 0.30

            onCompleteChanged: if (complete) win.write()
        }

        Column {
            anchors.centerIn: parent
            anchors.verticalCenterOffset: -win.height * 0.02
            width: parent.width
            spacing: 14

            Text {
                width: parent.width
                horizontalAlignment: Text.AlignHCenter
                text: "Vuo"
                font.family: light.name
                font.pixelSize: 128
                color: "#80c0ff"
            }

            Text {
                width: parent.width
                horizontalAlignment: Text.AlignHCenter
                text: "Focus on what matters."
                font.family: book.name
                font.pixelSize: 34
                font.letterSpacing: 0.6
                color: "#eef3f4"
            }
        }
    }

    function write() {
        frame.grabToImage(function (result) {
            console.log("wrote cover.png", result.saveToFile("cover.png"))
            Qt.quit()
        })
    }

    Timer {
        interval: 300000
        running: true
        onTriggered: { console.log("gave up"); Qt.quit() }
    }
}
