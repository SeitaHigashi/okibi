# AGENTS.md

[English](AGENTS.md)

Okibi（熾火）は Hyprland の背景を描く Wayland のネイティブアプリです。静止画の壁紙（全画面）と、小さい矩形で動くエフェクトを 1 つの Rust バイナリで描きます。設計は `docs/design_jp.md`、エフェクト言語はその 5 節にあります。

## 今の状態

設計と v1 の実装が終わっています。さらに kaze で書くプログラマブルなアニメーション壁紙（内部解像度＋wp_viewporter＋差分キャッシュ再生）も実装済みです。`src/` に CLI、config、pack、theme、animation、wallpaper、canvas、kaze（字句・構文・コンパイル・VM・組み込み）、wayland（layer-shell・shm・出力・viewporter・シグナル）、`examples/kumiko/` と `examples/flow/` に見本パック、`tests/` に kaze・pack・CLI/render・animation のテストがあります。

## コマンド

ビルドには Nix の開発シェルを使うので、nix develop --command を前に付けます。

~~~bash
nix develop --command cargo build
nix develop --command cargo test
nix develop --command cargo clippy --all-targets     # 警告ゼロを保つ
nix develop --command cargo fmt                      # 幅 120（rustfmt.toml）
nix develop --command cargo run -- run --pack x.okb
nix develop --command cargo run -- pack examples/kumiko -o kumiko.okb
nix develop --command cargo run -- render kumiko.okb --effect lantern --size 480x270 --t 0.5 -o f.png
~~~

## 決めごと

- 静止画の壁紙（background レイヤー `okibi-bg`）は、起動・出力の変更・テーマの変更のときだけ commit する。毎フレーム描き直さない。kaze 壁紙プログラムは内部解像度のフレームを差分キャッシュして、delta 更新だけでフレームごとに commit する（cover は wp_viewporter で拡大）。
- 動くのはエフェクトの小さいレイヤー（bottom、`okibi-fx-<name>`）だけ。レイヤーを動かす・リサイズしない（Hyprland は commit ごとにレイヤー矩形全体を damage にする）。
- エフェクトの fps は 15 が上限。大きくする変更はしない。内部解像度は `scale` で下げる。kaze 壁紙プログラムの fps は 30 が上限。
- 動く surface は `wl_surface.frame` の done を待ってから次を描く（見えない間は描かない）。Hyprland はレイヤー自身には隠れていても done を返すので、動くものは必ず desync subsurface に描く。
- 描画は wl_shm のソフトウェア描画。壁紙は XRGB8888、エフェクトは ARGB8888 premultiplied。GPU（dmabuf, Vulkan, OpenGL）は使わない。
- 入力は受けない（keyboard_interactivity = None、input region は空）。`exclusive_zone` は -1、位置は margin。
- blur の layerrule を okibi のレイヤーに付けない。
- パック `.okb` は信頼できない入力。展開サイズ・エントリ数・パス（相対、`..` なし）・画像の大きさ・kaze 壁紙プログラムのフレーム数/画素数を検証してから使う。パックをディスクに展開しない（kaze 壁紙の再生用デルタキャッシュは `~/.cache/okibi/wall-v1-*.bin` に置く）。ネットワークは使わない。
- エフェクトのエラーでプロセスを落とさない。そのエフェクトだけ止めて、壁紙と他のエフェクトは残す。エラーは `ファイル:行:列` で出す。
- kaze は決定的。フレーム間で状態を持たない。出力は (t, w, h, params, テクスチャ, 壁紙) だけで決まる。乱数は hash1 / hash2 だけ。
- kaze の組み込み（hash, noise, fbm）の値を変えたらテストの期待値も直す（仕様の一部）。
- 資料は英語版が正。`README.md`、`AGENTS.md`、`docs/*.md` を変えたら、同じ変更で日本語版（`*_jp.md`）も直す。
- 見た目・性能を変えたら実機で確かめる: `hyprctl layers` にレイヤーが出るか、`grim` で撮る、`top -p $(pgrep okibi)` で CPU。

## 構成（予定）

~~~text
src/main.rs        CLI（run / pack / check / render）
src/config.rs      ~/.config/okibi/config.toml
src/pack.rs        .okb の読み書きと検証（tar + zstd、メモリ上で読む）
src/wayland/       接続、layer-shell、shm バッファ、出力（xdg-output, scale）
src/render/        壁紙の復号・fit・拡縮、キャンバス
src/kaze/          エフェクト言語の字句・構文・バイトコード・VM・組み込み
examples/kumiko/   見本パックの素材
docs/design_jp.md     設計書
docs/kaze-guide_jp.md  ユーザーガイド（パック・theme.toml・kaze・CLI）
~~~

## 決めていないこと

- awww を置き換える手順（導入のときに決める）
