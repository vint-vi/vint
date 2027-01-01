### EngineHook: Español (es). The source of every text is en.ftl; docs/translating.md says how
### this file is written, checked and tried. Not checked by a native speaker yet.

## Words used in many places

common-on = Activado
common-off = Desactivado
common-default = Predeterminado
common-custom = Personalizado

## The interface language (this setting)

f10-interface-language = Idioma del menú
f10-interface-language-about = Idioma de este menú

## F10: head, pages and the keys at the bottom

f10-tab-graphics = Gráficos
f10-tab-advanced = Avanzado
f10-tab-display = Pantalla
f10-tab-overlay = Overlay
f10-tab-game = Juego
f10-close = Cerrar
f10-warning = Experimental: estos ajustes pueden cerrar el juego, estropear la imagen o ralentizarlo. Cambia uno cada vez.
f10-note-game = Estos ajustes prevalecen sobre lo que recuerda una partida guardada

f10-key-up-down = Arriba Abajo
f10-key-left-right = Izquierda Derecha
f10-key-del = Supr
f10-key-tab = Tab
f10-key-shift-up-down = Mayús + Arriba Abajo
f10-key-esc = Esc
f10-does-choose = elegir
f10-does-change = cambiar
f10-does-default = por defecto
f10-does-next-page = sig. página
f10-does-next-group = sig. grupo
f10-does-close = cerrar
f10-pad-dpad = Cruceta
f10-pad-a = A, Cruz
f10-pad-x = X, Cuadrado
f10-pad-shoulders = LB RB, L1 R1
f10-pad-triggers = LT RT, L2 R2
f10-pad-b = B, Círculo
f10-does-choose-change = elegir, cambiar
f10-does-press = pulsar
f10-does-page = página
f10-does-group = grupo
f10-saved-on-closing = Guarda al cerrar

## F10: what a row shows

f10-mark-now = Al instante
f10-mark-pause = Pausa breve
f10-mark-next-start = Próximo inicio
f10-mark-not-used = Aún sin uso
f10-mark-locked = Bloqueado
f10-mark-no-effect = Sin efecto
f10-mark-not-available = No disponible
f10-mark-part-pause = En parte tras una pausa breve
f10-mark-part-next-start = En parte en el próximo inicio
f10-reset = Reiniciar
f10-show = Mostrar
f10-hide = Ocultar
f10-default-is = Predeterminado: { $value }
f10-now-is = Ahora: { $value }
f10-go-to = Ir a { $setting }
f10-risk-is = Riesgo: { $risk }
f10-in-game-code = En el código del juego: { $section }
f10-section-video = Vídeo
f10-section-graphics = Gráficos
f10-section-advanced-graphics = Gráficos avanzados
f10-value-another = otro valor
f10-value-not-read = aún no leído
f10-value-with-note = { $value } ({ $note })
f10-note-default = por defecto
f10-note-beyond = más allá
f10-note-none = ninguno

f10-applies-now = Se aplica al instante
f10-applies-part-pause = Se aplica al instante, una parte tras una pausa breve
f10-applies-part-next-start = Se aplica al instante, una parte en el próximo inicio del juego
f10-applies-pause = Se aplica tras una pausa breve: el juego vuelve a preparar sus gráficos
f10-applies-next-start = Se aplica en el próximo inicio del juego
f10-applies-not-used = Guardado, pero esta versión aún no lo usa

f10-only-with-fsr4 = Solo con el upscaler FSR 4
f10-only-with-first-person = Solo con la vista en primera persona activada
f10-no-shading-rate = Esta tarjeta gráfica no tiene variable rate shading
f10-no-fsr4 = FSR 4 no está disponible en esta tarjeta
f10-own-refused = Tu propio upscaler no se inició, mira el registro

## F10: buttons that are no setting

