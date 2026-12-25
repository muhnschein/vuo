import QtQuick 2.6
QtObject {
    property int colorScheme: Theme.colorScheme
    property color secondaryColor:
        colorScheme === Theme.colorScheme ? Theme.secondaryColor
                                          : colorScheme === Theme.LightOnDark ? "#b0ffffff" : "#b0000000"
    property color secondaryHighlightColor:
        colorScheme === Theme.colorScheme ? Theme.secondaryHighlightColor
                                          : colorScheme === Theme.LightOnDark ? "#6090c0" : "#204060"
}
