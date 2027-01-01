### EngineHook: Italiano (it). The source of every text is en.ftl; docs/translating.md says how
### this file is written, checked and tried. Not checked by a native speaker yet.

## Words used in many places

common-on = Attivo
common-off = Disattivo
common-default = Predefinito
common-custom = Personalizzato

## The interface language (this setting)

f10-interface-language = Lingua del menu
f10-interface-language-about = Lingua di questo menu; il gioco ha la sua

## F10: head, pages and the keys at the bottom

f10-tab-graphics = Grafica
f10-tab-advanced = Avanzate
f10-tab-display = Schermo
f10-tab-overlay = Overlay
f10-tab-game = Gioco
f10-close = Chiudi
f10-warning = Sperimentale: possono far chiudere il gioco, rovinare l'immagine o rallentarlo. Cambiane una alla volta.
f10-note-game = Queste prevalgono su ciò che ricorda un salvataggio

f10-key-up-down = Su Giù
f10-key-left-right = Sinistra Destra
f10-key-del = Canc
f10-key-tab = Tab
f10-key-shift-up-down = Maiusc + Su Giù
f10-key-esc = Esc
f10-does-choose = scegli
f10-does-change = cambia
f10-does-default = predefinito
f10-does-next-page = pagina dopo
f10-does-next-group = gruppo dopo
f10-does-close = chiudi
f10-pad-dpad = Croce direz.
f10-pad-a = A, Croce
f10-pad-x = X, Quadrato
f10-pad-shoulders = LB RB, L1 R1
f10-pad-triggers = LT RT, L2 R2
f10-pad-b = B, Cerchio
f10-does-choose-change = scegli, cambia
f10-does-press = premi
f10-does-page = pagina
f10-does-group = gruppo
f10-saved-on-closing = Salvato alla chiusura

## F10: what a row shows

f10-mark-now = Subito
f10-mark-pause = Breve pausa
f10-mark-next-start = Prossimo avvio
f10-mark-not-used = Non ancora usato
f10-mark-locked = Bloccato
f10-mark-no-effect = Nessun effetto
f10-mark-not-available = Non disponibile
f10-mark-part-pause = In parte dopo una breve pausa
f10-mark-part-next-start = In parte al prossimo avvio
f10-reset = Ripristina
f10-show = Mostra
f10-hide = Nascondi
f10-default-is = Predefinito: { $value }
f10-now-is = Ora: { $value }
f10-go-to = Vai a { $setting }
f10-risk-is = Rischio: { $risk }
f10-in-game-code = Nel codice del gioco: { $section }
f10-section-video = Video
f10-section-graphics = Grafica
f10-section-advanced-graphics = Grafica avanzata
f10-value-another = un altro valore
f10-value-not-read = non ancora letto
f10-value-with-note = { $value } ({ $note })
f10-note-default = predefinito
f10-note-beyond = oltre
f10-note-none = nessuno

f10-applies-now = Si applica subito
f10-applies-part-pause = Si applica subito, in parte dopo una breve pausa
f10-applies-part-next-start = Si applica subito, in parte al prossimo avvio del gioco
f10-applies-pause = Si applica dopo una breve pausa: il gioco reimposta la grafica
f10-applies-next-start = Si applica al prossimo avvio del gioco
f10-applies-not-used = Salvato, ma non ancora usato da questa versione

f10-only-with-fsr4 = Solo con l'upscaler FSR 4
f10-only-with-first-person = Solo con la visuale in prima persona attiva
f10-no-shading-rate = Questa scheda grafica non ha il variable rate shading
f10-no-fsr4 = FSR 4 non disponibile su questa scheda
f10-own-refused = Il tuo upscaler non si è avviato, vedi il log

## F10: buttons that are no setting

