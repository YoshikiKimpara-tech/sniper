# Sniper 開発計画

Windows 向けの軽量スクリーンキャプチャ＆注釈ツール。
Snipping Tool のように画面の範囲を切り取り、手書きメモ・モザイク・枠線を付けて PNG 保存／クリップボードコピーできる。

## 1. 要件

### 必須機能
| # | 機能 | 備考 |
|---|------|------|
| 1 | 範囲選択キャプチャ | 全画面を一瞬で凍結 → ドラッグで矩形選択。マルチモニタ・高 DPI 対応 |
| 2 | 手書きペン | 色・太さ選択。ストロークはベクタ（点列）として保持 |
| 3 | 消しゴム | ストローク単位で消す（なぞって触れたストローク／図形／モザイクセルを削除） |
| 4 | 枠線オブジェクト | 矩形（赤枠など）。将来: 楕円・矢印 |
| 5 | モザイク | ブラシでなぞった領域をブロック単位でピクセル化 |
| 6 | PNG 保存 | 保存ダイアログ、既定ファイル名は `Sniper_YYYYMMDD_HHMMSS.png` |
| 7 | クリップボードコピー | CF_DIB と PNG 形式の両方を載せる（Office/ブラウザ/Slack など互換） |
| 8 | 遅延キャプチャ | 0 / 3 / 5 秒。トレイメニュー・CLI 引数から指定 |
| 9 | Undo / Redo | 注釈操作すべて |
| 10 | キャプチャ履歴 | 直近 5 件を保持。エディタ下部のサムネイル帯とトレイメニューから選んで再コピー／再編集 |
| 11 | 画面録画 | 範囲を選んで MP4（H.264、音声なし）に記録。任意のタイミングで停止、停止後に保存ダイアログ |
| 12 | メインウィンドウ | Snipping Tool 風にエディタ 1 つへ集約。タスクバーにピン留めでき、ツールバー左端と空のキャンバスの大きなボタンで新規キャプチャ / 録画 / 遅延を操作。閉じるとトレイに残る |

### 非機能要件（最重要: 軽量）
- 単一 exe、ランタイム不要、インストール不要
- exe サイズ 2 MB 未満、トレイ常駐時メモリ 10 MB 未満
- ホットキー押下 → 選択オーバーレイ表示まで 100 ms 未満（4K×2 枚想定）
- 外部依存は Windows 標準 API のみ（GPU 専用機能に依存しない）

## 2. 技術スタック

**採用: Rust + `windows` クレート（Win32 / Direct2D / DirectWrite / WIC）**

| 候補 | exe | メモリ | 起動 | 開発コスト | 判定 |
|------|-----|--------|------|-----------|------|
| Rust + Win32/Direct2D | ~1.5 MB | ~10–20 MB | 即時 | 高 | **採用** |
| C# .NET 10 WinForms | 0.3 MB + ランタイム要 / 自己完結 70 MB | ~50 MB | 200–400 ms | 低 | 軽量要件に不利 |
| C# .NET Framework 4.8 | 0.3 MB | ~30 MB | ~300 ms | 低 | OS 同梱で軽いが古い技術 |
| Rust + egui / Tauri など | 10 MB+ | 50 MB+ | 遅め | 中 | 不採用 |

採用理由:
- 軽量性で圧倒的。ランタイム不要なので GitHub 配布が exe 1 個で済む
- この PC に Rust toolchain と VS Build Tools（link.exe）が既に揃っており、.NET SDK は未導入
- Direct2D は Windows 7 以降標準。GPU がなくても WARP でソフトウェア描画にフォールバック

ターゲットは `x86_64-pc-windows-msvc` を `rust-toolchain.toml` で固定（現在の既定は gnu だが msvc の方が小さく標準的）。

依存クレート（ランタイム）: `windows` のみ。
ビルド時のみ: `winresource`（アイコン・マニフェスト埋め込み）。
設定ファイルは依存を増やさず、数行の手書きパーサで INI 風に読む。

## 3. アーキテクチャ

