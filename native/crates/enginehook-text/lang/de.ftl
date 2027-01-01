### EngineHook: Deutsch (de). The source of every text is en.ftl; docs/translating.md says how
### this file is written, checked and tried. Not checked by a native speaker yet.

## Words used in many places

common-on = Ein
common-off = Aus
common-default = Standard
common-custom = Eigene

## The interface language (this setting)

f10-interface-language = Menüsprache
f10-interface-language-about = Sprache dieses Menüs

## F10: head, pages and the keys at the bottom

f10-tab-graphics = Grafik
f10-tab-advanced = Erweitert
f10-tab-display = Anzeige
f10-tab-overlay = Overlay
f10-tab-game = Spiel
f10-close = Schließen
f10-warning = Experimentell: Diese Einstellungen können das Spiel abstürzen lassen, das Bild stören oder es verlangsamen. Immer nur eine ändern.
f10-note-game = Diese haben Vorrang vor dem, was ein Spielstand sich merkt

f10-key-up-down = Auf Ab
f10-key-left-right = Links Rechts
f10-key-del = Entf
f10-key-tab = Tab
f10-key-shift-up-down = Umschalt + Auf Ab
f10-key-esc = Esc
f10-does-choose = wählen
f10-does-change = ändern
f10-does-default = Standard
f10-does-next-page = nächste Seite
f10-does-next-group = nächste Gruppe
f10-does-close = schließen
f10-pad-dpad = Steuerkreuz
f10-pad-a = A, Kreuz
f10-pad-x = X, Quadrat
f10-pad-shoulders = LB RB, L1 R1
f10-pad-triggers = LT RT, L2 R2
f10-pad-b = B, Kreis
f10-does-choose-change = wählen, ändern
f10-does-press = drücken
f10-does-page = Seite
f10-does-group = Gruppe
f10-saved-on-closing = Beim Schließen gespeichert

## F10: what a row shows

f10-mark-now = Sofort
f10-mark-pause = Kurze Pause
f10-mark-next-start = Nächster Start
f10-mark-not-used = Noch ungenutzt
f10-mark-locked = Gesperrt
f10-mark-no-effect = Keine Wirkung
f10-mark-not-available = Nicht verfügbar
f10-mark-part-pause = Teils nach kurzer Pause
f10-mark-part-next-start = Teils beim nächsten Start
f10-reset = Zurück
f10-show = Zeigen
f10-hide = Verbergen
f10-default-is = Standard: { $value }
f10-now-is = Jetzt: { $value }
f10-go-to = Gehe zu { $setting }
f10-risk-is = Risiko: { $risk }
f10-in-game-code = Im Code des Spiels: { $section }
f10-section-video = Video
f10-section-graphics = Grafik
f10-section-advanced-graphics = Erweiterte Grafik
f10-value-another = ein anderer Wert
f10-value-not-read = noch nicht gelesen
f10-value-with-note = { $value } ({ $note })
f10-note-default = Standard
f10-note-beyond = darüber hinaus
f10-note-none = keine

f10-applies-now = Gilt sofort
f10-applies-part-pause = Gilt sofort, ein Teil nach einer kurzen Pause
f10-applies-part-next-start = Gilt sofort, ein Teil beim nächsten Start des Spiels
f10-applies-pause = Gilt nach einer kurzen Pause: Das Spiel richtet seine Grafik neu ein
f10-applies-next-start = Gilt beim nächsten Start des Spiels
f10-applies-not-used = Gespeichert, aber von dieser Version noch nicht genutzt

f10-only-with-fsr4 = Nur mit dem Upscaler FSR 4
f10-only-with-first-person = Nur mit eingeschalteter Ego-Perspektive
f10-no-shading-rate = Diese Grafikkarte hat kein Variable Rate Shading
f10-no-fsr4 = FSR 4 ist auf dieser Karte nicht verfügbar
f10-own-refused = Dein eigener Upscaler ist nicht gestartet, siehe Log

## F10: buttons that are no setting

