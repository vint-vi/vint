using System;
using System.Linq;

namespace Vint.Launcher
{
    // Turn launcher choices into the variables that the renderer reads.
    internal static class LaunchPlan
    {
        internal static void ApplyPalette(Values e, string name)
        {
            // Purple is the historic default INI token. Do not change it on disk.
            string pair = name switch
            {
                "Red" => "#ED1C24 #161619", "Midnight" => "#38BDF8 #131A24", "Santos" => "#34D399 #161B19",
                "Gold" => "#EAB308 #121216", "Synth" => "#EC4899 #180E26", "Slate" => "#CBD5E1 #1C1D21",
                _ => "#FFD3FF #26263D"
            };
            if (name == "Red" || name == "Santos" || name == "Gold") e["VINT_THEME"] = "red";
            e["VINT_THEME_ACCENT"] = pair.Substring(0, 7);
            e["VINT_THEME_BG"] = pair.Substring(8);
        }

        // Everything the renderer accepts from the Advanced switches field.
        static readonly string[] Variables = {
            "VINT_DATA_DIR", "VINT_FSR_FG_VERSION", "VINT_EXPOSURE", "VINT_THEME_ACCENT", "VINT_THEME_BG",
            "VINT_OWNED_ADDONS", "VINT_DS_TRIGGER_STRENGTH", "VINT_DS_HAPTICS", "VINT_HAPTICS_GAIN_DB"
        };

        internal static bool Allowed(string key) => Variables.Contains(key, StringComparer.OrdinalIgnoreCase);

        internal static void ApplyPlayOverrides(Values env, Values settings)
        {
            // Keep both-on implicit, as in the original standard renderer.
            bool ultimate = settings["Ultimate"] == "On";
            bool vintage = settings["VintageViceCity"] == "On";
            if (!ultimate || !vintage)
                env["VINT_OWNED_ADDONS"] = ultimate ? "ultimate" : vintage ? "vintage" : "0";
            ApplyOverrides(env, settings["Extra"]);
        }

        internal static void ApplyOverrides(Values env, string text)
        {
            foreach (var token in Preferences.CleanExtra(text).Split(';'))
            {
                int separator = token.IndexOf('=');
                if (separator <= 0) continue;
                string key = token.Substring(0, separator).ToUpperInvariant();
                string value = token.Substring(separator + 1).Trim();
                if (Allowed(key)) env[key] = value;
            }
        }
    }
}
