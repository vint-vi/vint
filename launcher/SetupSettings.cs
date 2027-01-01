using System;
using System.Collections.Generic;
using System.Globalization;
using System.Linq;

namespace Vint.Launcher
{
    internal sealed partial class FullRenderer
    {
        // These F10 choices have no exact launcher value. Keep their validated
        // wire values in the same local override layer as Ultra and split fog.
        // Unknown future values stay in the native file, never in an import.
        static bool ExtraValue(string field, string value)
        {
            if (string.IsNullOrEmpty(value) || value.IndexOf('\0') >= 0) return false;
            bool Between(int min, int max) =>
                int.TryParse(value, NumberStyles.None, CultureInfo.InvariantCulture, out int n) && n >= min && n <= max;
            return field switch
            {
                "internal_resolution" => value == "2880p",
                "fps_cap" => value == "auto" || System.Text.RegularExpressions.Regex.IsMatch(value, @"\A[0-9]{1,4}\.[0-9]{1,3}\z") &&
                    decimal.TryParse(value, NumberStyles.AllowDecimalPoint, CultureInfo.InvariantCulture, out var rate)
                    && rate >= 20 && rate <= 1000,
                "fsr_sharpness" or "overlay_opacity" => Between(0, 100),
                "hdr_peak" => Between(200, 10000),
                "hdr_game_white" or "hdr_ui_white" => Between(80, 500),
                "interface_language" => value is "it" or "es" or "pt-br" or "ru" or "ja" or "ko",
                _ => false
            };
        }

        static bool UnknownChoice(string field, string value)
        {
            if (field.StartsWith("title.", StringComparison.Ordinal))
            {
                string shared = Graphics.FirstOrDefault(p => "title." + p.Value == field).Key;
                return shared != null ? !Level(shared, field, value)
                    : value != "title" && !NativeGraphics.Choices(field).Contains(value);
            }
            var option = NativeGraphics.Options.FirstOrDefault(x => NativeField(x) == field);
            if (option != null) return option.Read(value) == null;
            string key = SharedFields.FirstOrDefault(p => p.Value == field).Key;
            return key != null && FromNative(Option.ByKey[key], value) == null;
        }

        // A save captures what Play would use, including unsaved F10 choices.
        // Do not mutate preferences or assign new edit IDs to the live state.
        internal static Values CaptureSetup(Values source, Values view, Values native)
        {
            var copy = new Values(source);
            if (native == null || native.Count == 0) return copy;
            foreach (var pair in SharedFields)
            {
                string key = pair.Key, field = pair.Value;
                if (key == "Console")
                {
                    if (view[key] is "PS5" or "PS5 Pro" or "Series S" or "Series X")
                        copy[Local(field)] = view[key] + "|" + copy["Console"];
                    continue;
                }
                copy.Remove(Local(field));
                if (Option.ByKey[key].Read(view[key]) is string choice) copy[key] = choice;
                else if (ExtraValue(field, native[field])) copy[Local(field)] = native[field];
            }
            foreach (var pair in Graphics)
            {
                string field = "title." + pair.Value;
                if (!native.ContainsKey(field)) RecordEdit(copy, pair.Key, "Profile");
                else if (Level(pair.Key, field, native[field])) RecordEdit(copy, pair.Key, native[field]);
            }
            foreach (var option in NativeGraphics.Options)
            {
                string field = NativeField(option);
                string choice = native.ContainsKey(field) ? option.Read(native[field]) : option.Values[0];
                if (choice != null) RecordEdit(copy, option.Key, choice);
            }
            return copy;
        }

        static bool Level(string key, string field, string value) => value is "Profile" or "title" ||
            NativeGraphics.Choices(field).Contains(value) &&
            (!NativeGraphics.Advanced(field) || Option.ByKey[key].Values.Contains(value));

        // Portable files share the launcher's FullValue_* names. Basis suffixes
        // and edit IDs are machine-local and regenerated when applying a setup.
        internal static Values SetupChoices(Values source, bool slot)
        {
            var result = new Values();
            foreach (var option in Option.All.Where(o => slot ? o.Portable : o.Exportable))
                result[option.Key] = source[option.Key];
            var local = new Values();
            IncludeNativeEdits(local, source);
            foreach (var pair in SharedFields)
            {
                string field = pair.Value;
                if (slot && !Option.ByKey[pair.Key].Portable) continue;
                if (field == "vint_profile" && local.ContainsKey(field))
                    result[Local(field)] = FromNative(Option.ByKey["Console"], local[field]);
                else if (ExtraValue(field, local[field])) result[Local(field)] = local[field];
            }
            foreach (var pair in Graphics)
            {
                string field = "title." + pair.Value;
                if (local.ContainsKey(field)) result[Local(field)] = local[field];
                else if (source[Local(field)] == "Profile" + Basis(source, pair.Key)) result[Local(field)] = "Profile";
            }
            foreach (var option in NativeGraphics.Options)
            {
                string field = NativeField(option);
                result[Local(field)] = option.Read(local[field]) ?? option.Values[0];
            }
            return result;
        }

