using System;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Data;
using System.Windows.Media;
using System.Windows.Shapes;

namespace Vint.Launcher
{
    internal static class Art
    {
        internal static Path Icon(string name, double size = 20, string colour = null)
        {
            string path = name switch
            {
                "Overview" => "M3 10 L12 3 21 10 V21 H15 V14 H9 V21 H3Z",
                "Display" => "M4 4 H20 Q22 4 22 6 V16 Q22 18 20 18 H4 Q2 18 2 16 V6 Q2 4 4 4Z M8 21 H16 M12 18V21",
                "Picture" => "M4 3H20Q21 3 21 4V20Q21 21 20 21H4Q3 21 3 20V4Q3 3 4 3Z M3 17L8 12 13 17 16 14 21 19 M17 8A2 2 0 1 1 13 8A2 2 0 1 1 17 8",
                "World" => "M2 8 L12 3 22 8 12 13Z M2 12L12 17 22 12 M2 16L12 21 22 16",
                "Controls" => "M1.5 16L3 9 Q3.8 5.5 7 5.5 H17 Q20.2 5.5 21 9 L22.5 16 Q23.5 21 19.5 19 L16 15.5 H8 L4.5 19 Q0.5 21 1.5 16 Z M5.8 10.6H10.2 M8 8.4V12.8 M15.3 11.6H15.4 M18 9.2 H18.1",
                "System" => "M3 6H6 M10 6 H21 M3 12H14 M18 12H21 M3 18H8 M12 18H21 M10 6A2 2 0 1 1 6 6A2 2 0 1 1 10 6 M18 12A2 2 0 1 1 14 12A2 2 0 1 1 18 12 M12 18A2 2 0 1 1 8 18A2 2 0 1 1 12 18",
                "FullRenderer" => "M12 2L21 7V17L12 22L3 17V7Z M3 7L12 12L21 7 M12 12V22 M7.5 4.5L16.5 9.5",
                "Experiments" => "M9 3H15 M10 3V9L4 19Q3 21 6 21H18Q21 21 20 19L14 9V3 M8 13H16 M10 17H10.2 M14 18H14.2",
                "Mods" => "M3 8H8.2A2.8 2.8 0 1 1 13.8 8H18V12.2A2.8 2.8 0 1 1 18 17.8V21H3V17.2A2.6 2.6 0 1 0 3 12Z",
                "Profiles" => "M5 3H19Q20 3 20 4V21L12 16 4 21V4Q4 3 5 3Z M9 8H15",
                "Tools" => "M14 4Q17 2 20 3L16 7 17 10 20 11 23 7Q24 15 15 15L8 22Q4 24 3 20L11 12Q9 7 14 4Z",
                "Folder" => "M2 6 Q2 4 4 4 H9 L12 7 H20Q22 7 22 9V18Q22 20 20 20H4Q2 20 2 18Z M2 10H22",
                "Arrow" => "M3 12H21 M14 5L21 12 14 19",
                "Open" => "M12 5H5Q3 5 3 7V19Q3 21 5 21H17Q19 21 19 19V12 M13 3H21V11 M21 3L10 14",
                "Refresh" => "M3 4V10H9 M3.3 10Q5 3 12 3Q20 3 21 11 M21 20V14H15 M20.7 14Q19 21 12 21Q4 21 3 13",
                "Play" => "M5 3Q5 1.2 7 2.3L21 11Q22.6 12 21 13L7 21.7Q5 22.8 5 21Z",
                "Dot" => "M19 12A7 7 0 1 1 5 12A7 7 0 1 1 19 12",
                _ => throw new ArgumentException("Unknown icon " + name)
            };
            var geometry = Geometry.Parse(path);
            geometry.Freeze();
            var icon = new Path
            {
                Data = geometry, Width = 24, Height = 24, StrokeThickness = 1.8, StrokeLineJoin = PenLineJoin.Round,
                StrokeStartLineCap = PenLineCap.Round, StrokeEndLineCap = PenLineCap.Round,
                VerticalAlignment = VerticalAlignment.Center, HorizontalAlignment = HorizontalAlignment.Center,
                IsHitTestVisible = false, LayoutTransform = new ScaleTransform(size / 24, size / 24)
            };
            var property = name == "Play" || name == "Dot" ? Shape.FillProperty : Shape.StrokeProperty;
            if (colour != null) icon.SetResourceReference(property, colour);
            else icon.SetBinding(property, new Binding("Foreground") { RelativeSource = new RelativeSource(RelativeSourceMode.FindAncestor, typeof(Button), 1) });
            return icon;
        }
    }
}
