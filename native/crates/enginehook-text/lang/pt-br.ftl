### EngineHook: Português (Brasil) (pt-br). The source of every text is en.ftl; docs/translating.md says how
### this file is written, checked and tried. Not checked by a native speaker yet.

## Words used in many places

common-on = Ativado
common-off = Desativado
common-default = Padrão
common-custom = Personalizado

## The interface language (this setting)

f10-interface-language = Idioma do menu
f10-interface-language-about = Idioma deste menu

## F10: head, pages and the keys at the bottom

f10-tab-graphics = Gráficos
f10-tab-advanced = Avançado
f10-tab-display = Tela
f10-tab-overlay = Overlay
f10-tab-game = Jogo
f10-close = Fechar
f10-warning = Experimental: estas opções podem travar o jogo, estragar a imagem ou deixá-lo lento. Mude uma de cada vez.
f10-note-game = Estas opções prevalecem sobre o que um jogo salvo lembra

f10-key-up-down = Cima Baixo
f10-key-left-right = Esquerda Direita
f10-key-del = Del
f10-key-tab = Tab
f10-key-shift-up-down = Shift + Cima Baixo
f10-key-esc = Esc
f10-does-choose = escolher
f10-does-change = mudar
f10-does-default = padrão
f10-does-next-page = próxima página
f10-does-next-group = próximo grupo
f10-does-close = fechar
f10-pad-dpad = Direcional
f10-pad-a = A, X
f10-pad-x = X, Quadrado
f10-pad-shoulders = LB RB, L1 R1
f10-pad-triggers = LT RT, L2 R2
f10-pad-b = B, Círculo
f10-does-choose-change = escolher, mudar
f10-does-press = pressionar
f10-does-page = página
f10-does-group = grupo
f10-saved-on-closing = Salvo ao fechar

## F10: what a row shows

f10-mark-now = Na hora
f10-mark-pause = Pausa curta
f10-mark-next-start = Próximo início
f10-mark-not-used = Ainda sem uso
f10-mark-locked = Bloqueado
f10-mark-no-effect = Sem efeito
f10-mark-not-available = Indisponível
f10-mark-part-pause = Em parte após uma pausa curta
f10-mark-part-next-start = Em parte no próximo início
f10-reset = Redefinir
f10-show = Mostrar
f10-hide = Ocultar
f10-default-is = Padrão: { $value }
f10-now-is = Agora: { $value }
f10-go-to = Ir para { $setting }
f10-risk-is = Risco: { $risk }
f10-in-game-code = No código do jogo: { $section }
f10-section-video = Vídeo
f10-section-graphics = Gráficos
f10-section-advanced-graphics = Gráficos avançados
f10-value-another = outro valor
f10-value-not-read = ainda não lido
f10-value-with-note = { $value } ({ $note })
f10-note-default = padrão
f10-note-beyond = além
f10-note-none = nenhum

f10-applies-now = Vale na hora
f10-applies-part-pause = Vale na hora, uma parte após uma pausa curta
f10-applies-part-next-start = Vale na hora, uma parte no próximo início do jogo
f10-applies-pause = Vale após uma pausa curta: o jogo prepara os gráficos de novo
f10-applies-next-start = Vale no próximo início do jogo
f10-applies-not-used = Salvo, mas ainda não usado por esta versão

f10-only-with-fsr4 = Só com o upscaler FSR 4
f10-only-with-first-person = Só com a visão em primeira pessoa ativada
f10-no-shading-rate = Esta placa de vídeo não tem variable rate shading
f10-no-fsr4 = FSR 4 não está disponível nesta placa
f10-own-refused = Seu próprio upscaler não iniciou, veja o log

## F10: buttons that are no setting

