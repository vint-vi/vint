### EngineHook: 한국어 (ko). The source of every text is en.ftl; docs/translating.md says how
### this file is written, checked and tried. Not checked by a native speaker yet.

## Words used in many places

common-on = 켜짐
common-off = 꺼짐
common-default = 기본값
common-custom = 사용자 지정

## The interface language (this setting)

f10-interface-language = 메뉴 언어
f10-interface-language-about = 이 메뉴의 언어

## F10: head, pages and the keys at the bottom

f10-tab-graphics = 그래픽
f10-tab-advanced = 고급
f10-tab-display = 디스플레이
f10-tab-overlay = 오버레이
f10-tab-game = 게임
f10-close = 닫기
f10-warning = 실험적: 이 설정들은 게임을 멈추게 하거나 화면을 깨뜨리거나 느리게 만들 수 있습니다. 한 번에 하나씩 바꾸세요.
f10-note-game = 이 설정들은 세이브에 저장된 값보다 우선합니다

f10-key-up-down = 위 아래
f10-key-left-right = 왼쪽 오른쪽
f10-key-del = Del
f10-key-tab = Tab
f10-key-shift-up-down = Shift + 위 아래
f10-key-esc = Esc
f10-does-choose = 선택
f10-does-change = 변경
f10-does-default = 기본값
f10-does-next-page = 다음 페이지
f10-does-next-group = 다음 그룹
f10-does-close = 닫기
f10-pad-dpad = 방향 패드
f10-pad-a = A, ×
f10-pad-x = X, □
f10-pad-shoulders = LB RB, L1 R1
f10-pad-triggers = LT RT, L2 R2
f10-pad-b = B, ○
f10-does-choose-change = 선택, 변경
f10-does-press = 누르기
f10-does-page = 페이지
f10-does-group = 그룹
f10-saved-on-closing = 닫을 때 저장됨

## F10: what a row shows

f10-mark-now = 즉시
f10-mark-pause = 잠깐 멈춤
f10-mark-next-start = 다음 실행 시
f10-mark-not-used = 아직 사용 안 함
f10-mark-locked = 잠김
f10-mark-no-effect = 효과 없음
f10-mark-not-available = 사용 불가
f10-mark-part-pause = 일부는 잠깐 멈춘 뒤
f10-mark-part-next-start = 일부는 다음 실행 시
f10-reset = 초기화
f10-show = 보기
f10-hide = 숨기기
f10-default-is = 기본값: { $value }
f10-now-is = 현재: { $value }
f10-go-to = { $setting }(으)로 이동
f10-risk-is = 위험: { $risk }
f10-in-game-code = 게임 코드 내 위치: { $section }
f10-section-video = 비디오
f10-section-graphics = 그래픽
f10-section-advanced-graphics = 고급 그래픽
f10-value-another = 다른 값
f10-value-not-read = 아직 읽지 않음
f10-value-with-note = { $value } ({ $note })
f10-note-default = 기본값
f10-note-beyond = 범위 밖
f10-note-none = 없음

f10-applies-now = 즉시 적용
f10-applies-part-pause = 즉시 적용, 일부는 잠깐 멈춘 뒤
f10-applies-part-next-start = 즉시 적용, 일부는 게임을 다음에 실행할 때
f10-applies-pause = 잠깐 멈춘 뒤 적용: 게임이 그래픽을 다시 설정합니다
f10-applies-next-start = 게임을 다음에 실행할 때 적용
f10-applies-not-used = 저장되었지만 이 버전에서는 아직 사용하지 않습니다

f10-only-with-fsr4 = FSR 4 업스케일러에서만
f10-only-with-first-person = 1인칭 시점이 켜져 있을 때만
f10-no-shading-rate = 이 그래픽 카드는 variable rate shading을 지원하지 않습니다
f10-no-fsr4 = 이 카드에서는 FSR 4를 사용할 수 없습니다
f10-own-refused = 직접 설치한 업스케일러가 시작되지 않았습니다. 로그를 확인하세요

