# Sniper

Windows 向けの軽量スクリーンキャプチャ＆注釈ツールです。
画面の範囲を切り取り、手書き・枠線・矢印・モザイクを付けて、PNG 保存やクリップボードコピーができます。
画面の範囲を MP4 で録画することもできます（音声なし）。

- 単一 exe（約 470 KB）、ランタイム不要。ダウンロードした exe を起動すると自分をインストールし（管理者権限不要）、スタートメニューと「設定 > アプリ」に登録されます。タスクバーにピン留めして Snipping Tool のように使えます
- 常駐時のメモリは約 3 MB（ワーキングセット）。エディタを閉じると描画リソースをすべて解放します
- 依存は Windows 標準 API（Win32 / Direct2D / DirectWrite / WIC）のみ
- Snipping Tool 風のウィンドウ 1 つに新規キャプチャ / 録画 / 遅延と注釈エディタをまとめ、トレイ常駐とグローバルホットキーも
- 直近 5 件のキャプチャを保持して、さかのぼってコピー・再編集
- 範囲を指定した画面録画（H.264 MP4、OS 内蔵エンコーダ使用、追加ソフト不要）

## インストール

1. [Releases](https://github.com/YoshikiKimpara-tech/sniper/releases) から `sniper.exe` をダウンロードして起動します
2. 「Sniper をこの PC にインストールしますか？」で「はい」を選びます。`%LOCALAPPDATA%\Programs\Sniper` にコピーされ、スタートメニューの「Sniper」と Windows の「設定 > アプリ」に登録されて、インストールされた方が起動します。サインイン時にトレイへ常駐するスタートアップ登録も行います
3. ダウンロードした exe は削除して構いません。タスクバーのアイコンを右クリック →「タスクバーにピン留めする」で Snipping Tool のように使えます

新しいバージョンに更新するときも同じです。ダウンロードした exe を起動して「はい」を選ぶと、常駐中の Sniper を終了して置き換えます。
アンインストールは「設定 > アプリ > インストールされているアプリ」の Sniper から（設定ファイルは残ります）。
サインイン時の常駐が不要なら、トレイメニューの「Windows 起動時に開始」をオフにします（更新時はこの設定を引き継ぎます）。

インストールせずに使いたい場合は「いいえ」を選びます（次回からは聞きません。`sniper.exe --portable` でも同じ）。


> **スマート アプリ コントロールについて**: この exe にはコード署名がないため、Windows 11 のスマート アプリ コントロールがオンの PC では起動がブロックされます。これはアプリ側で回避できない仕様です（署名のないアプリは一律にブロックされます）。使うには「Windows セキュリティ > アプリとブラウザー コントロール > スマート アプリ コントロール」をオフにする必要があります。一度オフにすると Windows を再インストールするまでオンに戻せないので、ご判断ください。

## 使い方

起動するとウィンドウが開きます。「新規キャプチャ」「録画を開始」ボタンで始められ、撮ったものは同じウィンドウで注釈を付けて保存できます。閉じてもトレイに残るのでホットキーはそのまま使えます。もう一度開くにはタスクバー（ピン留め可）や Start メニューから起動し直すか、トレイアイコンを左クリックします。

| 操作 | 方法 |
|------|------|
| ウィンドウを開く | タスクバーのアイコン / トレイアイコン左クリック / トレイメニューの「ウィンドウを表示」 |
| タスクバーにピン留め | 起動中にタスクバーのアイコンを右クリック →「タスクバーにピン留めする」 |
| キャプチャ開始 | ウィンドウの「新規キャプチャ」/ `Ctrl+Alt+P`（設定で変更可）/ トレイメニュー |
| 遅延キャプチャ | ウィンドウの「遅延」から 3 秒 / 5 秒 / 10 秒後のキャプチャを選択。トレイメニューの「3 秒後」「5 秒後」でも。待機中は画面右下に目覚まし時計のカウントダウンが出ます |
| 範囲選択 | ドラッグ。`Esc` または右クリックでキャンセル |
| 履歴 | エディタ下部のサムネイルをクリックで切り替え。トレイメニューの「履歴」から直接コピー |
| 画面録画 | ウィンドウの「録画」/ `Ctrl+Alt+R`（設定で変更可）/ トレイメニューの「画面を録画」→ ドラッグで範囲選択 |
| 録画の停止 | 範囲の上に出るバーの「停止」ボタン、ウィンドウの「停止」、もう一度 `Ctrl+Alt+R`、またはトレイメニューの「録画を停止」。停止後に保存ダイアログが開きます |

### エディタのショートカット

| キー | 機能 |
|------|------|
| `P` / `H` / `E` / `R` / `O` / `A` / `M` | ペン / 蛍光ペン / 消しゴム / 矩形 / 楕円 / 矢印 / モザイク |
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
sniper.exe              ウィンドウを開いてトレイに常駐
sniper.exe --tray       ウィンドウを開かずトレイに常駐（スタートアップ登録向け）
sniper.exe --capture    起動と同時にキャプチャ
sniper.exe --delay 5    5 秒後にキャプチャ
sniper.exe --install    確認なしでインストール（更新）して、インストールされた方を起動
sniper.exe --uninstall  アンインストール（「設定 > アプリ」が呼ぶのもこれ）
sniper.exe --portable   インストールを提案せずにこの場所から実行
```

既に起動している場合、2 回目の起動は常駐中のインスタンスに転送されます（引数なしならウィンドウを表示、`--capture` などならキャプチャ）。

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
show_window = 1       # 起動時にウィンドウを開く（0 = トレイのみ）
install_prompt = 1    # インストール先以外から起動したときにインストールを提案（0 = しない）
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
sniper.exe --instance test                 # 常駐中の Sniper と並行して起動（別クラス名・ホットキーなし。UI テスト用）
```

## 構成

```
build.rs        アイコンとバージョン情報の埋め込み（winresource）
assets/sniper.ico  アプリアイコン
src/
  main.rs       エントリ、CLI、単一インスタンス
  app.rs        トレイ常駐、ホットキー、遅延タイマ、履歴、録画の進行
  install.rs    自己インストール / アンインストール（%LOCALAPPDATA%\Programs、スタートメニュー、アプリ一覧、スタートアップ）
  capture.rs    BitBlt による全画面キャプチャ
  overlay.rs    範囲選択オーバーレイ（キャプチャ / 録画の範囲）
  record.rs     画面録画（GDI 取り込みスレッド、赤枠、停止バー）
  video.rs      Media Foundation による MP4 書き出し
  editor.rs     メインウィンドウ（新規キャプチャ / 録画 / 遅延、注釈ツールバー、キャンバス、履歴帯）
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
Select a region of the screen, draw on it (pen, highlighter, rectangle, ellipse, arrow, mosaic, stroke eraser),
then save as PNG or copy to the clipboard. One Snipping-Tool-like window (pin it to the taskbar) starts
captures and recordings and edits the result; the app also lives in the tray with global hotkeys (`Ctrl+Alt+P` by default),
delayed captures and keeps the last five captures for re-use.
It can also record a screen region to an H.264 MP4 (`Ctrl+Alt+R`, no audio) using the encoder built into Windows.

Single ~470 KB executable, no runtime. Run the downloaded exe and it offers to install itself
per user (no admin rights): Start menu entry, Settings > Apps entry, starts with Windows (can be
turned off from the tray menu). The exe is not code-signed, so Smart App Control blocks it. Built with Rust and the Win32 / Direct2D APIs only.

```
cargo build --release
```
