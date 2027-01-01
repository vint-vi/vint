### EngineHook: Polski (pl). The source of every text is en.ftl; docs/translating.md says how
### this file is written, checked and tried. Not checked by a native speaker yet.

## Words used in many places

common-on = Wł.
common-off = Wył.
common-default = Domyślne
common-custom = Własne

## The interface language (this setting)

f10-interface-language = Język menu
f10-interface-language-about = Język tego menu

## F10: head, pages and the keys at the bottom

f10-tab-graphics = Grafika
f10-tab-advanced = Zaawansowane
f10-tab-display = Ekran
f10-tab-overlay = Nakładka
f10-tab-game = Gra
f10-close = Zamknij
f10-warning = Eksperymentalne: te ustawienia mogą zawiesić grę, zepsuć obraz albo ją spowolnić. Zmieniaj po jednym.
f10-note-game = Te ustawienia mają pierwszeństwo przed tym, co pamięta zapis gry

f10-key-up-down = Góra Dół
f10-key-left-right = Lewo Prawo
f10-key-del = Del
f10-key-tab = Tab
f10-key-shift-up-down = Shift + Góra Dół
f10-key-esc = Esc
f10-does-choose = wybierz
f10-does-change = zmień
f10-does-default = domyślne
f10-does-next-page = następna strona
f10-does-next-group = następna grupa
f10-does-close = zamknij
f10-pad-dpad = Krzyżak
f10-pad-a = A, Krzyżyk
f10-pad-x = X, Kwadrat
f10-pad-shoulders = LB RB, L1 R1
f10-pad-triggers = LT RT, L2 R2
f10-pad-b = B, Kółko
f10-does-choose-change = wybierz, zmień
f10-does-press = naciśnij
f10-does-page = strona
f10-does-group = grupa
f10-saved-on-closing = Zapis przy zamknięciu

## F10: what a row shows

f10-mark-now = Od razu
f10-mark-pause = Krótka pauza
f10-mark-next-start = Następny start
f10-mark-not-used = Jeszcze nieużywane
f10-mark-locked = Zablokowane
f10-mark-no-effect = Brak efektu
f10-mark-not-available = Niedostępne
f10-mark-part-pause = Część po krótkiej pauzie
f10-mark-part-next-start = Część przy następnym starcie
f10-reset = Resetuj
f10-show = Pokaż
f10-hide = Ukryj
f10-default-is = Domyślnie: { $value }
f10-now-is = Teraz: { $value }
f10-go-to = Przejdź do: { $setting }
f10-risk-is = Ryzyko: { $risk }
f10-in-game-code = W kodzie gry: { $section }
f10-section-video = Wideo
f10-section-graphics = Grafika
f10-section-advanced-graphics = Grafika zaawansowana
f10-value-another = inna wartość
f10-value-not-read = jeszcze nie odczytano
f10-value-with-note = { $value } ({ $note })
f10-note-default = domyślne
f10-note-beyond = poza zakresem
f10-note-none = brak

f10-applies-now = Działa od razu
f10-applies-part-pause = Działa od razu, częściowo po krótkiej pauzie
f10-applies-part-next-start = Działa od razu, częściowo przy następnym uruchomieniu gry
f10-applies-pause = Działa po krótkiej pauzie: gra ustawia grafikę od nowa
f10-applies-next-start = Działa przy następnym uruchomieniu gry
f10-applies-not-used = Zapisane, ale ta wersja jeszcze tego nie używa

f10-only-with-fsr4 = Tylko z upscalerem FSR 4
f10-only-with-first-person = Tylko z włączonym widokiem z pierwszej osoby
f10-no-shading-rate = Ta karta graficzna nie ma variable rate shading
f10-no-fsr4 = FSR 4 nie jest dostępne na tej karcie
f10-own-refused = Twój własny upscaler nie uruchomił się, zobacz log

## F10: buttons that are no setting

f10-give-back = Resetuj wszystkie ustawienia grafiki
f10-give-back-about = Każde ustawienie grafiki wraca do wartości domyślnej, także zaawansowane
f10-reset-advanced = Resetuj ustawienia zaawansowane
f10-reset-advanced-about = Ustawienia tej strony wracają do wartości domyślnych
f10-unsupported = Nieobsługiwane przez grę
f10-unsupported-about = To, czego ta wersja gry nie czyta, albo czego nie wolno zmieniać
f10-unsupported-count = Nieobsługiwane przez grę ({ $count })
f10-unsupported-short = Nieobsługiwane
f10-press-again = Naciśnij ponownie, aby to zrobić
f10-profile-note = Rozdzielczość i limit klatek zostają bez zmian
f10-preset-note = Eksperymentalne: poziomy tej strony naraz

## F10: the line at the bottom when something went wrong

f10-status-file-unused = { $file }: { $error } (używane są wartości domyślne)
f10-status-unknown-key = { $file }: wiersz { $line }: nieznany klucz { $key } (zachowany, nieużywany)
f10-status-not-saved = nie zapisano: { $error }
f10-status-not-applied = Nie zastosowano: { $why } ({ $name })
f10-status-graphics-refused = nie zastosowano ustawień grafiki: { $name }
f10-status-hdr-changed = HDR ekranu się zmienił: gra uwzględni to przy następnym uruchomieniu
f10-scaling = Render { $render } -> Wyjście { $output } ({ $how })
f10-scaling-native = natywna
f10-scaling-by = { $name }, { $percent } %
f10-scaling-by-active = { $name }, { $percent } %; aktywny { $active }
f10-scaling-own = własny upscaler

## F10: the headings of the graphics settings

