# Sniper

Windows 向けの軽量スクリーンキャプチャ＆注釈ツールです。
画面の範囲を切り取り、手書き・枠線・矢印・モザイクを付けて、PNG 保存やクリップボードコピーができます。
画面の範囲を MP4 で録画することもできます（音声なし）。

- 単一 exe（約 250 KB）、ランタイム不要、インストール不要
- 常駐時のメモリは約 3 MB（ワーキングセット）。エディタを閉じると描画リソースをすべて解放します
- 依存は Windows 標準 API（Win32 / Direct2D / DirectWrite / WIC）のみ
- トレイ常駐、グローバルホットキー、遅延キャプチャ（3 秒 / 5 秒）
- 直近 5 件のキャプチャを保持して、さかのぼってコピー・再編集
- 範囲を指定した画面録画（H.264 MP4、OS 内蔵エンコーダ使用、追加ソフト不要）

## 使い方

| 操作 | 方法 |
|------|------|
| キャプチャ開始 | `Ctrl+Alt+P`（設定で変更可）/ トレイアイコン左クリック / トレイメニュー |
| 遅延キャプチャ | トレイメニューの「3 秒後」「5 秒後」、またはエディタの「遅延」ボタン（時計アイコン）。待機中は画面右下に目覚まし時計のカウントダウンが出ます |
| 範囲選択 | ドラッグ。`Esc` または右クリックでキャンセル |
| 履歴 | エディタ下部のサムネイルをクリックで切り替え。トレイメニューの「履歴」から直接コピー |
| 画面録画 | `Ctrl+Alt+R`（設定で変更可）またはトレイメニューの「画面を録画」→ ドラッグで範囲選択 |
| 録画の停止 | 範囲の上に出るバーの「停止」ボタン、もう一度 `Ctrl+Alt+R`、またはトレイメニューの「録画を停止」。停止後に保存ダイアログが開きます |

### エディタのショートカット

| キー | 機能 |
|------|------|
| `P` / `E` / `R` / `O` / `A` / `M` | ペン / 消しゴム / 矩形 / 楕円 / 矢印 / モザイク |
| `1` 〜 `6` | 色の選択 |
| `Ctrl+Z` / `Ctrl+Y` | 元に戻す / やり直す |
| `Ctrl+C` | クリップボードにコピー |
| `Ctrl+S` | PNG として保存 |
| `Ctrl+N` | 新しいキャプチャ |
| `Esc` | エディタを閉じる（トレイに常駐したまま） |

消しゴムはストローク単位です。なぞって触れた線・図形・モザイクをまとめて削除します。
モザイクは矩形と同じようにドラッグで範囲を囲むと、その内側がモザイク化されます。ブロックの大きさは画像サイズから自動で決まります（設定の `mosaic_block` で固定もできます）。
ペン選択中はカーソルがペン型（先端が選択色）になります。

### 画面録画

選んだ範囲を 30 fps（設定で変更可）の MP4 に記録します。録画中は範囲の周りに赤い枠、上に経過時間と停止ボタンのバーが出ますが、どちらも動画には写りません。マウスカーソルは既定で動画に含まれます。停止すると保存ダイアログが開き、キャンセルすると録画は破棄されます。安全のため既定では 10 分で自動停止します。

### コマンドライン

```
sniper.exe              トレイに常駐
sniper.exe --capture    起動と同時にキャプチャ
sniper.exe --delay 5    5 秒後にキャプチャ
```

既に起動している場合は、2 回目の起動が常駐中のインスタンスにキャプチャ要求を転送します。

## 設定

`%APPDATA%\Sniper\settings.ini` に保存されます（初回起動時に作成）。トレイメニューの「設定ファイルを開く」から開けます。

```ini
hotkey = Ctrl+Alt+P   # 例: Ctrl+Shift+S, F9, PrintScreen
default_delay = 0     # ホットキー押下時の遅延秒数
save_dir =            # 保存ダイアログの初期フォルダ（空 = ピクチャ）
history_size = 5      # 保持する履歴の件数
mosaic_block = 0      # モザイクのブロックサイズ px（0 = 自動）
record_hotkey = Ctrl+Alt+R   # 録画の開始 / 停止
record_fps = 30       # 録画のフレームレート（5〜60）
record_max_sec = 600  # 自動停止までの秒数
record_cursor = 1     # マウスカーソルを動画に含める（1 / 0）
```

設定の変更は再起動後に反映されます。

## ビルド

Rust（stable）と Visual Studio Build Tools（MSVC リンカ、Windows SDK の rc.exe）が必要です。

```
git clone https://github.com/YoshikiKimpara-tech/sniper.git
cd sniper
cargo build --release
```

`target\x86_64-pc-windows-msvc\release\sniper.exe` が生成されます。

```
cargo test                          # 単体テスト
cargo clippy                        # 静的解析
.\scripts\smoke.ps1 -Exe <exe> -Out <dir>   # UI スモークテスト（スクリーンショット出力）
sniper.exe --make-icon assets\sniper.ico   # アプリアイコン（ハサミ）を再生成。build.rs が exe に埋め込む
```

## 構成

```
build.rs        アイコンとバージョン情報の埋め込み（winresource）
assets/sniper.ico  アプリアイコン
src/
  main.rs       エントリ、CLI、単一インスタンス
  app.rs        トレイ常駐、ホットキー、遅延タイマ、履歴
  capture.rs    BitBlt による全画面キャプチャ
  overlay.rs    範囲選択オーバーレイ（キャプチャ / 録画の範囲）
  record.rs     画面録画（GDI 取り込みスレッド、赤枠、停止バー）
  video.rs      Media Foundation による MP4 書き出し
  editor.rs     注釈エディタ（ツールバー / キャンバス / 履歴帯）
  doc.rs        注釈モデル、ヒットテスト、Undo/Redo
  render.rs     Direct2D 描画と書き出し用の合成
  image.rs      画像処理、PNG エンコード/デコード、クリップボード
  gfx.rs        Direct2D / DirectWrite / WIC ヘルパー
  icon.rs       アプリアイコン（ハサミ）の描画と .ico 生成
  countdown.rs  遅延キャプチャのカウントダウン表示
  dialog.rs     保存ダイアログ
  settings.rs   設定ファイル
  win.rs        Win32 ウィンドウ基盤
```

## ライセンス

MIT

---

## English

Sniper is a lightweight screen capture and annotation tool for Windows.
Select a region of the screen, draw on it (pen, rectangle, ellipse, arrow, mosaic, stroke eraser),
then save as PNG or copy to the clipboard. It lives in the tray, supports a global hotkey
(`Ctrl+Alt+P` by default), delayed captures (3 s / 5 s) and keeps the last five captures for re-use.
It can also record a screen region to an H.264 MP4 (`Ctrl+Alt+R`, no audio) using the encoder built into Windows.

Single ~250 KB executable, no runtime, no installer. Built with Rust and the Win32 / Direct2D APIs only.

```
cargo build --release
```
