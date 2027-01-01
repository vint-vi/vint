### EngineHook: 日本語 (ja). The source of every text is en.ftl; docs/translating.md says how
### this file is written, checked and tried. Not checked by a native speaker yet.

## Words used in many places

common-on = オン
common-off = オフ
common-default = デフォルト
common-custom = カスタム

## The interface language (this setting)

f10-interface-language = メニューの言語
f10-interface-language-about = このメニューの言語

## F10: head, pages and the keys at the bottom

f10-tab-graphics = グラフィック
f10-tab-advanced = 詳細
f10-tab-display = ディスプレイ
f10-tab-overlay = オーバーレイ
f10-tab-game = ゲーム
f10-close = 閉じる
f10-warning = 実験的: これらの設定はゲームのクラッシュ、画面の乱れ、速度低下を招くことがあります。一度に一つずつ変更してください。
f10-note-game = これらの設定はセーブデータの記憶より優先されます

f10-key-up-down = 上 下
f10-key-left-right = 左 右
f10-key-del = Del
f10-key-tab = Tab
f10-key-shift-up-down = Shift + 上 下
f10-key-esc = Esc
f10-does-choose = 選択
f10-does-change = 変更
f10-does-default = デフォルト
f10-does-next-page = 次のページ
f10-does-next-group = 次のグループ
f10-does-close = 閉じる
f10-pad-dpad = 方向キー
f10-pad-a = A, ×
f10-pad-x = X, □
f10-pad-shoulders = LB RB, L1 R1
f10-pad-triggers = LT RT, L2 R2
f10-pad-b = B, ○
f10-does-choose-change = 選択、変更
f10-does-press = 決定
f10-does-page = ページ
f10-does-group = グループ
f10-saved-on-closing = 閉じるときに保存

## F10: what a row shows

f10-mark-now = すぐに
f10-mark-pause = 短い一時停止
f10-mark-next-start = 次回起動時
f10-mark-not-used = 未使用
f10-mark-locked = ロック中
f10-mark-no-effect = 効果なし
f10-mark-not-available = 利用不可
f10-mark-part-pause = 一部は短い一時停止の後
f10-mark-part-next-start = 一部は次回起動時
f10-reset = リセット
f10-show = 表示
f10-hide = 隠す
f10-default-is = デフォルト: { $value }
f10-now-is = 現在: { $value }
f10-go-to = { $setting } へ移動
f10-risk-is = リスク: { $risk }
f10-in-game-code = ゲームのコード内: { $section }
f10-section-video = ビデオ
f10-section-graphics = グラフィック
f10-section-advanced-graphics = 詳細グラフィック
f10-value-another = 別の値
f10-value-not-read = 未読み取り
f10-value-with-note = { $value }（{ $note }）
f10-note-default = デフォルト
f10-note-beyond = 範囲外
f10-note-none = なし

f10-applies-now = すぐに適用
f10-applies-part-pause = すぐに適用、一部は短い一時停止の後
f10-applies-part-next-start = すぐに適用、一部はゲームの次回起動時
f10-applies-pause = 短い一時停止の後に適用: ゲームがグラフィックを再設定します
f10-applies-next-start = ゲームの次回起動時に適用
f10-applies-not-used = 保存済みですが、このバージョンではまだ使われません

f10-only-with-fsr4 = FSR 4 アップスケーラー使用時のみ
f10-only-with-first-person = 一人称視点がオンのときのみ
f10-no-shading-rate = このグラフィックカードは variable rate shading に対応していません
f10-no-fsr4 = このカードでは FSR 4 を利用できません
f10-own-refused = 独自のアップスケーラーが起動しませんでした。ログを確認してください

## F10: buttons that are no setting

f10-give-back = すべてのグラフィック設定をリセット
f10-give-back-about = 詳細設定も含め、すべてのグラフィック設定をデフォルトに戻します
f10-reset-advanced = 詳細設定をリセット
f10-reset-advanced-about = このページの設定をデフォルトに戻します
f10-unsupported = ゲームが非対応
f10-unsupported-about = このバージョンのゲームが読み取らないもの、または変更してはならないもの
f10-unsupported-count = ゲームが非対応（{ $count }）
f10-unsupported-short = 非対応
f10-press-again = もう一度押すと実行
f10-profile-note = 解像度とフレーム上限はそのままです
f10-preset-note = 実験的: このページのレベルをまとめて設定

## F10: the line at the bottom when something went wrong

f10-status-file-unused = { $file }: { $error }（デフォルトを使用中）
f10-status-unknown-key = { $file }: { $line } 行目: 不明なキー { $key }（保持、未使用）
f10-status-not-saved = 保存されていません: { $error }
f10-status-not-applied = 適用されていません: { $why }（{ $name }）
f10-status-graphics-refused = グラフィック設定が適用されていません: { $name }
f10-status-hdr-changed = 画面の HDR が変わりました。次回の起動からゲームに反映されます
f10-scaling = 描画 { $render } -> 出力 { $output }（{ $how }）
f10-scaling-native = ネイティブ
f10-scaling-by = { $name }、{ $percent } %
f10-scaling-by-active = { $name }、{ $percent } %、使用中 { $active }
f10-scaling-own = 独自のアップスケーラー

## F10: the headings of the graphics settings