f10-give-back = Alle Grafikeinstellungen zurücksetzen
f10-give-back-about = Jede Grafikeinstellung zurück auf ihren Standard, auch die erweiterten
f10-reset-advanced = Erweiterte Einstellungen zurücksetzen
f10-reset-advanced-about = Die Einstellungen dieser Seite zurück auf ihre Standards
f10-unsupported = Vom Spiel nicht unterstützt
f10-unsupported-about = Was diese Version des Spiels nicht liest oder was sich nicht ändern darf
f10-unsupported-count = Vom Spiel nicht unterstützt ({ $count })
f10-unsupported-short = Nicht unterstützt
f10-press-again = Zum Ausführen noch einmal drücken
f10-profile-note = Auflösung und Bildratenlimit bleiben, wie sie sind
f10-preset-note = Experimentell: die Stufen dieser Seite zusammen

## F10: the line at the bottom when something went wrong

f10-status-file-unused = { $file }: { $error } (Standardwerte in Gebrauch)
f10-status-unknown-key = { $file }: Zeile { $line }: unbekannter Schlüssel { $key } (behalten, nicht genutzt)
f10-status-not-saved = nicht gespeichert: { $error }
f10-status-not-applied = Nicht angewendet: { $why } ({ $name })
f10-status-graphics-refused = Grafikeinstellungen nicht angewendet: { $name }
f10-status-hdr-changed = HDR des Bildschirms wurde umgestellt: Das Spiel folgt beim nächsten Start
f10-scaling = Gerendert { $render } -> Ausgabe { $output } ({ $how })
f10-scaling-native = nativ
f10-scaling-by = { $name }, { $percent } %
f10-scaling-by-active = { $name }, { $percent } %; aktiv { $active }
f10-scaling-own = dein eigener Upscaler

## F10: the headings of the graphics settings

f10-group-light = Licht
f10-group-shadows = Schatten
f10-group-ray-tracing = Raytracing
f10-group-reflections = Spiegelungen
f10-group-water = Wasser
f10-group-air = Nebel und Luft
f10-group-world = Welt
f10-group-textures = Texturen
f10-group-hair = Haare und Partikel
f10-group-camera = Kameraeffekte
f10-group-population = Bevölkerung
f10-group-ai = KI
f10-group-physics = Physik
f10-group-audio = Audio
f10-group-gpu = Grafikkarte
f10-group-system = System
f10-group-screen-effects = Bildschirmeffekte

## F10: the port's own settings

