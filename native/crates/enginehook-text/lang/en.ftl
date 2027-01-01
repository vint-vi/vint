### EngineHook: the English texts, the source of every other language.
### How a file is written, checked and tried: docs/translating.md.
###
### A name says where its text stands: f10-... is the settings menu opened
### with F10 in the game, hud-... is drawn over the game's picture,
### common-... is used in more than one place.
### "The game" is the game itself; "the port" is this program.

## Words used in many places

common-on = On
common-off = Off
common-default = Default
common-custom = Custom

## The interface language (this setting)

f10-interface-language = Menu language
f10-interface-language-about = Language of this menu

## F10: head, pages and the keys at the bottom

# room: 12
f10-tab-graphics = Graphics
# room: 12
f10-tab-advanced = Advanced
# room: 12
f10-tab-display = Display
# room: 12
f10-tab-overlay = Overlay
# room: 12
f10-tab-game = Game
# room: 10
f10-close = Close
# The one line at the top of the Advanced page.
f10-warning = Experimental: these can crash the game, break the picture or slow it down. Change one at a time.
# Under the rows of the Game page: these settings are stronger than the ones stored in a saved game.
f10-note-game = These win over what a save remembers

# The names of keyboard keys, as printed on the keys.
f10-key-up-down = Up Down
f10-key-left-right = Left Right
f10-key-del = Del
f10-key-tab = Tab
f10-key-shift-up-down = Shift + Up Down
f10-key-esc = Esc
# What a key does: one or two words, there is very little room.
# room: 16
f10-does-choose = choose
# room: 16
f10-does-change = change
# room: 16
f10-does-default = default
# room: 16
f10-does-next-page = next page
# room: 16
f10-does-next-group = next group
# room: 16
f10-does-close = close
# The buttons of a controller: Xbox name, then PlayStation name.
f10-pad-dpad = D-pad
f10-pad-a = A, Cross
f10-pad-x = X, Square
f10-pad-shoulders = LB RB, L1 R1
f10-pad-triggers = LT RT, L2 R2
f10-pad-b = B, Circle
# room: 20
f10-does-choose-change = choose, change
# room: 16
f10-does-press = press
# room: 16
f10-does-page = page
# room: 16
f10-does-group = group
# room: 30
f10-saved-on-closing = Saved on closing

## F10: what a row shows

# When a change takes effect, beside the value. Very little room.
# room: 18
f10-mark-now = At once
# room: 18
f10-mark-pause = Short pause
# room: 18
f10-mark-next-start = Next start
# room: 18
f10-mark-not-used = Not used yet
# room: 18
f10-mark-locked = Locked
# room: 18
f10-mark-no-effect = No effect
# room: 18
f10-mark-not-available = Not available
# room: 30
f10-mark-part-pause = Part after a short pause
# room: 30
f10-mark-part-next-start = Part at the next start
# A small button on a changed row: puts the default back.
# room: 10
f10-reset = Reset
# room: 10
f10-show = Show
# room: 10
f10-hide = Hide
# The value of a row whose value is the game's own.
f10-default-is = Default: { $value }
# The value in use now.
f10-now-is = Now: { $value }
# A button that leads to another setting; $setting is that setting's name.
f10-go-to = Go to { $setting }
# Before the reason why a setting is risky.
f10-risk-is = Risk: { $risk }
# $section is the name of a page of the game's own hidden menu.
f10-in-game-code = In the game's code: { $section }
f10-section-video = Video
f10-section-graphics = Graphics
f10-section-advanced-graphics = Advanced Graphics
f10-value-another = another value
f10-value-not-read = not read yet
# A value with a remark, such as "1 (default)".
f10-value-with-note = { $value } ({ $note })
f10-note-default = default
# A value beyond the range the game's own menu offers.
f10-note-beyond = beyond
f10-note-none = none

f10-applies-now = Applies at once
f10-applies-part-pause = Applies at once, a part after a short pause
f10-applies-part-next-start = Applies at once, a part at the next start of the game
f10-applies-pause = Applies after a short pause: the game sets its graphics up again
f10-applies-next-start = Applies at the next start of the game
f10-applies-not-used = Saved, but not used by this version yet

