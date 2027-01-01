### EngineHook: Français (fr). The source of every text is en.ftl; docs/translating.md says how
### this file is written, checked and tried. Not checked by a native speaker yet.

## Words used in many places

common-on = Activé
common-off = Désactivé
common-default = Par défaut
common-custom = Personnalisé

## The interface language (this setting)

f10-interface-language = Langue du menu
f10-interface-language-about = Langue de ce menu

## F10: head, pages and the keys at the bottom

f10-tab-graphics = Graphismes
f10-tab-advanced = Avancé
f10-tab-display = Affichage
f10-tab-overlay = Overlay
f10-tab-game = Jeu
f10-close = Fermer
f10-warning = Expérimental : ces réglages peuvent faire planter le jeu, abîmer l'image ou le ralentir. Changez-en un à la fois.
f10-note-game = Ces réglages l'emportent sur ce que retient une sauvegarde

f10-key-up-down = Haut Bas
f10-key-left-right = Gauche Droite
f10-key-del = Suppr
f10-key-tab = Tab
f10-key-shift-up-down = Maj + Haut Bas
f10-key-esc = Échap
f10-does-choose = choisir
f10-does-change = changer
f10-does-default = par défaut
f10-does-next-page = page suivante
f10-does-next-group = groupe suivant
f10-does-close = fermer
f10-pad-dpad = Croix dir.
f10-pad-a = A, Croix
f10-pad-x = X, Carré
f10-pad-shoulders = LB RB, L1 R1
f10-pad-triggers = LT RT, L2 R2
f10-pad-b = B, Rond
f10-does-choose-change = choisir, changer
f10-does-press = appuyer
f10-does-page = page
f10-does-group = groupe
f10-saved-on-closing = Enregistré à la fermeture

## F10: what a row shows

f10-mark-now = Tout de suite
f10-mark-pause = Courte pause
f10-mark-next-start = Prochain lancement
f10-mark-not-used = Pas encore utilisé
f10-mark-locked = Verrouillé
f10-mark-no-effect = Aucun effet
f10-mark-not-available = Indisponible
f10-mark-part-pause = Partie après courte pause
f10-mark-part-next-start = Partie au prochain lancement
f10-reset = Réinit.
f10-show = Afficher
f10-hide = Masquer
f10-default-is = Par défaut : { $value }
f10-now-is = Actuel : { $value }
f10-go-to = Aller à { $setting }
f10-risk-is = Risque : { $risk }
f10-in-game-code = Dans le code du jeu : { $section }
f10-section-video = Vidéo
f10-section-graphics = Graphismes
f10-section-advanced-graphics = Graphismes avancés
f10-value-another = une autre valeur
f10-value-not-read = pas encore lu
f10-value-with-note = { $value } ({ $note })
f10-note-default = par défaut
f10-note-beyond = au-delà
f10-note-none = aucun

f10-applies-now = S'applique tout de suite
f10-applies-part-pause = S'applique tout de suite, en partie après une courte pause
f10-applies-part-next-start = S'applique tout de suite, en partie au prochain lancement du jeu
f10-applies-pause = S'applique après une courte pause : le jeu reconfigure ses graphismes
f10-applies-next-start = S'applique au prochain lancement du jeu
f10-applies-not-used = Enregistré, mais pas encore utilisé par cette version

f10-only-with-fsr4 = Seulement avec l'upscaler FSR 4
f10-only-with-first-person = Seulement avec la vue à la première personne activée
f10-no-shading-rate = Cette carte graphique n'a pas le variable rate shading
f10-no-fsr4 = FSR 4 n'est pas disponible sur cette carte
f10-own-refused = Votre propre upscaler n'a pas démarré, voyez le journal

## F10: buttons that are no setting