f10-group-light = Światło
f10-group-shadows = Cienie
f10-group-ray-tracing = Ray tracing
f10-group-reflections = Odbicia
f10-group-water = Woda
f10-group-air = Mgła i powietrze
f10-group-world = Świat
f10-group-textures = Tekstury
f10-group-hair = Włosy i cząsteczki
f10-group-camera = Efekty kamery
f10-group-population = Populacja
f10-group-ai = SI
f10-group-physics = Fizyka
f10-group-audio = Dźwięk
f10-group-gpu = Karta graficzna
f10-group-system = System
f10-group-screen-effects = Efekty ekranu

## F10: the port's own settings

f10-fps-cap = Limit klatek
f10-fps-cap-about = Najwięcej klatek na sekundę; Auto dopasowuje się do monitora
f10-fps-uncapped = Bez limitu
f10-present = Wyświetlanie
f10-present-about = Bez V-sync: najmniejsze opóźnienie; tearing na monitorze bez VRR
f10-present-without-vsync = Bez V-sync (VRR)
f10-present-vsync = V-sync
f10-output = Rozdzielczość wyjściowa
f10-output-about = Rozmiar obrazu, który widzisz; 5120 x 2880 wymaga upscalera
f10-upscaler = Upscaler
f10-upscaler-native = Wył. (natywna)
f10-upscaler-native-about = Bez upscalingu, do 3840 x 2160: renderowanie w rozdzielczości wyjściowej
f10-upscaler-rockstar = Rockstar (z gry)
f10-upscaler-rockstar-about = Własny upscaler TAA gry: scena w 2/3, TAA do wyjścia
f10-upscaler-fsr4-about = AMD FSR 4 zamiast TAA gry, w skali renderowania
f10-upscaler-own = Twój własny upscaler
f10-upscaler-own-about = Zainstalowany przez ciebie upscaler, zamiast TAA gry
f10-upscaler-own-model = Twój własny upscaler sam wybiera model: zostaw Auto
f10-render-scale = Skala renderowania
f10-render-scale-about = Część rozdzielczości wyjściowej, którą renderuje FSR 4; mniej to szybciej
f10-scale-native = 100 % (natywna)
f10-scale-game = 67 % (z gry)
f10-scale-100 = 100 %
f10-scale-77 = 77 % (Ultra jakość)
f10-scale-67 = 67 % (Jakość)
f10-scale-59 = 59 % (Zrównoważony)
f10-scale-50 = 50 % (Wydajność)
f10-fsr4-model = Model FSR 4
f10-fsr4-model-about = Auto pozwala AMD wybrać model pasujący do karty graficznej
f10-auto = Auto
f10-auto-amd = Auto (AMD)
f10-language = Język
f10-language-about = Język tekstów i menu gry
f10-language-auto = Auto (Windows)
f10-subtitles = Napisy
f10-subtitles-about = To, co mówią postacie, jako tekst
f10-anti-lag-about = Tylko AMD: mniejsze opóźnienie sterowania, gdy ogranicza karta graficzna
f10-first-person = Widok z pierwszej osoby
f10-first-person-about = Wł.: przełącza go klawisz, B, jeśli nie wybrano innego
f10-first-person-fov = Pole widzenia z pierwszej osoby
f10-first-person-fov-about = Jak szeroko widzisz na boki pieszo; lunety się nie zmieniają
f10-fov-game = Z gry
f10-fov-degrees = { $degrees } stopni
# VINT, 2026-12-30. Three F9 states with shared panel rows.
f10-perf-overlay = Nakładka wydajności (F9)
f10-perf-overlay-about = F9 pokazuje panel kompaktowy, dodaje szczegóły poniżej, a potem ukrywa panel.
f10-perf-compact = Kompaktowa
f10-perf-full = Rozszerzona
f10-text-size = Rozmiar tekstu
f10-text-size-about = Rozmiar tekstu w menu F10
f10-size-small = Mały
f10-size-medium = Średni
f10-size-large = Duży
f10-preset = Wszystkie poziomy jakości
f10-preset-about = Eksperymentalne: poziomy jakości tej strony naraz
f10-profile = Profil konsoli
f10-profile-about = Grafika jak na tej konsoli; rozdzielczość i limit klatek zostają
f10-texture-detail = Szczegółowość tekstur
f10-texture-detail-about = Niżej: tekstury szybciej tracą ostrość z odległością, mniej VRAM

f10-effect-depth-of-field = Głębia ostrości
f10-effect-depth-of-field-about = Rozmycie tego, co poza ostrością, także w przerywnikach
f10-effect-vignette = Winieta
f10-effect-vignette-about = Ciemniejsze rogi przez cały czas
f10-effect-dark-edges = Ciemne krawędzie ekranu
f10-effect-dark-edges-about = Ciemny gradient wzdłuż krawędzi, oprócz winiety
f10-effect-heat-haze = Falowanie gorąca
f10-effect-heat-haze-about = Powietrze drgające nad gorącem; mgła i światło zostają
f10-effect-aim-vignette = Winieta przy celowaniu
f10-effect-aim-vignette-about = Ciemniejsze rogi przy celowaniu lub szybkim ruchu

## F10: values of the game's graphics settings

f10-level-low = Niski
f10-level-medium = Średni
f10-level-high = Wysoki
f10-level-ultra = Ultra
f10-value-reduced = Obniżony
f10-value-full = Pełny
f10-value-half = Połowa
f10-value-quarter = Ćwierć
f10-value-eighth = Jedna ósma
f10-value-normal = Normalny
f10-value-double = Podwójny

# VINT, 2026-12-30. Pipeline jobs and distinct resident pipelines.
hud-pipelines = Przygotowanie potoków
hud-known-pipelines = Znane potoki
hud-menu-waits = Po przygotowaniu wróci sterowanie.
hud-key-skip = Backspace
hud-hold-to-skip = przytrzymaj, by pominąć