f10-give-back = Redefinir todas as opções gráficas
f10-give-back-about = Cada opção gráfica volta ao padrão, as avançadas também
f10-reset-advanced = Redefinir as opções avançadas
f10-reset-advanced-about = As opções desta página voltam aos padrões
f10-unsupported = Sem suporte do jogo
f10-unsupported-about = O que esta versão do jogo não lê, ou o que não deve mudar
f10-unsupported-count = Sem suporte do jogo ({ $count })
f10-unsupported-short = Sem suporte
f10-press-again = Pressione de novo para fazer
f10-profile-note = A resolução e o limite de quadros ficam como estão
f10-preset-note = Experimental: os níveis desta página juntos

## F10: the line at the bottom when something went wrong

f10-status-file-unused = { $file }: { $error } (padrões em uso)
f10-status-unknown-key = { $file }: linha { $line }: chave desconhecida { $key } (mantida, sem uso)
f10-status-not-saved = não salvo: { $error }
f10-status-not-applied = Não aplicado: { $why } ({ $name })
f10-status-graphics-refused = opções gráficas não aplicadas: { $name }
f10-status-hdr-changed = O HDR da tela mudou: o jogo acompanha no próximo início
f10-scaling = Render { $render } -> Saída { $output } ({ $how })
f10-scaling-native = nativa
f10-scaling-by = { $name }, { $percent } %
f10-scaling-by-active = { $name }, { $percent } %; ativo { $active }
f10-scaling-own = seu próprio upscaler

## F10: the headings of the graphics settings

f10-group-light = Luz
f10-group-shadows = Sombras
f10-group-ray-tracing = Ray tracing
f10-group-reflections = Reflexos
f10-group-water = Água
f10-group-air = Névoa e ar
f10-group-world = Mundo
f10-group-textures = Texturas
f10-group-hair = Cabelo e partículas
f10-group-camera = Efeitos de câmera
f10-group-population = População
f10-group-ai = IA
f10-group-physics = Física
f10-group-audio = Áudio
f10-group-gpu = Placa de vídeo
f10-group-system = Sistema
f10-group-screen-effects = Efeitos de tela

## F10: the port's own settings

f10-fps-cap = Limite de quadros
f10-fps-cap-about = Máximo de quadros por segundo; Auto segue o monitor
f10-fps-uncapped = Sem limite
f10-present = Apresentação
f10-present-about = Sem V-sync: menor atraso; tearing em um monitor sem VRR
f10-present-without-vsync = Sem V-sync (VRR)
f10-present-vsync = V-sync
f10-output = Resolução de saída
f10-output-about = Tamanho da imagem que você vê; 5120 x 2880 precisa de um upscaler
f10-upscaler = Upscaler
f10-upscaler-native = Desativado (nativa)
f10-upscaler-native-about = Sem upscaling, até 3840 x 2160: renderiza na resolução de saída
f10-upscaler-rockstar = Rockstar (o do jogo)
f10-upscaler-rockstar-about = O upscaler TAA do jogo: cena a 2/3, TAA até a saída
f10-upscaler-fsr4-about = AMD FSR 4 no lugar do TAA do jogo, na escala de renderização
f10-upscaler-own = Seu próprio upscaler
f10-upscaler-own-about = O upscaler que você instalou, no lugar do TAA do jogo
f10-upscaler-own-model = Seu próprio upscaler escolhe o modelo: deixe em Auto
f10-render-scale = Escala de renderização
f10-render-scale-about = Parte da resolução de saída que o FSR 4 renderiza; menor é mais rápido
f10-scale-native = 100 % (nativa)
f10-scale-game = 67 % (a do jogo)
f10-scale-100 = 100 %
f10-scale-77 = 77 % (Ultra qualidade)
f10-scale-67 = 67 % (Qualidade)
f10-scale-59 = 59 % (Equilibrado)
f10-scale-50 = 50 % (Desempenho)
f10-fsr4-model = Modelo do FSR 4
f10-fsr4-model-about = Auto deixa a AMD escolher o modelo adequado à placa de vídeo
f10-auto = Auto
f10-auto-amd = Auto (AMD)
f10-language = Idioma
f10-language-about = Idioma dos textos e menus do jogo
f10-language-auto = Auto (Windows)
f10-subtitles = Legendas
f10-subtitles-about = O que os personagens dizem, em texto
f10-anti-lag-about = Só AMD: menos atraso de entrada quando o limite é a placa de vídeo
f10-first-person = Visão em primeira pessoa
f10-first-person-about = Ativado: uma tecla alterna, B se você não escolheu outra
f10-first-person-fov = Campo de visão em primeira pessoa
f10-first-person-fov-about = O quanto você vê para os lados a pé; as miras não mudam
f10-fov-game = O do jogo
f10-fov-degrees = { $degrees } graus
# VINT, 2026-12-30. Three F9 states with shared panel rows.
f10-perf-overlay = Overlay de desempenho (F9)
f10-perf-overlay-about = F9 mostra o painel compacto, adiciona detalhes abaixo e depois oculta o painel.
f10-perf-compact = Compacto
f10-perf-full = Expandido
f10-text-size = Tamanho do texto
f10-text-size-about = Tamanho do texto do menu F10
f10-size-small = Pequeno
f10-size-medium = Médio
f10-size-large = Grande
f10-counter-corner = Posição do contador
f10-counter-corner-about = Escolha o canto do painel. Os avisos aparecem no topo quando há espaço.
f10-corner-top-left = Superior esquerdo
f10-corner-top-right = Superior direito
f10-corner-bottom-left = Inferior esquerdo
f10-corner-bottom-right = Inferior direito
f10-counter-size = Tamanho do contador
f10-counter-size-about = Tamanho do contador e de seus avisos; segue a altura da tela
f10-preset = Todos os níveis de qualidade
f10-preset-about = Experimental: os níveis de qualidade desta página juntos
f10-profile = Perfil de console
f10-profile-about = Gráficos como naquele console; resolução e limite de quadros ficam
f10-texture-detail = Detalhe das texturas
f10-texture-detail-about = Mais baixo desfoca antes as texturas com a distância e poupa VRAM