f10-give-back = Réinitialiser tous les réglages graphiques
f10-give-back-about = Chaque réglage graphique revient à sa valeur par défaut, les réglages avancés aussi
f10-reset-advanced = Réinitialiser les réglages avancés
f10-reset-advanced-about = Les réglages de cette page reviennent à leurs valeurs par défaut
f10-unsupported = Non pris en charge par le jeu
f10-unsupported-about = Ce que cette version du jeu ne lit pas, ou ce qu'il ne faut pas changer
f10-unsupported-count = Non pris en charge par le jeu ({ $count })
f10-unsupported-short = Non pris en charge
f10-press-again = Appuyez encore pour le faire
f10-profile-note = La résolution et la limite d'images restent telles quelles
f10-preset-note = Expérimental : les niveaux de cette page tous ensemble

## F10: the line at the bottom when something went wrong

f10-status-file-unused = { $file } : { $error } (valeurs par défaut utilisées)
f10-status-unknown-key = { $file } : ligne { $line } : clé inconnue { $key } (gardée, non utilisée)
f10-status-not-saved = non enregistré : { $error }
f10-status-not-applied = Non appliqué : { $why } ({ $name })
f10-status-graphics-refused = réglages graphiques non appliqués : { $name }
f10-status-hdr-changed = Le HDR de l'écran a changé : le jeu suivra au prochain démarrage
f10-scaling = Rendu { $render } -> Sortie { $output } ({ $how })
f10-scaling-native = natif
f10-scaling-by = { $name }, { $percent } %
f10-scaling-by-active = { $name }, { $percent } % ; actif : { $active }
f10-scaling-own = votre upscaler

## F10: the headings of the graphics settings

f10-group-light = Lumière
f10-group-shadows = Ombres
f10-group-ray-tracing = Ray tracing
f10-group-reflections = Reflets
f10-group-water = Eau
f10-group-air = Brouillard et air
f10-group-world = Monde
f10-group-textures = Textures
f10-group-hair = Cheveux et particules
f10-group-camera = Effets de caméra
f10-group-population = Population
f10-group-ai = IA
f10-group-physics = Physique
f10-group-audio = Audio
f10-group-gpu = Carte graphique
f10-group-system = Système
f10-group-screen-effects = Effets d'écran

## F10: the port's own settings

f10-fps-cap = Limite d'images
f10-fps-cap-about = Maximum d'images par seconde ; Auto suit l'écran
f10-fps-uncapped = Sans limite
f10-present = Présentation
f10-present-about = Sans V-sync : délai minimal ; tearing sur un écran sans VRR
f10-present-without-vsync = Sans V-sync (VRR)
f10-present-vsync = V-sync
f10-output = Résolution de sortie
f10-output-about = Taille de l'image que vous voyez ; 5120 x 2880 demande un upscaler
f10-upscaler = Upscaler
f10-upscaler-native = Désactivé (natif)
f10-upscaler-native-about = Pas d'upscaling, jusqu'à 3840 x 2160 : rendu à la résolution de sortie
f10-upscaler-rockstar = Rockstar (celui du jeu)
f10-upscaler-rockstar-about = L'upscaler TAA du jeu : scène aux 2/3, TAA jusqu'à la sortie
f10-upscaler-fsr4-about = AMD FSR 4 à la place du TAA du jeu, à l'échelle de rendu
f10-upscaler-own = Votre propre upscaler
f10-upscaler-own-about = L'upscaler que vous avez installé, à la place du TAA du jeu
f10-upscaler-own-model = Votre propre upscaler choisit son modèle : laissez sur Auto
f10-render-scale = Échelle de rendu
f10-render-scale-about = Part de la résolution de sortie que FSR 4 calcule ; plus bas, c'est plus rapide
f10-scale-native = 100 % (natif)
f10-scale-game = 67 % (celle du jeu)
f10-scale-100 = 100 %
f10-scale-77 = 77 % (Ultra qualité)
f10-scale-67 = 67 % (Qualité)
f10-scale-59 = 59 % (Équilibré)
f10-scale-50 = 50 % (Performance)
f10-fsr4-model = Modèle FSR 4
f10-fsr4-model-about = Auto laisse AMD choisir le modèle qui convient à la carte graphique
f10-auto = Auto
f10-auto-amd = Auto (AMD)
f10-language = Langue
f10-language-about = Langue des textes et des menus du jeu
f10-language-auto = Auto (Windows)
f10-subtitles = Sous-titres
f10-subtitles-about = Ce que disent les personnages, en texte
f10-anti-lag-about = AMD seulement : moins de latence quand la carte graphique est la limite
f10-first-person = Vue à la première personne
f10-first-person-about = Activé : une touche la bascule, B si vous n'en avez pas choisi d'autre
f10-first-person-fov = Champ de vision à la première personne
f10-first-person-fov-about = Ce que vous voyez sur les côtés à pied ; les lunettes de visée ne changent pas
f10-fov-game = Celui du jeu
f10-fov-degrees = { $degrees } degrés
# VINT, 2026-12-30. Three F9 states with shared panel rows.
f10-perf-overlay = Overlay de performances (F9)
f10-perf-overlay-about = F9 affiche le panneau compact, ajoute les détails en dessous, puis masque le panneau.
f10-perf-compact = Compact
f10-perf-full = Détaillé
f10-text-size = Taille du texte
f10-text-size-about = Taille du texte du menu F10
f10-size-small = Petit
f10-size-medium = Moyen
f10-size-large = Grand
f10-counter-corner = Position du compteur
f10-counter-corner-about = Choisissez le coin du panneau. Les messages apparaissent en haut si la place le permet.
f10-corner-top-left = En haut à gauche
f10-corner-top-right = En haut à droite
f10-corner-bottom-left = En bas à gauche
f10-corner-bottom-right = En bas à droite
f10-counter-size = Taille du compteur
f10-counter-size-about = Taille du compteur et de ses messages ; elle suit la hauteur de l'écran
f10-preset = Tous les niveaux de qualité
f10-preset-about = Expérimental : les niveaux de qualité de cette page tous ensemble
f10-profile = Profil de console
f10-profile-about = Graphismes comme sur cette console ; résolution et limite d'images restent
f10-texture-detail = Détail des textures
f10-texture-detail-about = Plus bas, les textures sont floues de plus près et la VRAM est économisée

