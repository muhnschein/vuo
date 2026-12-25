import QtQuick 2.6
import Sailfish.Silica 1.0

Page {
    id: page

    property string source: ""
    property string alt: ""
    property real previewWidth: 0

    property bool settled: false
    onStatusChanged: if (page.status === PageStatus.Active) page.settled = true
    Component.onCompleted: if (page.status === PageStatus.Active) page.settled = true

    property real naturalWidth: picture.implicitWidth > 0 && picture.implicitHeight > 0
                                ? picture.implicitWidth : preview.implicitWidth
    property real naturalHeight: picture.implicitWidth > 0 && picture.implicitHeight > 0
                                 ? picture.implicitHeight : preview.implicitHeight

    property real zoom: 1
    readonly property real maximumZoom: 5

    readonly property real fittedWidth: {
        if (page.naturalWidth <= 0 || page.naturalHeight <= 0) {
            return page.width
        }
        return Math.min(page.width, page.height * page.naturalWidth / page.naturalHeight)
    }
    readonly property real fittedHeight:
        page.naturalWidth > 0 && page.naturalHeight > 0
        ? page.fittedWidth * page.naturalHeight / page.naturalWidth
        : page.height

    readonly property int decodeBound: 2 * Math.max(Screen.width, Screen.height)

    function within(value, limit) {
        return Math.max(0, Math.min(Math.max(0, limit), value))
    }

    function inset(size, viewport) {
        return Math.max(0, (Math.max(size, viewport) - size) / 2)
    }

    function zoomAt(target, viewX, viewY) {
        var next = Math.max(1, Math.min(page.maximumZoom, target))
        var wide = page.fittedWidth * page.zoom
        var high = page.fittedHeight * page.zoom
        if (wide <= 0 || high <= 0 || next === page.zoom) {
            return
        }
        var across = (flick.contentX + viewX - page.inset(wide, flick.width)) / wide
        var down = (flick.contentY + viewY - page.inset(high, flick.height)) / high

        page.zoom = next

        var wideAfter = page.fittedWidth * next
        var highAfter = page.fittedHeight * next
        flick.contentX = page.within(
            page.inset(wideAfter, flick.width) + across * wideAfter - viewX,
            Math.max(wideAfter, flick.width) - flick.width)
        flick.contentY = page.within(
            page.inset(highAfter, flick.height) + down * highAfter - viewY,
            Math.max(highAfter, flick.height) - flick.height)
    }

    function toggleZoom(viewX, viewY) {
        page.zoomAt(page.zoom > 1 ? 1 : 3, viewX, viewY)
    }

    allowedOrientations: Orientation.All
    palette.colorScheme: Theme.LightOnDark

    Rectangle {
        anchors.fill: parent
        color: "black"
    }

    SilicaFlickable {
        id: flick
        objectName: "imageFlick"

        anchors.fill: parent
        contentWidth: Math.max(flick.width, frame.width)
        contentHeight: Math.max(flick.height, frame.height)
        clip: true

        PinchArea {
            id: pincher

            width: flick.contentWidth
            height: flick.contentHeight
            pinch.minimumScale: 1
            pinch.maximumScale: page.maximumZoom

            property real startZoom: 1
            property real focusX: 0
            property real focusY: 0

            onPinchStarted: {
                pincher.startZoom = page.zoom
                pincher.focusX = pinch.startCenter.x - flick.contentX
                pincher.focusY = pinch.startCenter.y - flick.contentY
            }
            onPinchUpdated: page.zoomAt(pincher.startZoom * pinch.scale,
                                        pincher.focusX, pincher.focusY)

            Item {
                id: frame
                objectName: "imageFrame"

                width: page.fittedWidth * page.zoom
                height: page.fittedHeight * page.zoom
                x: Math.max(0, (flick.contentWidth - frame.width) / 2)
                y: Math.max(0, (flick.contentHeight - frame.height) / 2)

                Image {
                    id: preview
                    anchors.fill: parent
                    fillMode: Image.PreserveAspectFit
                    asynchronous: true
                    sourceSize.width: page.previewWidth
                    sourceSize.height: page.previewWidth * 4
                    source: page.previewWidth > 0 ? page.source : ""
                    visible: picture.status !== Image.Ready
                }

                Image {
                    id: picture
                    anchors.fill: parent
                    fillMode: Image.PreserveAspectFit
                    asynchronous: true
                    smooth: !flick.moving
                    sourceSize.width: page.decodeBound
                    sourceSize.height: page.decodeBound
                    source: page.settled || page.previewWidth <= 0 ? page.source : ""
                }

                MouseArea {
                    id: tap
                    anchors.fill: parent
                    onDoubleClicked: {
                        var point = tap.mapToItem(flick, mouse.x, mouse.y)
                        page.toggleZoom(point.x, point.y)
                    }
                }
            }
        }
    }

    BusyIndicator {
        anchors.centerIn: parent
        size: BusyIndicatorSize.Large
        running: picture.status === Image.Loading && preview.status !== Image.Ready
    }

    Label {
        visible: picture.status === Image.Error && preview.status !== Image.Ready
        anchors.centerIn: parent
        width: parent.width - Theme.horizontalPageMargin * 2
        horizontalAlignment: Text.AlignHCenter
        wrapMode: Text.Wrap
        textFormat: Text.PlainText
        color: page.palette.secondaryHighlightColor
        //% "The image could not be loaded."
        text: qsTrId("vuo-image-failed")
    }

    Label {
        visible: page.alt.length > 0 && page.zoom <= 1
                 && (picture.status === Image.Ready || preview.status === Image.Ready)
        anchors {
            left: parent.left
            right: parent.right
            bottom: parent.bottom
            margins: Theme.horizontalPageMargin
        }
        horizontalAlignment: Text.AlignHCenter
        wrapMode: Text.Wrap
        maximumLineCount: 4
        elide: Text.ElideRight
        textFormat: Text.PlainText
        text: page.alt
        font.pixelSize: Theme.fontSizeExtraSmall
        color: page.palette.secondaryColor
    }
}
