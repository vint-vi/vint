### EngineHook: 简体中文 (zh-cn). The source of every text is en.ftl; docs/translating.md says how
### this file is written, checked and tried. Not checked by a native speaker yet.

## Words used in many places

common-on = 开
common-off = 关
common-default = 默认
common-custom = 自定义

## The interface language (this setting)

f10-interface-language = 菜单语言
f10-interface-language-about = 此菜单的语言

## F10: head, pages and the keys at the bottom

f10-tab-graphics = 图形
f10-tab-advanced = 高级
f10-tab-display = 显示
f10-tab-overlay = 叠加层
f10-tab-game = 游戏
f10-close = 关闭
f10-warning = 实验性：这些设置可能导致游戏崩溃、画面异常或变慢。请一次只改一项。
f10-note-game = 这些设置优先于存档中记住的设置

f10-key-up-down = 上 下
f10-key-left-right = 左 右
f10-key-del = Del
f10-key-tab = Tab
f10-key-shift-up-down = Shift + 上 下
f10-key-esc = Esc
f10-does-choose = 选择
f10-does-change = 更改
f10-does-default = 默认
f10-does-next-page = 下一页
f10-does-next-group = 下一组
f10-does-close = 关闭
f10-pad-dpad = 方向键
f10-pad-a = A, ×
f10-pad-x = X, □
f10-pad-shoulders = LB RB, L1 R1
f10-pad-triggers = LT RT, L2 R2
f10-pad-b = B, ○
f10-does-choose-change = 选择、更改
f10-does-press = 按下
f10-does-page = 翻页
f10-does-group = 分组
f10-saved-on-closing = 关闭时保存

## F10: what a row shows

f10-mark-now = 立即
f10-mark-pause = 短暂停顿
f10-mark-next-start = 下次启动
f10-mark-not-used = 尚未使用
f10-mark-locked = 已锁定
f10-mark-no-effect = 无效果
f10-mark-not-available = 不可用
f10-mark-part-pause = 部分在短暂停顿后
f10-mark-part-next-start = 部分在下次启动时
f10-reset = 重置
f10-show = 显示
f10-hide = 隐藏
f10-default-is = 默认：{ $value }
f10-now-is = 当前：{ $value }
f10-go-to = 前往 { $setting }
f10-risk-is = 风险：{ $risk }
f10-in-game-code = 游戏代码中：{ $section }
f10-section-video = 视频
f10-section-graphics = 图形
f10-section-advanced-graphics = 高级图形
f10-value-another = 其他值
f10-value-not-read = 尚未读取
f10-value-with-note = { $value }（{ $note }）
f10-note-default = 默认
f10-note-beyond = 超出范围
f10-note-none = 无

f10-applies-now = 立即生效
f10-applies-part-pause = 立即生效，部分在短暂停顿后生效
f10-applies-part-next-start = 立即生效，部分在下次启动游戏时生效
f10-applies-pause = 短暂停顿后生效：游戏会重新设置图形
f10-applies-next-start = 下次启动游戏时生效
f10-applies-not-used = 已保存，但此版本尚未使用

f10-only-with-fsr4 = 仅限 FSR 4 超分辨率
f10-only-with-first-person = 仅在开启第一人称视角时
f10-no-shading-rate = 此显卡不支持 variable rate shading
f10-no-fsr4 = 此显卡无法使用 FSR 4
f10-own-refused = 你自己的超分辨率组件未能启动，请查看日志

## F10: buttons that are no setting

f10-give-back = 重置所有图形设置
f10-give-back-about = 所有图形设置恢复默认值，包括高级设置
f10-reset-advanced = 重置高级设置
f10-reset-advanced-about = 本页设置恢复默认值
f10-unsupported = 游戏不支持
f10-unsupported-about = 此版本游戏不读取的设置，或不得更改的设置
f10-unsupported-count = 游戏不支持（{ $count }）
f10-unsupported-short = 不支持
f10-press-again = 再按一次以执行
f10-profile-note = 分辨率和帧数上限保持不变
f10-preset-note = 实验性：本页各等级一并设置

## F10: the line at the bottom when something went wrong

f10-status-file-unused = { $file }：{ $error }（正在使用默认值）
f10-status-unknown-key = { $file }：第 { $line } 行：未知键 { $key }（已保留，未使用）
f10-status-not-saved = 未保存：{ $error }
f10-status-not-applied = 未应用：{ $why }（{ $name }）
f10-status-graphics-refused = 图形设置未应用：{ $name }
f10-status-hdr-changed = 屏幕的 HDR 已改变：游戏下次启动时生效
f10-scaling = 渲染 { $render } -> 输出 { $output }（{ $how }）
f10-scaling-native = 原生
f10-scaling-by = { $name }，{ $percent } %
f10-scaling-by-active = { $name }，{ $percent } %；当前 { $active }
f10-scaling-own = 自备的升采样器

## F10: the headings of the graphics settings