f10-effect-depth-of-field = Profundidade de campo
f10-effect-depth-of-field-about = Desfoque do que está fora de foco, também nas cenas
f10-effect-vignette = Vinheta
f10-effect-vignette-about = Cantos mais escuros o tempo todo
f10-effect-dark-edges = Bordas escuras da tela
f10-effect-dark-edges-about = Um degradê escuro ao longo das bordas, além da vinheta
f10-effect-heat-haze = Névoa de calor
f10-effect-heat-haze-about = O ar que treme sobre o calor; névoa e luz ficam
f10-effect-aim-vignette = Vinheta ao mirar
f10-effect-aim-vignette-about = Cantos mais escuros ao mirar ou ao se mover rápido

## F10: values of the game's graphics settings

f10-level-low = Baixo
f10-level-medium = Médio
f10-level-high = Alto
f10-level-ultra = Ultra
f10-value-reduced = Reduzido
f10-value-full = Inteiro
f10-value-half = Metade
f10-value-quarter = Um quarto
f10-value-eighth = Um oitavo
f10-value-normal = Normal
f10-value-double = Dobro

## F10: why a row of the game's settings is not an ordinary one

f10-state-unread = Nenhum efeito encontrado: nada no jogo lê isto
f10-state-reset-only = Nenhum efeito encontrado: uma mudança só causa uma reinicialização de quadros
f10-state-master = Nenhum efeito encontrado: só contam as opções separadas abaixo
f10-state-absent = Sem efeito: esta versão do jogo não tem esta opção
f10-risk-untried = Experimental
f10-risk-may-crash = Experimental; pode travar o jogo
f10-risk-beyond = Seus valores «além» ficam fora da faixa do menu do jogo
f10-risk-untried-memory = Experimental; níveis mais altos usam mais memória de vídeo
f10-state-set-by-output = Definido por Resolução de saída
f10-state-port-chooses = O port escolhe com suas próprias opções de tela

## Names of techniques (LOD, BVH, RT, TAA, MSAA, FSR) stay as they are.

