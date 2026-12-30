using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.IO;
using System.Linq;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Threading;

namespace Vint.Launcher
{
    internal partial class Shell : Window
    {
        internal Store Files;
        internal Values Settings;
        Values lastSync;
        internal Hardware Machine;
        internal Title Game;
        internal Section Current;
        internal bool Busy, Running;
        internal bool EnginePresent, HasDenoiser;
        string rootFolder;
        string gameError, slotsError;
        Dictionary<string,Slot> slots;
        readonly Dictionary<Section,Button> tabs = new Dictionary<Section,Button>();
        readonly List<(Border Line, TextBlock Caption)> dividers = new List<(Border, TextBlock)>();
        readonly Dictionary<Section,(StackPanel Panel, string Stamp)> pages =
            new Dictionary<Section,(StackPanel Panel, string Stamp)>();
        readonly StackPanel transient = new StackPanel();
        internal StackPanel ContentStack { get; private set; }
        readonly DispatcherTimer saving = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(350) };
        readonly DispatcherTimer findDelay = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(95) };
        readonly DispatcherTimer toast = new DispatcherTimer { Interval = TimeSpan.FromSeconds(6) };
        readonly SemaphoreSlim write = new SemaphoreSlim(1, 1);
        Section previous;
        readonly Dictionary<(Section Page, bool Setup), double> pageOffsets =
            new Dictionary<(Section, bool), double>();
        bool updatingSearch, firstLoad = true, mini, twoColumns, shortRail, wide, closing, closeWhenClean, refreshing;
        int revision, persisted, noticeVersion;
        TaskCompletionSource<bool> answer;
        IInputElement lastFocus;

        internal Shell()
        {
            InitializeComponent();
            SetupPad();
            SetupMotion();
            Minimise.Click += (_, _) => SystemCommands.MinimizeWindow(this);
            Maximise.Click += (_, _) =>
            {
                if (WindowState == WindowState.Maximized) SystemCommands.RestoreWindow(this);
                else SystemCommands.MaximizeWindow(this);
            };
            CloseWindow.Click += (_, _) => SystemCommands.CloseWindow(this);
            StateChanged += (_, _) => { UpdateCaption(); FitNativeFrame(); };
            LocationChanged += (_, _) => FitNativeFrame();
            SizeChanged += (_, _) => FitNativeFrame();
            DpiChanged += (_, _) => FitNativeFrame();
            ContentStack = transient;
            PageHost.Children.Add(transient);
            var work = SystemParameters.WorkArea;
            Width = Math.Min(Width, Math.Max(MinWidth, work.Width - 48));
            Height = Math.Min(Height, Math.Max(MinHeight, work.Height - 48));
            Root.SizeChanged += (_, e) => Resize(e.NewSize.Width, e.NewSize.Height);
            RailPlay.Click += (_, _) => Play();
            PrepCheck.Click += (_, _) => CheckOrDetails();
            PrepAction.Click += (_, _) => SetupAction();
            Dismiss.Click += (_, _) => HideNotice();
            Retry.Click += async (_, _) =>
            {
                if (revision == persisted || await Ask("Reload settings?", "Discard unsaved changes and read the settings on disk.", "Reload"))
                    Initialise(rootFolder);
            };
            Accept.Click += (_, _) => EndDialog(true);
            Cancel.Click += (_, _) => EndDialog(false);
            Skip.Click += (_, _) => EndSkipped();
            Search.TextChanged += (_, _) => SearchChanged();
            ClearSearch.Click += (_, _) => EndSearch();
            Search.GotKeyboardFocus += (_, _) => Shortcut.Visibility = Visibility.Collapsed;
            Search.LostKeyboardFocus += (_, _) => Shortcut.Visibility = Shown(padLayer == null && Search.Text.Length == 0 && !mini);
            PreviewKeyDown += OnShortcut;
            Closing += OnClosing;
            Closed += (_, _) => { closed = true; CancelRunnerCheck(); };
            Activated += (_, _) =>
            {
                if (!firstLoad && !Busy && !Running && answer == null && revision == persisted) RefreshGame();
                RefreshMods();
            };
            saving.Tick += async (_, _) => { saving.Stop(); await Flush(); };
            toast.Tick += (_, _) => HideNotice();
            findDelay.Tick += (_, _) => { findDelay.Stop(); if (Current == Section.Search) Draw(); };
            foreach (Section tab in Enum.GetValues(typeof(Section)))
            {
                if (tab == Section.Search) continue;
                var button = new Button { Style = StyleOf("Nav") };
                var target = tab;
                button.Click += (_, _) => Navigate(target);
                AutomationProperties.SetName(button, Label(tab));
                tabs.Add(tab, button);
                if (tab == Section.Display) Divide("Game settings");
                if (tab == Section.System) Divide("VINT");
                Nav.Children.Add(button);
            }
            void Divide(string text)
            {
                var line = new Border { Background = BrushOf("RailActive"), Height = 1 };
                var caption = LabelText(text, 12, "Dim", FontWeights.SemiBold);
                dividers.Add((line, caption));
                Nav.Children.Add(line);
                Nav.Children.Add(caption);
            }
            Resize(Width, Height);
            SetBusy(true);
            ContentStack.Children.Add(LabelText("Reading settings…", 15, "Muted"));
        }

        // React to native state changes too, including title double-click and Win+Arrow.
        internal void UpdateCaption()
        {
            bool maximised = WindowState == WindowState.Maximized;
            string text = maximised ? "Restore" : "Maximise";
            AutomationProperties.SetName(Maximise, text);
            Maximise.ToolTip = text;
            MaximiseGlyph.Data = Geometry.Parse(maximised
                ? "M0.5 2.5 H8.5 V10.5 H0.5 Z M2.5 2.5 V0.5 H10.5 V8.5 H8.5"
                : "M0.5 0.5 H10.5 V10.5 H0.5 Z");
        }

        internal async void Initialise(string root)
        {
            bool startup = firstLoad;
            CancelRunnerCheck();
            runnerStatus = null;
            rootFolder = root;
            saving.Stop(); HideNotice(); SetBusy(true);
            try
            {
                var hw = Task.Run(Hardware.Detect);
                var storage = await Task.Run(() =>
                {
                    var store = new Store(root);
                    return (store, settings: store.Load());
                });
                var machine = await hw;
                await LoadState(storage.store, storage.settings, machine);
                if (startup && EnginePresent && AutomaticUpdates && !closed)
                    _ = CheckRunnerAsync(true);
            }
            catch (Exception e)
            {
                Notify(e.Message, true, true);
                Status.Text = "Couldn’t read settings";
                ContentStack.Children.Clear();
            }
            finally { SetBusy(false); }
        }

        // Store and hardware are injected by the offline render harness.
        internal async Task LoadState(Store store, Values settings, Hardware hardware)
        {
            var state = await Task.Run(() =>
            {
                string error = null, profileError = null;
                Title title = null;
                if (settings["GameDir"].Length > 0)
                {
                    try
                    {
                        title = settings["FullRenderer"] == "On" ? Launcher.Title.Read(settings["GameDir"])
                            : new Runtime(store, settings, hardware, true).Title;
                    }
                    catch (Exception e) { error = e.Message; }
                }
                Dictionary<string,Slot> saved = null;
                try { saved = store.ReadSlots(); }
                catch (Exception e) { profileError = e.Message; }
                return (title, error, saved, profileError, hasEngine: File.Exists(store.Engine),
                    denoiser: File.Exists(Path.Combine(store.Bin, @"fsr\amd_fidelityfx_denoiser_dx12.dll")));
            });
            rootFolder = store.Root;
            ClearFullState();
            Files = store; Settings = settings; lastSync = new Values(settings); Machine = hardware; Game = state.title;
            foreach (var page in pages.Values) PageHost.Children.Remove(page.Panel);
            pages.Clear();
            pageOffsets.Clear();
            HasDenoiser = state.denoiser; EnginePresent = state.hasEngine;
            gameError = state.error; slots = state.saved; slotsError = state.profileError;
            revision = persisted = 0;
            nativeIni = nativeSnapshot = "";
            ReloadNative();
            ShowVersion();
            Status.Text = "Settings loaded";
            SetBusy(false);
            if (firstLoad) Navigate(Section.Overview);
            else Draw();
            firstLoad = false;
            if (!EnginePresent) Notify(@"Missing bin\vint.exe. Use the launcher in the extracted VINT package.", true, true);
            else if (gameError != null) Notify(gameError, true);
        }

        // A player can undo an F10 adjustment in the launcher by choosing the
        // original value. Even when it equals launcher-wrote.ini it must win.
        HashSet<string> EditedKeys() => new HashSet<string>(
            Option.All.Where(o => Settings[o.Key] != lastSync[o.Key]).Select(o => o.Key));

        async void RefreshGame()
        {
            if (refreshing || Running || Settings == null) return;
            if (FullSelected)
            {
                if (!Preparing && ReloadNative()) Draw(true);
                return;
            }
            if (Game == null) return;
            refreshing = true;
            try
            {
                var copy = new Values(Settings);
                var version = revision;
                var store = Files;
                var hw = Machine;
                var edited = EditedKeys();
                var update = await Task.Run(() => new Runtime(store, copy, hw, true, edited));
                if (closed || Running || version != revision || Busy || store != Files || update.Settings.Serialize() == Settings.Serialize()) return;
                foreach (var opt in Option.All.Where(o => !edited.Contains(o.Key))) lastSync[opt.Key] = update.Settings[opt.Key];
                Settings = update.Settings;
                Draw(true);
                Changed();
                Notify("Imported changes from the in-game menu.");
            }
            catch (Exception e) { Notify(e.Message, true); }
            finally { refreshing = false; }
        }

        internal void Resize(double width, double height)
        {
            if (width < 1 || height < 1) return;
            bool narrow = width < 930;
            double rail = narrow ? 150 : 426;
            double pad = width < 840 ? 23 : width < 1030 ? 30 : 38;
            bool two = width - rail - 2 * pad < 737;
            bool shortMenu = height < 780;
            bool large = width >= 1260 && height >= 835;
            bool changed = mini != narrow || twoColumns != two || shortRail != shortMenu || wide != large || tabs[Section.Overview].Height != (height < 620 ? 29 : 38);
            mini = narrow; twoColumns = two; shortRail = shortMenu; wide = large;
            // Keep consent actions visible even for long paths or many unsupported settings.
            DescriptionScroll.MaxHeight = Math.Max(126, height - 240);
            RailWidth.Width = new GridLength(rail);
            Head.Margin = new Thickness(pad, 2, pad, shortMenu ? 10 : 21);
            Head.MaxWidth = 1360;
            PageTitle.FontSize = narrow ? 32 : 39;
            Notice.Margin = new Thickness(pad, 0, pad, 14);
            Preparation.Margin = new Thickness(pad, 0, pad, shortMenu ? 10 : 16);
            SearchPanel.Width = narrow ? 184 : 238;
            Shortcut.Visibility = Shown(padLayer == null && !narrow && !Search.IsKeyboardFocusWithin && Search.Text.Length == 0);
            PageHost.Margin = new Thickness(pad, 0, pad, 23);
            if (!changed && tabs[Section.Overview].Content != null) return;
            Brand.Margin = new Thickness(mini ? 24 : 29, shortMenu ? 16 : 26, 0, shortMenu ? 16 : 25);
            BrandScale.Width = mini ? 92 : shortMenu ? 120 : 155;
            BrandSubtitle.FontSize = mini ? 12 : shortMenu ? 15 : 17;
            Build.Visibility = Shown(!mini && !shortRail);
            Nav.Margin = mini ? new Thickness(12, 0, 12, 0) : new Thickness(15, 0, 15, 0);
            RailFoot.Margin = new Thickness(mini ? 12 : 20, 12, mini ? 12 : 20, shortMenu ? 10 : 22);
            RailPlay.Padding = mini ? new Thickness(5) : new Thickness(17,10,17,10);
            RailPlay.Margin = new Thickness(0, 0, 0, mini || shortRail ? 0 : 24);
            foreach (var (line, caption) in dividers)
            {
                bool roomy = !mini && !shortMenu;
                line.Margin = new Thickness(10, roomy ? 8 : 5, 10, roomy ? 8 : 5);
                caption.Margin = new Thickness(14, 0, 0, 5);
                caption.Visibility = Shown(roomy);
            }
            foreach (var pair in tabs)
            {
                var button = pair.Value;
                button.HorizontalContentAlignment = HorizontalAlignment.Left;
                button.Padding = mini ? new Thickness(9,0,4,0) : new Thickness(14,0,14,0);
                button.Content = mini ? (object)WithIcon(pair.Key.ToString(), Label(pair.Key), 15, 6)
                    : WithIcon(pair.Key.ToString(), Label(pair.Key), 20, 13);
                button.ToolTip = mini ? Label(pair.Key) : null;
                button.FontSize = mini ? 12.5 : 16;
                // Leave space for all eleven destinations at the minimum height.
                button.MinHeight = shortMenu ? 29 : 32;
                button.Height = shortMenu && height < 620 ? 29 : 38;
                button.Margin = new Thickness(0);
            }
            if (Settings != null) { commitRate?.Invoke(); Draw(true); }
        }

        static string Label(Section page) => page == Section.FullRenderer ? "Full renderer" : page == Section.World ? "World detail" : page == Section.Search ? "Search results" : page.ToString();

        internal void Navigate(Section section)
        {
            if (Busy || Settings == null || answer != null) return;
            commitRate?.Invoke();
            if (Current != Section.Search) pageOffsets[(Current, FullPage)] = Scroll.VerticalOffset;
            if (section != Section.Search && Search.Text.Length > 0)
            {
                updatingSearch = true;
                Search.Text = "";
                updatingSearch = false;
            }
            if (Current != section) AnimatePanel(PageHost, true);
            Current = section;
            Draw(restorePage: true);
        }

        void Draw(bool retainScroll = false, bool restorePage = false)
        {
            if (Settings == null) return;
            ProjectNative();
            StopScroll();
            double offset = retainScroll ? Scroll.VerticalOffset : 0;
            if (restorePage) pageOffsets.TryGetValue((Current, FullPage), out offset);
            PageTitle.Text = Label(Current);
            foreach (var pair in tabs)
                pair.Value.Tag = pair.Key == Current ? "Active" : null;
            UpdatePlay();
            UpdateSetupHeader();
            ContentStack.Visibility = Visibility.Collapsed;
            if (Current >= Section.Display && Current <= Section.Experiments && Current != Section.Mods && !FullPage)
            {
                // Keep visited setting pages connected but collapsed. Reusing a
                // warm WPF template tree avoids layout and font work on every
                // tab change. Cross-page edits invalidate only affected pages.
                var stamp = PageStamp();
                if (pages.TryGetValue(Current, out var cached) && cached.Stamp == stamp)
                {
                    ContentStack = cached.Panel;
                    ContentStack.Visibility = Visibility.Visible;
                    Scroll.ScrollToVerticalOffset(offset);
                    return;
                }
                if (cached.Panel != null) PageHost.Children.Remove(cached.Panel);
                ContentStack = new StackPanel();
                PageHost.Children.Add(ContentStack);
                pages[Current] = (ContentStack, stamp);
            }
            else
            {
                ContentStack = transient;
                ContentStack.Children.Clear();
                ContentStack.Visibility = Visibility.Visible;
            }
            switch (Current)
            {
                case Section.FullRenderer: RendererPage(); break;
                case Section.Overview: Overview(); break;
                case Section.Mods: ModsPage(); break;
                case Section.Profiles: Profiles(); break;
                case Section.Tools: Tools(); break;
                case Section.Search: SearchResults(); break;
                default: SettingsPage(); break;
            }
            Scroll.ScrollToVerticalOffset(offset);
        }

        string PageStamp() => twoColumns + "|" + Running + "|" + FullSelected + "|" + HasDenoiser + "|" + (Current == Section.Display ? Settings["Extra"] : "") + "|" +
            (Current == Section.System ? Settings["CacheDir"] + (Game != null) + (FullState?.CanWarm != false) : "") + "|" +
            (FullSelected ? FullRenderer.Profile(nativeValues) : "") + "|" +
            string.Join("|", Option.All.Where(x => x.Page == Current).Select(Selected));

        void OnShortcut(object sender, KeyEventArgs e)
        {
            if (answer != null)
            {
                if (e.IsRepeat && (e.Key == Key.Enter || e.Key == Key.Space)) e.Handled = true;
                if (e.Key == Key.Escape) { EndDialog(false); e.Handled = true; }
                if (e.Key == Key.PageDown) { DescriptionScroll.PageDown(); e.Handled = true; }
                if (e.Key == Key.PageUp) { DescriptionScroll.PageUp(); e.Handled = true; }
                return;
            }
            if (Busy || Settings == null) return;
            if (e.Key == Key.Escape && Current == Section.FullRenderer) { Navigate(Section.Overview); e.Handled = true; return; }
            if (e.Key == Key.K && Keyboard.Modifiers == ModifierKeys.Control)
            {
                Search.Focus(); Search.SelectAll(); e.Handled = true;
            }
            if (e.Key == Key.Escape && Current == Section.Search && !(e.OriginalSource is ComboBox combo && combo.IsDropDownOpen))
            {
                EndSearch(); e.Handled = true;
            }
            if ((e.Key == Key.Enter || e.Key == Key.Return) && Keyboard.Modifiers == ModifierKeys.Control)
            {
                Play(); e.Handled = true;
            }
        }

        void SearchChanged()
        {
            SearchHint.Visibility = Shown(Search.Text.Length == 0);
            Shortcut.Visibility = Shown(padLayer == null && !mini && Search.Text.Length == 0 && !Search.IsKeyboardFocusWithin);
            ClearSearch.Visibility = Shown(Search.Text.Length != 0);
            if (updatingSearch || Settings == null) return;
            findDelay.Stop();
            if (Search.Text.Trim().Length == 0) { if (Current == Section.Search) Navigate(previous); return; }
            // The search page shares the transient control tree with Overview.
            // Commit the live editor before replacing it or changing its page.
            commitRate?.Invoke();
            if (Current != Section.Search)
            {
                pageOffsets[(Current, FullPage)] = Scroll.VerticalOffset;
                previous = Current;
            }
            Current = Section.Search;
            findDelay.Start();
        }

        void EndSearch()
        {
            Search.Text = "";
            if (Current == Section.Search) Navigate(previous);
            tabs[Current].Focus();
        }

        internal void Changed()
        {
            revision++;
            Status.Text = "Saving changes…";
            saving.Stop(); saving.Start();
        }

        internal async Task<bool> Flush()
        {
            saving.Stop();
            await write.WaitAsync();
            try
            {
                var version = revision;
                if (persisted == version) return true;
                var store = Files;
                var snapshot = new Values(Settings);
                await Task.Run(() => store.Save(snapshot));
                persisted = version;
                if (persisted == revision) Status.Text = "Changes saved";
                return true;
            }
            catch (Exception e)
            {
                Status.Text = "Unsaved changes";
                Notify(e.Message, true, true);
                return false;
            }
            finally { write.Release(); }
        }

        async void OnClosing(object sender, CancelEventArgs e)
        {
            commitRate?.Invoke();
            if (closeWhenClean) return;
            if (standardWarmup != null)
            {
                e.Cancel = true;
                closeAfterWarmup = true;
                if (answer != null) EndDialog(false);
                ShowStandardWarmup();
                return;
            }
            if (FullWorking)
            {
                e.Cancel = true;
                closeAfterFull = true;
                if (answer != null) EndDialog(false);
                StopFullRenderer();
                return;
            }
            if (closing || answer != null || Busy && !firstLoad)
            {
                e.Cancel = true;
                if (answer != null) EndDialog(false);
                return;
            }
            if (revision == persisted) return;
            e.Cancel = true;
            closing = true;
            SetBusy(true);
            bool saved = await Flush();
            SetBusy(false);
            if (saved || await Ask("Close without saving?", "Changes could not be saved. Closing now discards those changes.", "Discard"))
            {
                closeWhenClean = true;
                _ = Dispatcher.BeginInvoke(new Action(Close));
            }
            closing = false;
        }

        void SetBusy(bool value)
        {
            Busy = value;
            bool ready = !value && Settings != null;
            SearchPanel.IsEnabled = Nav.IsEnabled = ready;
            // Browsing, scrolling and the stop action remain available. Never
            // change the job's inputs or start a second action from another page.
            PageHost.IsEnabled = ready && !Preparing;
            Preparation.IsEnabled = ready;
            Retry.IsEnabled = !value && !Running;
            UpdatePlay();
        }

        void UpdatePlay()
        {
            string caption = Preparing ? "Preparing" : Running ? "Running" : Game == null ? "Choose folder"
                : FullSelected && !FullReady ? "Review setup" : "Play game";
            string icon = Game == null ? "Folder" : "Play";
            RailPlay.Content = WithIcon(icon, caption, mini ? 14 : 16, mini ? 5 : 8);
            RailPlay.FontSize = mini ? 12 : 16;
            RailPlay.Visibility = Shown(Current != Section.Overview);
            RailPlay.ToolTip = caption + "  ·  Ctrl Enter";
            AutomationProperties.SetName(RailPlay, caption);
            RailPlay.IsEnabled = !Busy && !Running;
        }

        internal void Notify(string text, bool error = false, bool reload = false)
        {
            toast.Stop();
            noticeVersion++;
            Message.Text = text;
            Message.Foreground = BrushOf(error ? "Error" : "Accent");
            Notice.Background = BrushOf(error ? "Warning" : "Soft");
            Retry.Visibility = Shown(reload);
            AnimatePanel(Notice);
            Notice.Visibility = Visibility.Visible;
            if (!error && !reload) toast.Start();
        }

        internal void HideNotice()
        {
            toast.Stop();
            if (Notice.Visibility != Visibility.Visible) return;
            // A notice posted during the fade must not be hidden when it ends.
            int version = ++noticeVersion;
            AnimatePanel(Notice, false, true, () =>
            {
                if (version == noticeVersion) Notice.Visibility = Visibility.Collapsed;
            });
        }

        // A skip label adds a third button. It accepts with skipped set.
        bool skipped;
        Task<bool> Ask(string title, string detail, string accept, bool guide = false, string skip = null)
        {
            if (answer != null) return Task.FromResult(false);
            answer = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
            lastFocus = Keyboard.FocusedElement;
            Question.Text = title;
            Description.Text = detail;
            DescriptionScroll.Visibility = Shown(!string.IsNullOrEmpty(detail));
            DescriptionScroll.ScrollToTop();
            Accept.Content = accept;
            skipped = false;
            Skip.Content = skip;
            Skip.Visibility = Shown(skip != null);
            Guide.Visibility = Shown(guide);
            Shade.Visibility = Visibility.Visible;
            AnimatePanel(Dialog);
            Rail.IsEnabled = Main.IsEnabled = false;
            dialogFocus = guide || skip != null ? Accept : Cancel;
            dialogFocus.Focus();
            return answer.Task;
        }

        void EndSkipped()
        {
            if (answer == null || dialogClosing) return;
            skipped = true;
            EndDialog(true);
        }

        bool dialogClosing;
        internal void EndDialog(bool value)
        {
            if (answer == null || dialogClosing) return;
            dialogClosing = true;
            Dialog.IsHitTestVisible = false;
            AnimatePanel(Dialog, false, true, () => FinishDialog(value));
        }

        void FinishDialog(bool value)
        {
            dialogClosing = false;
            editor = null;
            editorChoice = editorErase = editorSpace = editorShift = editorSymbols = null;
            dialogFocus = null;
            Dialog.IsHitTestVisible = true;
            Accept.IsEnabled = true;
            var source = answer;
            answer = null;
            PadContent.Content = null;
            Shade.Visibility = Visibility.Collapsed;
            Rail.IsEnabled = Main.IsEnabled = true;
            if (lastFocus != null) Keyboard.Focus(lastFocus);
            source.TrySetResult(value);
        }
    }
}