f10-give-back = Ripristina tutte le impostazioni grafiche
f10-give-back-about = Ogni impostazione grafica torna al valore predefinito, anche quelle avanzate
f10-reset-advanced = Ripristina le impostazioni avanzate
f10-reset-advanced-about = Le impostazioni di questa pagina tornano ai valori predefiniti
f10-unsupported = Non supportate dal gioco
f10-unsupported-about = Ciò che questa versione del gioco non legge, o che non va cambiato
f10-unsupported-count = Non supportate dal gioco ({ $count })
f10-unsupported-short = Non supportate
f10-press-again = Premi di nuovo per farlo
f10-profile-note = Risoluzione e limite di frame restano come sono
f10-preset-note = Sperimentale: i livelli di questa pagina tutti insieme

## F10: the line at the bottom when something went wrong

f10-status-file-unused = { $file }: { $error } (valori predefiniti in uso)
f10-status-unknown-key = { $file }: riga { $line }: chiave sconosciuta { $key } (tenuta, non usata)
f10-status-not-saved = non salvato: { $error }
f10-status-not-applied = Non applicato: { $why } ({ $name })
f10-status-graphics-refused = impostazioni grafiche non applicate: { $name }
f10-status-hdr-changed = L'HDR dello schermo è cambiato: il gioco lo segue dal prossimo avvio
f10-scaling = Rendering { $render } -> Uscita { $output } ({ $how })
f10-scaling-native = nativa
f10-scaling-by = { $name }, { $percent } %
f10-scaling-by-active = { $name }, { $percent } %; attivo { $active }
f10-scaling-own = il tuo upscaler

## F10: the headings of the graphics settings

f10-group-light = Luce
f10-group-shadows = Ombre
f10-group-ray-tracing = Ray tracing
f10-group-reflections = Riflessi
f10-group-water = Acqua
f10-group-air = Nebbia e aria
f10-group-world = Mondo
f10-group-textures = Texture
f10-group-hair = Capelli e particelle
f10-group-camera = Effetti di camera
f10-group-population = Popolazione
f10-group-ai = IA
f10-group-physics = Fisica
f10-group-audio = Audio
f10-group-gpu = Scheda grafica
f10-group-system = Sistema
f10-group-screen-effects = Effetti a schermo

## F10: the port's own settings

f10-fps-cap = Limite di frame
f10-fps-cap-about = Massimo di frame al secondo; Auto segue il monitor
f10-fps-uncapped = Senza limite
f10-present = Presentazione
f10-present-about = Senza V-sync: ritardo minimo; tearing su un monitor senza VRR
f10-present-without-vsync = Senza V-sync (VRR)
f10-present-vsync = V-sync
f10-output = Risoluzione di uscita
f10-output-about = Dimensione dell'immagine che vedi; 5120 x 2880 richiede un upscaler
f10-upscaler = Upscaler
f10-upscaler-native = Disattivo (nativa)
f10-upscaler-native-about = Nessun upscaling, fino a 3840 x 2160: il rendering è alla risoluzione di uscita
f10-upscaler-rockstar = Rockstar (del gioco)
f10-upscaler-rockstar-about = L'upscaler TAA del gioco: scena a 2/3, TAA fino all'uscita
f10-upscaler-fsr4-about = AMD FSR 4 al posto del TAA del gioco, alla scala di rendering
f10-upscaler-own = Il tuo upscaler
f10-upscaler-own-about = L'upscaler che hai installato, al posto del TAA del gioco
f10-upscaler-own-model = Il tuo upscaler sceglie da sé il modello: lascia Auto
f10-render-scale = Scala di rendering
f10-render-scale-about = Quota della risoluzione di uscita che FSR 4 calcola; più bassa è più veloce
f10-scale-native = 100 % (nativa)
f10-scale-game = 67 % (quella del gioco)
f10-scale-100 = 100 %
f10-scale-77 = 77 % (Ultra qualità)
f10-scale-67 = 67 % (Qualità)
f10-scale-59 = 59 % (Bilanciato)
f10-scale-50 = 50 % (Prestazioni)
f10-fsr4-model = Modello di FSR 4
f10-fsr4-model-about = Auto lascia ad AMD la scelta del modello adatto alla scheda grafica
f10-auto = Auto
f10-auto-amd = Auto (AMD)
f10-language = Lingua
f10-language-about = Lingua dei testi e dei menu del gioco
f10-language-auto = Auto (Windows)
f10-subtitles = Sottotitoli
f10-subtitles-about = Ciò che dicono i personaggi, come testo
f10-anti-lag-about = Solo AMD: meno ritardo dei comandi quando il limite è la scheda grafica
f10-first-person = Visuale in prima persona
f10-first-person-about = Attivo: un tasto la attiva, B se non ne hai scelto un altro
f10-first-person-fov = Campo visivo in prima persona
f10-first-person-fov-about = Quanto vedi ai lati a piedi; i mirini non cambiano
f10-fov-game = Quello del gioco
f10-fov-degrees = { $degrees } gradi
# VINT, 2026-12-30. Three F9 states with shared panel rows.
f10-perf-overlay = Overlay delle prestazioni (F9)
f10-perf-overlay-about = F9 mostra il pannello compatto, aggiunge i dettagli sotto e poi nasconde il pannello.
f10-perf-compact = Compatto
f10-perf-full = Esteso
f10-text-size = Dimensione del testo
f10-text-size-about = Dimensione del testo nel menu F10
f10-size-small = Piccolo
f10-size-medium = Medio
f10-size-large = Grande
f10-counter-corner = Posizione del contatore
f10-counter-corner-about = Scegli un angolo per il pannello. Gli avvisi appaiono in alto se lo spazio lo consente.
f10-corner-top-left = In alto a sinistra
f10-corner-top-right = In alto a destra
f10-corner-bottom-left = In basso a sinistra
f10-corner-bottom-right = In basso a destra
f10-counter-size = Dimensione del contatore
f10-counter-size-about = Dimensione del contatore e dei suoi avvisi; segue l'altezza dello schermo
f10-preset = Tutti i livelli di qualità
f10-preset-about = Sperimentale: i livelli di qualità di questa pagina tutti insieme
f10-profile = Profilo console
f10-profile-about = Grafica come su quella console; risoluzione e limite di frame restano
f10-texture-detail = Dettaglio delle texture
f10-texture-detail-about = Più basso sfoca prima le texture con la distanza e risparmia VRAM