f10-effect-depth-of-field = Profondeur de champ
f10-effect-depth-of-field-about = Flou de ce qui n'est pas net, aussi dans les cinématiques
f10-effect-vignette = Vignettage
f10-effect-vignette-about = Coins plus sombres en permanence
f10-effect-dark-edges = Bords d'écran sombres
f10-effect-dark-edges-about = Un dégradé sombre le long des bords, en plus du vignettage
f10-effect-heat-haze = Brume de chaleur
f10-effect-heat-haze-about = L'air qui ondule au-dessus de la chaleur ; brouillard et lumière restent
f10-effect-aim-vignette = Vignettage en visée
f10-effect-aim-vignette-about = Coins plus sombres en visant ou en allant vite

## F10: values of the game's graphics settings

f10-level-low = Bas
f10-level-medium = Moyen
f10-level-high = Élevé
f10-level-ultra = Ultra
f10-value-reduced = Réduit
f10-value-full = Entier
f10-value-half = Moitié
f10-value-quarter = Quart
f10-value-eighth = Huitième
f10-value-normal = Normal
f10-value-double = Double

## F10: why a row of the game's settings is not an ordinary one

f10-state-unread = Aucun effet trouvé : rien dans le jeu ne le lit
f10-state-reset-only = Aucun effet trouvé : un changement ne cause qu'une réinitialisation des images
f10-state-master = Aucun effet trouvé : seuls comptent les réglages séparés ci-dessous
f10-state-absent = Aucun effet : cette version du jeu n'a pas ce réglage
f10-risk-untried = Expérimental
f10-risk-may-crash = Expérimental ; peut faire planter le jeu
f10-risk-beyond = Ses valeurs « au-delà » sortent de la plage du menu du jeu
f10-risk-untried-memory = Expérimental ; les niveaux élevés prennent plus de mémoire vidéo
f10-state-set-by-output = Fixé par Résolution de sortie
f10-state-port-chooses = Le port le choisit avec ses propres réglages d'affichage