f10-fps-cap = Bildratenlimit
f10-fps-cap-about = Höchste Bilder pro Sekunde; Auto folgt dem Monitor
f10-fps-uncapped = Unbegrenzt
f10-present = Bildausgabe
f10-present-about = Ohne V-Sync: kleinste Verzögerung; Tearing auf Monitoren ohne VRR
f10-present-without-vsync = Ohne V-Sync (VRR)
f10-present-vsync = V-Sync
f10-output = Ausgabeauflösung
f10-output-about = Größe des Bildes, das du siehst; 5120 x 2880 braucht einen Upscaler
f10-upscaler = Upscaler
f10-upscaler-native = Aus (nativ)
f10-upscaler-native-about = Kein Upscaling, bis 3840 x 2160: gerendert wird in der Ausgabeauflösung
f10-upscaler-rockstar = Rockstar (der des Spiels)
f10-upscaler-rockstar-about = Der TAA-Upscaler des Spiels: Szene mit 2/3, TAA bis zur Ausgabe
f10-upscaler-fsr4-about = AMD FSR 4 anstelle des TAA des Spiels, mit der Render-Skalierung
f10-upscaler-own = Dein eigener Upscaler
f10-upscaler-own-about = Der Upscaler, den du installiert hast, anstelle des TAA des Spiels
f10-upscaler-own-model = Dein eigener Upscaler wählt sein Modell selbst: auf Auto lassen
f10-render-scale = Render-Skalierung
f10-render-scale-about = Anteil der Ausgabeauflösung, den FSR 4 rendert; niedriger ist schneller
f10-scale-native = 100 % (nativ)
f10-scale-game = 67 % (die des Spiels)
f10-scale-100 = 100 %
f10-scale-77 = 77 % (Ultra-Qualität)
f10-scale-67 = 67 % (Qualität)
f10-scale-59 = 59 % (Ausgewogen)
f10-scale-50 = 50 % (Leistung)
f10-fsr4-model = FSR-4-Modell
f10-fsr4-model-about = Auto lässt AMD das Modell wählen, das zur Grafikkarte passt
f10-auto = Auto
f10-auto-amd = Auto (AMD)
f10-language = Sprache
f10-language-about = Sprache der Texte und Menüs des Spiels
f10-language-auto = Auto (Windows)
f10-subtitles = Untertitel
f10-subtitles-about = Was die Figuren sagen, als Text
f10-anti-lag-about = Nur AMD: weniger Eingabeverzögerung, wenn die Grafikkarte die Grenze ist
f10-first-person = Ego-Perspektive
f10-first-person-about = Ein: Eine Taste schaltet sie um, B, wenn du keine andere gewählt hast
f10-first-person-fov = Sichtfeld in der Ego-Perspektive
f10-first-person-fov-about = Wie weit du zu Fuß zur Seite siehst; Zielfernrohre bleiben gleich
f10-fov-game = Das des Spiels
f10-fov-degrees = { $degrees } Grad
# VINT, 2026-12-30. Three F9 states with shared panel rows.
f10-perf-overlay = Leistungs-Overlay (F9)
f10-perf-overlay-about = F9 zeigt erst die kompakte Ansicht, ergänzt unten Details und blendet die Anzeige dann aus.
f10-perf-compact = Kompakt
f10-perf-full = Erweitert
f10-text-size = Textgröße
f10-text-size-about = Größe des Textes im F10-Menü
f10-size-small = Klein
f10-size-medium = Mittel
f10-size-large = Groß
f10-counter-corner = Position des Zählers
f10-counter-corner-about = Ecke für die Leistungsanzeige. Hinweise erscheinen nach Möglichkeit oben.
f10-corner-top-left = Oben links
f10-corner-top-right = Oben rechts
f10-corner-bottom-left = Unten links
f10-corner-bottom-right = Unten rechts
f10-counter-size = Größe des Zählers
f10-counter-size-about = Größe des Zählers und seiner Hinweise; folgt der Bildschirmhöhe
f10-preset = Alle Qualitätsstufen
f10-preset-about = Experimentell: die Qualitätsstufen dieser Seite zusammen
f10-profile = Konsolenprofil
f10-profile-about = Grafik wie auf dieser Konsole; Auflösung und Bildratenlimit bleiben
f10-texture-detail = Texturdetail
f10-texture-detail-about = Niedriger: Texturen werden mit der Entfernung früher unscharf, spart VRAM

f10-effect-depth-of-field = Tiefenschärfe
f10-effect-depth-of-field-about = Unschärfe dessen, was nicht im Fokus ist, auch in Zwischensequenzen
f10-effect-vignette = Vignette
f10-effect-vignette-about = Dunklere Ecken, die ganze Zeit
f10-effect-dark-edges = Dunkle Bildschirmränder
f10-effect-dark-edges-about = Ein dunkler Verlauf entlang der Ränder, zusätzlich zur Vignette
f10-effect-heat-haze = Hitzeflimmern
f10-effect-heat-haze-about = Luft, die über Hitze flimmert; Nebel und Licht bleiben
f10-effect-aim-vignette = Vignette beim Zielen
f10-effect-aim-vignette-about = Dunklere Ecken beim Zielen oder bei schneller Bewegung

## F10: values of the game's graphics settings

f10-level-low = Niedrig
f10-level-medium = Mittel
f10-level-high = Hoch
f10-level-ultra = Ultra
f10-value-reduced = Reduziert
f10-value-full = Voll
f10-value-half = Halb
f10-value-quarter = Viertel
f10-value-eighth = Achtel
f10-value-normal = Normal
f10-value-double = Doppelt

## F10: why a row of the game's settings is not an ordinary one

f10-state-unread = Keine Wirkung gefunden: Nichts im Spiel liest es
f10-state-reset-only = Keine Wirkung gefunden: Eine Änderung löst nur einen Frame-Reset aus
f10-state-master = Keine Wirkung gefunden: Nur die einzelnen Einstellungen darunter zählen
f10-state-absent = Keine Wirkung: Diese Version des Spiels hat diese Einstellung nicht
f10-risk-untried = Experimentell
f10-risk-may-crash = Experimentell; kann das Spiel abstürzen lassen
f10-risk-beyond = Die Werte „darüber hinaus“ liegen außerhalb des Menübereichs des Spiels
f10-risk-untried-memory = Experimentell; höhere Stufen brauchen mehr Videospeicher
f10-state-set-by-output = Bestimmt durch Ausgabeauflösung
f10-state-port-chooses = Der Port wählt es mit seinen eigenen Anzeigeeinstellungen