f10-only-with-fsr4 = Only with the FSR 4 upscaler
f10-only-with-first-person = Only with First person view on
f10-no-shading-rate = This graphics card has no variable rate shading
f10-no-fsr4 = FSR 4 not available on this card
f10-own-refused = Your own upscaler did not start, see the log

## F10: buttons that are no setting

f10-give-back = Reset all graphics settings
f10-give-back-about = Every graphics setting back to its default, also the advanced ones
f10-reset-advanced = Reset advanced settings
f10-reset-advanced-about = The settings of this page back to their defaults
f10-unsupported = Not supported by the game
f10-unsupported-about = What this version of the game does not read, or what must not change
# The same, with how many such settings there are.
f10-unsupported-count = Not supported by the game ({ $count })
# The short name of that part in the list on the left.
# room: 18
f10-unsupported-short = Not supported
f10-press-again = Press again to do it
f10-profile-note = Resolution and frame cap stay as they are
f10-preset-note = Experimental: the levels of this page together

## F10: the line at the bottom when something went wrong

# $file is the settings file's name, $error says what is wrong with it (in English).
f10-status-file-unused = { $file }: { $error } (defaults in use)
f10-status-unknown-key = { $file }: line { $line }: unknown key { $key } (kept, not used)
f10-status-not-saved = not saved: { $error }
# $why says it in words, $name is the technical name for a report.
f10-status-not-applied = Not applied: { $why } ({ $name })
f10-status-graphics-refused = graphics settings not applied: { $name }
# The setting hdr is on, and HDR was turned on or off in Windows since the start.
f10-status-hdr-changed = The screen's HDR changed: the game follows at the next start

# Under the Display rows: from what size to what size the picture is scaled.
# $render and $output are sizes like 2560x1440; $how is one of the next four.
f10-scaling = Render { $render } -> Output { $output } ({ $how })
f10-scaling-native = native
# $name is the upscaler's name (FSR 4, Rockstar TAA, or the text after these).
f10-scaling-by = { $name }, { $percent } %
# $active is the model in use, a technical name.
f10-scaling-by-active = { $name }, { $percent } %; active { $active }
f10-scaling-own = your own upscaler

## F10: the headings of the graphics settings

f10-group-light = Light
f10-group-shadows = Shadows
f10-group-ray-tracing = Ray tracing
f10-group-reflections = Reflections
f10-group-water = Water
f10-group-air = Fog and air
f10-group-world = World
f10-group-textures = Textures
f10-group-hair = Hair and particles
f10-group-camera = Camera effects
f10-group-population = Population
# Artificial intelligence: how the game's characters think.
f10-group-ai = AI
f10-group-physics = Physics
f10-group-audio = Audio
f10-group-gpu = Graphics card
f10-group-system = System
f10-group-screen-effects = Screen effects

## F10: the port's own settings