## Names of techniques (LOD, BVH, RT, TAA, MSAA, FSR) stay as they are.

f10-knob-ambient-lighting = Éclairage ambiant
f10-knob-ambient-lighting-about = Qualité de la lumière ambiante

f10-knob-sun-cascades = Ombres du soleil
f10-knob-sun-cascades-about = Qualité des ombres du soleil

f10-knob-global-illumination = Illumination globale
f10-knob-global-illumination-about = Qualité de la lumière indirecte (réfléchie)

f10-knob-hair = Cheveux
f10-knob-hair-about = Rendu des cheveux ; Ultra active un mode de plus

f10-knob-lighting = Éclairage
f10-knob-lighting-about = Qualité de l'éclairage ; Bas coupe certains termes de lumière

f10-knob-local-light-maps = Ombres des lumières locales
f10-knob-local-light-maps-about = Ombres des lampes et lumières locales ; Ultra : facteur 1,5

f10-knob-planar-reflections = Miroirs
f10-knob-planar-reflections-about = Qualité des reflets de miroir (planaires)

f10-knob-particles = Particules
f10-knob-particles-about = Qualité des effets de particules (fumée, étincelles, feu)

f10-knob-reflections = Reflets
f10-knob-reflections-about = Cartes de reflets : Bas 128 px, Moyen et plus 256 px

f10-knob-taa = AA temporel
f10-knob-taa-about = Anti-crénelage temporel ; Désactivé laisse des bords en escalier

f10-knob-tessellation = Tessellation
f10-knob-tessellation-about = Pas de tessellation des surfaces : 4, 2, 1, 0,5 (Bas..Ultra)

f10-knob-volumetrics = Volumétrie
f10-knob-volumetrics-about = Qualité du brouillard et des rayons de lumière

f10-knob-water = Eau
f10-knob-water-about = Qualité de la surface de l'eau

f10-knob-decals = Décalques
f10-knob-decals-about = Qualité des décalques (marques, saleté et dégâts sur les surfaces)

f10-knob-particle-lighting = Éclairage des particules
f10-knob-particle-lighting-about = Comment les particules sont éclairées

f10-knob-scattering-volume = Volume de diffusion
f10-knob-scattering-volume-about = Diffusion de la lumière dans l'air

f10-knob-terrain = Terrain
f10-knob-terrain-about = Détail du terrain

f10-knob-terrain-sun-maps = Ombres du terrain
f10-knob-terrain-sun-maps-about = Ombres que projette le terrain

f10-knob-trees = Arbres
f10-knob-trees-about = Détail des arbres

f10-knob-imposters = Imposteurs
f10-knob-imposters-about = Silhouettes plates dessinées à la place des objets lointains

f10-knob-volumetrics-lighting = Éclairage volumétrique
f10-knob-volumetrics-lighting-about = Éclairage dans le brouillard et les rayons de lumière

f10-knob-volumetrics-raymarch = Raymarch volumétrique
f10-knob-volumetrics-raymarch-about = Échantillonnage du brouillard et des rayons de lumière

f10-knob-water-lighting = Éclairage de l'eau
f10-knob-water-lighting-about = Comment l'eau est éclairée

f10-knob-water-reflections = Reflets sur l'eau
f10-knob-water-reflections-about = Reflets sur l'eau

f10-knob-water-refraction = Réfraction de l'eau
f10-knob-water-refraction-about = Ce qu'on voit à travers l'eau

f10-knob-water-simulation = Simulation de l'eau
f10-knob-water-simulation-about = Mouvement de l'eau (vagues, rides)

f10-knob-water-tessellation = Tessellation de l'eau
f10-knob-water-tessellation-about = Maillage de la surface de l'eau ; Ultra dépasse le menu du jeu
f10-knob-water-tessellation-risk = Ultra sort de la plage du menu du jeu

f10-knob-rt-structure = Structure RT (BVH)
f10-knob-rt-structure-about = Expérimental : détail de la structure de ray tracing (le RT reste actif)

