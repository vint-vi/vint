### EngineHook: Русский (ru). The source of every text is en.ftl; docs/translating.md says how
### this file is written, checked and tried. Not checked by a native speaker yet.

## Words used in many places

common-on = Вкл.
common-off = Выкл.
common-default = По умолчанию
common-custom = Своё

## The interface language (this setting)

f10-interface-language = Язык меню
f10-interface-language-about = Язык этого меню

## F10: head, pages and the keys at the bottom

f10-tab-graphics = Графика
f10-tab-advanced = Расширенные
f10-tab-display = Экран
f10-tab-overlay = Оверлей
f10-tab-game = Игра
f10-close = Закрыть
f10-warning = Экспериментально: эти настройки могут обрушить игру, испортить картинку или замедлить её. Меняйте по одной.
f10-note-game = Эти настройки важнее того, что помнит сохранение

f10-key-up-down = Вверх Вниз
f10-key-left-right = Влево Вправо
f10-key-del = Del
f10-key-tab = Tab
f10-key-shift-up-down = Shift + Вверх Вниз
f10-key-esc = Esc
f10-does-choose = выбрать
f10-does-change = изменить
f10-does-default = по умолчанию
f10-does-next-page = след. страница
f10-does-next-group = след. группа
f10-does-close = закрыть
f10-pad-dpad = Крестовина
f10-pad-a = A, Крест
f10-pad-x = X, Квадрат
f10-pad-shoulders = LB RB, L1 R1
f10-pad-triggers = LT RT, L2 R2
f10-pad-b = B, Круг
f10-does-choose-change = выбрать, изменить
f10-does-press = нажать
f10-does-page = страница
f10-does-group = группа
f10-saved-on-closing = Сохраняется при закрытии

## F10: what a row shows

f10-mark-now = Сразу
f10-mark-pause = Короткая пауза
f10-mark-next-start = След. запуск
f10-mark-not-used = Не используется
f10-mark-locked = Заблокировано
f10-mark-no-effect = Нет эффекта
f10-mark-not-available = Недоступно
f10-mark-part-pause = Частично после короткой паузы
f10-mark-part-next-start = Частично при следующем запуске
f10-reset = Сброс
f10-show = Показать
f10-hide = Скрыть
f10-default-is = По умолчанию: { $value }
f10-now-is = Сейчас: { $value }
f10-go-to = Перейти к: { $setting }
f10-risk-is = Риск: { $risk }
f10-in-game-code = В коде игры: { $section }
f10-section-video = Видео
f10-section-graphics = Графика
f10-section-advanced-graphics = Расширенная графика
f10-value-another = другое значение
f10-value-not-read = ещё не прочитано
f10-value-with-note = { $value } ({ $note })
f10-note-default = по умолчанию
f10-note-beyond = за пределами
f10-note-none = нет

f10-applies-now = Применяется сразу
f10-applies-part-pause = Применяется сразу, часть после короткой паузы
f10-applies-part-next-start = Применяется сразу, часть при следующем запуске игры
f10-applies-pause = Применяется после короткой паузы: игра заново настраивает графику
f10-applies-next-start = Применяется при следующем запуске игры
f10-applies-not-used = Сохранено, но эта версия пока этого не использует

f10-only-with-fsr4 = Только с апскейлером FSR 4
f10-only-with-first-person = Только с включённым видом от первого лица
f10-no-shading-rate = У этой видеокарты нет variable rate shading
f10-no-fsr4 = FSR 4 недоступен на этой видеокарте
f10-own-refused = Ваш собственный апскейлер не запустился, смотрите лог

## F10: buttons that are no setting

f10-give-back = Сбросить все настройки графики
f10-give-back-about = Каждая настройка графики возвращается к значению по умолчанию, дополнительные тоже
f10-reset-advanced = Сбросить дополнительные настройки
f10-reset-advanced-about = Настройки этой страницы возвращаются к значениям по умолчанию
f10-unsupported = Не поддерживается игрой
f10-unsupported-about = То, что эта версия игры не читает, или то, что нельзя менять
f10-unsupported-count = Не поддерживается игрой ({ $count })
f10-unsupported-short = Не поддерживается
f10-press-again = Нажмите ещё раз, чтобы выполнить
f10-profile-note = Разрешение и предел кадров остаются как есть
f10-preset-note = Экспериментально: уровни этой страницы разом

## F10: the line at the bottom when something went wrong

f10-status-file-unused = { $file }: { $error } (используются значения по умолчанию)
f10-status-unknown-key = { $file }: строка { $line }: неизвестный ключ { $key } (сохранён, не используется)
f10-status-not-saved = не сохранено: { $error }
f10-status-not-applied = Не применено: { $why } ({ $name })
f10-status-graphics-refused = настройки графики не применены: { $name }
f10-status-hdr-changed = HDR экрана изменился: игра учтёт это при следующем запуске
f10-scaling = Рендер { $render } -> Вывод { $output } ({ $how })
f10-scaling-native = нативно
f10-scaling-by = { $name }, { $percent } %
f10-scaling-by-active = { $name }, { $percent } %; активен { $active }
f10-scaling-own = свой апскейлер

## F10: the headings of the graphics settings