f10-knob-ambient-lighting = Iluminação ambiente
f10-knob-ambient-lighting-about = Qualidade da luz ambiente

f10-knob-sun-cascades = Sombras do sol
f10-knob-sun-cascades-about = Qualidade das sombras do sol

f10-knob-global-illumination = Iluminação global
f10-knob-global-illumination-about = Qualidade da luz indireta (rebatida)

f10-knob-hair = Cabelo
f10-knob-hair-about = Renderização do cabelo; Ultra ativa um modo a mais

f10-knob-lighting = Iluminação
f10-knob-lighting-about = Qualidade da iluminação; Baixo desliga alguns termos de luz

f10-knob-local-light-maps = Sombras de luzes locais
f10-knob-local-light-maps-about = Sombras de lâmpadas e luzes locais; Ultra: fator 1,5

f10-knob-planar-reflections = Espelhos
f10-knob-planar-reflections-about = Qualidade dos reflexos de espelho (planares)

f10-knob-particles = Partículas
f10-knob-particles-about = Qualidade dos efeitos de partículas (fumaça, faíscas, fogo)

f10-knob-reflections = Reflexos
f10-knob-reflections-about = Mapas de reflexo: Baixo 128 px, Médio ou mais 256 px

f10-knob-taa = AA temporal
f10-knob-taa-about = Anti-aliasing temporal; Desativado deixa bordas serrilhadas

f10-knob-tessellation = Tesselação
f10-knob-tessellation-about = Passo de tesselação das superfícies: 4, 2, 1, 0,5 (Baixo..Ultra)

f10-knob-volumetrics = Volumetria
f10-knob-volumetrics-about = Qualidade da névoa e dos feixes de luz

f10-knob-water = Água
f10-knob-water-about = Qualidade da superfície da água

f10-knob-decals = Decalques
f10-knob-decals-about = Qualidade dos decalques (marcas, sujeira e danos nas superfícies)

f10-knob-particle-lighting = Iluminação das partículas
f10-knob-particle-lighting-about = Como as partículas são iluminadas

f10-knob-scattering-volume = Volume de dispersão
f10-knob-scattering-volume-about = Dispersão da luz no ar

f10-knob-terrain = Terreno
f10-knob-terrain-about = Detalhe do terreno

f10-knob-terrain-sun-maps = Sombras do terreno
f10-knob-terrain-sun-maps-about = Sombras que o terreno projeta

f10-knob-trees = Árvores
f10-knob-trees-about = Detalhe das árvores

f10-knob-imposters = Impostores
f10-knob-imposters-about = Silhuetas planas desenhadas no lugar dos objetos distantes

f10-knob-volumetrics-lighting = Iluminação volumétrica
f10-knob-volumetrics-lighting-about = Iluminação dentro da névoa e dos feixes de luz

f10-knob-volumetrics-raymarch = Raymarch volumétrico
f10-knob-volumetrics-raymarch-about = Amostragem da névoa e dos feixes de luz

f10-knob-water-lighting = Iluminação da água
f10-knob-water-lighting-about = Como a água é iluminada

f10-knob-water-reflections = Reflexos da água
f10-knob-water-reflections-about = Reflexos na água

f10-knob-water-refraction = Refração da água
f10-knob-water-refraction-about = O que aparece através da água

f10-knob-water-simulation = Simulação da água
f10-knob-water-simulation-about = Movimento da água (ondas, ondulações)

f10-knob-water-tessellation = Tesselação da água
f10-knob-water-tessellation-about = Malha da superfície da água; Ultra vai além do menu do jogo
f10-knob-water-tessellation-risk = Ultra fica fora da faixa do menu do jogo

f10-knob-rt-structure = Estrutura RT (BVH)
f10-knob-rt-structure-about = Experimental: detalhe da estrutura de ray tracing (o RT continua ligado)

f10-knob-rt-sun = Qualidade RT do sol
f10-knob-rt-sun-about = Acima de Baixo as sombras do sol usam ray tracing; o RT continua ligado
f10-knob-rt-sun-risk = Experimental; sombras do sol com ray tracing custam tempo de GPU