## Names of techniques (LOD, BVH, RT, TAA, MSAA, FSR) stay as they are.

f10-knob-ambient-lighting = Umgebungslicht
f10-knob-ambient-lighting-about = Qualität des Umgebungslichts

f10-knob-sun-cascades = Sonnenschatten
f10-knob-sun-cascades-about = Qualität der Schatten der Sonne

f10-knob-global-illumination = Globale Beleuchtung
f10-knob-global-illumination-about = Qualität des indirekten (reflektierten) Lichts

f10-knob-hair = Haare
f10-knob-hair-about = Darstellung der Haare; Ultra schaltet einen weiteren Modus ein

f10-knob-lighting = Beleuchtung
f10-knob-lighting-about = Qualität der Beleuchtung; Niedrig schaltet einige Lichtanteile ab

f10-knob-local-light-maps = Schatten lokaler Lichter
f10-knob-local-light-maps-about = Schatten von Lampen und lokalen Lichtern; Ultra: Faktor 1,5

f10-knob-planar-reflections = Spiegel
f10-knob-planar-reflections-about = Qualität der Spiegelreflexionen (planar)

f10-knob-particles = Partikel
f10-knob-particles-about = Qualität der Partikeleffekte (Rauch, Funken, Feuer)

f10-knob-reflections = Spiegelungen
f10-knob-reflections-about = Reflexionskarten: Niedrig 128 px, ab Mittel 256 px

f10-knob-taa = Temporales AA
f10-knob-taa-about = Temporale Kantenglättung; Aus lässt gezackte Kanten

f10-knob-tessellation = Tessellation
f10-knob-tessellation-about = Tessellationsschritt der Oberflächen: 4, 2, 1, 0,5 (Niedrig..Ultra)

f10-knob-volumetrics = Volumetrik
f10-knob-volumetrics-about = Qualität von Nebel und Lichtstrahlen

f10-knob-water = Wasser
f10-knob-water-about = Qualität der Wasseroberfläche

f10-knob-decals = Decals
f10-knob-decals-about = Qualität der Decals (Spuren, Schmutz und Schäden auf Oberflächen)

f10-knob-particle-lighting = Partikelbeleuchtung
f10-knob-particle-lighting-about = Wie Partikel beleuchtet werden

f10-knob-scattering-volume = Streuvolumen
f10-knob-scattering-volume-about = Lichtstreuung in der Luft

f10-knob-terrain = Gelände
f10-knob-terrain-about = Detail des Geländes

f10-knob-terrain-sun-maps = Geländeschatten
f10-knob-terrain-sun-maps-about = Schatten, die das Gelände wirft

f10-knob-trees = Bäume
f10-knob-trees-about = Detail der Bäume

f10-knob-imposters = Imposter
f10-knob-imposters-about = Flache Platzhalter, die für ferne Objekte gezeichnet werden

f10-knob-volumetrics-lighting = Volumetrische Beleuchtung
f10-knob-volumetrics-lighting-about = Beleuchtung in Nebel und Lichtstrahlen

f10-knob-volumetrics-raymarch = Volumetrisches Raymarching
f10-knob-volumetrics-raymarch-about = Abtastung von Nebel und Lichtstrahlen

f10-knob-water-lighting = Wasserbeleuchtung
f10-knob-water-lighting-about = Wie Wasser beleuchtet wird

f10-knob-water-reflections = Wasserspiegelungen
f10-knob-water-reflections-about = Spiegelungen auf dem Wasser

f10-knob-water-refraction = Wasserbrechung
f10-knob-water-refraction-about = Was durch das Wasser zu sehen ist

f10-knob-water-simulation = Wassersimulation
f10-knob-water-simulation-about = Bewegung des Wassers (Wellen, Kräuselung)

f10-knob-water-tessellation = Wasser-Tessellation
f10-knob-water-tessellation-about = Netz der Wasseroberfläche; Ultra liegt jenseits des Spielmenüs
f10-knob-water-tessellation-risk = Ultra liegt außerhalb des Menübereichs des Spiels

f10-knob-rt-structure = RT-Struktur (BVH)
f10-knob-rt-structure-about = Experimentell: Detail der Raytracing-Struktur (RT bleibt an)

