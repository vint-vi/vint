using System;
using System.Collections.Generic;
using System.Linq;

namespace Vint.Launcher
{
    // Only the native renderer can use these choices. They never enter
    // Option.All, portable exports, or the normal renderer's environment.
    internal static partial class NativeGraphics
    {
        sealed class Row
        {
            internal readonly string Key, Group, Label, Help, Risk;
            internal readonly string[] Choices, Profiles, Preset;

            internal Row(string key, string group, string label, string help, string choices, string profiles, string risk, string preset)
            {
                Key = key;
                Group = group;
                Label = label;
                Help = help.Replace("; ", ". ").Replace(": ", ". ");
                Choices = choices.Split('|');
                Profiles = profiles.Split('|');
                Risk = risk;
                Preset = preset.Length == 0 ? Array.Empty<string>() : preset.Split('|');
            }
        }

        static readonly Dictionary<string, Row> Rows = Catalog().ToDictionary(row => row.Key);
        internal static bool Advanced(string field) => Rows.TryGetValue(field, out var row) && row.Risk.Length > 0;
        internal static string[] Choices(string field) => Rows.TryGetValue(field, out var row) ? row.Choices : Array.Empty<string>();
        // The side effects of the F10 quality row are generated directly by
        // knobs::preset_choice. In particular Low uses Medium sun cascades.
        internal static IEnumerable<string> PresetFields => Rows.Values.Where(row => row.Preset.Length > 0).Select(row => row.Key);

        internal static string PresetValue(string field, string level)
        {
            int index = level switch { "low" => 0, "medium" => 1, "high" => 2, "ultra" => 3, _ => -1 };
            return index >= 0 && Rows.TryGetValue(field, out var row) && row.Preset.Length > index ? row.Preset[index] : "title";
        }

        internal static string ProfileValue(string field, string profile)
        {
            int index = profile switch { "series-s" => 0, "series-x" => 1, "ps5" => 2, "ps5-pro" => 3, _ => -1 };
            return index >= 0 && Rows.TryGetValue(field, out var row) ? row.Profiles[index] : "title";
        }

        internal static readonly Option[] Options = Additional().ToArray();

        static IEnumerable<Option> Additional()
        {
            const Section page = Section.FullRenderer;
            const string video = "Display and scaling", camera = "Camera effects";
            yield return new Option(page, video, "present", "Presentation",
                "V-Sync waits for the display. VRR allows tearing when variable refresh is unavailable.", "tearing|vsync", null);
            yield return new Option(page, video, "fsr4_model", "FSR 4 model",
                "Auto lets AMD choose for your GPU. INT8 Lite uses fewer passes.", "auto|int8|int8-lite", null);
            yield return new Option(page, camera, "effect_aim_vignette", "Aiming and speed vignette",
                "Darken the corners when aiming or driving fast. Takes effect on the next launch.", "On|Off", null);
            yield return new Option(page, camera, "effect_dark_edges", "Dark edges",
                "Add the dark gradient around the screen on the next launch.", "Off|On", null);
            yield return new Option(page, camera, "effect_heat_haze", "Heat haze",
                "Show shimmering air over hot surfaces on the next launch.", "Off|On", null);
            yield return new Option(page, "World and textures", "texture_detail", "Texture detail scale",
                "Lower percentages reduce the distance at which the game requests the finest texture level.", "100|90|80|70|60|50", null);
            foreach (var row in Rows.Values)
            {
                if (row.Risk.Length > 0 || FullRenderer.Graphics.ContainsValue(row.Key.Substring(6))) continue;
                string group = row.Group switch {
                    "Light" or "Shadows" or "Ray tracing" or "Reflections" => "Lighting and shadows",
                    "Fog and air" or "Water" or "Hair and particles" => "Water and effects",
                    "Camera effects" => camera,
                    _ => "World and textures"
                };
                string label = row.Key switch {
                    "title.screen_space_sun" => "Screen-space sun shadows",
                    "title.height_map_sun" => "Height-map sun shadows",
                    "title.tinted_alpha_occlusion" => "Tinted glass shadows",
                    "title.texture_upgrades" => "Texture upgrades per frame",
                    "title.hair" => "Hair quality",
                    "title.rt_structure" => "Ray tracing detail",
                    _ => row.Label
                };
                yield return new Option(page, group, row.Key, label, row.Help, "Profile|title|" + string.Join("|", row.Choices), null);
            }
        }
    }
}