f10-knob-rt-sun = Qualité RT du soleil
f10-knob-rt-sun-about = Au-dessus de Bas, les ombres du soleil sont en ray tracing ; le RT reste actif
f10-knob-rt-sun-risk = Expérimental ; les ombres du soleil en ray tracing coûtent du temps GPU

f10-knob-alpha-transmission = Lumière à travers le feuillage
f10-knob-alpha-transmission-about = Lumière à travers les feuilles et les surfaces fines

f10-knob-hair-simulation = Simulation des cheveux
f10-knob-hair-simulation-about = Mouvement des cheveux

f10-knob-texture-streaming = Streaming des textures
f10-knob-texture-streaming-about = Qualité du streaming des textures

f10-knob-grass-sun-occlusion = Ombres de l'herbe
f10-knob-grass-sun-occlusion-about = Ombres de l'herbe ; Bas n'en a pas, les autres niveaux sont identiques

f10-knob-draw-distance = Distance d'affichage (LOD)
f10-knob-draw-distance-about = Distance de détail des objets ; au-dessus de 1, le détail va plus loin

f10-knob-texture-distance = Distance des textures
f10-knob-texture-distance-about = Distance de détail des textures ; au-dessus de 1, le détail va plus loin

f10-knob-small-cull = Élimination des petits objets
f10-knob-small-cull-about = Les objets plus petits que cela ne sont pas dessinés ; 0 les dessine tous

f10-knob-texture-upgrades = Améliorations de texture/image
f10-knob-texture-upgrades-about = Améliorations de détail de texture que le streamer fait par image

f10-knob-vehicle-detail-bias = Biais de détail des véhicules
f10-knob-vehicle-detail-bias-about = Biais de détail des véhicules

f10-knob-screen-space-sun = Occl. solaire screen-space
f10-knob-screen-space-sun-about = Terme d'ombre solaire en screen-space, de 0 à 1

f10-knob-height-map-sun = Occl. solaire height-map
f10-knob-height-map-sun-about = Terme d'ombre solaire de la height-map du monde, de 0 à 1

f10-knob-tinted-alpha-occlusion = Occl. des vitres teintées
f10-knob-tinted-alpha-occlusion-about = Ombres colorées à travers les vitres teintées

f10-knob-particle-occlusion = Occlusion solaire des particules
f10-knob-particle-occlusion-about = Les particules projettent des ombres du soleil

f10-knob-tree-tessellation = Tessellation des arbres
f10-knob-tree-tessellation-about = Tessellation des arbres

f10-knob-variable-rate-shading = Variable rate shading
f10-knob-variable-rate-shading-about = Échange du détail contre de la vitesse : certains objets ont un shading plus grossier
f10-knob-variable-rate-shading-risk = L'herbe devient plus granuleuse ; 0,1 à 0,6 ms par image

f10-knob-title-upscaler-level = Niveau de l'upscaler du jeu
f10-knob-title-upscaler-level-about = Une constante de l'upscaler du jeu
f10-knob-title-upscaler-level-risk = Expérimental ; vu seulement avec l'upscaler Rockstar

f10-knob-skin-scattering = Lumière dans la peau
f10-knob-skin-scattering-about = Lumière sous la peau ; sous Élevé, elle est calculée à demi-taille

f10-knob-textures = Textures
f10-knob-textures-about = Qualité des textures

f10-knob-async-compute = Calcul asynchrone
f10-knob-async-compute-about = Travail de la carte graphique à côté du dessin

f10-knob-damage-models = Modèles de dégâts
f10-knob-damage-models-about = Modèles des choses endommagées

f10-knob-decoration-size = Taille de la cible de décoration
f10-knob-decoration-size-about = Taille de la cible de saleté et d'usure
f10-knob-decoration-size-risk = Expérimental ; Entier prend plus de mémoire vidéo

f10-knob-deep-surface = Surfaces profondes
f10-knob-deep-surface-about = Sol qui cède, comme le sable et la boue

f10-knob-grass-distance = Distance de l'herbe
f10-knob-grass-distance-about = Distance de détail de l'herbe