f10-knob-alpha-transmission = Luz através da folhagem
f10-knob-alpha-transmission-about = Luz através de folhas e superfícies finas

f10-knob-hair-simulation = Simulação do cabelo
f10-knob-hair-simulation-about = Movimento do cabelo

f10-knob-texture-streaming = Streaming de texturas
f10-knob-texture-streaming-about = Qualidade do streaming de texturas

f10-knob-grass-sun-occlusion = Sombras da grama
f10-knob-grass-sun-occlusion-about = Sombras da grama; Baixo não tem, os outros níveis são iguais

f10-knob-draw-distance = Distância de desenho (LOD)
f10-knob-draw-distance-about = Distância de detalhe dos objetos; acima de 1 o detalhe vai mais longe

f10-knob-texture-distance = Distância das texturas
f10-knob-texture-distance-about = Distância de detalhe das texturas; acima de 1 o detalhe vai mais longe

f10-knob-small-cull = Descarte de objetos pequenos
f10-knob-small-cull-about = Objetos menores que isto não são desenhados; 0 desenha todos

f10-knob-texture-upgrades = Melhorias de textura/quadro
f10-knob-texture-upgrades-about = Melhorias de detalhe de textura que o streamer faz por quadro

f10-knob-vehicle-detail-bias = Viés de detalhe dos veículos
f10-knob-vehicle-detail-bias-about = Viés de detalhe dos veículos

f10-knob-screen-space-sun = Ocl. solar screen-space
f10-knob-screen-space-sun-about = Termo de sombra solar em screen-space, de 0 a 1

f10-knob-height-map-sun = Ocl. solar height-map
f10-knob-height-map-sun-about = Termo de sombra solar do height-map do mundo, de 0 a 1

f10-knob-tinted-alpha-occlusion = Ocl. de vidros coloridos
f10-knob-tinted-alpha-occlusion-about = Sombras coloridas através de vidros coloridos

f10-knob-particle-occlusion = Oclusão solar das partículas
f10-knob-particle-occlusion-about = As partículas projetam sombras do sol

f10-knob-tree-tessellation = Tesselação das árvores
f10-knob-tree-tessellation-about = Tesselação das árvores

f10-knob-variable-rate-shading = Variable rate shading
f10-knob-variable-rate-shading-about = Troca detalhe por velocidade: alguns objetos têm shading mais grosseiro
f10-knob-variable-rate-shading-risk = A grama fica mais granulada; de 0,1 a 0,6 ms por quadro

f10-knob-title-upscaler-level = Nível do upscaler do jogo
f10-knob-title-upscaler-level-about = Uma constante do upscaler do jogo
f10-knob-title-upscaler-level-risk = Experimental; só aparece com o upscaler Rockstar

f10-knob-skin-scattering = Luz na pele
f10-knob-skin-scattering-about = Luz sob a pele; abaixo de Alto é calculada na metade do tamanho

f10-knob-textures = Texturas
f10-knob-textures-about = Qualidade das texturas

f10-knob-async-compute = Computação assíncrona
f10-knob-async-compute-about = Trabalho da placa de vídeo ao lado do desenho

f10-knob-damage-models = Modelos de dano
f10-knob-damage-models-about = Modelos das coisas danificadas

f10-knob-decoration-size = Tamanho do alvo de decoração
f10-knob-decoration-size-about = Tamanho do alvo de sujeira e desgaste
f10-knob-decoration-size-risk = Experimental; Inteiro usa mais memória de vídeo

f10-knob-deep-surface = Superfícies profundas
f10-knob-deep-surface-about = Chão que cede, como areia e lama

f10-knob-grass-distance = Distância da grama
f10-knob-grass-distance-about = Distância de detalhe da grama

f10-knob-hair-memory = Memória do cabelo
f10-knob-hair-memory-about = Memória de vídeo reservada ao cabelo: de cerca de 47 a 126 MB