f10-give-back = Restablecer todos los ajustes gráficos
f10-give-back-about = Cada ajuste gráfico vuelve a su valor predeterminado, también los avanzados
f10-reset-advanced = Restablecer los ajustes avanzados
f10-reset-advanced-about = Los ajustes de esta página vuelven a sus valores predeterminados
f10-unsupported = No compatibles con el juego
f10-unsupported-about = Lo que esta versión del juego no lee, o lo que no debe cambiarse
f10-unsupported-count = No compatibles con el juego ({ $count })
f10-unsupported-short = No compatibles
f10-press-again = Pulsa otra vez para hacerlo
f10-profile-note = La resolución y el límite de fotogramas se quedan como están
f10-preset-note = Experimental: los niveles de esta página a la vez

## F10: the line at the bottom when something went wrong

f10-status-file-unused = { $file }: { $error } (se usan los valores predeterminados)
f10-status-unknown-key = { $file }: línea { $line }: clave desconocida { $key } (conservada, sin uso)
f10-status-not-saved = no guardado: { $error }
f10-status-not-applied = No aplicado: { $why } ({ $name })
f10-status-graphics-refused = ajustes gráficos no aplicados: { $name }
f10-status-hdr-changed = El HDR de la pantalla cambió: el juego lo seguirá en el próximo inicio
f10-scaling = Render { $render } -> Salida { $output } ({ $how })
f10-scaling-native = nativa
f10-scaling-by = { $name }, { $percent } %
f10-scaling-by-active = { $name }, { $percent } %; activo { $active }
f10-scaling-own = tu propio upscaler

## F10: the headings of the graphics settings

f10-group-light = Luz
f10-group-shadows = Sombras
f10-group-ray-tracing = Ray tracing
f10-group-reflections = Reflejos
f10-group-water = Agua
f10-group-air = Niebla y aire
f10-group-world = Mundo
f10-group-textures = Texturas
f10-group-hair = Pelo y partículas
f10-group-camera = Efectos de cámara
f10-group-population = Población
f10-group-ai = IA
f10-group-physics = Física
f10-group-audio = Audio
f10-group-gpu = Tarjeta gráfica
f10-group-system = Sistema
f10-group-screen-effects = Efectos de pantalla

## F10: the port's own settings

f10-fps-cap = Límite de fotogramas
f10-fps-cap-about = Máximo de fotogramas por segundo; Auto sigue al monitor
f10-fps-uncapped = Sin límite
f10-present = Presentación
f10-present-about = Sin V-sync: retraso mínimo; tearing en un monitor sin VRR
f10-present-without-vsync = Sin V-sync (VRR)
f10-present-vsync = V-sync
f10-output = Resolución de salida
f10-output-about = Tamaño de la imagen que ves; 5120 x 2880 necesita un upscaler
f10-upscaler = Upscaler
f10-upscaler-native = Desactivado (nativa)
f10-upscaler-native-about = Sin upscaling, hasta 3840 x 2160: se renderiza a la resolución de salida
f10-upscaler-rockstar = Rockstar (el del juego)
f10-upscaler-rockstar-about = El upscaler TAA del juego: escena a 2/3, TAA hasta la salida
f10-upscaler-fsr4-about = AMD FSR 4 en lugar del TAA del juego, a la escala de renderizado
f10-upscaler-own = Tu propio upscaler
f10-upscaler-own-about = El upscaler que instalaste, en lugar del TAA del juego
f10-upscaler-own-model = Tu propio upscaler elige su modelo: déjalo en Auto
f10-render-scale = Escala de renderizado
f10-render-scale-about = Parte de la resolución de salida que renderiza FSR 4; más baja es más rápida
f10-scale-native = 100 % (nativa)
f10-scale-game = 67 % (la del juego)
f10-scale-100 = 100 %
f10-scale-77 = 77 % (Ultracalidad)
f10-scale-67 = 67 % (Calidad)
f10-scale-59 = 59 % (Equilibrado)
f10-scale-50 = 50 % (Rendimiento)
f10-fsr4-model = Modelo de FSR 4
f10-fsr4-model-about = Auto deja que AMD elija el modelo adecuado para la tarjeta gráfica
f10-auto = Auto
f10-auto-amd = Auto (AMD)
f10-language = Idioma
f10-language-about = Idioma de los textos y menús del juego
f10-language-auto = Auto (Windows)
f10-subtitles = Subtítulos
f10-subtitles-about = Lo que dicen los personajes, como texto
f10-anti-lag-about = Solo AMD: menos retraso de entrada cuando el límite es la tarjeta gráfica
f10-first-person = Vista en primera persona
f10-first-person-about = Activado: una tecla la cambia, B si no elegiste otra
f10-first-person-fov = Campo de visión en primera persona
f10-first-person-fov-about = Cuánto ves hacia los lados a pie; las miras no cambian
f10-fov-game = El del juego
f10-fov-degrees = { $degrees } grados
# VINT, 2026-12-30. Three F9 states with shared panel rows.
f10-perf-overlay = Overlay de rendimiento (F9)
f10-perf-overlay-about = F9 muestra el panel compacto, añade detalles debajo y luego oculta el panel.
f10-perf-compact = Compacto
f10-perf-full = Ampliado
f10-text-size = Tamaño del texto
f10-text-size-about = Tamaño del texto del menú F10
f10-size-small = Pequeño
f10-size-medium = Mediano
f10-size-large = Grande
f10-counter-corner = Posición del contador
f10-counter-corner-about = Elige la esquina del panel. Los avisos aparecen arriba si hay espacio.
f10-corner-top-left = Arriba a la izquierda
f10-corner-top-right = Arriba a la derecha
f10-corner-bottom-left = Abajo a la izquierda
f10-corner-bottom-right = Abajo a la derecha
f10-counter-size = Tamaño del contador
f10-counter-size-about = Tamaño del contador y de sus avisos; sigue la altura de la pantalla
f10-preset = Todos los niveles de calidad
f10-preset-about = Experimental: los niveles de calidad de esta página a la vez
f10-profile = Perfil de consola
f10-profile-about = Gráficos como en esa consola; resolución y límite de fotogramas se quedan
f10-texture-detail = Detalle de las texturas
f10-texture-detail-about = Más bajo desenfoca antes las texturas con la distancia y ahorra VRAM

