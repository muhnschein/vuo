import QtQuick 2.6
import QtQuick.Window 2.2
import Sailfish.Silica 1.0
import "selection.js" as Selection

Window {
    id: win

    width: 400; height: 220
    visible: true
    color: "#101820"

    FontLoader { id: digits; source: "FiraSans-ExtraBold.ttf" }

    FontLoader { id: filler; source: "SailSansPro-Light.ttf" }

    readonly property int coverWidth: 512
    readonly property int coverHeight: 768

    readonly property var coverNudge: ({ "1": -0.039, "3": 0.0105, "4": -0.022 })

    function coverJob(key) {
        if (key === "none") {
            return {
                file: "cover/none.png",
                width: win.coverWidth, height: win.coverHeight, across: 64,
                levelOffset: 0.6,
                topsFaceSource: true,
                ink: 0.55 / 1.5
            }
        }
        return {
            file: "cover/" + key + ".png",
            edgeFile: "cover/" + key + "-edge.png",
            obstacleEdge: 3.5,
            width: win.coverWidth, height: win.coverHeight, across: 64,
            obstacle: key,
            obstacleMaxWidth: 0.72,
            obstacleMaxHeight: 0.56,
            obstacleNudge: win.coverNudge[key] || 0,
            fitAspect: 0.60,
            reservedBottom: Math.round(win.coverHeight * 80 / 374),
            levelOffset: 0.6,
            topsFaceSource: true,
            farInk: 0.55 / 1.5,
            haloReach: 6
        }
    }

    readonly property var jobs: {
        var out = []
        if (Selection.sets.indexOf("onboarding") >= 0) {
            out.push({ file: "onboarding.png", width: 1080, height: 2160, across: 115 })
        }
        if (Selection.sets.indexOf("cover") >= 0) {
            var keys = Selection.keys
            if (keys.length === 0) {
                keys.push("none")
                for (var n = 1; n <= 99; n++) {
                    keys.push("" + n)
                }
                keys.push("99+")
            }
            for (var k = 0; k < keys.length; k++) {
                out.push(win.coverJob(keys[k]))
            }
        }
        return out
    }

    property int done: 0
    property var job: null

    Text {
        anchors.centerIn: parent
        color: "white"
        text: win.done + " of " + win.jobs.length + " painted"
    }

    TextArtPainter {
        id: painter
        width: win.job ? win.job.width : 0
        height: win.job ? win.job.height : 0
        glyphsAcross: win.job ? win.job.across : 64
        obstacle: win.job && win.job.obstacle ? win.job.obstacle : ""
        obstacleFont: digits.name
        obstacleMaxWidth: win.job && win.job.obstacleMaxWidth ? win.job.obstacleMaxWidth : 0.80
        obstacleMaxHeight: win.job && win.job.obstacleMaxHeight ? win.job.obstacleMaxHeight : 0.62
        obstacleEdge: win.job && win.job.obstacleEdge ? win.job.obstacleEdge : 0
        obstacleNudge: win.job && win.job.obstacleNudge ? win.job.obstacleNudge : 0
        fillerFont: filler.status === FontLoader.Ready ? filler.name : Theme.fontFamily
        fitAspect: win.job && win.job.fitAspect ? win.job.fitAspect : 0
        reservedBottom: win.job && win.job.reservedBottom ? win.job.reservedBottom : 0
        levelOffset: win.job && win.job.levelOffset ? win.job.levelOffset : 0.5
        topsFaceSource: win.job && win.job.topsFaceSource ? true : false
        farInk: win.job && win.job.farInk ? win.job.farInk : 1.0
        haloReach: win.job && win.job.haloReach ? win.job.haloReach : 0
        ink: win.job && win.job.ink ? win.job.ink : 1.0
        colour: "white"
        visible: false

        onCompleteChanged: {
            if (!complete || !win.job || width === 0) {
                return
            }
            var job = win.job
            console.log("wrote", job.file, save(job.file))
            if (job.edgeFile) {
                console.log("wrote", job.edgeFile, saveEdge(job.edgeFile))
            }
            console.log("OVERLAPS", job.file, overlaps())
            if (_obstacle) {
                console.log("OBSTACLE", job.file, _obstacle.left, _obstacle.top,
                            _obstacle.right, _obstacle.bottom, "px", _obstacle.px)
            }
            win.done++
            win.next()
        }
    }

    function next() {
        if (win.done >= win.jobs.length) {
            Qt.quit()
            return
        }
        patience.restart()
        win.job = win.jobs[win.done]
    }

    Timer {
        interval: 50
        repeat: true
        running: digits.status !== FontLoader.Loading && filler.status !== FontLoader.Loading
        onTriggered: {
            stop()
            if (digits.status === FontLoader.Error) {
                console.log("the digits' font did not load; see render-textart.sh")
                Qt.quit()
                return
            }
            console.log("FILLER FONT", filler.status === FontLoader.Ready
                        ? filler.name : "not found; using the host's " + Theme.fontFamily)
            win.next()
        }
    }

    Timer {
        id: patience
        interval: 300000
        onTriggered: {
            console.log("gave up with", win.done, "of", win.jobs.length, "painted")
            Qt.quit()
        }
    }
}