f10-knob-motion-blur = Desfoque de movimento
f10-knob-motion-blur-about = Desfoque do que se move rápido

f10-knob-motion-blur-limit = Limite do desfoque de movimento
f10-knob-motion-blur-limit-about = O desfoque mais longo; precisa de Desfoque de movimento

f10-knob-motion-blur-strength = Força do desfoque de movimento
f10-knob-motion-blur-strength-about = O quão forte é o desfoque; precisa de Desfoque de movimento

f10-knob-surface-relief = Relevo das superfícies
f10-knob-surface-relief-about = Relevo desenhado em superfícies planas (paralaxe)

f10-knob-rt-local = Sombras RT de lâmpadas
f10-knob-rt-local-about = Acima de Baixo as lâmpadas dão sombras com ray tracing; o RT continua ligado
f10-knob-rt-local-risk = Experimental; sombras de lâmpadas com ray tracing custam tempo de GPU

f10-knob-rt-far-lights = Sombras RT de luzes distantes
f10-knob-rt-far-lights-about = Sombras com ray tracing de luzes distantes; precisa de RT do sol acima de Baixo
f10-knob-rt-far-lights-risk = Experimental; custa tempo de GPU

f10-knob-see-through-shadows = Tamanho das sombras translúcidas
f10-knob-see-through-shadows-about = Tamanho do shadow map das coisas translúcidas; Alto é o maior

f10-knob-soft-shadows = Sombras suaves
f10-knob-soft-shadows-about = Filtro das bordas das sombras do sol: 2, 7, 11, 12

f10-knob-sharpening = Nitidez
f10-knob-sharpening-about = A nitidez de imagem própria do jogo
f10-knob-sharpening-risk = Experimental; com FSR 4 pode não fazer nada

f10-knob-reflection-samples = Amostras de reflexo
f10-knob-reflection-samples-about = Amostras dos reflexos em screen-space

f10-knob-transfer-queues = Filas de transferência
f10-knob-transfer-queues-about = Cópias em uma fila própria da placa de vídeo

f10-knob-vehicle-textures = Texturas dos veículos
f10-knob-vehicle-textures-about = Tamanho máximo das texturas dos veículos

f10-knob-hd-vehicles = Veículos com detalhe total
f10-knob-hd-vehicles-about = Quantos veículos têm detalhe total ao mesmo tempo

f10-knob-fog-full-size = Névoa sem limite de tamanho
f10-knob-fog-full-size-about = Deixa o tamanho da névoa crescer com o tamanho de saída
f10-knob-fog-full-size-risk = Experimental; Ativado custa mais tempo de GPU em 4K

f10-knob-water-reflection-width = Largura dos reflexos da água
f10-knob-water-reflection-width-about = Largura do alvo dos reflexos da água, em pixels

f10-knob-water-reflection-height = Altura dos reflexos da água
f10-knob-water-reflection-height-about = Altura do alvo dos reflexos da água, em pixels

f10-knob-water-screen-reflections = Reflexos screen-space da água
f10-knob-water-screen-reflections-about = Reflexos em screen-space na água

f10-knob-water-waves = Ondas da superfície da água
f10-knob-water-waves-about = Simulação das ondas na superfície da água

f10-knob-weapon-textures = Texturas das armas
f10-knob-weapon-textures-about = Tamanho máximo das texturas das armas

f10-knob-time-cycle = Qualidade da hora do dia
f10-knob-time-cycle-about = Um nível da luz e do clima ao longo do dia
f10-knob-time-cycle-risk = Experimental; não se sabe o que cada nível muda

f10-knob-mip-bias = Viés de nitidez das texturas
f10-knob-mip-bias-about = Abaixo de 0 as texturas ficam mais nítidas e cintilam mais
f10-knob-mip-bias-risk = Experimental; um valor baixo cintila e custa tempo de GPU

f10-knob-texture-distance-near = Dist. texturas, mat. finos
f10-knob-texture-distance-near-about = Distância das texturas dos materiais marcados como altos

