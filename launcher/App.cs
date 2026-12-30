using System;
using System.Reflection;
using System.Windows;
using System.Windows.Media;

[assembly: AssemblyTitle("VINT Launcher")]
[assembly: AssemblyProduct("VINT")]
[assembly: AssemblyDescription("VINT desktop launcher")]
[assembly: AssemblyVersion("1.0.0.0")]
[assembly: AssemblyFileVersion("1.0.0.0")]

namespace Vint.Launcher
{
    internal sealed class App : Application
    {
        internal App()
        {
            Resources.Source = new Uri("pack://application:,,,/Theme.xaml");
        }

        [STAThread]
        public static void Main(string[] args)
        {
            if (PadReader.RunChild(args)) return;
            try
            {
                var app = new App();
                var shell = new Shell();
                shell.Loaded += (_, _) => shell.Initialise(AppDomain.CurrentDomain.BaseDirectory);
                app.Run(shell);
            }
            catch (Exception e)
            {
                var log = LauncherFault.Record(System.IO.Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "logs"), e);
                var message = e.GetBaseException().Message;
                if (log != null) message += "\n\nDiagnostic details saved in logs/" + log;
                MessageBox.Show(message, "VINT Launcher", MessageBoxButton.OK, MessageBoxImage.Error);
            }
        }
    }
}