f10-group-light = 光照
f10-group-shadows = 阴影
f10-group-ray-tracing = 光线追踪
f10-group-reflections = 反射
f10-group-water = 水
f10-group-air = 雾与大气
f10-group-world = 世界
f10-group-textures = 纹理
f10-group-hair = 毛发与粒子
f10-group-camera = 镜头效果
f10-group-population = 人口
f10-group-ai = AI
f10-group-physics = 物理
f10-group-audio = 音频
f10-group-gpu = 显卡
f10-group-system = 系统
f10-group-screen-effects = 屏幕效果

## F10: the port's own settings

f10-fps-cap = 帧数上限
f10-fps-cap-about = 每秒最多帧数；自动跟随显示器
f10-fps-uncapped = 不限制
f10-present = 呈现
f10-present-about = 无 V-sync：延迟最低；没有 VRR 的显示器上画面会撕裂
f10-present-without-vsync = 无 V-sync (VRR)
f10-present-vsync = V-sync
f10-output = 输出分辨率
f10-output-about = 你看到的画面大小；5120 x 2880 需要超分辨率
f10-upscaler = 超分辨率
f10-upscaler-native = 关（原生）
f10-upscaler-native-about = 不使用超分辨率，最高 3840 x 2160：按输出分辨率渲染
f10-upscaler-rockstar = Rockstar（游戏自带）
f10-upscaler-rockstar-about = 游戏自带的 TAA 超分辨率：场景为 2/3，由 TAA 放大到输出
f10-upscaler-fsr4-about = 用 AMD FSR 4 取代游戏的 TAA，按渲染比例工作
f10-upscaler-own = 你自己的超分辨率组件
f10-upscaler-own-about = 用你安装的超分辨率组件取代游戏的 TAA
f10-upscaler-own-model = 你自己的超分辨率组件会自行选择模型：请保持自动
f10-render-scale = 渲染比例
f10-render-scale-about = FSR 4 渲染的输出分辨率比例；越低越快
f10-scale-native = 100 %（原生）
f10-scale-game = 67 %（游戏自带）
f10-scale-100 = 100 %
f10-scale-77 = 77 %（超高质量）
f10-scale-67 = 67 %（质量）
f10-scale-59 = 59 %（平衡）
f10-scale-50 = 50 %（性能）
f10-fsr4-model = FSR 4 模型
f10-fsr4-model-about = 自动由 AMD 选择适合显卡的模型
f10-auto = 自动
f10-auto-amd = 自动（AMD）
f10-language = 语言
f10-language-about = 游戏文本和菜单的语言
f10-language-auto = 自动（Windows）
f10-subtitles = 字幕
f10-subtitles-about = 以文字显示角色说的话
f10-anti-lag-about = 仅限 AMD：显卡成为瓶颈时降低输入延迟
f10-first-person = 第一人称视角
f10-first-person-about = 开：用按键切换，未另选按键时为 B
f10-first-person-fov = 第一人称视野
f10-first-person-fov-about = 步行时左右能看到多宽；瞄准镜不变
f10-fov-game = 游戏自带
f10-fov-degrees = { $degrees } 度
# VINT, 2026-12-30. Three F9 states with shared panel rows.
f10-perf-overlay = 性能叠加层 (F9)
f10-perf-overlay-about = 按 F9 显示简洁面板，再按一次在下方展开详细信息，再次按下可隐藏面板。
f10-perf-compact = 简洁
f10-perf-full = 展开
f10-text-size = 文字大小
f10-text-size-about = F10 菜单的文字大小
f10-size-small = 小
f10-size-medium = 中
f10-size-large = 大
f10-preset = 所有质量等级
f10-preset-about = 实验性：本页各质量等级一并设置
f10-profile = 主机配置
f10-profile-about = 与该主机相同的图形；分辨率和帧数上限保持不变
f10-texture-detail = 纹理细节
f10-texture-detail-about = 调低后，纹理会在更近的距离开始变模糊，并节省 VRAM

f10-effect-depth-of-field = 景深
f10-effect-depth-of-field-about = 虚化焦外的景物，过场动画中也生效
f10-effect-vignette = 暗角
f10-effect-vignette-about = 四角始终较暗
f10-effect-dark-edges = 屏幕边缘变暗
f10-effect-dark-edges-about = 沿边缘的暗色渐变，独立于暗角
f10-effect-heat-haze = 热浪扭曲
f10-effect-heat-haze-about = 热源上方晃动的空气；雾和光保留
f10-effect-aim-vignette = 瞄准暗角
f10-effect-aim-vignette-about = 瞄准或高速移动时四角变暗

## F10: values of the game's graphics settings

f10-level-low = 低
f10-level-medium = 中
f10-level-high = 高
f10-level-ultra = 超高
f10-value-reduced = 降低
f10-value-full = 全尺寸
f10-value-half = 一半
f10-value-quarter = 四分之一
f10-value-eighth = 八分之一
f10-value-normal = 正常
f10-value-double = 两倍

# VINT, 2026-12-30. Pipeline jobs and distinct resident pipelines.
hud-pipelines = 正在准备管线
hud-known-pipelines = 已知管线数
hud-menu-waits = 准备完成后即可继续操作。
hud-key-skip = Backspace
hud-hold-to-skip = 长按跳过