f10-knob-texture-distance-medium = Dist. texturas, mat. médios
f10-knob-texture-distance-medium-about = Distância das texturas dos materiais marcados como médios

f10-knob-texture-distance-low = Dist. texturas, mat. simples
f10-knob-texture-distance-low-about = Distância das texturas dos materiais marcados como baixos

f10-knob-texture-distance-buildings = Dist. texturas, prédios
f10-knob-texture-distance-buildings-about = Distância das texturas dos prédios

f10-knob-texture-distance-objects = Dist. texturas, objetos
f10-knob-texture-distance-objects-about = Distância das texturas dos objetos

f10-knob-texture-distance-hd = Dist. texturas, modelos HD
f10-knob-texture-distance-hd-about = Distância das texturas dos modelos com detalhe total

f10-knob-texture-distance-orphan-hd = Dist. texturas, HD avulsos
f10-knob-texture-distance-orphan-hd-about = Distância das texturas dos modelos HD sem modelos distantes

f10-knob-texture-distance-lod = Dist. texturas, modelos distantes
f10-knob-texture-distance-lod-about = Distância das texturas dos modelos distantes (LOD)

f10-knob-texture-distance-slod1 = Dist. texturas, distantes 1
f10-knob-texture-distance-slod1-about = Distância das texturas dos modelos mais distantes, passo 1

f10-knob-texture-distance-slod2 = Dist. texturas, distantes 2
f10-knob-texture-distance-slod2-about = Distância das texturas dos modelos mais distantes, passo 2

f10-knob-texture-distance-slod3 = Dist. texturas, distantes 3
f10-knob-texture-distance-slod3-about = Distância das texturas dos modelos mais distantes, passo 3

f10-knob-texture-distance-slod4 = Dist. texturas, distantes 4
f10-knob-texture-distance-slod4-about = Distância das texturas dos modelos mais distantes, passo 4

f10-knob-lens-flare-size = Tamanho dos lens flares
f10-knob-lens-flare-size-about = Tamanho em que os lens flares são desenhados

f10-knob-triple-buffering = Buffer triplo
f10-knob-triple-buffering-about = 3 imagens do jogo em rodízio em vez de 2; nossa cadeia tem 3
f10-knob-triple-buffering-risk = Nenhum ganho de velocidade medido; 63 MB a mais em 4K

f10-knob-fullscreen-size = Resolução em tela cheia
f10-knob-fullscreen-size-about = Tamanho da imagem

f10-knob-frame-rate-limit = Limite de quadros por segundo
f10-knob-frame-rate-limit-about = Máximo de quadros por segundo
f10-knob-frame-rate-limit-state = Definido por Limite de quadros

f10-knob-vertical-sync = V-sync
f10-knob-vertical-sync-about = Espera pela tela
f10-knob-vertical-sync-state = Definido por Apresentação

f10-knob-ui-overlay = Imagem separada da interface
f10-knob-ui-overlay-about = A interface desenhada em tamanho próprio

f10-knob-ui-size = Resolução da interface
f10-knob-ui-size-about = Tamanho em que a interface é desenhada

f10-knob-windowed = Em janela
f10-knob-windowed-about = Janela ou tela cheia
f10-knob-windowed-state = Sempre uma janela, do tamanho de Resolução de saída

f10-knob-windowed-size = Resolução da janela
f10-knob-windowed-size-about = Tamanho da janela

f10-knob-pause-on-focus-loss = Pausa em segundo plano
f10-knob-pause-on-focus-loss-about = Pausa quando outra janela está na frente

f10-knob-card-name = Nome da placa de vídeo
f10-knob-card-name-about = O nome do console nas predefinições do jogo
f10-knob-card-name-state = Nenhum efeito encontrado: um nome que o jogo só copia

f10-knob-ai-behaviour = Comportamento da IA
f10-knob-ai-behaviour-about = Comportamento dos personagens

f10-knob-ai-components = Componentes da IA
f10-knob-ai-components-about = Partes da mente dos personagens

