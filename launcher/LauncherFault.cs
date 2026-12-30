using System;
using System.Diagnostics;
using System.IO;
using System.Text;

namespace Vint.Launcher
{
    // Store only exception types and method names. Exception messages, paths,
    // command lines and the native progress text may all contain personal data.
    internal static class LauncherFault
    {
        internal static string Record(string folder, Exception error, FullRendererStatus progress = null)
        {
            try
            {
                Paths.CheckOutput(folder);
                Directory.CreateDirectory(folder);
                string name = "launcher-error-" + DateTime.UtcNow.ToString("yyyyMMdd-HHmmss-fff") +
                    "-" + Guid.NewGuid().ToString("N").Substring(0, 8) + ".log";
                using var stream = new FileStream(Path.Combine(folder, name), FileMode.CreateNew, FileAccess.Write, FileShare.Read);
                using var output = new StreamWriter(stream, new UTF8Encoding(false));
                output.WriteLine("VINT Launcher {0:O} {1}", DateTime.UtcNow, typeof(App).Module.ModuleVersionId);
                if (progress != null)
                    output.WriteLine("Preparation stage {0}/{1}, group {2}/{3}, units {4}/{5}",
                        progress.StageIndex, progress.StageCount, progress.GroupIndex, progress.GroupCount, progress.Done, progress.Total);
                for (int depth = 0; error != null && depth < 6; ++depth, error = error.InnerException)
                {
                    output.WriteLine(error.GetType().FullName);
                    var stack = new StackTrace(error, false);
                    for (int i = 0; i < Math.Min(48, stack.FrameCount); ++i)
                    {
                        var frame = stack.GetFrame(i);
                        var method = frame?.GetMethod();
                        if (method != null)
                            output.WriteLine("  {0}.{1} IL {2:x}", method.DeclaringType?.FullName, method.Name, frame.GetILOffset());
                    }
                }
                return name;
            }
            catch (Exception) { return null; } // Reporting must not obscure the original error.
        }
    }

    // System.Progress posts on the dispatcher, outside RunFullRenderer's
    // await/catch. Isolate only painting failures, never supervision failures.
    internal sealed class PreparationDisplay
    {
        bool reported;

        internal void Update(FullRendererStatus step, Action draw, string logs)
        {
            try { draw(); }
            catch (Exception error) when (error is NullReferenceException || error is InvalidOperationException)
            {
                if (reported) return;
                reported = true;
                LauncherFault.Record(logs, error, step);
            }
        }
    }
}