        internal static void ReadSetupRows(Values source, Values changes, bool slot)
        {
            foreach (var pair in SharedFields)
            {
                if (slot && !Option.ByKey[pair.Key].Portable) continue;
                string key = Local(pair.Value), value = source[key];
                if (pair.Value == "vint_profile" && value is "PS5" or "PS5 Pro" or "Series S" or "Series X"
                    || ExtraValue(pair.Value, value)) changes[key] = value;
            }
            foreach (var pair in Graphics)
            {
                string field = "title." + pair.Value, key = Local(field);
                if (Level(pair.Key, field, source[key])) changes[key] = source[key];
            }
            foreach (var option in NativeGraphics.Options)
            {
                string key = Local(NativeField(option));
                if (source.ContainsKey(key) && option.Read(source[key]) is string value) changes[key] = value;
            }
        }

        internal static string ImportNote(IDictionary<string, string> changes) =>
            changes != null && NativeGraphics.Options.Any(o => !changes.ContainsKey(Local(NativeField(o))))
                ? " Renderer settings missing from this setup will keep their current values." : "";

        internal static void ApplySetup(Values target, Values changes, Values native)
        {
            bool console = changes.ContainsKey("Console") || changes.ContainsKey(Local("vint_profile"));
            var before = new Values();
            IncludeNativeEdits(before, target);
            foreach (var pair in changes)
                if (!pair.Key.StartsWith("FullValue_", StringComparison.Ordinal)) target[pair.Key] = pair.Value;
            // Changing the console discards title overrides. Apply this first,
            // then rebuild only validated overrides against the new basis.
            if (console)
                RecordEdit(target, "Console", changes.TryGetValue(Local("vint_profile"), out var profile) ? profile : null);
            foreach (var pair in changes)
                if (pair.Key != "Console" && Option.ByKey.ContainsKey(pair.Key)) RecordEdit(target, pair.Key);
            foreach (var pair in SharedFields)
                if (pair.Key != "Console" && changes.TryGetValue(Local(pair.Value), out var value))
                    RecordEdit(target, pair.Key, value);
            foreach (var pair in Graphics)
                if (changes.TryGetValue(Local("title." + pair.Value), out var value)) RecordEdit(target, pair.Key, value);
            foreach (var option in NativeGraphics.Options)
            {
                string field = NativeField(option);
                if (changes.TryGetValue(Local(field), out var value)) RecordEdit(target, option.Key, value);
                else if (console && field.StartsWith("title.", StringComparison.Ordinal) ||
                    changes.ContainsKey(Fog) && FogFields.Contains(field))
                {
                    // Legacy setups have no split fog or Direct-only title
                    // rows. Restore those overrides after the broad edits.
                    string previous = native == null ? before[field] : native[field];
                    if (previous.Length == 0 && FogFields.Contains(field)) RecordEdit(target, option.Key, "Profile");
                    else if (option.Read(previous) is string choice) RecordEdit(target, option.Key, choice);
                }
            }
        }

        internal static void ResetSetup(Values s, Section? page)
        {
            var defaults = Preferences.Defaults();
            foreach (var opt in Option.All.Where(x => page.HasValue ? x.Page == page.Value : x.Portable))
            {
                if (page.HasValue && (opt.Key == "Console" || LocalTitleOption(opt.Key)))
                    RecordEdit(s, opt.Key, defaults[opt.Key]);
                else
                {
                    s[opt.Key] = defaults[opt.Key];
                    RecordEdit(s, opt.Key);
                }
            }
            foreach (var opt in NativeGraphics.Options.Where(x => !page.HasValue || x.Page == page.Value))
                RecordEdit(s, opt.Key, opt.Values[0]);
            if (!page.HasValue)
            {
                s["Extra"] = "";
                s["Profile"] = defaults["Profile"];
            }
        }
    }
}