## F10: buttons that are no setting

f10-give-back = 모든 그래픽 설정 초기화
f10-give-back-about = 고급 설정을 포함한 모든 그래픽 설정을 기본값으로 되돌립니다
f10-reset-advanced = 고급 설정 초기화
f10-reset-advanced-about = 이 페이지의 설정을 기본값으로 되돌립니다
f10-unsupported = 게임에서 지원하지 않음
f10-unsupported-about = 이 버전의 게임이 읽지 않는 것, 또는 바꾸면 안 되는 것
f10-unsupported-count = 게임에서 지원하지 않음 ({ $count })
f10-unsupported-short = 지원하지 않음
f10-press-again = 실행하려면 한 번 더 누르세요
f10-profile-note = 해상도와 프레임 제한은 그대로 유지됩니다
f10-preset-note = 실험적: 이 페이지의 레벨을 한꺼번에 설정

## F10: the line at the bottom when something went wrong

f10-status-file-unused = { $file }: { $error } (기본값 사용 중)
f10-status-unknown-key = { $file }: { $line }번째 줄: 알 수 없는 키 { $key } (유지됨, 사용 안 함)
f10-status-not-saved = 저장되지 않음: { $error }
f10-status-not-applied = 적용되지 않음: { $why } ({ $name })
f10-status-graphics-refused = 그래픽 설정이 적용되지 않음: { $name }
f10-status-hdr-changed = 화면의 HDR이 바뀌었습니다. 다음 시작부터 게임에 적용됩니다
f10-scaling = 렌더 { $render } -> 출력 { $output } ({ $how })
f10-scaling-native = 네이티브
f10-scaling-by = { $name }, { $percent } %
f10-scaling-by-active = { $name }, { $percent } %; 사용 중 { $active }
f10-scaling-own = 직접 넣은 업스케일러

## F10: the headings of the graphics settings

f10-group-light = 조명
f10-group-shadows = 그림자
f10-group-ray-tracing = 레이 트레이싱
f10-group-reflections = 반사
f10-group-water = 물
f10-group-air = 안개와 대기
f10-group-world = 월드
f10-group-textures = 텍스처
f10-group-hair = 머리카락과 파티클
f10-group-camera = 카메라 효과
f10-group-population = 인구
f10-group-ai = AI
f10-group-physics = 물리
f10-group-audio = 오디오
f10-group-gpu = 그래픽 카드
f10-group-system = 시스템
f10-group-screen-effects = 화면 효과

## F10: the port's own settings