f10-effect-depth-of-field = Profundidad de campo
f10-effect-depth-of-field-about = Desenfoque de lo que está fuera de foco, también en las cinemáticas
f10-effect-vignette = Viñeta
f10-effect-vignette-about = Esquinas más oscuras todo el tiempo
f10-effect-dark-edges = Bordes de pantalla oscuros
f10-effect-dark-edges-about = Un degradado oscuro a lo largo de los bordes, aparte de la viñeta
f10-effect-heat-haze = Calima
f10-effect-heat-haze-about = El aire que tiembla sobre el calor; la niebla y la luz se quedan
f10-effect-aim-vignette = Viñeta al apuntar
f10-effect-aim-vignette-about = Esquinas más oscuras al apuntar o al moverte rápido

## F10: values of the game's graphics settings

f10-level-low = Bajo
f10-level-medium = Medio
f10-level-high = Alto
f10-level-ultra = Ultra
f10-value-reduced = Reducido
f10-value-full = Completo
f10-value-half = Mitad
f10-value-quarter = Un cuarto
f10-value-eighth = Un octavo
f10-value-normal = Normal
f10-value-double = Doble

## F10: why a row of the game's settings is not an ordinary one

f10-state-unread = Sin efecto conocido: nada en el juego lo lee
f10-state-reset-only = Sin efecto conocido: un cambio solo provoca un reinicio de fotogramas
f10-state-master = Sin efecto conocido: solo cuentan los ajustes separados de abajo
f10-state-absent = Sin efecto: esta versión del juego no tiene este ajuste
f10-risk-untried = Experimental
f10-risk-may-crash = Experimental; puede cerrar el juego
f10-risk-beyond = Sus valores «más allá» quedan fuera del rango del menú del juego
f10-risk-untried-memory = Experimental; los niveles altos usan más memoria de vídeo
f10-state-set-by-output = Lo fija Resolución de salida
f10-state-port-chooses = Lo elige el port con sus propios ajustes de pantalla

## Names of techniques (LOD, BVH, RT, TAA, MSAA, FSR) stay as they are.