```
sniper/
├─ Cargo.toml / rust-toolchain.toml / build.rs
├─ assets/            アイコン、app.manifest（PerMonitorV2 DPI）
├─ src/
│  ├─ main.rs         エントリ、CLI 引数、単一インスタンス(Mutex)
│  ├─ app.rs          トレイ常駐・メッセージ専用ウィンドウ・ホットキー・遅延タイマ
│  ├─ capture/
│  │  ├─ screen.rs    仮想スクリーン矩形取得、BitBlt で全画面取得
│  │  └─ overlay.rs   選択オーバーレイ（暗転、矩形、サイズ表示、Esc キャンセル）
│  ├─ editor/
│  │  ├─ window.rs    エディタウィンドウ、メニュー/ショートカット
│  │  ├─ toolbar.rs   自前描画ツールバー（ツール、色、太さ、Undo/Redo、保存、コピー）
│  │  ├─ canvas.rs    キャンバス描画・入力ハンドリング・ズーム/フィット
│  │  ├─ document.rs  Annotation 列、Undo/Redo スタック
│  │  ├─ annotation.rs Stroke / Rect / Ellipse / Mosaic の定義とヒットテスト
│  │  └─ tools.rs     Pen / Eraser / Shape / Mosaic ツールの状態機械
│  ├─ render/
│  │  ├─ d2d.rs       Direct2D ファクトリ・レンダーターゲット・ブラシキャッシュ
│  │  ├─ text.rs      DirectWrite ラッパ
│  │  └─ flatten.rs   WIC レンダーターゲットへ合成 → ピクセル取得
│  ├─ output/
│  │  ├─ png.rs       WIC PNG エンコーダ（ファイル / メモリ）
│  │  ├─ clipboard.rs CF_DIB + "PNG" 登録形式
│  │  └─ dialog.rs    IFileSaveDialog
│  ├─ history.rs      直近 5 件の Document を保持（ベース画像は PNG 圧縮でメモリ節約）
│  ├─ settings.rs     %APPDATA%\Sniper\settings.ini
│  └─ win/            P/Invoke 風ユーティリティ（ウィンドウクラス、DPI、エラー変換）
└─ .github/workflows/ build.yml（cargo build + clippy + Release 添付）
```

### データモデル
```rust
enum Annotation {
    Stroke { points: Vec<Point>, color: Color, width: f32 },
    Rect   { rect: RectF, color: Color, width: f32 },
    Ellipse{ rect: RectF, color: Color, width: f32 },
    Mosaic { cells: HashSet<(u16, u16)>, block: u16 },
}
struct Document { base: Image, items: Vec<Annotation>, undo: Vec<Op>, redo: Vec<Op> }
enum Op { Add(Annotation), Remove(usize, Annotation), Replace(usize, Annotation, Annotation) }
```

### 主要処理の方針
- **キャプチャ**: `GetDC(NULL)` → `BitBlt(CAPTUREBLT)` で仮想スクリーン全体を 1 回取得。
  プロセス全体を PerMonitorV2 にして物理ピクセルで統一し、DPI 換算を排除する。
- **オーバーレイ**: `WS_POPUP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW` の全画面ウィンドウ 1 枚。
  凍結画像 → 半透明の暗転 → 選択矩形を切り抜き → 枠線とサイズラベル。
- **モザイク**: ベース画像のブロック平均化画像を 1 回だけ生成してキャッシュ。
  なぞったセル座標だけを保持し、描画時はセル矩形ごとに平均化画像を転写する。軽量かつ Undo 可能。
- **消しゴム**: ピクセル消去ではなくオブジェクト消去（ストローク単位）。ストローク・図形はヒットテスト、モザイクはセル削除。
- **履歴**: `VecDeque<Document>` を最大 5 件。ベース画像は PNG バイト列で保持し、表示・書き出し時にデコードする。4K 相当 5 枚でも数 MB〜十数 MB に収まる。
- **書き出し**: WIC ビットマップ上に Direct2D で合成 → PNG エンコード。
  クリップボードには CF_DIB と PNG の両方を載せる。
- **描画性能**: ドラッグ中は差分領域だけ `InvalidateRect`。ブラシ類はキャッシュ。毎フレームの確保を避ける。

## 4. 実装フェーズ

進捗（2026-12-10 時点）: Phase 0〜5 の主要機能を実装済み。追加対応: 遅延ボタン（時計アイコン）と目覚まし時計型のカウントダウン表示（ピクセル単位アルファのレイヤードウィンドウ）、ペン型カーソル、矩形指定のモザイク、常駐時のメモリ削減（エディタ破棄・描画ファクトリ解放、待機時ワーキングセット約 3 MB）、ハサミのアプリアイコン（コードで描画して .ico 生成、リソース埋め込み）、画面録画（GDI 取り込み + Media Foundation の H.264 SinkWriter、停止バーと赤枠は WDA_EXCLUDEFROMCAPTURE で動画から除外）、エディタをメインウィンドウ化（起動時に空の状態で表示、新規キャプチャ / 録画 / 遅延ボタン、録画中は赤い「停止」、タスクバーのピン留め対応、2 回目の起動はウィンドウ表示に転送。当初の別ランチャーは廃止）、蛍光ペン（半透明・平らな端のストローク。1 本を 1 ジオメトリで描いて重なりが濃くならないように）、全ウィンドウで IME コンテキストを外し、Windows 11 の A / あ 表示がキャプチャに写らないように、自己インストール（ダウンロードした exe の起動時に提案。%LOCALAPPDATA%\Programs\Sniper へコピー、スタートメニューのショートカット、HKCU の Uninstall エントリで「設定 > アプリ」からアンインストール可、--install / --uninstall / --portable、新規インストール時は Run キーに登録して Windows 起動時にトレイ常駐、トレイの「Windows 起動時に開始」で切り替え）、キャプチャ・録画の開始時は自分のウィンドウを DWM のフェードなしで隠し、タイマ 100 ms + DwmFlush で合成を待ってから画面を凍結（ランチャーやエディタの写り込み防止）。残: 履歴のディスク永続化、サムネイルへの注釈反映、スクリーンショット付き README。