f10-knob-rt-sun = RT-Qualität der Sonne
f10-knob-rt-sun-about = Über Niedrig sind die Sonnenschatten raytraced; RT bleibt an
f10-knob-rt-sun-risk = Experimentell; raytraced Sonnenschatten kosten GPU-Zeit

f10-knob-alpha-transmission = Licht durch Laub
f10-knob-alpha-transmission-about = Licht durch Blätter und dünne Oberflächen

f10-knob-hair-simulation = Haarsimulation
f10-knob-hair-simulation-about = Bewegung der Haare

f10-knob-texture-streaming = Textur-Streaming
f10-knob-texture-streaming-about = Qualität des Textur-Streamings

f10-knob-grass-sun-occlusion = Grasschatten
f10-knob-grass-sun-occlusion-about = Schatten von Gras; Niedrig hat keine, die anderen Stufen sind gleich

f10-knob-draw-distance = Sichtweite (LOD)
f10-knob-draw-distance-about = Detaildistanz der Objekte; über 1 bleibt das Detail weiter erhalten

f10-knob-texture-distance = Texturdistanz
f10-knob-texture-distance-about = Detaildistanz der Texturen; über 1 bleibt das Detail weiter erhalten

f10-knob-small-cull = Kleine Objekte auslassen
f10-knob-small-cull-about = Kleinere Objekte als dies werden nicht gezeichnet; 0 zeichnet alle

f10-knob-texture-upgrades = Textur-Upgrades/Frame
f10-knob-texture-upgrades-about = Textur-Detail-Upgrades, die der Streamer pro Frame macht

f10-knob-vehicle-detail-bias = Detail-Bias der Fahrzeuge
f10-knob-vehicle-detail-bias-about = Detail-Bias der Fahrzeuge

f10-knob-screen-space-sun = Screen-Space-Sonnenverd.
f10-knob-screen-space-sun-about = Screen-Space-Anteil des Sonnenschattens, 0 bis 1

f10-knob-height-map-sun = Height-Map-Sonnenverd.
f10-knob-height-map-sun-about = Anteil des Sonnenschattens aus der Height-Map der Welt, 0 bis 1

f10-knob-tinted-alpha-occlusion = Verd. getönter Scheiben
f10-knob-tinted-alpha-occlusion-about = Farbige Schatten durch getöntes Glas

f10-knob-particle-occlusion = Sonnenverdeckung der Partikel
f10-knob-particle-occlusion-about = Partikel werfen Sonnenschatten

f10-knob-tree-tessellation = Baum-Tessellation
f10-knob-tree-tessellation-about = Tessellation der Bäume

f10-knob-variable-rate-shading = Variable Rate Shading
f10-knob-variable-rate-shading-about = Tauscht Detail gegen Tempo: Manche Objekte werden gröber schattiert
f10-knob-variable-rate-shading-risk = Gras wird körniger; 0,1 bis 0,6 ms pro Frame

f10-knob-title-upscaler-level = Stufe des Spiel-Upscalers
f10-knob-title-upscaler-level-about = Eine Konstante des Upscalers des Spiels
f10-knob-title-upscaler-level-risk = Experimentell; nur mit dem Rockstar-Upscaler zu sehen

f10-knob-skin-scattering = Licht in der Haut
f10-knob-skin-scattering-about = Licht unter der Haut; unter Hoch wird es in halber Größe berechnet

f10-knob-textures = Texturen
f10-knob-textures-about = Texturqualität

f10-knob-async-compute = Async Compute
f10-knob-async-compute-about = Arbeit der Grafikkarte neben dem Zeichnen

f10-knob-damage-models = Schadensmodelle
f10-knob-damage-models-about = Modelle beschädigter Dinge

f10-knob-decoration-size = Größe des Dekorationsziels
f10-knob-decoration-size-about = Größe des Ziels für Schmutz und Verwitterung
f10-knob-decoration-size-risk = Experimentell; Voll braucht mehr Videospeicher

f10-knob-deep-surface = Tiefe Oberflächen
f10-knob-deep-surface-about = Boden, der nachgibt, etwa Sand und Schlamm

f10-knob-grass-distance = Grasdistanz
f10-knob-grass-distance-about = Detaildistanz des Grases