f10-knob-ambient-lighting = Iluminación ambiental
f10-knob-ambient-lighting-about = Calidad de la luz ambiental

f10-knob-sun-cascades = Sombras del sol
f10-knob-sun-cascades-about = Calidad de las sombras del sol

f10-knob-global-illumination = Iluminación global
f10-knob-global-illumination-about = Calidad de la luz indirecta (rebotada)

f10-knob-hair = Pelo
f10-knob-hair-about = Renderizado del pelo; Ultra activa un modo más

f10-knob-lighting = Iluminación
f10-knob-lighting-about = Calidad de la iluminación; Bajo apaga algunos términos de luz

f10-knob-local-light-maps = Sombras de luces locales
f10-knob-local-light-maps-about = Sombras de lámparas y luces locales; Ultra: factor 1,5

f10-knob-planar-reflections = Espejos
f10-knob-planar-reflections-about = Calidad de los reflejos de espejo (planares)

f10-knob-particles = Partículas
f10-knob-particles-about = Calidad de los efectos de partículas (humo, chispas, fuego)

f10-knob-reflections = Reflejos
f10-knob-reflections-about = Mapas de reflejos: Bajo 128 px, Medio o más 256 px

f10-knob-taa = AA temporal
f10-knob-taa-about = Antialiasing temporal; Desactivado deja bordes dentados

f10-knob-tessellation = Teselación
f10-knob-tessellation-about = Paso de teselación de las superficies: 4, 2, 1, 0,5 (Bajo..Ultra)

f10-knob-volumetrics = Volumetría
f10-knob-volumetrics-about = Calidad de la niebla y los haces de luz

f10-knob-water = Agua
f10-knob-water-about = Calidad de la superficie del agua

f10-knob-decals = Calcomanías
f10-knob-decals-about = Calidad de las calcomanías (marcas, suciedad y daños en las superficies)

f10-knob-particle-lighting = Iluminación de partículas
f10-knob-particle-lighting-about = Cómo se iluminan las partículas

f10-knob-scattering-volume = Volumen de dispersión
f10-knob-scattering-volume-about = Dispersión de la luz en el aire

f10-knob-terrain = Terreno
f10-knob-terrain-about = Detalle del terreno

f10-knob-terrain-sun-maps = Sombras del terreno
f10-knob-terrain-sun-maps-about = Sombras que proyecta el terreno

f10-knob-trees = Árboles
f10-knob-trees-about = Detalle de los árboles

f10-knob-imposters = Impostores
f10-knob-imposters-about = Siluetas planas dibujadas en lugar de los objetos lejanos

f10-knob-volumetrics-lighting = Iluminación volumétrica
f10-knob-volumetrics-lighting-about = Iluminación dentro de la niebla y los haces de luz

f10-knob-volumetrics-raymarch = Raymarch volumétrico
f10-knob-volumetrics-raymarch-about = Muestreo de la niebla y los haces de luz

f10-knob-water-lighting = Iluminación del agua
f10-knob-water-lighting-about = Cómo se ilumina el agua

f10-knob-water-reflections = Reflejos del agua
f10-knob-water-reflections-about = Reflejos en el agua

f10-knob-water-refraction = Refracción del agua
f10-knob-water-refraction-about = Lo que se ve a través del agua

f10-knob-water-simulation = Simulación del agua
f10-knob-water-simulation-about = Movimiento del agua (olas, ondas)

f10-knob-water-tessellation = Teselación del agua
f10-knob-water-tessellation-about = Malla de la superficie del agua; Ultra va más allá del menú del juego
f10-knob-water-tessellation-risk = Ultra queda fuera del rango del menú del juego

f10-knob-rt-structure = Estructura RT (BVH)
f10-knob-rt-structure-about = Experimental: detalle de la estructura de ray tracing (el RT sigue activo)

f10-knob-rt-sun = Calidad RT del sol
f10-knob-rt-sun-about = Por encima de Bajo las sombras del sol usan ray tracing; el RT sigue activo
f10-knob-rt-sun-risk = Experimental; las sombras del sol con ray tracing cuestan tiempo de GPU

