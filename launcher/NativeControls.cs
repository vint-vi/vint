using System.Collections.Generic;

namespace Vint.Launcher
{
    internal static partial class NativeGraphics
    {
        // The first choice is the default when a native INI has no such key.
        // Game language has its own launcher key because Values ignores case.
        static IEnumerable<Option> ControlRows()
        {
            yield return new Option("first_person_fov", "Field of view",
                "Set the horizontal field of view on foot in first person, measured at 16:9 while not aiming.",
                "title|90|95|100|105|110|120");
            yield return new Option("overlay_corner", "Counter corner",
                "Choose where the performance counter and its notices appear.",
                "top_left|top_right|bottom_left|bottom_right");
            yield return new Option("counter_size", "Counter size",
                "Resize the F9 performance panel and notices.", "medium|small|large");
            yield return new Option("overlay_scale", "Menu text size",
                "Resize the text in the F10 menu.", "2|1|3");
            yield return new Option("frame_log_key", "Frame log key",
                "Choose the key that starts and stops recording frame times. F7 to F11 are reserved.",
                "F6|F1|F2|F3|F4|F5|F12|off");
            yield return new Option("game_language", "Game",
                "Choose the language of the game. Auto follows the Windows display language. VINT menus have their own setting.",
                "auto|en|fr|de|it|es|es-mx|pt|pt-br|pl|ru|ja|ko|zh-cn|zh-tw");
            yield return new Option("subtitles", "Subtitles",
                "Show subtitles in the game. This choice takes priority over the saved game's preference.", "On|Off");
        }

        internal static string ControlCaption(string key, string value) => key switch
        {
            "first_person_fov" when value == "title" => "Game default",
            "first_person_fov" when int.TryParse(value, out _) => value + "°",
            "overlay_corner" => value switch {
                "top_left" => "Top left", "top_right" => "Top right",
                "bottom_left" => "Bottom left", "bottom_right" => "Bottom right", _ => null
            },
            "counter_size" => value switch {
                "small" => "Small", "medium" => "Medium", "large" => "Large", _ => null
            },
            "overlay_scale" => value switch {
                "1" => "Small", "2" => "Medium", "3" => "Large", _ => null
            },
            "frame_log_key" when value == "off" => "Off",
            "game_language" => value switch {
                "auto" => "Auto (Windows)", "en" => "English", "fr" => "Français", "de" => "Deutsch",
                "it" => "Italiano", "es" => "Español", "es-mx" => "Español (México)",
                "pt" => "Português", "pt-br" => "Português (Brasil)", "pl" => "Polski", "ru" => "Русский",
                "ja" => "日本語", "ko" => "한국어", "zh-cn" => "简体中文", "zh-tw" => "繁體中文", _ => null
            },
            _ => null
        };
    }
}