f10-knob-hair-memory = Mémoire des cheveux
f10-knob-hair-memory-about = Mémoire vidéo réservée aux cheveux : environ 47 à 126 Mo

f10-knob-motion-blur = Flou de mouvement
f10-knob-motion-blur-about = Flou de ce qui bouge vite

f10-knob-motion-blur-limit = Limite du flou de mouvement
f10-knob-motion-blur-limit-about = Le flou le plus long ; demande Flou de mouvement

f10-knob-motion-blur-strength = Force du flou de mouvement
f10-knob-motion-blur-strength-about = Force du flou ; demande Flou de mouvement

f10-knob-surface-relief = Relief des surfaces
f10-knob-surface-relief-about = Relief dessiné dans les surfaces plates (parallaxe)

f10-knob-rt-local = Ombres RT des lampes
f10-knob-rt-local-about = Au-dessus de Bas, les lampes font des ombres en ray tracing ; le RT reste actif
f10-knob-rt-local-risk = Expérimental ; les ombres des lampes en ray tracing coûtent du temps GPU

f10-knob-rt-far-lights = Ombres RT des lumières lointaines
f10-knob-rt-far-lights-about = Ombres en ray tracing des lumières lointaines ; demande RT du soleil au-dessus de Bas
f10-knob-rt-far-lights-risk = Expérimental ; coûte du temps GPU

f10-knob-see-through-shadows = Taille des ombres transparentes
f10-knob-see-through-shadows-about = Taille de la shadow map des choses transparentes ; Élevé est la plus grande

f10-knob-soft-shadows = Ombres douces
f10-knob-soft-shadows-about = Filtre des bords des ombres du soleil : 2, 7, 11, 12

f10-knob-sharpening = Netteté
f10-knob-sharpening-about = La netteté d'image propre au jeu
f10-knob-sharpening-risk = Expérimental ; peut ne rien faire avec FSR 4

f10-knob-reflection-samples = Échantillons de reflets
f10-knob-reflection-samples-about = Échantillons des reflets en screen-space

f10-knob-transfer-queues = Files de transfert
f10-knob-transfer-queues-about = Copies sur une file à part de la carte graphique

f10-knob-vehicle-textures = Textures des véhicules
f10-knob-vehicle-textures-about = Taille maximale des textures des véhicules

f10-knob-hd-vehicles = Véhicules en plein détail
f10-knob-hd-vehicles-about = Combien de véhicules ont le plein détail à la fois

f10-knob-fog-full-size = Brouillard sans limite de taille
f10-knob-fog-full-size-about = Laisse la taille du brouillard grandir avec la taille de sortie
f10-knob-fog-full-size-risk = Expérimental ; Activé coûte plus de temps GPU en 4K

f10-knob-water-reflection-width = Largeur des reflets de l'eau
f10-knob-water-reflection-width-about = Largeur de la cible des reflets de l'eau, en pixels

f10-knob-water-reflection-height = Hauteur des reflets de l'eau
f10-knob-water-reflection-height-about = Hauteur de la cible des reflets de l'eau, en pixels

f10-knob-water-screen-reflections = Reflets screen-space de l'eau
f10-knob-water-screen-reflections-about = Reflets en screen-space sur l'eau

f10-knob-water-waves = Vagues de surface de l'eau
f10-knob-water-waves-about = Simulation des vagues à la surface de l'eau

f10-knob-weapon-textures = Textures des armes
f10-knob-weapon-textures-about = Taille maximale des textures des armes

f10-knob-time-cycle = Qualité de l'heure du jour
f10-knob-time-cycle-about = Un niveau de la lumière et de la météo au fil de la journée
f10-knob-time-cycle-risk = Expérimental ; on ne sait pas ce que change chaque niveau

f10-knob-mip-bias = Biais de netteté des textures
f10-knob-mip-bias-about = Sous 0, les textures sont plus nettes et scintillent davantage
f10-knob-mip-bias-risk = Expérimental ; une valeur basse scintille et coûte du temps GPU