f10-knob-alpha-transmission = Luz a través del follaje
f10-knob-alpha-transmission-about = Luz a través de hojas y superficies finas

f10-knob-hair-simulation = Simulación del pelo
f10-knob-hair-simulation-about = Movimiento del pelo

f10-knob-texture-streaming = Streaming de texturas
f10-knob-texture-streaming-about = Calidad del streaming de texturas

f10-knob-grass-sun-occlusion = Sombras de la hierba
f10-knob-grass-sun-occlusion-about = Sombras de la hierba; Bajo no tiene, los demás niveles son iguales

f10-knob-draw-distance = Distancia de dibujado (LOD)
f10-knob-draw-distance-about = Distancia de detalle de los objetos; por encima de 1 llega más lejos

f10-knob-texture-distance = Distancia de texturas
f10-knob-texture-distance-about = Distancia de detalle de las texturas; por encima de 1 llega más lejos

f10-knob-small-cull = Descarte de objetos pequeños
f10-knob-small-cull-about = Los objetos más pequeños que esto no se dibujan; 0 los dibuja todos

f10-knob-texture-upgrades = Mejoras de textura/fotograma
f10-knob-texture-upgrades-about = Mejoras de detalle de textura que hace el streamer por fotograma

f10-knob-vehicle-detail-bias = Sesgo de detalle de vehículos
f10-knob-vehicle-detail-bias-about = Sesgo de detalle de los vehículos

f10-knob-screen-space-sun = Ocl. solar screen-space
f10-knob-screen-space-sun-about = Término de sombra solar en screen-space, de 0 a 1

f10-knob-height-map-sun = Ocl. solar height-map
f10-knob-height-map-sun-about = Término de sombra solar del height-map del mundo, de 0 a 1

f10-knob-tinted-alpha-occlusion = Ocl. de cristales tintados
f10-knob-tinted-alpha-occlusion-about = Sombras de color a través de cristales tintados

f10-knob-particle-occlusion = Oclusión solar de partículas
f10-knob-particle-occlusion-about = Las partículas proyectan sombras del sol

f10-knob-tree-tessellation = Teselación de árboles
f10-knob-tree-tessellation-about = Teselación de los árboles

f10-knob-variable-rate-shading = Variable rate shading
f10-knob-variable-rate-shading-about = Cambia detalle por velocidad: algunos objetos tienen un shading más tosco
f10-knob-variable-rate-shading-risk = La hierba se ve más granulada; de 0,1 a 0,6 ms por fotograma

f10-knob-title-upscaler-level = Nivel del upscaler del juego
f10-knob-title-upscaler-level-about = Una constante del upscaler del juego
f10-knob-title-upscaler-level-risk = Experimental; solo se nota con el upscaler Rockstar

f10-knob-skin-scattering = Luz en la piel
f10-knob-skin-scattering-about = Luz bajo la piel; por debajo de Alto se calcula a mitad de tamaño

f10-knob-textures = Texturas
f10-knob-textures-about = Calidad de las texturas

f10-knob-async-compute = Cómputo asíncrono
f10-knob-async-compute-about = Trabajo de la tarjeta gráfica junto al dibujado

f10-knob-damage-models = Modelos de daños
f10-knob-damage-models-about = Modelos de las cosas dañadas

f10-knob-decoration-size = Tamaño del destino de decoración
f10-knob-decoration-size-about = Tamaño del destino de suciedad y desgaste
f10-knob-decoration-size-risk = Experimental; Completo usa más memoria de vídeo

f10-knob-deep-surface = Superficies profundas
f10-knob-deep-surface-about = Suelo que cede, como arena y barro

f10-knob-grass-distance = Distancia de la hierba
f10-knob-grass-distance-about = Distancia de detalle de la hierba

f10-knob-hair-memory = Memoria del pelo
f10-knob-hair-memory-about = Memoria de vídeo reservada al pelo: de unos 47 a 126 MB

f10-knob-motion-blur = Desenfoque de movimiento
f10-knob-motion-blur-about = Desenfoque de lo que se mueve rápido

