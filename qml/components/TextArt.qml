import QtQuick 2.6
import Sailfish.Silica 1.0

Item {
    id: art

    property url source

    property color colour: Theme.primaryColor
    property real ink: 0.55

    property real fadeFrom: 0
    property real fadeTo: 0

    property real fadeOutFrom: 0
    property real fadeOutTo: 0

    property real clearX: 0
    property real clearY: 0
    property real clearRadius: 0
    property real clearFeather: 0

    property url edgeSource
    property color edgeColour: Theme.highlightColor
    property real edgeInk: 1.0

    Image {
        id: mask

        source: art.source
        visible: false
        asynchronous: true
    }

    Image {
        id: edgeMask

        source: art.edgeSource
        visible: false
        asynchronous: false
    }

    ShaderEffect {
        anchors.fill: parent
        visible: mask.status === Image.Ready

        property variant source: mask
        property color tint: art.colour
        property real ink: art.ink
        property variant size: Qt.size(Math.max(1, art.width), Math.max(1, art.height))
        property real srcAspect: mask.implicitHeight > 0
                                 ? mask.implicitWidth / mask.implicitHeight
                                 : 1
        property real fadeFrom: art.fadeFrom
        property real fadeTo: art.fadeTo
        property real fadeOutFrom: art.fadeOutFrom
        property real fadeOutTo: art.fadeOutTo
        property variant clearAt: Qt.point(art.clearX, art.clearY)
        property real clearRadius: art.clearRadius
        property real clearFeather: art.clearFeather

        property variant edge: edgeMask.status === Image.Ready ? edgeMask : mask
        property color edgeTint: art.edgeColour
        property real edgeInk: edgeMask.status === Image.Ready ? art.edgeInk : 0

        fragmentShader: "
            varying highp vec2 qt_TexCoord0;
            uniform sampler2D source;
            uniform lowp vec4 tint;
            uniform lowp float ink;
            uniform highp vec2 size;
            uniform highp float srcAspect;
            uniform highp float fadeFrom;
            uniform highp float fadeTo;
            uniform highp float fadeOutFrom;
            uniform highp float fadeOutTo;
            uniform highp vec2 clearAt;
            uniform highp float clearRadius;
            uniform highp float clearFeather;
            uniform sampler2D edge;
            uniform lowp vec4 edgeTint;
            uniform lowp float edgeInk;
            uniform lowp float qt_Opacity;

            void main() {
                // Cover item with mask, keep mask proportions, centred: pattern
                // cropped, not stretched.
                highp float itemAspect = size.x / size.y;
                highp vec2 span = vec2(1.0, 1.0);
                if (itemAspect > srcAspect) {
                    span.y = srcAspect / itemAspect;
                } else {
                    span.x = itemAspect / srcAspect;
                }
                highp vec2 uv = (qt_TexCoord0 - 0.5) * span + 0.5;

                // App's three cut shapes in one factor before either layer
                // drawn. BOTH take it: outline staying while pattern sinks
                // under status line = seam this avoids. highp, not lowp:
                // factors multiply, foot ramp spans hundreds of pixels; lowp
                // rounding bands where eye wants smoothness.
                highp vec2 px = qt_TexCoord0 * size;
                highp float cut = 1.0;
                if (fadeTo > fadeFrom) {
                    cut *= clamp((px.y - fadeFrom) / (fadeTo - fadeFrom), 0.0, 1.0);
                }
                if (fadeOutTo > fadeOutFrom) {
                    highp float sink = clamp((fadeOutTo - px.y)
                                             / (fadeOutTo - fadeOutFrom), 0.0, 1.0);
                    cut *= sink * sink;
                }
                if (clearRadius > 0.0) {
                    cut *= clamp((distance(px, clearAt) - clearRadius)
                                 / max(1.0, clearFeather), 0.0, 1.0);
                }

                lowp float a = texture2D(source, uv).r * ink * cut;
                lowp float e = texture2D(edge, uv).r * edgeInk * cut;

                // Premultiplied (scene graph composites that). Line OVER
                // pattern, not beside: where ring runs under line, line shows,
                // ambience colour unmixed.
                lowp vec4 line = vec4(edgeTint.rgb, 1.0) * e;
                lowp vec4 base = vec4(tint.rgb, 1.0) * a;
                gl_FragColor = (line + base * (1.0 - e)) * qt_Opacity;
            }"
    }
}