f10-knob-hair-memory = Haarspeicher
f10-knob-hair-memory-about = Videospeicher für Haare: etwa 47 bis 126 MB

f10-knob-motion-blur = Bewegungsunschärfe
f10-knob-motion-blur-about = Unschärfe von Dingen, die sich schnell bewegen

f10-knob-motion-blur-limit = Limit der Bewegungsunschärfe
f10-knob-motion-blur-limit-about = Die längste Unschärfe; braucht Bewegungsunschärfe

f10-knob-motion-blur-strength = Stärke der Bewegungsunschärfe
f10-knob-motion-blur-strength-about = Wie stark die Unschärfe ist; braucht Bewegungsunschärfe

f10-knob-surface-relief = Oberflächenrelief
f10-knob-surface-relief-about = In flache Oberflächen gezeichnetes Relief (Parallaxe)

f10-knob-rt-local = RT-Lampenschatten
f10-knob-rt-local-about = Über Niedrig werfen Lampen raytraced Schatten; RT bleibt an
f10-knob-rt-local-risk = Experimentell; raytraced Lampenschatten kosten GPU-Zeit

f10-knob-rt-far-lights = RT-Schatten ferner Lichter
f10-knob-rt-far-lights-about = Raytraced Schatten ferner Lichter; braucht RT-Sonne über Niedrig
f10-knob-rt-far-lights-risk = Experimentell; kostet GPU-Zeit

f10-knob-see-through-shadows = Größe durchsichtiger Schatten
f10-knob-see-through-shadows-about = Shadow-Map-Größe durchsichtiger Dinge; Hoch ist die größte

f10-knob-soft-shadows = Weiche Schatten
f10-knob-soft-shadows-about = Filter der Kanten der Sonnenschatten: 2, 7, 11, 12

f10-knob-sharpening = Schärfen
f10-knob-sharpening-about = Das spieleigene Schärfen des Bildes
f10-knob-sharpening-risk = Experimentell; bewirkt mit FSR 4 womöglich nichts

f10-knob-reflection-samples = Reflexions-Samples
f10-knob-reflection-samples-about = Samples der Screen-Space-Reflexionen

f10-knob-transfer-queues = Transfer-Queues
f10-knob-transfer-queues-about = Kopien auf einer eigenen Queue der Grafikkarte

f10-knob-vehicle-textures = Fahrzeugtexturen
f10-knob-vehicle-textures-about = Größte Texturgröße der Fahrzeuge

f10-knob-hd-vehicles = Fahrzeuge in vollem Detail
f10-knob-hd-vehicles-about = Wie viele Fahrzeuge zugleich volles Detail haben

f10-knob-fog-full-size = Nebelgröße ohne Limit
f10-knob-fog-full-size-about = Lässt die Größe des Nebels mit der Ausgabegröße wachsen
f10-knob-fog-full-size-risk = Experimentell; Ein kostet in 4K mehr GPU-Zeit

f10-knob-water-reflection-width = Breite der Wasserspiegelung
f10-knob-water-reflection-width-about = Breite des Ziels der Wasserspiegelung, in Pixeln

f10-knob-water-reflection-height = Höhe der Wasserspiegelung
f10-knob-water-reflection-height-about = Höhe des Ziels der Wasserspiegelung, in Pixeln

f10-knob-water-screen-reflections = Screen-Space-Wasserspiegelung
f10-knob-water-screen-reflections-about = Screen-Space-Reflexionen auf dem Wasser

f10-knob-water-waves = Wellen der Wasseroberfläche
f10-knob-water-waves-about = Simulation der Wellen auf der Wasseroberfläche

f10-knob-weapon-textures = Waffentexturen
f10-knob-weapon-textures-about = Größte Texturgröße der Waffen

f10-knob-time-cycle = Qualität der Tageszeit
f10-knob-time-cycle-about = Eine Stufe von Licht und Wetter über den Tag
f10-knob-time-cycle-risk = Experimentell; was jede Stufe ändert, ist nicht bekannt

f10-knob-mip-bias = Schärfe-Bias der Texturen
f10-knob-mip-bias-about = Unter 0 sind Texturen schärfer und flimmern mehr
f10-knob-mip-bias-risk = Experimentell; ein niedriger Wert flimmert und kostet GPU-Zeit