f10-knob-motion-blur-limit = Límite del desenfoque de movimiento
f10-knob-motion-blur-limit-about = El desenfoque más largo; necesita Desenfoque de movimiento

f10-knob-motion-blur-strength = Fuerza del desenfoque de movimiento
f10-knob-motion-blur-strength-about = Lo fuerte que es el desenfoque; necesita Desenfoque de movimiento

f10-knob-surface-relief = Relieve de superficies
f10-knob-surface-relief-about = Relieve dibujado en superficies planas (paralaje)

f10-knob-rt-local = Sombras RT de lámparas
f10-knob-rt-local-about = Por encima de Bajo las lámparas dan sombras con ray tracing; el RT sigue activo
f10-knob-rt-local-risk = Experimental; las sombras de lámparas con ray tracing cuestan tiempo de GPU

f10-knob-rt-far-lights = Sombras RT de luces lejanas
f10-knob-rt-far-lights-about = Sombras con ray tracing de luces lejanas; necesita RT del sol por encima de Bajo
f10-knob-rt-far-lights-risk = Experimental; cuesta tiempo de GPU

f10-knob-see-through-shadows = Tamaño de sombras translúcidas
f10-knob-see-through-shadows-about = Tamaño del shadow map de las cosas translúcidas; Alto es el mayor

f10-knob-soft-shadows = Sombras suaves
f10-knob-soft-shadows-about = Filtro de los bordes de las sombras del sol: 2, 7, 11, 12

f10-knob-sharpening = Nitidez
f10-knob-sharpening-about = El enfoque de imagen propio del juego
f10-knob-sharpening-risk = Experimental; con FSR 4 puede no hacer nada

f10-knob-reflection-samples = Muestras de reflejos
f10-knob-reflection-samples-about = Muestras de los reflejos en screen-space

f10-knob-transfer-queues = Colas de transferencia
f10-knob-transfer-queues-about = Copias en una cola propia de la tarjeta gráfica

f10-knob-vehicle-textures = Texturas de vehículos
f10-knob-vehicle-textures-about = Tamaño máximo de las texturas de los vehículos

f10-knob-hd-vehicles = Vehículos con todo el detalle
f10-knob-hd-vehicles-about = Cuántos vehículos tienen todo el detalle a la vez

f10-knob-fog-full-size = Niebla sin límite de tamaño
f10-knob-fog-full-size-about = Deja crecer el tamaño de la niebla con el tamaño de salida
f10-knob-fog-full-size-risk = Experimental; Activado cuesta más tiempo de GPU en 4K

f10-knob-water-reflection-width = Ancho de los reflejos del agua
f10-knob-water-reflection-width-about = Ancho del destino de los reflejos del agua, en píxeles

f10-knob-water-reflection-height = Alto de los reflejos del agua
f10-knob-water-reflection-height-about = Alto del destino de los reflejos del agua, en píxeles

f10-knob-water-screen-reflections = Reflejos screen-space del agua
f10-knob-water-screen-reflections-about = Reflejos en screen-space sobre el agua

f10-knob-water-waves = Olas de la superficie del agua
f10-knob-water-waves-about = Simulación de las olas en la superficie del agua

f10-knob-weapon-textures = Texturas de armas
f10-knob-weapon-textures-about = Tamaño máximo de las texturas de las armas

f10-knob-time-cycle = Calidad de la hora del día
f10-knob-time-cycle-about = Un nivel de la luz y el clima a lo largo del día
f10-knob-time-cycle-risk = Experimental; no se sabe qué cambia cada nivel

f10-knob-mip-bias = Sesgo de nitidez de texturas
f10-knob-mip-bias-about = Por debajo de 0 las texturas son más nítidas y centellean más
f10-knob-mip-bias-risk = Experimental; un valor bajo centellea y cuesta tiempo de GPU

f10-knob-texture-distance-near = Dist. texturas, mat. finos
f10-knob-texture-distance-near-about = Distancia de texturas de los materiales marcados como altos

