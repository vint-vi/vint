using System;
using System.Linq;
using System.Web.Script.Serialization;

namespace Vint.Launcher.Tests
{
    static partial class FullRendererChecks
    {
        static void CheckNativeControls(Hardware hw)
        {
            var rows = new[] {
                ("first_person_fov", "first_person_fov", "title", "105"),
                ("overlay_corner", "overlay_corner", "top_left", "bottom_right"),
                ("counter_size", "counter_size", "medium", "large"),
                ("overlay_scale", "overlay_scale", "2", "1"),
                ("frame_log_key", "frame_log_key", "F6", "F12"),
                ("game_language", "language", "auto", "es-mx"),
                ("subtitles", "subtitles", "On", "Off")
            };
            var json = new JavaScriptSerializer();
            var settings = Preferences.Defaults();
            var previous = json.Serialize(FullRenderer.NativeOptions(settings, hw));
            var empty = FullRenderer.Project(settings, hw, "", "", out _);
            foreach (var (key, field, initial, chosen) in rows)
            {
                var option = NativeGraphics.Options.Single(o => o.Key == key);
                Check(option.Page == Section.Controls && option.Values[0] == initial && empty[key] == initial,
                    "default and owner of " + key);
                Check(FullRenderer.NativeField(option) == field && option.Read(chosen) == chosen,
                    "valid native value for " + key);
                Check(option.Values.Select(option.Caption).Distinct().Count() == option.Values.Length,
                    "distinct labels for " + key);
                FullRenderer.RecordEdit(settings, key, chosen);
            }
            var desired = FullRenderer.NativeOptions(settings, hw);
            string file = FullRenderer.MergeSettings("interface_language = de\n", previous, desired);
            var written = FullRenderer.ReadNative(file);
            Check(written["interface_language"] == "de" && written["language"] == "es-mx" &&
                !written.ContainsKey("game_language"), "game language does not change the menu language");
            var slot = Preferences.Defaults();
            Slot.From(settings, false).Apply(slot, false);
            var imported = Preferences.Defaults();
            Preferences.ApplySetup(imported, Preferences.Import(Preferences.Export(settings).Serialize()));
            foreach (var (key, field, _, chosen) in rows)
            {
                foreach (var saved in new[] { written, FullRenderer.NativeOptions(slot, hw), FullRenderer.NativeOptions(imported, hw) })
                    Check(chosen.Equals(saved[field], StringComparison.OrdinalIgnoreCase), "written and portable " + key);
            }

            var snapshot = json.Serialize(desired);
            const string changed = "language = ja\ninterface_language = fr\nfirst_person_fov = 95\n" +
                "overlay_corner = top_right\ncounter_size = small\noverlay_scale = 3\nframe_log_key = off\nsubtitles = on\n";
            var view = FullRenderer.Project(settings, hw, changed, snapshot, out var native);
            Check(view["game_language"] == "ja" && view["Language"] == "Français" && view["subtitles"] == "On" &&
                view["first_person_fov"] == "95" && view["counter_size"] == "small" && view["overlay_scale"] == "3" &&
                view["overlay_corner"] == "top_right" && view["frame_log_key"] == "off", "F10 wins after delivery");
            FullRenderer.RecordEdit(settings, "game_language", "pt-br");
            FullRenderer.Project(settings, hw, changed, snapshot, out native);
            Check(native["language"] == "pt-br" && native["interface_language"] == "fr" &&
                native["overlay_corner"] == "top_right", "later edit changes only the game language");
            var legacy = FullRenderer.Project(Preferences.Defaults(), hw, "overlay_scale = 3\n", previous, out _);
            Check(legacy["counter_size"] == "large", "old counter size follows menu scale when absent");
            Check(NativeGraphics.Options.Single(o => o.Key == "frame_log_key").Read("F9") == null &&
                NativeGraphics.Options.Single(o => o.Key == "first_person_fov").Read("115") == null,
                "exclude reserved keys and unsupported field-of-view values");
        }
    }
}