f10-fps-cap = 프레임 제한
f10-fps-cap-about = 초당 최대 프레임 수. 자동은 모니터를 따릅니다
f10-fps-uncapped = 제한 없음
f10-present = 프레젠트
f10-present-about = V-sync 없음: 지연 최소. VRR이 없는 모니터에서는 테어링이 생깁니다
f10-present-without-vsync = V-sync 없음 (VRR)
f10-present-vsync = V-sync
f10-output = 출력 해상도
f10-output-about = 보이는 화면의 크기. 5120 x 2880은 업스케일러가 필요합니다
f10-upscaler = 업스케일러
f10-upscaler-native = 꺼짐 (네이티브)
f10-upscaler-native-about = 업스케일링 없음, 3840 x 2160까지: 출력 해상도로 렌더링합니다
f10-upscaler-rockstar = Rockstar (게임 자체)
f10-upscaler-rockstar-about = 게임 자체 TAA 업스케일러: 장면은 2/3, TAA로 출력 크기까지
f10-upscaler-fsr4-about = 게임의 TAA 대신 AMD FSR 4를 렌더 스케일로 사용
f10-upscaler-own = 직접 설치한 업스케일러
f10-upscaler-own-about = 게임의 TAA 대신 직접 설치한 업스케일러를 사용
f10-upscaler-own-model = 직접 설치한 업스케일러가 모델을 고릅니다: 자동으로 두세요
f10-render-scale = 렌더 스케일
f10-render-scale-about = FSR 4가 렌더링하는 출력 해상도의 비율. 낮을수록 빠릅니다
f10-scale-native = 100 % (네이티브)
f10-scale-game = 67 % (게임 자체)
f10-scale-100 = 100 %
f10-scale-77 = 77 % (울트라 품질)
f10-scale-67 = 67 % (품질)
f10-scale-59 = 59 % (균형)
f10-scale-50 = 50 % (성능)
f10-fsr4-model = FSR 4 모델
f10-fsr4-model-about = 자동은 그래픽 카드에 맞는 모델을 AMD가 고르게 합니다
f10-auto = 자동
f10-auto-amd = 자동 (AMD)
f10-language = 언어
f10-language-about = 게임의 텍스트와 메뉴 언어
f10-language-auto = 자동 (Windows)
f10-subtitles = 자막
f10-subtitles-about = 캐릭터의 대사를 텍스트로 표시
f10-anti-lag-about = AMD 전용: 그래픽 카드가 한계일 때 입력 지연을 줄입니다
f10-first-person = 1인칭 시점
f10-first-person-about = 켜짐: 키로 전환합니다. 다른 키를 고르지 않았다면 B
f10-first-person-fov = 1인칭 시야각
f10-first-person-fov-about = 걸을 때 좌우로 얼마나 보이는지. 조준경은 바뀌지 않습니다
f10-fov-game = 게임 자체
f10-fov-degrees = { $degrees }도
# VINT, 2026-12-30. Three F9 states with shared panel rows.
f10-perf-overlay = 성능 오버레이 (F9)
f10-perf-overlay-about = F9를 누르면 간략한 패널이 표시되고, 아래에 세부 정보가 추가된 뒤 패널이 숨겨집니다.
f10-perf-compact = 간략
f10-perf-full = 확장
f10-text-size = 글자 크기
f10-text-size-about = F10 메뉴의 글자 크기
f10-size-small = 작게
f10-size-medium = 보통
f10-size-large = 크게
f10-preset = 모든 품질 레벨
f10-preset-about = 실험적: 이 페이지의 품질 레벨을 한꺼번에 설정
f10-profile = 콘솔 프로필
f10-profile-about = 해당 콘솔과 같은 그래픽. 해상도와 프레임 제한은 유지됩니다
f10-texture-detail = 텍스처 세부 묘사
f10-texture-detail-about = 낮추면 텍스처가 더 가까운 거리부터 흐려지고 VRAM을 아낍니다

f10-effect-depth-of-field = 피사계 심도
f10-effect-depth-of-field-about = 초점이 맞지 않는 부분의 흐림. 컷신에도 적용
f10-effect-vignette = 비네트
f10-effect-vignette-about = 항상 모서리를 어둡게 합니다
f10-effect-dark-edges = 어두운 화면 가장자리
f10-effect-dark-edges-about = 비네트와는 별개로 가장자리를 따라 어두워지는 그라데이션
f10-effect-heat-haze = 아지랑이
f10-effect-heat-haze-about = 열기 위에서 일렁이는 공기. 안개와 빛은 그대로
f10-effect-aim-vignette = 조준 시 비네트
f10-effect-aim-vignette-about = 조준 중이거나 빠르게 움직일 때 모서리를 어둡게 합니다

## F10: values of the game's graphics settings

f10-level-low = 낮음
f10-level-medium = 보통
f10-level-high = 높음
f10-level-ultra = 울트라
f10-value-reduced = 낮춤
f10-value-full = 전체
f10-value-half = 절반
f10-value-quarter = 1/4
f10-value-eighth = 1/8
f10-value-normal = 보통
f10-value-double = 2배

# VINT, 2026-12-30. Pipeline jobs and distinct resident pipelines.
hud-pipelines = 파이프라인 준비 중
hud-known-pipelines = 알려진 파이프라인
hud-menu-waits = 준비가 끝나면 조작할 수 있습니다.
hud-key-skip = Backspace
hud-hold-to-skip = 길게 눌러 건너뛰기