f10-knob-texture-distance-medium = Dist. texturas, mat. medios
f10-knob-texture-distance-medium-about = Distancia de texturas de los materiales marcados como medios

f10-knob-texture-distance-low = Dist. texturas, mat. simples
f10-knob-texture-distance-low-about = Distancia de texturas de los materiales marcados como bajos

f10-knob-texture-distance-buildings = Dist. texturas, edificios
f10-knob-texture-distance-buildings-about = Distancia de texturas de los edificios

f10-knob-texture-distance-objects = Dist. texturas, objetos
f10-knob-texture-distance-objects-about = Distancia de texturas de los objetos

f10-knob-texture-distance-hd = Dist. texturas, modelos HD
f10-knob-texture-distance-hd-about = Distancia de texturas de los modelos con todo el detalle

f10-knob-texture-distance-orphan-hd = Dist. texturas, HD sueltos
f10-knob-texture-distance-orphan-hd-about = Distancia de texturas de los modelos HD sin modelos lejanos

f10-knob-texture-distance-lod = Dist. texturas, modelos lejanos
f10-knob-texture-distance-lod-about = Distancia de texturas de los modelos lejanos (LOD)

f10-knob-texture-distance-slod1 = Dist. texturas, lejanos 1
f10-knob-texture-distance-slod1-about = Distancia de texturas de los modelos más lejanos, paso 1

f10-knob-texture-distance-slod2 = Dist. texturas, lejanos 2
f10-knob-texture-distance-slod2-about = Distancia de texturas de los modelos más lejanos, paso 2

f10-knob-texture-distance-slod3 = Dist. texturas, lejanos 3
f10-knob-texture-distance-slod3-about = Distancia de texturas de los modelos más lejanos, paso 3

f10-knob-texture-distance-slod4 = Dist. texturas, lejanos 4
f10-knob-texture-distance-slod4-about = Distancia de texturas de los modelos más lejanos, paso 4

f10-knob-lens-flare-size = Tamaño de los destellos de lente
f10-knob-lens-flare-size-about = Tamaño al que se dibujan los destellos de lente

f10-knob-triple-buffering = Triple búfer
f10-knob-triple-buffering-about = 3 imágenes del juego por turnos en vez de 2; nuestra cadena tiene 3
f10-knob-triple-buffering-risk = Sin ganancia de velocidad medida; 63 MB más en 4K

f10-knob-fullscreen-size = Resolución a pantalla completa
f10-knob-fullscreen-size-about = Tamaño de la imagen

f10-knob-frame-rate-limit = Límite de fotogramas por segundo
f10-knob-frame-rate-limit-about = Máximo de fotogramas por segundo
f10-knob-frame-rate-limit-state = Lo fija Límite de fotogramas

f10-knob-vertical-sync = V-sync
f10-knob-vertical-sync-about = Espera a la pantalla
f10-knob-vertical-sync-state = Lo fija Presentación

f10-knob-ui-overlay = Imagen aparte de la interfaz
f10-knob-ui-overlay-about = La interfaz dibujada a su propio tamaño

f10-knob-ui-size = Resolución de la interfaz
f10-knob-ui-size-about = Tamaño al que se dibuja la interfaz

f10-knob-windowed = En ventana
f10-knob-windowed-about = Ventana o pantalla completa
f10-knob-windowed-state = Siempre una ventana, del tamaño de Resolución de salida

f10-knob-windowed-size = Resolución de la ventana
f10-knob-windowed-size-about = Tamaño de la ventana

f10-knob-pause-on-focus-loss = Pausa en segundo plano
f10-knob-pause-on-focus-loss-about = Pausa cuando otra ventana está delante

f10-knob-card-name = Nombre de la tarjeta gráfica
f10-knob-card-name-about = El nombre de la consola en los preajustes del juego
f10-knob-card-name-state = Sin efecto conocido: un nombre que el juego solo copia

f10-knob-ai-behaviour = Comportamiento de la IA
f10-knob-ai-behaviour-about = Comportamiento de los personajes

f10-knob-ai-components = Componentes de la IA
f10-knob-ai-components-about = Partes de la mente de los personajes