f10-knob-texture-distance-near = Dist. textures, mat. fins
f10-knob-texture-distance-near-about = Distance des textures des matériaux marqués élevés

f10-knob-texture-distance-medium = Dist. textures, mat. moyens
f10-knob-texture-distance-medium-about = Distance des textures des matériaux marqués moyens

f10-knob-texture-distance-low = Dist. textures, mat. simples
f10-knob-texture-distance-low-about = Distance des textures des matériaux marqués bas

f10-knob-texture-distance-buildings = Dist. textures, bâtiments
f10-knob-texture-distance-buildings-about = Distance des textures des bâtiments

f10-knob-texture-distance-objects = Dist. textures, objets
f10-knob-texture-distance-objects-about = Distance des textures des objets

f10-knob-texture-distance-hd = Dist. textures, modèles HD
f10-knob-texture-distance-hd-about = Distance des textures des modèles en plein détail

f10-knob-texture-distance-orphan-hd = Dist. textures, HD isolés
f10-knob-texture-distance-orphan-hd-about = Distance des textures des modèles HD sans modèles lointains

f10-knob-texture-distance-lod = Dist. textures, modèles lointains
f10-knob-texture-distance-lod-about = Distance des textures des modèles lointains (LOD)

f10-knob-texture-distance-slod1 = Dist. textures, lointains 1
f10-knob-texture-distance-slod1-about = Distance des textures des modèles plus lointains, palier 1

f10-knob-texture-distance-slod2 = Dist. textures, lointains 2
f10-knob-texture-distance-slod2-about = Distance des textures des modèles plus lointains, palier 2

f10-knob-texture-distance-slod3 = Dist. textures, lointains 3
f10-knob-texture-distance-slod3-about = Distance des textures des modèles plus lointains, palier 3

f10-knob-texture-distance-slod4 = Dist. textures, lointains 4
f10-knob-texture-distance-slod4-about = Distance des textures des modèles plus lointains, palier 4

f10-knob-lens-flare-size = Taille des lens flares
f10-knob-lens-flare-size-about = Taille à laquelle les lens flares sont dessinés

f10-knob-triple-buffering = Triple tampon
f10-knob-triple-buffering-about = 3 images du jeu à tour de rôle au lieu de 2 ; notre chaîne en a 3
f10-knob-triple-buffering-risk = Aucun gain de vitesse mesuré ; 63 Mo de plus en 4K

f10-knob-fullscreen-size = Résolution en plein écran
f10-knob-fullscreen-size-about = Taille de l'image

f10-knob-frame-rate-limit = Limite d'images par seconde
f10-knob-frame-rate-limit-about = Maximum d'images par seconde
f10-knob-frame-rate-limit-state = Fixé par Limite d'images

f10-knob-vertical-sync = V-sync
f10-knob-vertical-sync-about = Attente de l'écran
f10-knob-vertical-sync-state = Fixé par Présentation

f10-knob-ui-overlay = Image séparée de l'interface
f10-knob-ui-overlay-about = L'interface dessinée à sa propre taille

f10-knob-ui-size = Résolution de l'interface
f10-knob-ui-size-about = Taille à laquelle l'interface est dessinée

f10-knob-windowed = Fenêtré
f10-knob-windowed-about = Fenêtre ou plein écran
f10-knob-windowed-state = Toujours une fenêtre, de la taille de Résolution de sortie

f10-knob-windowed-size = Résolution de la fenêtre
f10-knob-windowed-size-about = Taille de la fenêtre

f10-knob-pause-on-focus-loss = Pause en arrière-plan
f10-knob-pause-on-focus-loss-about = Pause quand une autre fenêtre est devant

f10-knob-card-name = Nom de la carte graphique
f10-knob-card-name-about = Le nom de la console dans les préréglages du jeu
f10-knob-card-name-state = Aucun effet trouvé : un nom que le jeu ne fait que copier

f10-knob-ai-behaviour = Comportement de l'IA
f10-knob-ai-behaviour-about = Comportement des personnages

f10-knob-ai-components = Composants de l'IA
f10-knob-ai-components-about = Parties de l'esprit des personnages