f10-fps-cap = Frame cap
f10-fps-cap-about = Most frames per second; Auto follows the monitor's rate
f10-fps-uncapped = Uncapped
# How finished pictures reach the screen ("present" as in graphics programming).
f10-present = Present
f10-present-about = Without V-sync: least delay; tears on a monitor without VRR
f10-present-without-vsync = Without V-sync (VRR)
f10-present-vsync = V-sync
f10-output = Output resolution
f10-output-about = Size of the picture you see; 5120 x 2880 needs an upscaler
f10-upscaler = Upscaler
f10-upscaler-native = Off (native)
f10-upscaler-native-about = No upscaling, up to 3840 x 2160: renders at the output size
f10-upscaler-rockstar = Rockstar (the game's)
f10-upscaler-rockstar-about = The game's own TAA upscaler: scene at 2/3, TAA to output
f10-upscaler-fsr4-about = AMD FSR 4 in place of the game's TAA, at render scale
# The player put an upscaler library of their own beside the program.
f10-upscaler-own = Your own upscaler
f10-upscaler-own-about = The upscaler you installed, in place of the game's TAA
f10-upscaler-own-model = Your own upscaler picks its model: leave this on Auto
f10-render-scale = Render scale
f10-render-scale-about = Share of the output size FSR 4 renders; lower is faster
f10-scale-native = 100 % (native)
f10-scale-game = 67 % (the game's own)
f10-scale-100 = 100 %
# The names AMD gives its FSR quality modes.
f10-scale-77 = 77 % (Ultra quality)
f10-scale-67 = 67 % (Quality)
f10-scale-59 = 59 % (Balanced)
f10-scale-50 = 50 % (Performance)
f10-fsr4-model = FSR 4 model
f10-fsr4-model-about = Auto lets AMD pick the model that suits the graphics card
f10-auto = Auto
f10-auto-amd = Auto (AMD)
# The language of the game itself, not of this menu.
f10-language = Language
f10-language-about = Language of the game's texts and menus
f10-language-auto = Auto (Windows)
f10-subtitles = Subtitles
f10-subtitles-about = What the characters say, as text
f10-anti-lag-about = AMD only: less input lag when the graphics card is the limit
f10-first-person = First person view
f10-first-person-about = On: a key switches it, B unless you chose another
f10-first-person-fov = First person field of view
f10-first-person-fov-about = How far to the sides you see on foot; scopes are unchanged
f10-fov-game = The game's own
f10-fov-degrees = { $degrees } degrees
# VINT, 2026-12-30. Three F9 states with shared panel rows.
f10-perf-overlay = Performance overlay (F9)
f10-perf-overlay-about = F9 cycles through compact, expanded and off.
# room: 24
f10-perf-compact = Compact
f10-perf-full = Expanded
f10-text-size = Text size
f10-text-size-about = Size of the text in the F10 menu
f10-size-small = Small
f10-size-medium = Medium
f10-size-large = Large
# Where the frame counter stands on the screen.
f10-counter-corner = Counter position
f10-counter-corner-about = Choose the screen corner for the performance panel.
# room: 24
f10-corner-top-left = Top left
# room: 24
f10-corner-top-right = Top right
# room: 24
f10-corner-bottom-left = Bottom left
# room: 24
f10-corner-bottom-right = Bottom right
f10-counter-size = Counter size
f10-counter-size-about = Size of the counter and its notices; follows screen height
f10-preset = All quality levels
f10-preset-about = Experimental: the quality levels of this page together
f10-texture-detail = Texture detail
f10-texture-detail-about = Lower blurs textures sooner with distance and saves VRAM
# The consoles whose settings the game ships: "as on that console".
f10-profile = Console profile
f10-profile-about = Graphics as on that console; resolution and frame cap stay

f10-effect-depth-of-field = Depth of field
f10-effect-depth-of-field-about = Blur of what is out of focus, also in cutscenes
f10-effect-vignette = Vignette
f10-effect-vignette-about = Darker corners all the time
f10-effect-dark-edges = Dark screen edges
f10-effect-dark-edges-about = A dark gradient along the edges, apart from the vignette
f10-effect-heat-haze = Heat haze
f10-effect-heat-haze-about = Air that shimmers over heat; fog and light stay
f10-effect-aim-vignette = Aim vignette
f10-effect-aim-vignette-about = Darker corners while aiming or moving fast

## F10: values of the game's graphics settings

f10-level-low = Low
f10-level-medium = Medium
f10-level-high = High
f10-level-ultra = Ultra
f10-value-reduced = Reduced
# Sizes of a picture the game draws into: full size, half, a quarter, an eighth.
f10-value-full = Full
f10-value-half = Half
f10-value-quarter = Quarter
f10-value-eighth = Eighth
f10-value-normal = Normal
f10-value-double = Double

## F10: why a row of the game's settings is not an ordinary one

f10-state-unread = No effect found: nothing in the game reads it
f10-state-reset-only = No effect found: a change only causes a frame reset
f10-state-master = No effect found: only the separate settings below count
f10-state-absent = No effect: this version of the game has no such setting
f10-risk-untried = Experimental
f10-risk-may-crash = Experimental; may crash the game
f10-risk-beyond = Its beyond values are outside the game's own menu range
f10-risk-untried-memory = Experimental; higher levels take more video memory
f10-state-set-by-output = Set by Output resolution
f10-state-port-chooses = The port chooses it with its own display settings

## F10: the game's graphics settings, each with its one line of help.
## Names of techniques (LOD, BVH, RT, TAA, MSAA, FSR) stay as they are.

f10-knob-ambient-lighting = Ambient lighting
f10-knob-ambient-lighting-about = Ambient light quality

f10-knob-sun-cascades = Sun shadows
f10-knob-sun-cascades-about = Quality of the sun's shadows

f10-knob-global-illumination = Global illumination
f10-knob-global-illumination-about = Indirect (bounced) light quality

f10-knob-hair = Hair
f10-knob-hair-about = Hair rendering; Ultra sets one extra hair mode

f10-knob-lighting = Lighting
f10-knob-lighting-about = Lighting quality; Low turns some lighting terms off

f10-knob-local-light-maps = Local light shadows
f10-knob-local-light-maps-about = Shadows of lamps and local lights; Ultra: factor 1.5

f10-knob-planar-reflections = Mirrors
f10-knob-planar-reflections-about = Mirror (planar) reflection quality

f10-knob-particles = Particles
f10-knob-particles-about = Particle effect quality (smoke, sparks, fire)

f10-knob-reflections = Reflections
f10-knob-reflections-about = Reflection maps: Low 128 px, Medium and up 256 px

f10-knob-taa = Temporal AA
f10-knob-taa-about = Temporal anti-aliasing; Off leaves jagged edges

f10-knob-tessellation = Tessellation
f10-knob-tessellation-about = Surface tessellation step: 4, 2, 1, 0.5 (Low..Ultra)

f10-knob-volumetrics = Volumetrics
f10-knob-volumetrics-about = Fog and light shaft quality

f10-knob-water = Water
f10-knob-water-about = Water surface quality

f10-knob-decals = Decals
f10-knob-decals-about = Decal quality (marks, dirt and damage on surfaces)

f10-knob-particle-lighting = Particle lighting
f10-knob-particle-lighting-about = How particles are lit

f10-knob-scattering-volume = Scattering volume
f10-knob-scattering-volume-about = Light scattering in the air

f10-knob-terrain = Terrain
f10-knob-terrain-about = Terrain detail

f10-knob-terrain-sun-maps = Terrain shadows
f10-knob-terrain-sun-maps-about = Shadows the terrain casts

f10-knob-trees = Trees
f10-knob-trees-about = Tree detail

f10-knob-imposters = Imposters
f10-knob-imposters-about = Flat stand-ins drawn for distant objects

f10-knob-volumetrics-lighting = Volumetrics lighting
f10-knob-volumetrics-lighting-about = Lighting inside fog and light shafts

f10-knob-volumetrics-raymarch = Volumetrics raymarch
f10-knob-volumetrics-raymarch-about = Sampling of fog and light shafts

f10-knob-water-lighting = Water lighting
f10-knob-water-lighting-about = How water is lit

f10-knob-water-reflections = Water reflections
f10-knob-water-reflections-about = Reflections on water

f10-knob-water-refraction = Water refraction
f10-knob-water-refraction-about = What shows through water

f10-knob-water-simulation = Water simulation
f10-knob-water-simulation-about = Water motion (waves, ripples)

f10-knob-water-tessellation = Water tessellation
f10-knob-water-tessellation-about = Water surface mesh; Ultra is beyond the game's own menu
f10-knob-water-tessellation-risk = Ultra is outside the game's own menu range

f10-knob-rt-structure = RT structure (BVH)
f10-knob-rt-structure-about = Experimental: ray-tracing structure detail (RT stays on)

f10-knob-rt-sun = RT sun quality
f10-knob-rt-sun-about = Above Low the sun's shadows are ray traced; RT stays on
f10-knob-rt-sun-risk = Experimental; ray-traced sun shadows cost GPU time

f10-knob-alpha-transmission = Light through foliage
f10-knob-alpha-transmission-about = Light through leaves and thin surfaces

f10-knob-hair-simulation = Hair simulation
f10-knob-hair-simulation-about = Hair motion

f10-knob-texture-streaming = Texture streaming
f10-knob-texture-streaming-about = Texture streaming quality

f10-knob-grass-sun-occlusion = Grass shadows
f10-knob-grass-sun-occlusion-about = Shadows of grass; Low has none, the others are the same

f10-knob-draw-distance = Draw distance (LOD)
f10-knob-draw-distance-about = Object detail distance; above 1 keeps detail farther

f10-knob-texture-distance = Texture distance
f10-knob-texture-distance-about = Texture detail distance; above 1 keeps detail farther

f10-knob-small-cull = Small object cull
f10-knob-small-cull-about = Objects smaller than this are not drawn; 0 draws all

f10-knob-texture-upgrades = Texture upgrades/frame
f10-knob-texture-upgrades-about = Texture detail upgrades the streamer makes a frame

f10-knob-vehicle-detail-bias = Vehicle detail bias
f10-knob-vehicle-detail-bias-about = Vehicle detail bias

f10-knob-screen-space-sun = Screen-space sun occl.
f10-knob-screen-space-sun-about = Screen-space sun shadow term, 0 to 1

f10-knob-height-map-sun = Height-map sun occl.
f10-knob-height-map-sun-about = World height-map sun shadow term, 0 to 1

f10-knob-tinted-alpha-occlusion = Tinted see-through occl.
f10-knob-tinted-alpha-occlusion-about = Coloured shadows through tinted glass

f10-knob-particle-occlusion = Particle sun occlusion
f10-knob-particle-occlusion-about = Particles cast sun shadows

f10-knob-tree-tessellation = Tree tessellation
f10-knob-tree-tessellation-about = Tessellation of trees

f10-knob-variable-rate-shading = Variable rate shading
f10-knob-variable-rate-shading-about = Trades detail for speed: some objects are shaded coarser
f10-knob-variable-rate-shading-risk = Grass gets grainier; 0.1 to 0.6 ms a frame

f10-knob-title-upscaler-level = Game's upscaler level
f10-knob-title-upscaler-level-about = One constant of the game's own upscaler
f10-knob-title-upscaler-level-risk = Experimental; seen only with the Rockstar upscaler

f10-knob-skin-scattering = Light in skin
f10-knob-skin-scattering-about = Light under skin; below High it is worked at half size

f10-knob-textures = Textures
f10-knob-textures-about = Texture quality

f10-knob-async-compute = Async compute
f10-knob-async-compute-about = Graphics card work beside the drawing

f10-knob-damage-models = Damage models
f10-knob-damage-models-about = Models of damaged things

f10-knob-decoration-size = Decoration target size
f10-knob-decoration-size-about = Size of the dirt and weathering target
f10-knob-decoration-size-risk = Experimental; Full takes more video memory

f10-knob-deep-surface = Deep surfaces
f10-knob-deep-surface-about = Ground that gives way, such as sand and mud

f10-knob-grass-distance = Grass distance
f10-knob-grass-distance-about = Grass detail distance

f10-knob-hair-memory = Hair memory
f10-knob-hair-memory-about = Video memory kept for hair: about 47 to 126 MB

f10-knob-motion-blur = Motion blur
f10-knob-motion-blur-about = Blur of things that move fast

f10-knob-motion-blur-limit = Motion blur limit
f10-knob-motion-blur-limit-about = The longest blur; needs Motion blur

f10-knob-motion-blur-strength = Motion blur strength
f10-knob-motion-blur-strength-about = How strong the blur is; needs Motion blur

f10-knob-surface-relief = Surface relief
f10-knob-surface-relief-about = Relief drawn into flat surfaces (parallax)

f10-knob-rt-local = RT lamp shadows
f10-knob-rt-local-about = Above Low lamps cast ray-traced shadows; RT stays on
f10-knob-rt-local-risk = Experimental; ray-traced lamp shadows cost GPU time

f10-knob-rt-far-lights = RT far light shadows
f10-knob-rt-far-lights-about = Ray-traced shadows of far lights; needs RT sun above Low
f10-knob-rt-far-lights-risk = Experimental; costs GPU time

f10-knob-see-through-shadows = See-through shadow size
f10-knob-see-through-shadows-about = Shadow map size of see-through things; High is largest

f10-knob-soft-shadows = Soft shadows
f10-knob-soft-shadows-about = Filter of the sun's shadow edges: 2, 7, 11, 12

f10-knob-sharpening = Sharpening
f10-knob-sharpening-about = The game's own sharpening of the picture
f10-knob-sharpening-risk = Experimental; may do nothing with FSR 4

f10-knob-reflection-samples = Reflection samples
f10-knob-reflection-samples-about = Samples of the screen-space reflections

f10-knob-transfer-queues = Transfer queues
f10-knob-transfer-queues-about = Copies on their own queue of the graphics card

f10-knob-vehicle-textures = Vehicle textures
f10-knob-vehicle-textures-about = Largest texture size of vehicles

f10-knob-hd-vehicles = Vehicles in full detail
f10-knob-hd-vehicles-about = How many vehicles have full detail at once

f10-knob-fog-full-size = Fog size without a limit
f10-knob-fog-full-size-about = Lets the fog's size grow with the output size
f10-knob-fog-full-size-risk = Experimental; On costs more GPU time at 4K

f10-knob-water-reflection-width = Water reflection width
f10-knob-water-reflection-width-about = Width of the water reflection target, in pixels

f10-knob-water-reflection-height = Water reflection height
f10-knob-water-reflection-height-about = Height of the water reflection target, in pixels

f10-knob-water-screen-reflections = Water screen reflections
f10-knob-water-screen-reflections-about = Screen-space reflections on water

f10-knob-water-waves = Water surface waves
f10-knob-water-waves-about = Simulation of the waves on the water surface

f10-knob-weapon-textures = Weapon textures
f10-knob-weapon-textures-about = Largest texture size of weapons

f10-knob-time-cycle = Time of day quality
f10-knob-time-cycle-about = A level of the light and weather over the day
f10-knob-time-cycle-risk = Experimental; what each level changes is not known

f10-knob-mip-bias = Texture sharpness bias
f10-knob-mip-bias-about = Below 0 textures are sharper and shimmer more
f10-knob-mip-bias-risk = Experimental; a low value shimmers and costs GPU time

f10-knob-texture-distance-near = Texture dist., fine mats
f10-knob-texture-distance-near-about = Texture distance of materials marked high

f10-knob-texture-distance-medium = Texture dist., mid mats
f10-knob-texture-distance-medium-about = Texture distance of materials marked medium

f10-knob-texture-distance-low = Texture dist., plain mats
f10-knob-texture-distance-low-about = Texture distance of materials marked low

f10-knob-texture-distance-buildings = Texture dist., buildings
f10-knob-texture-distance-buildings-about = Texture distance of buildings

f10-knob-texture-distance-objects = Texture dist., objects
f10-knob-texture-distance-objects-about = Texture distance of objects

f10-knob-texture-distance-hd = Texture dist., HD models
f10-knob-texture-distance-hd-about = Texture distance of full-detail models

f10-knob-texture-distance-orphan-hd = Texture dist., lone HD
f10-knob-texture-distance-orphan-hd-about = Texture distance of HD models without far models

f10-knob-texture-distance-lod = Texture dist., far models
f10-knob-texture-distance-lod-about = Texture distance of far (LOD) models

f10-knob-texture-distance-slod1 = Texture dist., far 1
f10-knob-texture-distance-slod1-about = Texture distance of farther models, step 1

f10-knob-texture-distance-slod2 = Texture dist., far 2
f10-knob-texture-distance-slod2-about = Texture distance of farther models, step 2

f10-knob-texture-distance-slod3 = Texture dist., far 3
f10-knob-texture-distance-slod3-about = Texture distance of farther models, step 3

f10-knob-texture-distance-slod4 = Texture dist., far 4
f10-knob-texture-distance-slod4-about = Texture distance of farther models, step 4

f10-knob-lens-flare-size = Lens flare size
f10-knob-lens-flare-size-about = Size the lens flares are drawn at

f10-knob-triple-buffering = Triple buffering
f10-knob-triple-buffering-about = 3 game pictures in turn instead of 2; our chain has 3
f10-knob-triple-buffering-risk = No speed gain measured; 63 MB more at 4K

f10-knob-fullscreen-size = Fullscreen resolution
f10-knob-fullscreen-size-about = Size of the picture

f10-knob-frame-rate-limit = Frame rate limit
f10-knob-frame-rate-limit-about = Most frames per second
f10-knob-frame-rate-limit-state = Set by Frame cap

f10-knob-vertical-sync = V-sync
f10-knob-vertical-sync-about = Wait for the screen
f10-knob-vertical-sync-state = Set by Present

f10-knob-ui-overlay = Separate interface picture
f10-knob-ui-overlay-about = The interface drawn at its own size

f10-knob-ui-size = Interface resolution
f10-knob-ui-size-about = Size the interface is drawn at

f10-knob-windowed = Windowed
f10-knob-windowed-about = Window or full screen
f10-knob-windowed-state = Always a window, of the size of Output resolution

f10-knob-windowed-size = Window resolution
f10-knob-windowed-size-about = Size of the window

f10-knob-pause-on-focus-loss = Pause in the background
f10-knob-pause-on-focus-loss-about = Pause when another window is in front

f10-knob-card-name = Graphics card name
f10-knob-card-name-about = The console's name in the game's presets
f10-knob-card-name-state = No effect found: a name the game only copies

f10-knob-ai-behaviour = AI behaviour
f10-knob-ai-behaviour-about = Behaviour of the characters

f10-knob-ai-components = AI components
f10-knob-ai-components-about = Parts of the characters' minds

f10-knob-ai-motion = AI motion
f10-knob-ai-motion-about = Movement of the characters

f10-knob-ai-time-slices = AI update rate
f10-knob-ai-time-slices-about = Step new characters think at: 0.1 at Low to 0.04

f10-knob-audio-voices = Voice budget
f10-knob-audio-voices-about = Sounds played at once

f10-knob-audio-ambisonics = Surround ambience budget
f10-knob-audio-ambisonics-about = Surround ambience sounds at once

f10-knob-audio-groups = Sound environment groups
f10-knob-audio-groups-about = Groups of sounds that share an environment

f10-knob-audio-metrics = Sound environment detail
f10-knob-audio-metrics-about = Measuring of the surroundings for echo

f10-knob-audio-slow-updates = Fewer sound updates
f10-knob-audio-slow-updates-about = Updates sounds less often

f10-knob-people-density = People density
f10-knob-people-density-about = People in the streets

f10-knob-traffic-density = Traffic density
f10-knob-traffic-density-about = Vehicles on the roads

f10-knob-physics = Physics
f10-knob-physics-about = Low is cheaper physics; the other levels are the same
f10-knob-physics-risk = Experimental; Low can change how things move

f10-knob-anisotropic-filtering = Anisotropic filtering
f10-knob-anisotropic-filtering-about = Sharpness of textures seen at an angle

f10-knob-desired-fps = Desired frame rate
f10-knob-desired-fps-about = The frame rate the game should aim for

f10-knob-overall-quality = Overall quality
f10-knob-overall-quality-about = One slider for all of the graphics

f10-knob-fsr-sharpening = FSR sharpening
f10-knob-fsr-sharpening-about = Sharpening after the game's FSR

f10-knob-fur = Fur
f10-knob-fur-about = Quality of fur; the game only tests for High

f10-knob-people-textures = People textures
f10-knob-people-textures-about = Largest texture size of people

f10-knob-people-prop-textures = People's item textures
f10-knob-people-prop-textures-about = Largest texture size of what people wear and carry

f10-knob-rt-moving-things = RT moving shadows
f10-knob-rt-moving-things-about = Moving things in ray-traced lamp shadows; RT stays on

f10-knob-scene-scale = Scene scale
f10-knob-scene-scale-about = Both sides of the scene times this; less is faster
f10-knob-scene-scale-risk = Experimental; only with Upscaler off, it scales on top

f10-knob-long-shadows = Long shadows
f10-knob-long-shadows-about = Shadows that reach farther

f10-knob-sharpening-strength = Sharpening strength
f10-knob-sharpening-strength-about = How strong the sharpening is

f10-knob-map-smoothing = Map edge smoothing
f10-knob-map-smoothing-about = Edge smoothing (MSAA) of the map

f10-knob-graphics-card = Graphics card
f10-knob-graphics-card-about = The card the game draws with

f10-knob-monitor = Monitor
f10-knob-monitor-about = The monitor the game shows on

## Over the game: the frame counter and the short notices beside it. Very little room: a few words.

# VINT, 2026-12-30. Pipeline jobs and distinct resident pipelines.
# room: 30
hud-pipelines = Preparing pipelines
# room: 30
hud-known-pipelines = Known pipelines
# VINT, 2027-01-01. Under the pipelines' progress while the main menu takes no input.
# room: 48
hud-menu-waits = Input resumes when preparation finishes.
# A keyboard key, as printed on it, or a controller button stands before the next text: that one is held down.
# room: 12
hud-key-skip = Backspace
# room: 28
hud-hold-to-skip = hold to skip
# The game shows no picture for a while; the seconds follow.
# room: 20
hud-loading = Loading
# A frame log (a file of frame times, for testers) is being recorded; the time follows.
# room: 30
hud-recording = Recording frames
# The file's name follows.
# room: 34
hud-saved = Frame log saved
hud-not-saved = Frame log not written: the log says why