f10-knob-ai-motion = Movimiento de la IA
f10-knob-ai-motion-about = Movimiento de los personajes

f10-knob-ai-time-slices = Frecuencia de la IA
f10-knob-ai-time-slices-about = Paso al que piensan los personajes nuevos: de 0,1 en Bajo a 0,04

f10-knob-audio-voices = Presupuesto de voces
f10-knob-audio-voices-about = Sonidos reproducidos a la vez

f10-knob-audio-ambisonics = Presupuesto de ambiente envolvente
f10-knob-audio-ambisonics-about = Sonidos de ambiente envolvente a la vez

f10-knob-audio-groups = Grupos de entornos sonoros
f10-knob-audio-groups-about = Grupos de sonidos que comparten un entorno

f10-knob-audio-metrics = Detalle del entorno sonoro
f10-knob-audio-metrics-about = Medición del entorno para el eco

f10-knob-audio-slow-updates = Menos actualizaciones de sonido
f10-knob-audio-slow-updates-about = Actualiza los sonidos con menos frecuencia

f10-knob-people-density = Densidad de gente
f10-knob-people-density-about = Gente en las calles

f10-knob-traffic-density = Densidad de tráfico
f10-knob-traffic-density-about = Vehículos en las carreteras

f10-knob-physics = Física
f10-knob-physics-about = Bajo es una física más barata; los demás niveles son iguales
f10-knob-physics-risk = Experimental; Bajo puede cambiar cómo se mueven las cosas

f10-knob-anisotropic-filtering = Filtrado anisotrópico
f10-knob-anisotropic-filtering-about = Nitidez de las texturas vistas en ángulo

f10-knob-desired-fps = Fotogramas por segundo deseados
f10-knob-desired-fps-about = Los fotogramas por segundo a los que el juego debería aspirar

f10-knob-overall-quality = Calidad general
f10-knob-overall-quality-about = Un solo control para todos los gráficos

f10-knob-fsr-sharpening = Nitidez de FSR
f10-knob-fsr-sharpening-about = Enfoque después del FSR del juego

f10-knob-fur = Pelaje
f10-knob-fur-about = Calidad del pelaje; el juego solo comprueba Alto

f10-knob-people-textures = Texturas de personas
f10-knob-people-textures-about = Tamaño máximo de las texturas de las personas

f10-knob-people-prop-textures = Texturas de objetos de personas
f10-knob-people-prop-textures-about = Tamaño máximo de las texturas de lo que las personas visten y llevan

f10-knob-rt-moving-things = Sombras RT en movimiento
f10-knob-rt-moving-things-about = Cosas en movimiento en las sombras RT de lámparas; el RT sigue activo

f10-knob-scene-scale = Escala de la escena
f10-knob-scene-scale-about = Ambos lados de la escena por este valor; menos es más rápido
f10-knob-scene-scale-risk = Experimental; solo con Upscaler desactivado, escala por encima

f10-knob-long-shadows = Sombras largas
f10-knob-long-shadows-about = Sombras que llegan más lejos

f10-knob-sharpening-strength = Fuerza de la nitidez
f10-knob-sharpening-strength-about = Lo fuerte que es el enfoque

f10-knob-map-smoothing = Suavizado de bordes del mapa
f10-knob-map-smoothing-about = Suavizado de bordes (MSAA) del mapa

f10-knob-graphics-card = Tarjeta gráfica
f10-knob-graphics-card-about = La tarjeta con la que dibuja el juego

f10-knob-monitor = Monitor
f10-knob-monitor-about = El monitor en el que se muestra el juego

# VINT, 2026-12-30. Pipeline jobs and distinct resident pipelines.
hud-pipelines = Preparando pipelines
hud-known-pipelines = Pipelines conocidos
hud-menu-waits = Los controles volverán al terminar.
hud-key-skip = Retroceso
hud-hold-to-skip = mantener para omitir
hud-loading = Cargando
hud-recording = Grabando fotogramas
hud-saved = Registro de fotogramas guardado
hud-not-saved = Registro de fotogramas no escrito: el registro dice por qué
