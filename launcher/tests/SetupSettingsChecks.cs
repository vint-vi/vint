using System.Linq;
using System.Web.Script.Serialization;

namespace Vint.Launcher.Tests
{
    static partial class FullRendererChecks
    {
        static void CheckSavedSetups()
        {
            var hw = new Hardware { Height = 1440, Width = 2560 };
            var source = Preferences.Defaults();
            FullRenderer.RecordEdit(source, "Console", "PS5");
            FullRenderer.RecordEdit(source, "D_reflection_quality", "ultra");
            FullRenderer.RecordEdit(source, "D_rt_directional_shadows", "ultra");
            FullRenderer.RecordEdit(source, "D_lod_scale", "1.25");
            foreach (var option in NativeGraphics.Options)
                FullRenderer.RecordEdit(source, option.Key, option.Values.Last());
            FullRenderer.RecordEdit(source, "title.volumetrics_lighting", "low");
            var expected = FullRenderer.NativeOptions(source, hw);
            var file = Preferences.Export(source);
            var slot = Slot.From(source, true);
            var imported = Preferences.Import(file.Serialize());
            Check(FullRenderer.ImportNote(imported) == "" && file.Keys.All(k => !k.StartsWith("FullEdit_")),
                "exports include the Direct catalogue and omit local revisions");
            var restored = Preferences.Defaults();
            Preferences.ApplySetup(restored, imported);
            var loaded = Preferences.Defaults();
            slot.Apply(loaded, true);
            foreach (var target in new[] { restored, loaded, Preferences.Load(restored.Serialize()) })
            {
                var actual = FullRenderer.NativeOptions(target, hw);
                foreach (var option in NativeGraphics.Options)
                {
                    string field = FullRenderer.NativeField(option);
                    Check(actual.ContainsKey(field) && actual[field] == expected[field], "Direct setup round trip for " + field);
                }
                Check(actual["title.rt_sun"] == "ultra" && actual["title.draw_distance"] == "1.25" && actual["vint_profile"] == "ps5" && actual["title.reflections"] == "ultra" &&
                    actual["title.volumetrics_lighting"] == "low" && actual["title.volumetrics_raymarch"] == "ultra" &&
                    actual["_edit.present"] != expected["_edit.present"], "profile, Ultra and split fog survive with fresh edits");
            }

            var legacy = Preferences.Import("Console=Series X\nD_volumetrics_quality=medium\nFullValue_texture_detail=bad\n" +
                "FullEdit_present=unsafe\nFullValue_storage_mode=full\nFullValue_title_future=unsafe\n");
            foreach (var bad in new[] { "60.", "59.9999", "60.1\0" })
                Check(!Preferences.Import("FullValue_fps_cap=" + bad).ContainsKey("FullValue_fps_cap"),
                    "import rejects cap formats unavailable to the renderer");
            var untouched = Preferences.Defaults();
            Preferences.ApplySetup(untouched, legacy);
            Check(!FullRenderer.NativeOptions(untouched, hw).ContainsKey("title.volumetrics_raymarch"),
                "legacy imports retain inherited fog when no override existed");
            Check(legacy.Count == 2 && FullRenderer.ImportNote(legacy).Length > 0,
                "legacy import explains missing rows and skips unknown or invalid keys");
            Preferences.ApplySetup(restored, legacy);
            var afterLegacy = FullRenderer.NativeOptions(restored, hw);
            Check(NativeGraphics.Options.All(o => afterLegacy[FullRenderer.NativeField(o)] == expected[FullRenderer.NativeField(o)]),
                "legacy console and combined fog do not discard independent Direct choices");
            FullRenderer.ResetSetup(restored, null);
            var defaults = Preferences.Export(restored);
            Check(NativeGraphics.Options.All(o => defaults["FullValue_" + FullRenderer.NativeField(o).Replace('.', '_')] == o.Values[0]),
                "reset returns every Direct row to its default");

            var s = Preferences.Defaults();
            var snapshot = new JavaScriptSerializer().Serialize(FullRenderer.NativeOptions(s, hw));
            const string ini = "console_profile = ps5\ninternal_resolution = 2880p\nfps_cap = 59.94\npresent = vsync\n" +
                "title.reflections = ultra\ntitle.terrain = low\nfsr_sharpness = 37\ninterface_language = ja\n";
            var view = FullRenderer.Project(s, hw, ini, snapshot, out var raw);
            Check(view["Resolution"] == "2880p" && view["D_upscaler_sharpening"] == "37" && view["present"] == "vsync",
                "show F10-only values without falling back to stale launcher defaults");
            var capture = FullRenderer.CaptureSetup(s, view, raw);
            var saved = Preferences.Import(Preferences.Export(capture).Serialize());
            var fresh = Preferences.Defaults();
            Preferences.ApplySetup(fresh, saved);
            var preview = FullRenderer.Project(fresh, hw, "", "", out var actualRaw);
            Check(preview["Resolution"] == "2880p" && preview["FrameRate"] == "59.94" && actualRaw["fsr_sharpness"] == "37" &&
                actualRaw["title.reflections"] == "ultra" && actualRaw["title.terrain"] == "low" && actualRaw["interface_language"] == "ja" &&
                actualRaw["present"] == "vsync" && !s.ContainsKey("FullEdit_present"), "capture a projected setup without changing the source");
            const string future = "internal_resolution = 3600p\ntitle.reflections = cinematic\ntexture_detail = 95\nfps_cap = display\n";
            var unknown = FullRenderer.Project(s, hw, future, "{\"internal_resolution\":\"1080p\"}", out _);
            Check(unknown["Resolution"] == "3600p" && unknown["D_reflection_quality"] == "cinematic" &&
                unknown["texture_detail"] == "95" && unknown["FrameRate"] == "display", "unknown choices survive a changed snapshot");
            s["Resolution"] = "1440p";
            FullRenderer.RecordEdit(s, "Resolution");
            FullRenderer.Project(s, hw, future, snapshot, out var changed);
            Check(changed["internal_resolution"] == "1440p" && changed["texture_detail"] == "95" &&
                changed["title.reflections"] == "cinematic", "only the explicitly edited field supersedes an unknown F10 value");
            Check(Option.ByKey["FrameRate"].Caption("Profile") == "60 (recommended)" &&
                Option.ByKey["FrameRate"].Caption("60") == "60 (recommended)" &&
                FullRenderer.NativeOptions(Preferences.Load("FrameRate=Auto"), hw)["fps_cap"] == "60",
                "legacy launcher Auto means 60, independent of F10 Auto");
        }
    }
}
