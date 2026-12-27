# Okibi（熾火）設計書

[English](design.md)

Hyprland の壁紙（静止画）と、その上に重ねる小さいエフェクトを描く Wayland ネイティブアプリ。設計の日付: 2026-12-25。

## 1. 目的と範囲

- 1 つの Rust バイナリが、全画面の壁紙と小さな矩形のエフェクトの両方を描く。壁紙だけなら awww-daemon の置き換えになる。
- 壁紙・エフェクト・テクスチャ・設定は、zstd で圧縮した 1 ファイルのパック（`.okb`）で受け取る。展開はメモリ上で行い、ディスクには書かない。
- エフェクトは独自言語 kaze で書く。コンパイルしてバイトコードを実行する。
- 対象は Wayland の wlr-layer-shell（Hyprland 0.57 で確認）。x86_64 Linux。GPU は使わず、wl_shm のソフトウェア描画。
- 壁紙のアニメーションは kaze の壁紙プログラム（`[wallpaper] program = ...`）で書く。内部解像度のフレームを事前に差分キャッシュし、再生時は差分適用と commit だけを行う（awww の動画再生より低電力）。アニメーション WebP/GIF のデコーダは入れない。

やらないこと（v1）: 入力の受け取り、バーなど他の UI、X11、壁紙のスライドショー、小数の出力スケール、GPU レンダリング。動画壁紙（mp4 など）も対象外。

## 2. 全体像