f10-effect-depth-of-field = Profondità di campo
f10-effect-depth-of-field-about = Sfocatura di ciò che è fuori fuoco, anche nei filmati
f10-effect-vignette = Vignettatura
f10-effect-vignette-about = Angoli più scuri sempre
f10-effect-dark-edges = Bordi scuri dello schermo
f10-effect-dark-edges-about = Una sfumatura scura lungo i bordi, oltre alla vignettatura
f10-effect-heat-haze = Foschia di calore
f10-effect-heat-haze-about = L'aria che tremola sopra il calore; nebbia e luce restano
f10-effect-aim-vignette = Vignettatura in mira
f10-effect-aim-vignette-about = Angoli più scuri mentre miri o ti muovi in fretta

## F10: values of the game's graphics settings

f10-level-low = Basso
f10-level-medium = Medio
f10-level-high = Alto
f10-level-ultra = Ultra
f10-value-reduced = Ridotto
f10-value-full = Intero
f10-value-half = Metà
f10-value-quarter = Un quarto
f10-value-eighth = Un ottavo
f10-value-normal = Normale
f10-value-double = Doppio

## F10: why a row of the game's settings is not an ordinary one

f10-state-unread = Nessun effetto trovato: nulla nel gioco la legge
f10-state-reset-only = Nessun effetto trovato: un cambio causa solo un reset dei frame
f10-state-master = Nessun effetto trovato: contano solo le impostazioni separate qui sotto
f10-state-absent = Nessun effetto: questa versione del gioco non ha questa impostazione
f10-risk-untried = Sperimentale
f10-risk-may-crash = Sperimentale; può far chiudere il gioco
f10-risk-beyond = I valori «oltre» sono fuori dall'intervallo del menu del gioco
f10-risk-untried-memory = Sperimentale; i livelli più alti usano più memoria video
f10-state-set-by-output = Deciso da Risoluzione di uscita
f10-state-port-chooses = Lo sceglie il port con le proprie impostazioni dello schermo

## Names of techniques (LOD, BVH, RT, TAA, MSAA, FSR) stay as they are.