| Phase | 内容 | 完了条件 |
|-------|------|----------|
| 0 | 雛形: cargo プロジェクト、toolchain 固定、DPI マニフェスト、CI 雛形、MIT LICENSE、.gitignore | `cargo build --release` が通り exe が起動する |
| 1 | **MVP キャプチャ**: 全画面取得 → オーバーレイ範囲選択 → 即 PNG 保存 & クリップボード | 選択範囲が正しく保存される。マルチモニタ・150% DPI で座標ズレなし |
| 2 | **エディタ基盤**: ウィンドウ、ツールバー、キャンバス、ペン、矩形枠、色/太さ、Undo/Redo、保存/コピー | 手書きと赤枠を付けた画像を出力できる |
| 3 | **消しゴム・モザイク** | なぞって消せる。モザイクが滑らかに追従する |
| 4 | **常駐と遅延**: トレイアイコン、グローバルホットキー、3/5 秒遅延、単一インスタンス、CLI 引数 | ホットキーと遅延で運用できる |
| 4.5 | **履歴**: 直近 5 件保持、サムネイル帯、トレイからの再コピー | 過去のキャプチャをさかのぼってコピーできる |
| 5 | **仕上げ**: 楕円/矢印、設定ファイル、アイコン、README（日英）、スクリーンショット、GitHub Actions でリリース添付 | v0.1.0 を GitHub Release で配布できる |

## 5. UI 概要

- **オーバーレイ**: 画面全体が暗転し十字カーソル。ドラッグで選択、離すとエディタへ。Esc で中止。
- **エディタ**: 上部ツールバー + キャンバス。
  - ツール: ペン / 蛍光ペン / 消しゴム / 矩形 / 楕円 / モザイク
  - 色: 赤・黄・緑・青・黒・白のプリセット
  - 太さ: 細・中・太
  - 操作: Undo (Ctrl+Z) / Redo (Ctrl+Y) / コピー (Ctrl+C) / 保存 (Ctrl+S) / 再キャプチャ (Ctrl+N)
- **トレイメニュー**: ウィンドウを表示 / 画面を録画（録画中は「録画を停止」）/ 今すぐキャプチャ / 3 秒後 / 5 秒後 / 履歴 / 設定 / 終了。トレイ左クリックはウィンドウを表示
- **ホットキー既定**: Ctrl+Alt+P（設定で変更可）。PrintScreen は Windows 11 の Snipping Tool 起動設定と衝突し、Ctrl+P はグローバル登録すると全アプリの印刷を奪うため避ける
- **履歴**: エディタ下部に直近 5 件のサムネイル帯。クリックでそのキャプチャに切り替え、注釈も保持される。トレイメニューの「履歴」から時刻を選ぶと即クリップボードへコピー
- **CLI**: `sniper.exe --delay 5`、`sniper.exe --capture`

## 6. テスト方針

- 単体テスト: ヒットテスト、モザイクのセル計算、矩形正規化、INI パーサ
- 手動チェックリスト: マルチモニタ（DPI 混在）、縮尺 100/125/150/200%、
  クリップボード貼り付け先（ペイント / Word / ブラウザ / Slack）、遅延中のキャンセル
- 計測: exe サイズ、起動〜オーバーレイ表示時間、常駐メモリ

## 7. 配布・リポジトリ

- ライセンス: MIT
- GitHub Actions: push で `cargo clippy` + `cargo build --release`、タグ push で exe を Release に添付
- README: 日本語＋英語。機能一覧、スクリーンショット、ショートカット表、ビルド手順
- リリースプロファイル: `lto = "fat"`, `codegen-units = 1`, `opt-level = "s"`, `panic = "abort"`, `strip = true`