f10-knob-texture-distance-near = Texturdist., feine Mat.
f10-knob-texture-distance-near-about = Texturdistanz der als hoch markierten Materialien

f10-knob-texture-distance-medium = Texturdist., mittlere Mat.
f10-knob-texture-distance-medium-about = Texturdistanz der als mittel markierten Materialien

f10-knob-texture-distance-low = Texturdist., einfache Mat.
f10-knob-texture-distance-low-about = Texturdistanz der als niedrig markierten Materialien

f10-knob-texture-distance-buildings = Texturdist., Gebäude
f10-knob-texture-distance-buildings-about = Texturdistanz der Gebäude

f10-knob-texture-distance-objects = Texturdist., Objekte
f10-knob-texture-distance-objects-about = Texturdistanz der Objekte

f10-knob-texture-distance-hd = Texturdist., HD-Modelle
f10-knob-texture-distance-hd-about = Texturdistanz der Modelle in vollem Detail

f10-knob-texture-distance-orphan-hd = Texturdist., einzelne HD
f10-knob-texture-distance-orphan-hd-about = Texturdistanz der HD-Modelle ohne ferne Modelle

f10-knob-texture-distance-lod = Texturdist., ferne Modelle
f10-knob-texture-distance-lod-about = Texturdistanz der fernen (LOD-)Modelle

f10-knob-texture-distance-slod1 = Texturdist., fern 1
f10-knob-texture-distance-slod1-about = Texturdistanz der ferneren Modelle, Stufe 1

f10-knob-texture-distance-slod2 = Texturdist., fern 2
f10-knob-texture-distance-slod2-about = Texturdistanz der ferneren Modelle, Stufe 2

f10-knob-texture-distance-slod3 = Texturdist., fern 3
f10-knob-texture-distance-slod3-about = Texturdistanz der ferneren Modelle, Stufe 3

f10-knob-texture-distance-slod4 = Texturdist., fern 4
f10-knob-texture-distance-slod4-about = Texturdistanz der ferneren Modelle, Stufe 4

f10-knob-lens-flare-size = Größe der Lens Flares
f10-knob-lens-flare-size-about = Größe, in der die Lens Flares gezeichnet werden

f10-knob-triple-buffering = Dreifachpufferung
f10-knob-triple-buffering-about = 3 Spielbilder im Wechsel statt 2; unsere Kette hat 3
f10-knob-triple-buffering-risk = Kein Tempogewinn gemessen; 63 MB mehr in 4K

f10-knob-fullscreen-size = Vollbildauflösung
f10-knob-fullscreen-size-about = Größe des Bildes

f10-knob-frame-rate-limit = Bildratenbegrenzung
f10-knob-frame-rate-limit-about = Höchste Bilder pro Sekunde
f10-knob-frame-rate-limit-state = Bestimmt durch Bildratenlimit

f10-knob-vertical-sync = V-Sync
f10-knob-vertical-sync-about = Warten auf den Bildschirm
f10-knob-vertical-sync-state = Bestimmt durch Bildausgabe

f10-knob-ui-overlay = Eigenes Bild der Oberfläche
f10-knob-ui-overlay-about = Die Oberfläche in ihrer eigenen Größe gezeichnet

f10-knob-ui-size = Auflösung der Oberfläche
f10-knob-ui-size-about = Größe, in der die Oberfläche gezeichnet wird

f10-knob-windowed = Fenstermodus
f10-knob-windowed-about = Fenster oder Vollbild
f10-knob-windowed-state = Immer ein Fenster, in der Größe der Ausgabeauflösung

f10-knob-windowed-size = Fensterauflösung
f10-knob-windowed-size-about = Größe des Fensters

f10-knob-pause-on-focus-loss = Pause im Hintergrund
f10-knob-pause-on-focus-loss-about = Pause, wenn ein anderes Fenster vorn ist

f10-knob-card-name = Name der Grafikkarte
f10-knob-card-name-about = Der Name der Konsole in den Voreinstellungen des Spiels
f10-knob-card-name-state = Keine Wirkung gefunden: ein Name, den das Spiel nur kopiert

f10-knob-ai-behaviour = KI-Verhalten
f10-knob-ai-behaviour-about = Verhalten der Figuren

f10-knob-ai-components = KI-Komponenten
f10-knob-ai-components-about = Teile des Denkens der Figuren