f10-group-light = ライト
f10-group-shadows = 影
f10-group-ray-tracing = レイトレーシング
f10-group-reflections = 反射
f10-group-water = 水
f10-group-air = 霧と大気
f10-group-world = ワールド
f10-group-textures = テクスチャ
f10-group-hair = 髪とパーティクル
f10-group-camera = カメラ効果
f10-group-population = 人口
f10-group-ai = AI
f10-group-physics = 物理
f10-group-audio = オーディオ
f10-group-gpu = グラフィックカード
f10-group-system = システム
f10-group-screen-effects = 画面効果

## F10: the port's own settings

f10-fps-cap = フレーム上限
f10-fps-cap-about = 1 秒あたりの最大フレーム数。自動はモニターに合わせます
f10-fps-uncapped = 上限なし
f10-present = プレゼント
f10-present-about = V-sync なしは遅延が最小。VRR 非対応モニターではティアリングが出ます
f10-present-without-vsync = V-sync なし (VRR)
f10-present-vsync = V-sync
f10-output = 出力解像度
f10-output-about = 表示される画像のサイズ。5120 x 2880 はアップスケーラーが必要です
f10-upscaler = アップスケーラー
f10-upscaler-native = オフ（ネイティブ）
f10-upscaler-native-about = アップスケーリングなし、3840 x 2160 まで: 出力解像度で描画します
f10-upscaler-rockstar = Rockstar（ゲーム標準）
f10-upscaler-rockstar-about = ゲーム標準の TAA アップスケーラー: シーンは 2/3、TAA で出力サイズへ
f10-upscaler-fsr4-about = ゲームの TAA の代わりに AMD FSR 4 を描画スケールで使用
f10-upscaler-own = 独自のアップスケーラー
f10-upscaler-own-about = インストールしたアップスケーラーをゲームの TAA の代わりに使用
f10-upscaler-own-model = 独自のアップスケーラーがモデルを選びます: 自動のままにしてください
f10-render-scale = 描画スケール
f10-render-scale-about = FSR 4 が描画する出力解像度の割合。低いほど高速です
f10-scale-native = 100 %（ネイティブ）
f10-scale-game = 67 %（ゲーム標準）
f10-scale-100 = 100 %
f10-scale-77 = 77 %（ウルトラクオリティ）
f10-scale-67 = 67 %（クオリティ）
f10-scale-59 = 59 %（バランス）
f10-scale-50 = 50 %（パフォーマンス）
f10-fsr4-model = FSR 4 モデル
f10-fsr4-model-about = 自動ではグラフィックカードに合うモデルを AMD が選びます
f10-auto = 自動
f10-auto-amd = 自動（AMD）
f10-language = 言語
f10-language-about = ゲームのテキストとメニューの言語
f10-language-auto = 自動（Windows）
f10-subtitles = 字幕
f10-subtitles-about = キャラクターのセリフをテキストで表示
f10-anti-lag-about = AMD のみ: グラフィックカードが限界のときの入力遅延を減らします
f10-first-person = 一人称視点
f10-first-person-about = オン: キーで切り替え。別のキーを選んでいなければ B
f10-first-person-fov = 一人称視点の視野角
f10-first-person-fov-about = 徒歩時に左右がどこまで見えるか。スコープは変わりません
f10-fov-game = ゲーム標準
f10-fov-degrees = { $degrees } 度
# VINT, 2026-12-30. Three F9 states with shared panel rows.
f10-perf-overlay = パフォーマンスオーバーレイ (F9)
f10-perf-overlay-about = F9 でコンパクト表示、下に詳細を追加した拡張表示、非表示の順に切り替えます。
f10-perf-compact = コンパクト
f10-perf-full = 拡張
f10-text-size = 文字サイズ
f10-text-size-about = F10 メニューの文字サイズ
f10-size-small = 小
f10-size-medium = 中
f10-size-large = 大
f10-preset = すべての品質レベル
f10-preset-about = 実験的: このページの品質レベルをまとめて設定
f10-profile = コンソールプロファイル
f10-profile-about = そのコンソールと同じグラフィック。解像度とフレーム上限はそのまま
f10-texture-detail = テクスチャの細かさ
f10-texture-detail-about = 下げると遠くのテクスチャが早めにぼやけ、VRAM を節約します

f10-effect-depth-of-field = 被写界深度
f10-effect-depth-of-field-about = ピントの外れた部分のぼかし。カットシーンにも適用
f10-effect-vignette = ビネット
f10-effect-vignette-about = 常に四隅を暗くします
f10-effect-dark-edges = 画面端の暗がり
f10-effect-dark-edges-about = ビネットとは別の、画面端に沿った暗いグラデーション
f10-effect-heat-haze = 陽炎
f10-effect-heat-haze-about = 熱でゆらめく空気。霧と光はそのまま
f10-effect-aim-vignette = エイム時のビネット
f10-effect-aim-vignette-about = エイム中や高速移動中に四隅を暗くします

## F10: values of the game's graphics settings

f10-level-low = 低
f10-level-medium = 中
f10-level-high = 高
f10-level-ultra = ウルトラ
f10-value-reduced = 軽減
f10-value-full = フル
f10-value-half = 1/2
f10-value-quarter = 1/4
f10-value-eighth = 1/8
f10-value-normal = 標準
f10-value-double = 2 倍

# VINT, 2026-12-30. Pipeline jobs and distinct resident pipelines.
hud-pipelines = パイプラインを準備中
hud-known-pipelines = 既知のパイプライン
hud-menu-waits = 準備が終わると操作できます。
hud-key-skip = Backspace
hud-hold-to-skip = 長押しでスキップ
