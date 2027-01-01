using System.Linq;

namespace Vint.Launcher
{
    // Launcher choices whose saved name differs from the renderer's value.
    internal sealed class GameLink
    {
        readonly string key;
        internal readonly Values Map = new Values();

        GameLink(string key, string values)
        {
            this.key = key;
            foreach (var pair in values.Split('|'))
            {
                var split = pair.Split('=');
                Map[split[0]] = split.Length > 1 ? split[1] : split[0].ToLowerInvariant();
            }
        }

        static readonly GameLink[] All =
        {
            new GameLink("Language", "English=en|Deutsch=de|Français=fr|Polski=pl|Türkçe=tr|简体中文=zh-CN|繁體中文=zh-TW"),
            new GameLink("FgScheduler", "Immediate|Smooth|Smooth+|EngineHook"),
            new GameLink("Resolution", "4K=3840x2160|1440p=2560x1440|1080p=1920x1080|Game=default"),
            new GameLink("Ultrawide", "Off|Auto (this monitor)=auto|2560x1080 (21:9)=2560x1080|3440x1440 (21:9)=3440x1440|3840x1600 (21:9)=3840x1600|5120x2160 (21:9)=5120x2160|3840x1080 (32:9)=3840x1080|5120x1440 (32:9)=5120x1440"),
            new GameLink("HdrMapper", "Game|PhotopicDRT=photopic|Vanilla+=vanilla plus|PsychoV|Neutral")
        };

        internal static GameLink For(string key) => All.First(x => x.key == key);
        internal static string InterfaceCode(string value) => ToGame("Language", Option.ByKey["Language"].Read(value) ?? "English");
        internal static string ToGame(string key, string value, string fallback = "default") =>
            For(key).Map.TryGetValue(value, out var result) ? result : fallback;
    }
}