f10-knob-ai-motion = KI-Bewegung
f10-knob-ai-motion-about = Bewegung der Figuren

f10-knob-ai-time-slices = KI-Aktualisierungsrate
f10-knob-ai-time-slices-about = Schritt, in dem neue Figuren denken: 0,1 bei Niedrig bis 0,04

f10-knob-audio-voices = Stimmenbudget
f10-knob-audio-voices-about = Zugleich abgespielte Klänge

f10-knob-audio-ambisonics = Budget der Surround-Umgebung
f10-knob-audio-ambisonics-about = Surround-Umgebungsklänge zugleich

f10-knob-audio-groups = Gruppen von Klangumgebungen
f10-knob-audio-groups-about = Gruppen von Klängen, die eine Umgebung teilen

f10-knob-audio-metrics = Detail der Klangumgebung
f10-knob-audio-metrics-about = Vermessung der Umgebung für das Echo

f10-knob-audio-slow-updates = Weniger Klang-Updates
f10-knob-audio-slow-updates-about = Aktualisiert Klänge seltener

f10-knob-people-density = Personendichte
f10-knob-people-density-about = Menschen auf den Straßen

f10-knob-traffic-density = Verkehrsdichte
f10-knob-traffic-density-about = Fahrzeuge auf den Straßen

f10-knob-physics = Physik
f10-knob-physics-about = Niedrig ist eine günstigere Physik; die anderen Stufen sind gleich
f10-knob-physics-risk = Experimentell; Niedrig kann ändern, wie sich Dinge bewegen

f10-knob-anisotropic-filtering = Anisotrope Filterung
f10-knob-anisotropic-filtering-about = Schärfe von Texturen, die schräg gesehen werden

f10-knob-desired-fps = Gewünschte Bildrate
f10-knob-desired-fps-about = Die Bildrate, die das Spiel anstreben soll

f10-knob-overall-quality = Gesamtqualität
f10-knob-overall-quality-about = Ein Regler für die ganze Grafik

f10-knob-fsr-sharpening = FSR-Schärfen
f10-knob-fsr-sharpening-about = Schärfen nach dem FSR des Spiels

f10-knob-fur = Fell
f10-knob-fur-about = Qualität des Fells; das Spiel prüft nur auf Hoch

f10-knob-people-textures = Personentexturen
f10-knob-people-textures-about = Größte Texturgröße der Personen

f10-knob-people-prop-textures = Texturen der Sachen von Personen
f10-knob-people-prop-textures-about = Größte Texturgröße dessen, was Personen tragen

f10-knob-rt-moving-things = Bewegte RT-Schatten
f10-knob-rt-moving-things-about = Bewegte Dinge in raytraced Lampenschatten; RT bleibt an

f10-knob-scene-scale = Szenenskalierung
f10-knob-scene-scale-about = Beide Seiten der Szene mal diesen Wert; weniger ist schneller
f10-knob-scene-scale-risk = Experimentell; nur mit Upscaler aus, skaliert zusätzlich

f10-knob-long-shadows = Lange Schatten
f10-knob-long-shadows-about = Schatten, die weiter reichen

f10-knob-sharpening-strength = Stärke des Schärfens
f10-knob-sharpening-strength-about = Wie stark das Schärfen ist

f10-knob-map-smoothing = Kantenglättung der Karte
f10-knob-map-smoothing-about = Kantenglättung (MSAA) der Karte

f10-knob-graphics-card = Grafikkarte
f10-knob-graphics-card-about = Die Karte, mit der das Spiel zeichnet

f10-knob-monitor = Monitor
f10-knob-monitor-about = Der Monitor, auf dem das Spiel angezeigt wird

# VINT, 2026-12-30. Pipeline jobs and distinct resident pipelines.
hud-pipelines = Pipelines vorbereiten
hud-known-pipelines = Bekannte Pipelines
hud-menu-waits = Danach ist die Eingabe wieder möglich.
hud-key-skip = Rücktaste
hud-hold-to-skip = zum Überspringen halten
hud-loading = Lädt
hud-recording = Frames werden aufgezeichnet
hud-saved = Frame-Protokoll gespeichert
hud-not-saved = Frame-Protokoll nicht geschrieben: das Protokoll nennt den Grund