f10-knob-ai-motion = Movimento da IA
f10-knob-ai-motion-about = Movimento dos personagens

f10-knob-ai-time-slices = Frequência da IA
f10-knob-ai-time-slices-about = Passo em que os novos personagens pensam: de 0,1 em Baixo a 0,04

f10-knob-audio-voices = Orçamento de vozes
f10-knob-audio-voices-about = Sons tocados ao mesmo tempo

f10-knob-audio-ambisonics = Orçamento de ambiente surround
f10-knob-audio-ambisonics-about = Sons de ambiente surround ao mesmo tempo

f10-knob-audio-groups = Grupos de ambientes sonoros
f10-knob-audio-groups-about = Grupos de sons que compartilham um ambiente

f10-knob-audio-metrics = Detalhe do ambiente sonoro
f10-knob-audio-metrics-about = Medição dos arredores para o eco

f10-knob-audio-slow-updates = Menos atualizações de som
f10-knob-audio-slow-updates-about = Atualiza os sons com menos frequência

f10-knob-people-density = Densidade de pessoas
f10-knob-people-density-about = Pessoas nas ruas

f10-knob-traffic-density = Densidade do trânsito
f10-knob-traffic-density-about = Veículos nas ruas

f10-knob-physics = Física
f10-knob-physics-about = Baixo é uma física mais barata; os outros níveis são iguais
f10-knob-physics-risk = Experimental; Baixo pode mudar como as coisas se movem

f10-knob-anisotropic-filtering = Filtro anisotrópico
f10-knob-anisotropic-filtering-about = Nitidez das texturas vistas em ângulo

f10-knob-desired-fps = Quadros por segundo desejados
f10-knob-desired-fps-about = Os quadros por segundo que o jogo deve buscar

f10-knob-overall-quality = Qualidade geral
f10-knob-overall-quality-about = Um só controle para todos os gráficos

f10-knob-fsr-sharpening = Nitidez do FSR
f10-knob-fsr-sharpening-about = Nitidez depois do FSR do jogo

f10-knob-fur = Pelagem
f10-knob-fur-about = Qualidade da pelagem; o jogo só testa Alto

f10-knob-people-textures = Texturas das pessoas
f10-knob-people-textures-about = Tamanho máximo das texturas das pessoas

f10-knob-people-prop-textures = Texturas dos itens das pessoas
f10-knob-people-prop-textures-about = Tamanho máximo das texturas do que as pessoas vestem e carregam

f10-knob-rt-moving-things = Sombras RT em movimento
f10-knob-rt-moving-things-about = Coisas em movimento nas sombras RT de lâmpadas; o RT continua ligado

f10-knob-scene-scale = Escala da cena
f10-knob-scene-scale-about = Os dois lados da cena vezes este valor; menos é mais rápido
f10-knob-scene-scale-risk = Experimental; só com Upscaler desativado, escala por cima

f10-knob-long-shadows = Sombras longas
f10-knob-long-shadows-about = Sombras que chegam mais longe

f10-knob-sharpening-strength = Força da nitidez
f10-knob-sharpening-strength-about = O quão forte é a nitidez

f10-knob-map-smoothing = Suavização das bordas do mapa
f10-knob-map-smoothing-about = Suavização de bordas (MSAA) do mapa

f10-knob-graphics-card = Placa de vídeo
f10-knob-graphics-card-about = A placa com que o jogo desenha

f10-knob-monitor = Monitor
f10-knob-monitor-about = O monitor em que o jogo aparece

# VINT, 2026-12-30. Pipeline jobs and distinct resident pipelines.
hud-pipelines = Preparando pipelines
hud-known-pipelines = Pipelines conhecidos
hud-menu-waits = Os controles voltam ao terminar.
hud-key-skip = Backspace
hud-hold-to-skip = segure para pular
hud-loading = Carregando
hud-recording = Gravando quadros
hud-saved = Registro de quadros salvo
hud-not-saved = Registro de quadros não gravado: o log diz por quê