f10-knob-ai-motion = Mouvement de l'IA
f10-knob-ai-motion-about = Mouvement des personnages

f10-knob-ai-time-slices = Fréquence de l'IA
f10-knob-ai-time-slices-about = Pas auquel pensent les nouveaux personnages : 0,1 à Bas jusqu'à 0,04

f10-knob-audio-voices = Budget de voix
f10-knob-audio-voices-about = Sons joués à la fois

f10-knob-audio-ambisonics = Budget d'ambiance surround
f10-knob-audio-ambisonics-about = Sons d'ambiance surround à la fois

f10-knob-audio-groups = Groupes d'environnements sonores
f10-knob-audio-groups-about = Groupes de sons qui partagent un environnement

f10-knob-audio-metrics = Détail de l'environnement sonore
f10-knob-audio-metrics-about = Mesure des alentours pour l'écho

f10-knob-audio-slow-updates = Moins de mises à jour des sons
f10-knob-audio-slow-updates-about = Met les sons à jour moins souvent

f10-knob-people-density = Densité des passants
f10-knob-people-density-about = Passants dans les rues

f10-knob-traffic-density = Densité du trafic
f10-knob-traffic-density-about = Véhicules sur les routes

f10-knob-physics = Physique
f10-knob-physics-about = Bas est une physique moins coûteuse ; les autres niveaux sont identiques
f10-knob-physics-risk = Expérimental ; Bas peut changer la façon dont les choses bougent

f10-knob-anisotropic-filtering = Filtrage anisotrope
f10-knob-anisotropic-filtering-about = Netteté des textures vues de biais

f10-knob-desired-fps = Images par seconde souhaitées
f10-knob-desired-fps-about = Les images par seconde que le jeu devrait viser

f10-knob-overall-quality = Qualité globale
f10-knob-overall-quality-about = Un seul curseur pour tous les graphismes

f10-knob-fsr-sharpening = Netteté FSR
f10-knob-fsr-sharpening-about = Netteté après le FSR du jeu

f10-knob-fur = Fourrure
f10-knob-fur-about = Qualité de la fourrure ; le jeu ne teste que Élevé

f10-knob-people-textures = Textures des personnes
f10-knob-people-textures-about = Taille maximale des textures des personnes

f10-knob-people-prop-textures = Textures des objets des personnes
f10-knob-people-prop-textures-about = Taille maximale des textures de ce que les personnes portent

f10-knob-rt-moving-things = Ombres RT en mouvement
f10-knob-rt-moving-things-about = Choses en mouvement dans les ombres RT des lampes ; le RT reste actif

f10-knob-scene-scale = Échelle de la scène
f10-knob-scene-scale-about = Les deux côtés de la scène multipliés par cela ; moins, c'est plus rapide
f10-knob-scene-scale-risk = Expérimental ; seulement avec Upscaler désactivé, s'ajoute à l'échelle

f10-knob-long-shadows = Ombres longues
f10-knob-long-shadows-about = Ombres qui portent plus loin

f10-knob-sharpening-strength = Force de la netteté
f10-knob-sharpening-strength-about = Force de la netteté

f10-knob-map-smoothing = Lissage des bords de la carte
f10-knob-map-smoothing-about = Lissage des bords (MSAA) de la carte

f10-knob-graphics-card = Carte graphique
f10-knob-graphics-card-about = La carte avec laquelle le jeu dessine

f10-knob-monitor = Moniteur
f10-knob-monitor-about = Le moniteur sur lequel le jeu s'affiche

# VINT, 2026-12-30. Pipeline jobs and distinct resident pipelines.
hud-pipelines = Préparation des pipelines
hud-known-pipelines = Pipelines connus
hud-menu-waits = Les commandes seront ensuite disponibles.
hud-key-skip = Retour arr.
hud-hold-to-skip = maintenir pour passer
hud-loading = Chargement
hud-recording = Enregistrement des images
hud-saved = Journal des images enregistré
hud-not-saved = Journal des images non écrit : le journal dit pourquoi