f10-knob-ambient-lighting = Illuminazione ambientale
f10-knob-ambient-lighting-about = Qualità della luce ambientale

f10-knob-sun-cascades = Ombre del sole
f10-knob-sun-cascades-about = Qualità delle ombre del sole

f10-knob-global-illumination = Illuminazione globale
f10-knob-global-illumination-about = Qualità della luce indiretta (rimbalzata)

f10-knob-hair = Capelli
f10-knob-hair-about = Resa dei capelli; Ultra attiva una modalità in più

f10-knob-lighting = Illuminazione
f10-knob-lighting-about = Qualità dell'illuminazione; Basso spegne alcuni termini di luce

f10-knob-local-light-maps = Ombre delle luci locali
f10-knob-local-light-maps-about = Ombre di lampade e luci locali; Ultra: fattore 1,5

f10-knob-planar-reflections = Specchi
f10-knob-planar-reflections-about = Qualità dei riflessi degli specchi (planari)

f10-knob-particles = Particelle
f10-knob-particles-about = Qualità degli effetti di particelle (fumo, scintille, fuoco)

f10-knob-reflections = Riflessi
f10-knob-reflections-about = Mappe dei riflessi: Basso 128 px, da Medio in su 256 px

f10-knob-taa = AA temporale
f10-knob-taa-about = Anti-aliasing temporale; Disattivo lascia i bordi seghettati

f10-knob-tessellation = Tassellazione
f10-knob-tessellation-about = Passo di tassellazione delle superfici: 4, 2, 1, 0,5 (Basso..Ultra)

f10-knob-volumetrics = Volumetria
f10-knob-volumetrics-about = Qualità di nebbia e fasci di luce

f10-knob-water = Acqua
f10-knob-water-about = Qualità della superficie dell'acqua

f10-knob-decals = Decalcomanie
f10-knob-decals-about = Qualità delle decalcomanie (segni, sporco e danni sulle superfici)

f10-knob-particle-lighting = Illuminazione delle particelle
f10-knob-particle-lighting-about = Come sono illuminate le particelle

f10-knob-scattering-volume = Volume di diffusione
f10-knob-scattering-volume-about = Diffusione della luce nell'aria

f10-knob-terrain = Terreno
f10-knob-terrain-about = Dettaglio del terreno

f10-knob-terrain-sun-maps = Ombre del terreno
f10-knob-terrain-sun-maps-about = Ombre proiettate dal terreno

f10-knob-trees = Alberi
f10-knob-trees-about = Dettaglio degli alberi

f10-knob-imposters = Impostori
f10-knob-imposters-about = Sagome piatte disegnate al posto degli oggetti lontani

f10-knob-volumetrics-lighting = Illuminazione volumetrica
f10-knob-volumetrics-lighting-about = Illuminazione dentro nebbia e fasci di luce

f10-knob-volumetrics-raymarch = Raymarch volumetrico
f10-knob-volumetrics-raymarch-about = Campionamento di nebbia e fasci di luce

f10-knob-water-lighting = Illuminazione dell'acqua
f10-knob-water-lighting-about = Come è illuminata l'acqua

f10-knob-water-reflections = Riflessi sull'acqua
f10-knob-water-reflections-about = Riflessi sull'acqua

f10-knob-water-refraction = Rifrazione dell'acqua
f10-knob-water-refraction-about = Ciò che si vede attraverso l'acqua

f10-knob-water-simulation = Simulazione dell'acqua
f10-knob-water-simulation-about = Movimento dell'acqua (onde, increspature)

f10-knob-water-tessellation = Tassellazione dell'acqua
f10-knob-water-tessellation-about = Maglia della superficie dell'acqua; Ultra è oltre il menu del gioco
f10-knob-water-tessellation-risk = Ultra è fuori dall'intervallo del menu del gioco