f10-group-light = Свет
f10-group-shadows = Тени
f10-group-ray-tracing = Трассировка лучей
f10-group-reflections = Отражения
f10-group-water = Вода
f10-group-air = Туман и воздух
f10-group-world = Мир
f10-group-textures = Текстуры
f10-group-hair = Волосы и частицы
f10-group-camera = Эффекты камеры
f10-group-population = Население
f10-group-ai = ИИ
f10-group-physics = Физика
f10-group-audio = Звук
f10-group-gpu = Видеокарта
f10-group-system = Система
f10-group-screen-effects = Экранные эффекты

## F10: the port's own settings

f10-fps-cap = Предел кадров
f10-fps-cap-about = Максимум кадров в секунду; Авто следует за монитором
f10-fps-uncapped = Без предела
f10-present = Вывод кадров
f10-present-about = Без V-sync: наименьшая задержка; разрывы на мониторе без VRR
f10-present-without-vsync = Без V-sync (VRR)
f10-present-vsync = V-sync
f10-output = Выходное разрешение
f10-output-about = Размер картинки, которую вы видите; 5120 x 2880 требует апскейлера
f10-upscaler = Апскейлер
f10-upscaler-native = Выкл. (нативное)
f10-upscaler-native-about = Без апскейлинга, до 3840 x 2160: рендер в выходном разрешении
f10-upscaler-rockstar = Rockstar (игровой)
f10-upscaler-rockstar-about = Собственный TAA-апскейлер игры: сцена в 2/3, TAA до выходного размера
f10-upscaler-fsr4-about = AMD FSR 4 вместо TAA игры, в масштабе рендера
f10-upscaler-own = Ваш собственный апскейлер
f10-upscaler-own-about = Установленный вами апскейлер вместо TAA игры
f10-upscaler-own-model = Ваш апскейлер сам выбирает модель: оставьте Авто
f10-render-scale = Масштаб рендера
f10-render-scale-about = Доля выходного разрешения, которую рендерит FSR 4; меньше — быстрее
f10-scale-native = 100 % (нативное)
f10-scale-game = 67 % (как в игре)
f10-scale-100 = 100 %
f10-scale-77 = 77 % (Ультракачество)
f10-scale-67 = 67 % (Качество)
f10-scale-59 = 59 % (Баланс)
f10-scale-50 = 50 % (Производительность)
f10-fsr4-model = Модель FSR 4
f10-fsr4-model-about = Авто даёт AMD выбрать модель, подходящую видеокарте
f10-auto = Авто
f10-auto-amd = Авто (AMD)
f10-language = Язык
f10-language-about = Язык текстов и меню игры
f10-language-auto = Авто (Windows)
f10-subtitles = Субтитры
f10-subtitles-about = То, что говорят персонажи, текстом
f10-anti-lag-about = Только AMD: меньше задержка ввода, когда всё упирается в видеокарту
f10-first-person = Вид от первого лица
f10-first-person-about = Вкл.: переключается клавишей, B, если вы не выбрали другую
f10-first-person-fov = Поле зрения от первого лица
f10-first-person-fov-about = Насколько широко вы видите по сторонам пешком; прицелы не меняются
f10-fov-game = Как в игре
f10-fov-degrees = { $degrees }°
# VINT, 2026-12-30. Three F9 states with shared panel rows.
f10-perf-overlay = Оверлей производительности (F9)
f10-perf-overlay-about = F9 открывает компактную панель, добавляет подробности снизу, затем скрывает панель.
f10-perf-compact = Компактный
f10-perf-full = Расширенный
f10-text-size = Размер текста
f10-text-size-about = Размер текста в меню F10
f10-size-small = Мелкий
f10-size-medium = Средний
f10-size-large = Крупный
f10-preset = Все уровни качества
f10-preset-about = Экспериментально: уровни качества этой страницы разом
f10-profile = Профиль консоли
f10-profile-about = Графика как на этой консоли; разрешение и предел кадров остаются
f10-texture-detail = Детализация текстур
f10-texture-detail-about = Ниже: текстуры раньше размываются с расстоянием, меньше VRAM

f10-effect-depth-of-field = Глубина резкости
f10-effect-depth-of-field-about = Размытие того, что не в фокусе, в том числе в роликах
f10-effect-vignette = Виньетка
f10-effect-vignette-about = Тёмные углы всё время
f10-effect-dark-edges = Тёмные края экрана
f10-effect-dark-edges-about = Тёмный градиент вдоль краёв, помимо виньетки
f10-effect-heat-haze = Марево
f10-effect-heat-haze-about = Воздух, дрожащий над жаром; туман и свет остаются
f10-effect-aim-vignette = Виньетка при прицеливании
f10-effect-aim-vignette-about = Тёмные углы при прицеливании или быстром движении

## F10: values of the game's graphics settings

f10-level-low = Низкий
f10-level-medium = Средний
f10-level-high = Высокий
f10-level-ultra = Ультра
f10-value-reduced = Сниженный
f10-value-full = Полный
f10-value-half = Половина
f10-value-quarter = Четверть
f10-value-eighth = Восьмая
f10-value-normal = Обычный
f10-value-double = Двойной

# VINT, 2026-12-30. Pipeline jobs and distinct resident pipelines.
hud-pipelines = Подготовка конвейеров
hud-known-pipelines = Известные конвейеры
hud-menu-waits = Управление вернётся после подготовки.
hud-key-skip = Backspace
hud-hold-to-skip = удерживайте: пропуск