~~~text
             .okb (tar + zstd)                  Wayland
   +----------------------------+        +----------------------------+
   | theme.toml                 |        | wl_compositor, wl_shm      |
   | wallpaper.webp             |--読む->| zwlr_layer_shell_v1        |
   | effects/*.kaze             | 検証   | wl_output, xdg-output      |
   | textures/*.png             | 実行   | wp_viewporter              |
   +----------------------------+        |                            |
                                         | background: okibi-bg      |
                                         | bottom:     okibi-fx-<名> |
                                         +----------------------------+
~~~

- 1 プロセス・1 スレッド。Wayland のイベントとタイマーを calloop で回す（smithay-client-toolkit の calloop 連携）。
- 起動時: パックを読んで検証 → 壁紙を復号して出力ごとに拡縮 → 出力ごとにレイヤーを作る → 壁紙を 1 回 commit。
- 静止画の壁紙は出力やテーマが変わるまで触らない。kaze 壁紙プログラムは初回に内部解像度のフレーム列を生成してデルタをディスクキャッシュし（`~/.cache/okibi/wall-v1-*.bin`）、専用タイマーでフレームごとに差分だけをバッファへ適用して commit する。cover では内部解像度の shm バッファを wp_viewporter で出力全体へ拡大し、CPU もメモリも転送量も小さくする。
- エフェクトはタイマー（最大 15fps）で描いて commit する。
- 終了: SIGTERM / SIGINT。SIGUSR1 でパックと設定を読み直す。

## 3. Wayland レイヤー

| 役割 | layer | namespace | 大きさ | バッファ | commit する時 |
| --- | --- | --- | --- | --- | --- |
| 壁紙（静止画） | background | `okibi-bg` | 4 辺 anchor、size 0（configure された大きさ＝出力全体） | XRGB8888 | 起動、出力の変更、テーマの変更 |
| 壁紙（kaze プログラム） | background | `okibi-bg` | 同上（cover は内部解像度バッファを viewporter で拡大） | XRGB8888（1 枚） | フレームごと（デルタ適用） |
| エフェクト | bottom | `okibi-fx-<name>` | anchor 1〜2 方向 + margin、大きさは theme.toml の logical px | ARGB8888 premultiplied | fps ごと |

決めごと:

- `exclusive_zone = -1`（他の排他領域を無視して出力の端から測る）。バーと重ねたくない位置は margin でずらす。
- keyboard_interactivity = None。wl_surface の input region は空にして、クリックを下へ通す。
- 1 レイヤーにつき shm バッファは 2 枚。wl_buffer.release で返却。空きが無ければそのフレームは捨てる（キューは貯めない）。
- 例外: kaze 壁紙プログラムのレイヤーは shm バッファを 1 枚だけ持つ（Hyprland では次フレームまでに release が返ることを実機で確認済み。返らなければそのフレームを捨てる）。
- kaze 壁紙プログラムで `size` があり `fit = cover` のときは、バッファを内部解像度のまま置き、wp_viewporter の source 矩形で中央クロップして logical サイズへ拡大する。それ以外は出力画素サイズへ拡縮したフレームを準備する。
- commit のたびに `damage_buffer` でレイヤー矩形全体を指定する。
- 出力のスケールは wl_output の整数倍のみ。バッファ = logical × scale × エフェクトの scale。バッファの画素数が logical と違う時は wp_viewporter で宛先の大きさ（logical）を指定する（scale < 1 の内部解像度を下げるのに使う。小数スケール対応もこれで v2 に回す）。
- 出力ごとに surface を一式持つ。出力の名前は xdg-output の name（例 DP-1）で、config の出力別上書きに使う。

理由:

- Hyprland 0.57 は、レイヤーの commit ごとにそのレイヤーの矩形全体を damage にする（`CLayerSurface::onCommit`）。部分 damage を細かく送っても減らない。だから動く部分は小さいレイヤーに閉じ込める。480×270 は 1920×1080 の 1/16。
- エフェクトのレイヤー自身には透明な 1 画素を logical サイズへ広げて 1 回だけ commit し、動く絵はその子の desync subsurface に描く。wl_subcompositor が無ければレイヤーに直接描く。
- エフェクトを壁紙と同じ background に置くと、同じレイヤーの中の重なり順が読みにくい。bottom に分ければ常に壁紙の上、タイル窓の下になる。
- レイヤーに `blur` の layerrule を付けない（付いていたら外す）。

## 4. パック `.okb`

- 中身は POSIX tar を zstd（既定レベル 19）で圧縮した 1 ファイル。拡張子は `.okb`。
- 壁紙はすでに圧縮された形式（webp / png / jpeg）、テクスチャは png、エフェクトのソースは zstd の中で圧縮される。使う側が手で展開することはない。

### 4.1 中身

~~~text
theme.toml
wallpaper.webp
effects/lantern.kaze
textures/glow.png
~~~

### 4.2 theme.toml

~~~toml
format = 1
name = "kumiko"
version = "1.0"

[wallpaper]
file = "wallpaper.webp"
fit = "cover"              # cover | contain | center | tile
backdrop = "#101014"       # contain / center の余白の色

[[texture]]
name = "glow"
file = "textures/glow.png"

[[effect]]
name = "lantern"
source = "effects/lantern.kaze"
anchor = "bottom-right"    # top / bottom / left / right / 組合わせ
margin = [48, 48]          # 出力の端からの logical px
size = [480, 270]          # レイヤーの logical px
scale = 0.5                # 内部解像度の倍率（0.25〜1）。1 未満は wp_viewporter で拡大
fps = 15                   # 1〜60（config の max_fps を超えない）
max_steps = 4000000        # 1 フレームの命令上限（任意。既定 4,000,000、上限 16,000,000）

[effect.params]
speed = 0.5
~~~

kaze の壁紙プログラムを使う場合は `file` の代わりに `program` を書く:

~~~toml
[wallpaper]
program = "wallpaper.kaze"
size = [480, 270]          # kaze のキャンバス（内部解像度）。省略時は出力バッファと同じ
fit = "cover"              # cover は viewporter で拡大。それ以外は出力サイズへ拡縮
backdrop = "#101014"
fps = 30                   # 1〜30（既定 30）
duration = 10.0            # 1 ループの秒数（既定 10）。フレーム数 = round(duration * fps)
max_steps = 16000000       # 任意。既定 4,000,000、上限 16,000,000

[wallpaper.params]
speed = 0.5
~~~

### 4.3 検証（信頼できない入力として扱う）

パックは使う前に次の上限を確かめる。超えたらパックを丸ごと断り、理由を stderr に出して終わる。

| 項目 | 上限 |
| --- | --- |
| 圧縮ファイル | 64 MiB |
| 展開後 | 512 MiB |
| tar エントリ数 | 256 |
| 1 ファイル | 64 MiB |
| パス | 相対のみ、`..` なし、通常ファイルのみ |
| 画像 | 16384 px 角まで、復号後 256 MiB まで |
| エフェクト | 16 個まで、ソース 64 KiB まで |
| kaze 壁紙プログラム | ソース 64 KiB まで、fps 1〜30、600 フレームまで、フレーム数 × キャンバス画素数は 3840×2160×600（約 4.98e9）まで、圧縮後の差分 1 GiB まで |

- `format = 1` 以外は断る。
- tar はメモリ上で読み、エントリを名前で引く。ディスクへ展開する処理は持たない。
- `okibi pack` と `okibi check` も同じ検証を通す。

## 5. エフェクト言語 kaze

### 5.1 なぜ独自か

| 候補 | 利点 | 嫌な点 |
| --- | --- | --- |
| Lua (mlua) | 実績、資料が多い | 1 画素ずつ回すと遅い。文字列・テーブルなど余地が大きい。C を同梱してビルド |
| Rhai | 純 Rust で組込みが簡単 | 動的型で 1 画素ループが遅い。依存が大きい |
| WGSL (wgpu) | GPU で速い | Vulkan のスタックが重い。ソフトウェア描画の方針に合わない |
| 独自 (kaze) | 1 値型 f32、バイトコード VM で速く、予算で必ず止まる。決定的で依存なし | 実装が要る |

採用: 独自の kaze。数はすべて f32、文は手続き型、実行は 1 命令ずつ数えて予算で打ち切る。

### 5.2 実行モデル

- エントリ: `fn frame(t, w, h)`。毎フレーム新しい状態で呼ぶ。フレーム間で持ち越す変数はない（出力は引数と資源だけで決まる）。
- `t`: 読み込みからの秒。フレーム番号 n から `t = n / fps` で作る（到着時刻の揺れを持ち込まない）。読み直すと 0 に戻る。
- `w`, `h`: このレイヤーのバッファの画素数。
- ホストが渡す資源: キャンバス、出力に合わせて拡縮した壁紙、テクスチャ、パラメータ。
- 命令の上限: `max_steps`（既定 4,000,000/フレーム）。超えたらそのフレームを打ち切り、エラーにする。
- `for` は、できるときは 64 回分をまとめて実行する（`src/kaze/batch.rs`）。コンパイラがループの本体を、自作関数を展開したレジスタ形式のコードに直し、別の分岐へ進む回はマスクで分ける。描画命令は回の順に適用するので、画素も `max_steps` の数え方も 1 回ずつの実行と同じになる。本体がループの外で宣言した変数に代入する、`break` や `return` でそのループを抜ける、または範囲が定数でない（か 64 回を超える）`for` を含むループは、今までどおり 1 回ずつ実行する。
- 再帰は禁止（コンパイル時に呼び出しグラフを見て検出）。呼び出しの深さ 32、関数 64、局所変数 64/関数まで。
- エラー（コンパイル時・実行時）は `ファイル:行:列: メッセージ` で stderr に出す。そのエフェクトだけ止め、壁紙と他のエフェクトは続ける。

### 5.3 文法（v1）

- コメントは `//`（行末まで）。
- 値は数（f32）だけ。真偽は 0 / 1 で、0 以外が真。
- 文字列は資源名にだけ書ける: `tex("glow")`, `param("speed")`。コンパイル時に添字へ直す。
- トップレベル: `const NAME = 数式`、`fn name(a, b) { ... }`。
- 文: `let x = e`（不変）、`var x = e`（可変）、代入、`if / else`、`while`、`for i in a..b`（a 以上 b 未満）、`break`、`continue`、`return e`、式文。
- 式: 算術 `+ - * / %`（`%` は床方向の剰余。負でも正になる）、比較、`&& || !`、関数呼び出し、括弧。`^` は無く `pow(a, b)` を使う。
- 配列・構造体・クロージャは無い。const は数式だけ。

~~~text
// lantern.kaze — ゆっくり流れる光の帯
fn frame(t, w, h) {
    clear(0, 0, 0, 0)
    for y in 0..h {
        for x in 0..w {
            let u = x / w
            let v = y / h
            let n = fbm2(u * 3 + t * 0.05, v * 3 - t * 0.02, 3)
            let glow = smoothstep(0.55, 0.9, n)
            plot(x, y, 1.0, 0.72, 0.35, glow * 0.45)
        }
    }
}
~~~

### 5.4 組み込み関数

| 区分 | 関数 |
| --- | --- |
| 数学 | `abs floor ceil round fract sqrt pow exp log log2 sin cos tan atan atan2 min max clamp mix step smoothstep sign mod hypot length` |
| ノイズ | `hash1(n) hash2(x, y) noise1(x) noise2(x, y) fbm2(x, y, oct)` |
| キャンバス | `clear(r,g,b,a)` `plot(x,y,r,g,b,a)` `rect(x0,y0,x1,y1,r,g,b,a)` `disc(cx,cy,rad,r,g,b,a)` `line(x0,y0,x1,y1,width,r,g,b,a)` |
| 壁紙 | `bg_r(x,y) bg_g(x,y) bg_b(x,y)` — 出力の画素座標。範囲外は 0 |
| テクスチャ | `tex_r("名",u,v)` `tex_g` `tex_b` `tex_a`（u,v は 0..1、双線形、端はクランプ）、`tex_w("名")` `tex_h("名")` |
| パラメータ | `param("名")` |

- 色は r,g,b,a とも 0..1。キャンバスは乗算済みアルファ。`plot` などは source-over。
- 座標は f32。`plot` は整数に切り下げ、キャンバスの外は捨てる。
- `rect` の x1, y1 は排他。`disc` と `line` の縁は 1 画素のアンチエイリアス（距離で滑らかにする）。

### 5.5 ノイズの仕様（変えない）

- `hash1` / `hash2`: 引数を整数のビットに直し、32 bit の mix（xorshift と乗算の組）をかけて上位 24 bit を 0..1 に写す。乱数の状態は持たない。
- `noise2`: 格子点 4 つの hash を smoothstep の重みで補間。
- `fbm2`: オクターブを重ねる。倍率 2、振幅 0.5、oct は 1〜8 に丸める。
- 値はテストに期待値として留める。変えるならテストも直す（出力が変わる変更なので）。

## 6. 描画

### 6.1 壁紙

- 復号: image crate。webp（静止画）/ png / jpeg。
- fit: `cover`（はみ出しは中央で切る）、`contain`（余白は backdrop）、`center`（原寸、はみ出しは切る）、`tile`（繰り返し）。
- 拡縮: fast_image_resize（Lanczos3）。起動と出力の変更のときだけ 1 回。
- 出力ごとに XRGB8888 のバッファを 1 枚持つ。壁紙レイヤーのバッファと、エフェクトの `bg_*` が読む配列は同じものを使う。1920×1080 で 8.3 MiB。

### 6.1.1 kaze 壁紙プログラム

- `[wallpaper] program` で kaze の `fn frame(t, w, h)` を書く。1 ループのフレーム数は `round(duration * fps)`（1〜600、fps は 1〜30）。
- 初回にフレーム 0..frames-1 を kaze VM で描き（`t = n / fps`）、フレーム間差分を「変更のない画素数のスキップ、変更画素数のラン、変更後の画素」のランフローにしてフレームごとに zstd（レベル 3）で圧縮する。最初のフレームは非圧縮で 1 枚持つ。フレームは番号だけで決まるので、連続した範囲に分けて最大 4 スレッドで準備する（結果はスレッド数に依らない）。
- `size` があり `fit = cover` なら、フレームはこの内部解像度のまま準備する（拡縮しない）。再生時は shm バッファを内部解像度にし、wp_viewporter の `set_source` で中央クロップ・`set_destination` で出力 logical サイズへ拡大する。これが一番軽い経路（480×270 を 1920×1080 に出すと画素・転送量・差分が 1/16）。
- `size` が無い・`fit` が cover 以外なら、出力画素サイズへ fit・Lanczos3 拡縮したフレームを準備する従来経路。
- 準備結果は `~/.cache/okibi/wall-v1-<hash>.bin` にキャッシュする（プログラムのソース・テクスチャ・パラメータ・内部サイズ・fps・フレーム数・出力サイズ・fit・backdrop をキーに含む）。キャッシュはパックの展開ではなく再生用の派生データ。キャッシュが読めない・書けない場合は準備からやり直すだけで、起動は失敗させない。
- 再生は 1 枚の shm バッファに対して、表示すべきフレーム番号までの delta を順に適用し、バッファ全体に `damage_buffer` して commit する。バッファは必要なときだけ zstd の展開バッファを使い回す。ループの折り返しやフレーム飛びでは必要に応じて先頭フレームからやり直す。
- エフェクトの `bg_*` が読む壁紙配列は最初のフレーム（エフェクトがあるときは出力サイズへ拡縮した最初のフレーム）のまま。アニメーションに追従しない。
- フレームごとの damage 矩形は、差分のラン（変わった画素の位置）から求める。フレーム全体の比較はループの継ぎ目の 1 回だけ。
- 停止した動きや静的な部分はフレーム間差分が 0 になるため、再生 CPU とキャッシュが小さくなる。動く面積を小さくする・描画を軽くするのが電力効率のつまみ。

### 6.2 エフェクト

- バッファは `round(logical × output scale × effect scale)` 画素。ホストが `frame(t, w, h)` を呼んで描いた結果をそのまま attach する。
- 前のフレームとバイト単位で同じなら commit しない。止まった絵のエフェクトは commit 0 になる。
- 任意の最適化: 読み込み時に t の違う 2 フレームを描いて一致したら、時刻に依存しないとみなし最初の 1 回だけで止める。

### 6.3 時間とタイマー

- 15Hz の calloop タイマー 1 本で全エフェクトを動かす。フレーム番号 n から `t = n / fps`。描けるエフェクトが無い間はタイマーを外すので、隠れている間は起きない。
- 遅れが出たらフレームを飛ばして合わせ直す（貯めない）。
- 再読み込み（SIGUSR1）で n = 0。
- commit のたびに `wl_surface.frame` を頼み、done が返るまで次のフレームを描かない。コンポジタが見えない surface に done を返さない間は描画が止まる。Hyprland 0.57.2 は隠れたレイヤー自身には done を返し続け、subsurface には返さない。そのため kaze 壁紙もエフェクトも desync subsurface に描き、全画面の窓の裏で両方止める（sway 1.12 でも止まる）。見えるようになったら、その時刻のフレームへ合わせ直す。
- layer-shell の configure が同じ大きさで繰り返されても描き直さない。
- kaze 壁紙プログラムは専用の calloop タイマーを 1 本だけ登録し、次のフレーム境界の時刻を `TimeoutAction::ToInstant` で予約する。アニメーションが無いときと、壁紙が隠れている間はタイマーを外す。

## 7. 設定

`~/.config/okibi/config.toml`:

~~~toml
# 名前なら ~/.local/share/okibi/themes/<名前>.okb、パスならそのファイル
theme = "kumiko"
max_fps = 15

[outputs."DP-1"]
theme = "kumiko-small"     # 出力ごとの上書き（任意）
~~~

- 優先順: `--pack` > config の `theme`。
- SIGUSR1 で config とパックを読み直す。

## 8. CLI

| コマンド | 内容 |
| --- | --- |
| `okibi run [--pack <file.okb>]` | デーモンとして動く。既定は config の theme |
| `okibi pack <dir> [-o <out.okb>]` | 素材ディレクトリを検証して `.okb` にする（kaze のコンパイルもここで通す） |
| `okibi check <file.okb>` | パックを検証し、エフェクトをコンパイルして結果を出す |
| `okibi render <file.okb> [--effect <名>] --size 480x270 --t 1.5 -o f.png` | Wayland 無しで 1 フレームを PNG に描く（テスト用。`--effect` 省略時は壁紙） |
| `okibi --version` | |

## 9. 性能

| 状態 | 目標 | 実測（release、2026-12-25） |
| --- | --- | --- |
| 静止画の壁紙だけ | 起動時の 1 commit の後は commit 0、CPU ほぼ 0% | commit 0、CPU ほぼ 0% |
| 見本のエフェクト（480×270、scale 0.5 → 内部 240×135、15fps） | 1 コアの 5% 以下 | 3.7 ms/フレーム、run で約 6%（pulse 込み） |
| 1 フレームの処理 | 15fps の枠（66 ms）の 1/4 以内 | 3.7 ms（枠の約 1/18） |
| kaze 壁紙プログラム（`examples/flow`、内部 480×270 → 出力 1920×1080、30fps、300 フレーム、キャッシュ済み起動） | awww より電力効率で上（CPU・メモリ・転送量が少ない） | CPU 約 0.65%（awww 実測 約 3.90%）、RSS 約 7 MB（awww 約 133 MB）、キャッシュ 2.1 MB（awww 75 MB）、起動 0.02 秒 |

- 費用の目安: VM の命令 1 つ 2〜3 ns、組み込みの fbm2（3 オクターブ）1 回 50〜100 ns。240×135 = 32,400 画素で fbm2 を 1 回/画素でも 2〜3 ms/フレーム → 15fps で 1 コアの 3〜5%。
- まとめて実行する効果（4 コアのクラウド VM、headless の sway、4K、2026-12-27。比だけを見る）: `examples/kumiko` は 1 コアの 8.8% から約 1.9% に減った。全画素で `if`・自作関数・内側のループを使うエフェクトは 30.4% から 6.0% に減った。2 つは別の回の計測。前の項目の命令ごとの費用は、1 回ずつ実行する場合のもの。
- 実測（release、`okibi render examples/kumiko --effect lantern --size 240x135 --time`）: 3.7 ms/フレーム。run の CPU は約 6% で、目標の 5% をわずかに上回る。fbm2 の Rust 実装と VM の解釈実行が主な費用。
- kaze 壁紙の実測（同じ 1920×1080 出力で、awww は 30fps のアニメーション WebP（2560×1600） を再生中の比較）: okibi（`examples/flow`）は 9.16 秒で 6 ticks（約 0.65%、307 commit / skip 0）、awww は 10.01 秒で 39 ticks（約 3.90%）。okibi のキャッシュは 2.1 MB（awww 75 MB）、RSS は約 7 MB（awww 約 133 MB）。
- kaze 壁紙の初回準備（`examples/flow` 300 フレーム）は 0.36 秒、以後はキャッシュから 0.02 秒で起動する。内部解像度で描き viewporter で拡大するため、フル解像度へ毎フレーム拡縮しない。
- 4K（`examples/flow` を `size = [3840, 2160]` にした 300 フレーム、4 コアのクラウド VM、2026-12-26）:

  | 項目 | 変更前（上限だけ拡張） | 変更後 |
  | --- | --- | --- |
  | 初回準備 | 約 22 秒（60 フレームの 4.51 秒から換算） | 4.7 秒 |
  | damage 矩形の計算（起動ごと） | 約 5 秒（同じく換算） | 0.42 秒 |
  | 再生の CPU（表示中） | 1 コアの約 2.2% | 約 2.2% |
  | 再生の CPU（全画面の窓の裏） | 約 2.2% | 0% |

  再生は headless の sway（pixman）で測った。pixman は表示中のバッファを返さないので、返却待ちだけを外した計測用ビルドを使った。
- Hyprland 0.57.2 での確認（QEMU の VM、virtio-gpu、llvmpipe、2026-12-26）。実 GPU の数字ではないので、比だけを見る。30fps の滑らかさは VM が遅くて確かめられていない。
  - 全画面の窓の裏: 変更前は Hyprland の合成が続き（VM の 4 コアで約 230%）、変更後は壁紙の commit も合成も 0。窓を閉じると再開する。
  - `examples/kumiko` のエフェクトも同じ。subsurface に移す前は隠れていても commit が続き（VM で okibi 約 57%、Hyprland 約 79%）、移した後は commit 0、CPU は合わせて 1% 未満。表示中の負荷は変わらない。
  - 1 フレームの合成 CPU（4K 出力、damage のみ）: 内部 480×270 で 2.7〜2.9 秒、1920×1080 で 2.4 秒、3840×2160 で 2.3 秒。実行ごとの揺れが 15% ほどあり、内部解像度の差はほぼ無い。合成の重さは画面上の damage の面積で決まる。
  - 画面全体を damage にすると 12〜13 秒かかる。damage を絞る効果は約 8 割。
  - 幅 960 未満のフレームは damage のタイルを 8 画素にする（それ以上は 16）。480×270 の damage は 14.1% から 11.8% に減り、合成 CPU は 2 回ずつの平均で約 14% 減った。
- 内部解像度の比較（同じ環境、差分の適用だけの時間）: 480×270 は 0.03 ms/フレーム・damage 1.8 万画素、1920×1080 は 0.17 ms・23 万画素、3840×2160 は 0.44 ms・89 万画素。どれも 4K へ拡大表示できる。
- 下げるつまみ: `fps`、`scale`/壁紙の `size`（内部解像度）、`size`（矩形）、`max_steps`、エフェクト/壁紙プログラムの式。
- 上げすぎは予算超過でフレームを打ち切る。数字を変えたら `render --time` と `top` で測り直してここを更新する。

## 10. テストと確認

- `nix develop --command cargo test`: kaze（字句・構文・予算・エラー位置・ハッシュの期待値）、pack（往復・不正なパック・上限）、fit の計算、`render` で描いた PNG の比較。
- 実機: `cargo run -- run --pack ...` → `hyprctl layers` に `okibi-bg` と `okibi-fx-*` が出る、`grim` で撮って見る、`top -p $(pgrep okibi)` で CPU を見る。
- ビルドには nix develop を使う。

## 11. 構成（予定）

~~~text
src/main.rs              CLI（run / pack / check / render）
src/config.rs            config.toml
src/pack.rs              .okb の読み書きと検証
src/theme.rs             検証済みパックの読み込みとエフェクトのコンパイル
src/animation.rs         kaze 壁紙のフレーム差分準備・キャッシュ・再生
src/wayland/mod.rs       接続・registry・アニメーション再生
src/wayland/layer.rs     layer-shell サーフェス
src/wayland/shm.rs       shm バッファ（memfd + mmap）
src/wayland/output.rs    出力の追跡（xdg-output, scale）
src/render/wallpaper.rs  復号・fit・拡縮
src/render/canvas.rs     キャンバスと合成
src/kaze/{lexer,parser,compile,vm,builtins}.rs
examples/kumiko/         見本パックの素材（静止画壁紙 + エフェクト）
examples/flow/           kaze 壁紙プログラムの見本（動く格子と灯り）
~~~

## 12. 将来（v2 以降）

- トリガー: 音楽の再生中だけエフェクトを動かす（MPRIS）、フルスクリーンの窓がある間は止める、アイドルで別の壁紙。
- 動画壁紙（mp4 など）。
- アニメーション WebP/GIF のデコーダ（アニメーションは kaze で書く方針）。
- 壁紙の入れ替えにフェード。
- kaze: 配列、文字列、複数のエントリ（イベント入力）。
- 小数スケール（wp_fractional_scale_v1）。
- ファイルが変わったら自動で読み直す。

## 13. 未決

- awww を置き換えるか併用するか。
- tar + zstd を独自の容器にするかは、必要になるまで変えない。
- 見本のエフェクトの中身と枚数。