f10-knob-rt-structure = Struttura RT (BVH)
f10-knob-rt-structure-about = Sperimentale: dettaglio della struttura di ray tracing (l'RT resta attivo)

f10-knob-rt-sun = Qualità RT del sole
f10-knob-rt-sun-about = Sopra Basso le ombre del sole sono in ray tracing; l'RT resta attivo
f10-knob-rt-sun-risk = Sperimentale; le ombre del sole in ray tracing costano tempo di GPU

f10-knob-alpha-transmission = Luce attraverso il fogliame
f10-knob-alpha-transmission-about = Luce attraverso foglie e superfici sottili

f10-knob-hair-simulation = Simulazione dei capelli
f10-knob-hair-simulation-about = Movimento dei capelli

f10-knob-texture-streaming = Streaming delle texture
f10-knob-texture-streaming-about = Qualità dello streaming delle texture

f10-knob-grass-sun-occlusion = Ombre dell'erba
f10-knob-grass-sun-occlusion-about = Ombre dell'erba; Basso non ne ha, gli altri livelli sono uguali

f10-knob-draw-distance = Distanza di disegno (LOD)
f10-knob-draw-distance-about = Distanza del dettaglio degli oggetti; sopra 1 lo tiene più lontano

f10-knob-texture-distance = Distanza delle texture
f10-knob-texture-distance-about = Distanza del dettaglio delle texture; sopra 1 lo tiene più lontano

f10-knob-small-cull = Scarto degli oggetti piccoli
f10-knob-small-cull-about = Gli oggetti più piccoli di così non sono disegnati; 0 li disegna tutti

f10-knob-texture-upgrades = Migliorie texture/frame
f10-knob-texture-upgrades-about = Migliorie di dettaglio delle texture che lo streamer fa in un frame

f10-knob-vehicle-detail-bias = Bias di dettaglio dei veicoli
f10-knob-vehicle-detail-bias-about = Bias di dettaglio dei veicoli

f10-knob-screen-space-sun = Occl. solare screen-space
f10-knob-screen-space-sun-about = Termine d'ombra solare in screen-space, da 0 a 1

f10-knob-height-map-sun = Occl. solare height-map
f10-knob-height-map-sun-about = Termine d'ombra solare dalla height-map del mondo, da 0 a 1

f10-knob-tinted-alpha-occlusion = Occl. dei vetri colorati
f10-knob-tinted-alpha-occlusion-about = Ombre colorate attraverso i vetri colorati

f10-knob-particle-occlusion = Occlusione solare particelle
f10-knob-particle-occlusion-about = Le particelle proiettano ombre del sole

f10-knob-tree-tessellation = Tassellazione degli alberi
f10-knob-tree-tessellation-about = Tassellazione degli alberi

f10-knob-variable-rate-shading = Variable rate shading
f10-knob-variable-rate-shading-about = Scambia dettaglio con velocità: alcuni oggetti hanno uno shading più grezzo
f10-knob-variable-rate-shading-risk = L'erba diventa più granulosa; da 0,1 a 0,6 ms a frame

f10-knob-title-upscaler-level = Livello dell'upscaler del gioco
f10-knob-title-upscaler-level-about = Una costante dell'upscaler del gioco
f10-knob-title-upscaler-level-risk = Sperimentale; visto solo con l'upscaler Rockstar

f10-knob-skin-scattering = Luce nella pelle
f10-knob-skin-scattering-about = Luce sotto la pelle; sotto Alto è calcolata a metà dimensione

f10-knob-textures = Texture
f10-knob-textures-about = Qualità delle texture

f10-knob-async-compute = Calcolo asincrono
f10-knob-async-compute-about = Lavoro della scheda grafica a fianco del disegno

f10-knob-damage-models = Modelli danneggiati
f10-knob-damage-models-about = Modelli delle cose danneggiate

f10-knob-decoration-size = Dimensione del target decorazioni
f10-knob-decoration-size-about = Dimensione del target di sporco e usura
f10-knob-decoration-size-risk = Sperimentale; Intero usa più memoria video

f10-knob-deep-surface = Superfici profonde
f10-knob-deep-surface-about = Terreno che cede, come sabbia e fango

f10-knob-grass-distance = Distanza dell'erba
f10-knob-grass-distance-about = Distanza del dettaglio dell'erba

f10-knob-hair-memory = Memoria dei capelli
f10-knob-hair-memory-about = Memoria video riservata ai capelli: da circa 47 a 126 MB

f10-knob-motion-blur = Motion blur
f10-knob-motion-blur-about = Sfocatura di ciò che si muove in fretta

f10-knob-motion-blur-limit = Limite del motion blur
f10-knob-motion-blur-limit-about = La sfocatura più lunga; richiede Motion blur

f10-knob-motion-blur-strength = Intensità del motion blur
f10-knob-motion-blur-strength-about = Quanto è forte la sfocatura; richiede Motion blur

f10-knob-surface-relief = Rilievo delle superfici
f10-knob-surface-relief-about = Rilievo disegnato nelle superfici piatte (parallasse)

f10-knob-rt-local = Ombre RT delle lampade
f10-knob-rt-local-about = Sopra Basso le lampade fanno ombre in ray tracing; l'RT resta attivo
f10-knob-rt-local-risk = Sperimentale; le ombre delle lampade in ray tracing costano tempo di GPU

f10-knob-rt-far-lights = Ombre RT delle luci lontane
f10-knob-rt-far-lights-about = Ombre in ray tracing delle luci lontane; richiede RT del sole sopra Basso
f10-knob-rt-far-lights-risk = Sperimentale; costa tempo di GPU

f10-knob-see-through-shadows = Dimensione ombre trasparenti
f10-knob-see-through-shadows-about = Dimensione della shadow map delle cose trasparenti; Alto è la più grande

f10-knob-soft-shadows = Ombre morbide
f10-knob-soft-shadows-about = Filtro dei bordi delle ombre del sole: 2, 7, 11, 12

f10-knob-sharpening = Nitidezza
f10-knob-sharpening-about = La nitidezza dell'immagine propria del gioco
f10-knob-sharpening-risk = Sperimentale; con FSR 4 può non fare nulla

f10-knob-reflection-samples = Campioni dei riflessi
f10-knob-reflection-samples-about = Campioni dei riflessi in screen-space

f10-knob-transfer-queues = Code di trasferimento
f10-knob-transfer-queues-about = Copie su una coda propria della scheda grafica

f10-knob-vehicle-textures = Texture dei veicoli
f10-knob-vehicle-textures-about = Dimensione massima delle texture dei veicoli

f10-knob-hd-vehicles = Veicoli in pieno dettaglio
f10-knob-hd-vehicles-about = Quanti veicoli hanno il pieno dettaglio insieme

f10-knob-fog-full-size = Nebbia senza limite di dimensione
f10-knob-fog-full-size-about = Lascia crescere la dimensione della nebbia con quella di uscita
f10-knob-fog-full-size-risk = Sperimentale; Attivo costa più tempo di GPU in 4K

f10-knob-water-reflection-width = Larghezza riflessi dell'acqua
f10-knob-water-reflection-width-about = Larghezza del target dei riflessi dell'acqua, in pixel

f10-knob-water-reflection-height = Altezza riflessi dell'acqua
f10-knob-water-reflection-height-about = Altezza del target dei riflessi dell'acqua, in pixel

f10-knob-water-screen-reflections = Riflessi screen-space dell'acqua
f10-knob-water-screen-reflections-about = Riflessi in screen-space sull'acqua

f10-knob-water-waves = Onde di superficie dell'acqua
f10-knob-water-waves-about = Simulazione delle onde sulla superficie dell'acqua

f10-knob-weapon-textures = Texture delle armi
f10-knob-weapon-textures-about = Dimensione massima delle texture delle armi

f10-knob-time-cycle = Qualità dell'ora del giorno
f10-knob-time-cycle-about = Un livello della luce e del meteo nel corso del giorno
f10-knob-time-cycle-risk = Sperimentale; non si sa che cosa cambi ogni livello

f10-knob-mip-bias = Bias di nitidezza delle texture
f10-knob-mip-bias-about = Sotto 0 le texture sono più nitide e sfarfallano di più
f10-knob-mip-bias-risk = Sperimentale; un valore basso sfarfalla e costa tempo di GPU

f10-knob-texture-distance-near = Dist. texture, mat. fini
f10-knob-texture-distance-near-about = Distanza delle texture dei materiali marcati alti

f10-knob-texture-distance-medium = Dist. texture, mat. medi
f10-knob-texture-distance-medium-about = Distanza delle texture dei materiali marcati medi

f10-knob-texture-distance-low = Dist. texture, mat. semplici
f10-knob-texture-distance-low-about = Distanza delle texture dei materiali marcati bassi

f10-knob-texture-distance-buildings = Dist. texture, edifici
f10-knob-texture-distance-buildings-about = Distanza delle texture degli edifici

f10-knob-texture-distance-objects = Dist. texture, oggetti
f10-knob-texture-distance-objects-about = Distanza delle texture degli oggetti

f10-knob-texture-distance-hd = Dist. texture, modelli HD
f10-knob-texture-distance-hd-about = Distanza delle texture dei modelli in pieno dettaglio

f10-knob-texture-distance-orphan-hd = Dist. texture, HD isolati
f10-knob-texture-distance-orphan-hd-about = Distanza delle texture dei modelli HD senza modelli lontani

f10-knob-texture-distance-lod = Dist. texture, modelli lontani
f10-knob-texture-distance-lod-about = Distanza delle texture dei modelli lontani (LOD)

f10-knob-texture-distance-slod1 = Dist. texture, lontani 1
f10-knob-texture-distance-slod1-about = Distanza delle texture dei modelli più lontani, passo 1

f10-knob-texture-distance-slod2 = Dist. texture, lontani 2
f10-knob-texture-distance-slod2-about = Distanza delle texture dei modelli più lontani, passo 2

f10-knob-texture-distance-slod3 = Dist. texture, lontani 3
f10-knob-texture-distance-slod3-about = Distanza delle texture dei modelli più lontani, passo 3

f10-knob-texture-distance-slod4 = Dist. texture, lontani 4
f10-knob-texture-distance-slod4-about = Distanza delle texture dei modelli più lontani, passo 4

f10-knob-lens-flare-size = Dimensione dei lens flare
f10-knob-lens-flare-size-about = Dimensione a cui sono disegnati i lens flare

f10-knob-triple-buffering = Triplo buffer
f10-knob-triple-buffering-about = 3 immagini del gioco a turno invece di 2; la nostra catena ne ha 3
f10-knob-triple-buffering-risk = Nessun guadagno di velocità misurato; 63 MB in più in 4K

f10-knob-fullscreen-size = Risoluzione a schermo intero
f10-knob-fullscreen-size-about = Dimensione dell'immagine

f10-knob-frame-rate-limit = Limite di frame al secondo
f10-knob-frame-rate-limit-about = Massimo di frame al secondo
f10-knob-frame-rate-limit-state = Deciso da Limite di frame

f10-knob-vertical-sync = V-sync
f10-knob-vertical-sync-about = Attesa dello schermo
f10-knob-vertical-sync-state = Deciso da Presentazione

f10-knob-ui-overlay = Immagine separata dell'interfaccia
f10-knob-ui-overlay-about = L'interfaccia disegnata a una dimensione propria

f10-knob-ui-size = Risoluzione dell'interfaccia
f10-knob-ui-size-about = Dimensione a cui è disegnata l'interfaccia

f10-knob-windowed = In finestra
f10-knob-windowed-about = Finestra o schermo intero
f10-knob-windowed-state = Sempre una finestra, della dimensione di Risoluzione di uscita

f10-knob-windowed-size = Risoluzione della finestra
f10-knob-windowed-size-about = Dimensione della finestra

f10-knob-pause-on-focus-loss = Pausa in secondo piano
f10-knob-pause-on-focus-loss-about = Pausa quando un'altra finestra è davanti

f10-knob-card-name = Nome della scheda grafica
f10-knob-card-name-about = Il nome della console nei preset del gioco
f10-knob-card-name-state = Nessun effetto trovato: un nome che il gioco si limita a copiare

f10-knob-ai-behaviour = Comportamento dell'IA
f10-knob-ai-behaviour-about = Comportamento dei personaggi

f10-knob-ai-components = Componenti dell'IA
f10-knob-ai-components-about = Parti della mente dei personaggi

f10-knob-ai-motion = Movimento dell'IA
f10-knob-ai-motion-about = Movimento dei personaggi

f10-knob-ai-time-slices = Frequenza dell'IA
f10-knob-ai-time-slices-about = Passo a cui pensano i nuovi personaggi: da 0,1 a Basso fino a 0,04

f10-knob-audio-voices = Budget delle voci
f10-knob-audio-voices-about = Suoni riprodotti insieme

f10-knob-audio-ambisonics = Budget dell'ambiente surround
f10-knob-audio-ambisonics-about = Suoni d'ambiente surround insieme

f10-knob-audio-groups = Gruppi di ambienti sonori
f10-knob-audio-groups-about = Gruppi di suoni che condividono un ambiente

f10-knob-audio-metrics = Dettaglio dell'ambiente sonoro
f10-knob-audio-metrics-about = Misura dei dintorni per l'eco

f10-knob-audio-slow-updates = Meno aggiornamenti dei suoni
f10-knob-audio-slow-updates-about = Aggiorna i suoni meno spesso

f10-knob-people-density = Densità delle persone
f10-knob-people-density-about = Persone nelle strade

f10-knob-traffic-density = Densità del traffico
f10-knob-traffic-density-about = Veicoli sulle strade

f10-knob-physics = Fisica
f10-knob-physics-about = Basso è una fisica meno costosa; gli altri livelli sono uguali
f10-knob-physics-risk = Sperimentale; Basso può cambiare come si muovono le cose

f10-knob-anisotropic-filtering = Filtro anisotropico
f10-knob-anisotropic-filtering-about = Nitidezza delle texture viste di sbieco

f10-knob-desired-fps = Frame al secondo desiderati
f10-knob-desired-fps-about = I frame al secondo a cui il gioco dovrebbe puntare

f10-knob-overall-quality = Qualità complessiva
f10-knob-overall-quality-about = Un solo cursore per tutta la grafica

f10-knob-fsr-sharpening = Nitidezza FSR
f10-knob-fsr-sharpening-about = Nitidezza dopo l'FSR del gioco

f10-knob-fur = Pelliccia
f10-knob-fur-about = Qualità della pelliccia; il gioco controlla solo se è Alto

f10-knob-people-textures = Texture delle persone
f10-knob-people-textures-about = Dimensione massima delle texture delle persone

f10-knob-people-prop-textures = Texture degli oggetti delle persone
f10-knob-people-prop-textures-about = Dimensione massima delle texture di ciò che le persone indossano e portano

f10-knob-rt-moving-things = Ombre RT in movimento
f10-knob-rt-moving-things-about = Cose in movimento nelle ombre RT delle lampade; l'RT resta attivo

f10-knob-scene-scale = Scala della scena
f10-knob-scene-scale-about = Entrambi i lati della scena per questo valore; meno è più veloce
f10-knob-scene-scale-risk = Sperimentale; solo con Upscaler disattivo, scala in aggiunta

f10-knob-long-shadows = Ombre lunghe
f10-knob-long-shadows-about = Ombre che arrivano più lontano

f10-knob-sharpening-strength = Intensità della nitidezza
f10-knob-sharpening-strength-about = Quanto è forte la nitidezza

f10-knob-map-smoothing = Smussatura dei bordi della mappa
f10-knob-map-smoothing-about = Smussatura dei bordi (MSAA) della mappa

f10-knob-graphics-card = Scheda grafica
f10-knob-graphics-card-about = La scheda con cui il gioco disegna

f10-knob-monitor = Monitor
f10-knob-monitor-about = Il monitor su cui il gioco si mostra

# VINT, 2026-12-30. Pipeline jobs and distinct resident pipelines.
hud-pipelines = Preparazione delle pipeline
hud-known-pipelines = Pipeline note
hud-menu-waits = I comandi tornano al termine.
hud-key-skip = Backspace
hud-hold-to-skip = tieni premuto per saltare
hud-loading = Caricamento
hud-recording = Registrazione dei frame
hud-saved = Registro dei frame salvato
hud-not-saved = Registro dei frame non scritto: il log dice perché
