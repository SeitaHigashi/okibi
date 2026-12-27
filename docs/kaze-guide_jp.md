# kaze guide — パックと kaze の書き方

[English](kaze-guide.md)

Okibi の `.okb` パックを作るためのユーザーガイドです。`theme.toml` の全項目、kaze 言語の文法と組み込み関数、静止画壁紙・kaze 壁紙プログラム・エフェクトの書き方、CLI と検証ルールをまとめています。設計の背景は `docs/design_jp.md` を参照してください。

---

## 1. クイックスタート

作業ディレクトリの例:

```text
mytheme/
├── theme.toml
├── wallpaper.png          # 静止画壁紙（png / jpeg / webp）
├── textures/
│   └── glow.png           # 任意のテクスチャ
└── effects/
    └── lantern.kaze       # 任意のエフェクト
```

`theme.toml`:

```toml
format = 1
name = "mytheme"
version = "1.0"

[wallpaper]
file = "wallpaper.png"
fit = "cover"
backdrop = "#101014"

[[texture]]
name = "glow"
file = "textures/glow.png"

[[effect]]
name = "lantern"
source = "effects/lantern.kaze"
anchor = "bottom-right"
margin = [48, 48]
size = [480, 270]
scale = 0.5
fps = 15

[effect.params]
speed = 0.5
```

`effects/lantern.kaze`:

```text
fn frame(t, w, h) {
    clear(0, 0, 0, 0)
    let speed = param("speed")
    let cx = w * 0.5 + sin(t * speed) * w * 0.25
    for y in 0..h {
        for x in 0..w {
            let u = x / w
            let v = y / h
            let d = length(u - cx / w, v - 0.5)
            let glow = smoothstep(0.45, 0.05, d)
            plot(x, y, 1.0, 0.72, 0.35, glow * 0.45)
        }
    }
}
```

コマンド（プロジェクトルートで実行）:

```bash
# パック作成（検証と kaze のコンパイルも同時に行う）
nix develop --command cargo run --release -- pack path/to/mytheme -o mytheme.okb

# 検証とコンパイル結果の確認
nix develop --command cargo run --release -- check mytheme.okb

# エフェクトの 1 フレームを PNG に描く
nix develop --command cargo run --release -- render mytheme.okb \
  --effect lantern --size 480x270 --t 0.5 -o frame.png

# 実機で動かす（Wayland / Hyprland が必要）
nix develop --command cargo run --release -- run --pack mytheme.okb
```

`pack` を `-o` なしで実行すると、`<dir>.okb` に出力されます（例: `examples/flow` → `examples/flow.okb`）。

---

## 2. パック（`.okb`）の仕組み

- 中身は **POSIX tar を zstd（レベル 19）で圧縮**した 1 ファイル。
- 読み込みはメモリ上で行い、ディスクへ展開しない。
- `theme.toml` は必須。その他のファイルは `theme.toml` から相対パスで参照する。
- `okibi pack` / `okibi check` / `okibi run` はすべて同じ検証を通る。
- アニメーション壁紙の再生用キャッシュだけは `~/.cache/okibi/wall-v1-*.bin` に置く（パックの展開ではない。消しても次回再生成される）。

### 2.1 検証の上限

| 項目 | 上限 |
| --- | --- |
| 圧縮ファイル | 64 MiB |
| 展開後 | 512 MiB |
| tar エントリ数 | 256 |
| 1 ファイル | 64 MiB |
| パス | 相対のみ、`..` なし、通常ファイルのみ、UTF-8 |
| 画像 | 1 辺 16384 px まで、復号後 256 MiB まで |
| エフェクト | 16 個まで、ソース 64 KiB まで |
| 壁紙プログラム | ソース 64 KiB まで、fps 1〜30、600 フレームまで、フレーム数 × キャンバス画素数は 4K（3840×2160）× 600 フレームまで、圧縮後の差分 1 GiB まで |
| `format` | `1` のみ |
| `max_steps` | 1〜16,000,000（既定 4,000,000） |

画像は PNG / JPEG / WebP（静止画）に対応しています。アニメーション WebP / GIF のデコーダはありません。壁紙のアニメーションは kaze の壁紙プログラムで書きます。

---

## 3. `theme.toml` リファレンス

### 3.1 トップレベル

```toml
format = 1            # 必須。1 のみ
name = "kumiko"       # 必須。空でないこと
version = "1.0"       # 任意（既定は空文字）
```

### 3.2 `[wallpaper]`

壁紙は **静止画 `file`** か **kaze プログラム `program`** のどちらか一方です。両方指定したり、どちらも無い場合はエラーになります。

#### 静止画壁紙

```toml
[wallpaper]
file = "wallpaper.png"   # 必須。png / jpeg / 静止 webp
fit = "cover"            # cover | contain | center | tile（既定 cover）
backdrop = "#101014"     # contain / center の余白色（既定 #000000）
```

- `file` 形式では `size` / `fps` / `duration` / `max_steps` / `params` は指定できません（エラー）。
- `fit`:
  - `cover`: 出力を覆うように拡縮し、はみ出しを中央で切る
  - `contain`: 全体が収まるように拡縮し、余白を `backdrop` で埋める
  - `center`: 原寸のまま中央に置き、はみ出しを切る
  - `tile`: 原寸でタイル状に繰り返す
- `backdrop` は `#RRGGBB` または `#RRGGBBAA`。

#### kaze 壁紙プログラム（アニメーション）

```toml
[wallpaper]
program = "wallpaper.kaze" # kaze のソース。エントリは frame(t, w, h)
size = [480, 270]          # 任意。kaze のキャンバスサイズ（内部解像度）
fit = "cover"              # cover | contain | center | tile
backdrop = "#101014"
fps = 30                   # 任意。1〜30（既定 30）
duration = 10.0            # 任意。1 ループの秒数（既定 10.0）
max_steps = 16000000       # 任意。既定 4,000,000、上限 16,000,000

[wallpaper.params]
speed = 0.5
```

- フレーム数は `round(duration * fps)`。1〜600 の範囲。再生は常にループ（無限）。
- `size` は kaze に渡る `w`, `h`。省略時は出力バッファの画素数が渡される。
- **cover + `size` あり**のときは、フレームを内部解像度のまま差分キャッシュし、`wp_viewporter` で出力全体へ拡大する（一番軽い経路）。それ以外は出力画素サイズへ fit・Lanczos3 拡縮したフレームを準備する。
- 各フレームは `t = n / fps`（n = 0..frames-1）で描かれる。ループが滑らかになるよう、`t` について周期的な式（`sin` / `cos` と `TAU * t / duration` など）にするのがおすすめ。
- 描画は `backdrop` の上に合成される。`clear` せずに描いても余白は `backdrop` になる。
- 初回にフレームを生成して差分キャッシュ（`~/.cache/okibi/wall-v1-<hash>.bin`）を作る。以後の起動はキャッシュを読むだけ。
- `duration * fps` が 600 を超える場合や、`size` の総画素数（`size.w * size.h * frames`）が 4K（3840×2160）× 600 フレーム分を超える場合はエラー。圧縮後の差分が 1 GiB を超える場合も、準備の途中でエラーになる。重い壁紙は `size`、`fps`、`duration` を下げる。
- プログラムのコンパイルエラーや `frame` の実行時エラー（予算超過など）は `ファイル:行:列` 付きで報告される。
- 壁紙プログラムでは `w`, `h` がキャンバスサイズ、`t` が秒（`n / fps`）。`bg_*` は背景が無いので 0 を返す。
- エフェクトの `bg_*` が読む壁紙配列は、アニメーション中は最初のフレームのまま。

### 3.3 `[[texture]]`

```toml
[[texture]]
name = "glow"
file = "textures/glow.png"
```

- 名前は空でなく一意。kaze から `tex_r("glow", u, v)` などで参照する。
- 複数指定できる。画像の検証は壁紙と同じ上限。

### 3.4 `[[effect]]`

```toml
[[effect]]
name = "lantern"           # ASCII 英数字・-・_、64 文字まで、一意
source = "effects/lantern.kaze"
anchor = "bottom-right"    # top / bottom / left / right の 1〜2 方向（- で連結）
margin = [48, 48]          # [水平, 垂直] の logical px（既定 [0, 0]）
size = [480, 270]          # レイヤーの logical px（必須、0 不可）
scale = 0.5                # 内部解像度の倍率 0.25〜1.0（既定 1.0）
fps = 15                   # 1〜60（既定 15）※実行時は 15fps が上限
max_steps = 4000000        # 任意。既定 4,000,000、上限 16,000,000

[effect.params]
speed = 0.5
```

- `anchor` は `top`, `bottom`, `left`, `right` の 1 つ、または直交する 2 つの組み合わせ（`bottom-right`, `top-left` など）。3 方向以上、同じ方向の重複、`top-bottom` のような対向指定はエラー。1 方向だけのときは、指定していない軸は layer-shell が中央に置く。
- `margin` は出力の端からの距離（logical px）。水平は左右、垂直は上下の anchor 側にだけ効く。
- バッファの画素数は `round(logical × 出力スケール × scale)`。logical と違うときは `wp_viewporter` で logical サイズへ表示する。
- `fps` は設定の `max_fps`（既定 15）と 15 の小さい方に制限される。
- `[effect.params]` は直前の `[[effect]]` に属する TOML テーブル。値は f32。kaze では `param("speed")` で読む。定義されていない名前を `param` に書くとコンパイルエラー。
- エフェクトのコンパイルエラー・実行時エラーは、そのエフェクトだけを止める。壁紙と他のエフェクトは続く。`pack` はコンパイルエラーがあると失敗し、`check` は全エフェクトの結果を表示する。

### 3.5 設定ファイル（`~/.config/okibi/config.toml`）

```toml
theme = "kumiko"       # 名前なら ~/.local/share/okibi/themes/kumiko.okb、パスならそのファイル
max_fps = 15

[outputs."DP-1"]
theme = "kumiko-small"
```

- 優先順: `--pack` > `[outputs."出力名"].theme` > `theme`。
- `SIGUSR1` で設定とパックを読み直す（アニメーションとエフェクトは t = 0 に戻る）。

---

## 4. kaze 言語

すべての数は **f32** です。真偽は `0` / `1` で表し、`0` 以外が真です。文字列は資源名（テクスチャ名・パラメータ名）にだけ書けます。

### 4.1 コメントとトップレベル

```text
// 行コメント（行末まで）

const TAU = 6.2831853
const HALF_TAU = TAU / 2

fn frame(t, w, h) {
    ...
}
```

- トップレベルには `const NAME = 式` と `fn name(...) { ... }` だけ。
- `const` はコンパイル時に評価される数式。数値・他の const・純粋な組み込み（数学・ノイズ）が使える。文字列・ローカル変数・キャンバス系は使えない。
- **エントリ関数 `fn frame(t, w, h)` が必須**（引数 3 つ）。
- 関数は最大 64 個。`frame` を含む。組み込み関数と同じ名前の関数は定義できない。
- 関数の再帰は禁止（コンパイル時に呼び出しグラフを検査）。呼び出しの深さは最大 32。
- 1 関数の局所変数は最大 64（引数を含む）。
- 関数は `return 式` で値を返す。末尾まで落ちた場合は 0 を返す。
- 文の後ろの `;` は省略可能（あってもよい）。

### 4.2 文

```text
let x = 1          // 不変変数。再代入はコンパイルエラー
var y = 2          // 可変変数
y = y + 1          // 代入

if y > 2 {
    ...
} else if y == 2 {
    ...
} else {
    ...
}

while y < 10 {
    y = y + 1
}

for i in 0..10 {   // i = 0, 1, ..., 9（a 以上 b 未満）
    if i == 3 {
        continue
    }
    if i == 7 {
        break
    }
}

return y
```

- `if` / `while` の条件に括弧は不要（`if (x > 0) { ... }` も可）。
- ブロック `{ ... }` は必須。ブロック内で宣言した変数はそのブロックの外では見えない。
- 同じスコープでの変数名の重複宣言はエラー。内側のブロックではシャドーイングできる。
- `break` / `continue` はループ内でのみ有効。
- `for i in a..b` は `a` から `b` 未満まで 1 ずつ増える。`i` はループ変数で、内側で代入もできる。
- 演算子のない式文（`plot(...)` など）も書ける。

### 4.3 式と演算子

- 算術: `+ - * / %`
  - `%` は床方向の剰余（`-1 % 3 == 2`）。`mod(a, b)` も同じ。
  - `^` は無い。累乗は `pow(a, b)`。
- 比較: `== != < <= > >=`（結果は 0 / 1）
- 論理: `&& || !`（短絡評価、結果は 0 / 1）
- 単項: `-x`, `!x`
- 優先順位: 単項 > `* / %` > `+ -` > 比較 > `== !=` > `&&` > `||`。括弧でグループ化できる。
- 0 除算や `sqrt(-1)` などは f32 の規則どおり（NaN / Inf など）。エラーにはならない。NaN を色に渡した場合は 0 として扱われる。
- 関数呼び出しは `name(arg1, arg2, ...)`。組み込みは引数の個数がコンパイル時に検査される。

### 4.4 組み込み関数

#### 数学

| 関数 | 説明 |
| --- | --- |
| `abs(x)` `floor(x)` `ceil(x)` `round(x)` `fract(x)` | 絶対値・切り下げ・切り上げ・四捨五入（`floor(x + 0.5)`）・小数部 |
| `sqrt(x)` `pow(a, b)` `exp(x)` `log(x)` `log2(x)` | 平方根・累乗・指数・自然対数・2 対数 |
| `sin(x)` `cos(x)` `tan(x)` `atan(x)` `atan2(y, x)` | 三角関数（ラジアン） |
| `min(a, b)` `max(a, b)` `clamp(x, lo, hi)` | 最小・最大・範囲制限 |
| `mix(a, b, t)` | `a + (b - a) * t` |
| `step(edge, x)` | `x < edge` なら 0、そうでなければ 1 |
| `smoothstep(e0, e1, x)` | `x` を `e0..e1` で 0→1 に滑らかに補間 |
| `sign(x)` | `-1` / `0` / `1` |
| `mod(a, b)` | 床方向の剰余 |
| `hypot(a, b)` `length(a, b)` | `sqrt(a*a + b*b)` |

#### ノイズ（値は仕様。出力が変わる変更はテストも更新する）

| 関数 | 説明 |
| --- | --- |
| `hash1(n)` | 整数化した `n` の 32bit ハッシュ上位 24bit を 0..1 に写す |
| `hash2(x, y)` | 2 引数のハッシュ |
| `noise1(x)` | 1 次元の格子ノイズ（smoothstep 補間） |
| `noise2(x, y)` | 2 次元の格子ノイズ（4 格子点を smoothstep で補間） |
| `fbm2(x, y, oct)` | `noise2` を倍率 2・振幅 0.5 で `oct` 回重ねる。`oct` は四捨五入して 1〜8 に丸め、振幅和で正規化 |

#### キャンバス

色は `r, g, b, a` とも 0..1（ストレートアルファ）。内部は乗算済み ARGB、描画は source-over。

| 関数 | 説明 |
| --- | --- |
| `clear(r, g, b, a)` | 全体をその色で置き換える（透明にするなら `clear(0,0,0,0)`） |
| `plot(x, y, r, g, b, a)` | 画素 `(floor(x), floor(y))` に描く。キャンバス外は捨てる |
| `rect(x0, y0, x1, y1, r, g, b, a)` | 矩形。`x1, y1` は排他 |
| `disc(cx, cy, rad, r, g, b, a)` | 円。縁は 1 画素のアンチエイリアス |
| `line(x0, y0, x1, y1, width, r, g, b, a)` | 線分。`width` は線の太さ、縁は 1 画素のアンチエイリアス |

これらは値を返さない代わりに `0` を返す。

#### 壁紙

| 関数 | 説明 |
| --- | --- |
| `bg_r(x, y)` `bg_g(x, y)` `bg_b(x, y)` | 壁紙の画素 `(floor(x), floor(y))` の R/G/B を 0..1 で返す。範囲外は 0。座標は出力の画素座標。kaze 壁紙プログラムでは常に 0 |

#### テクスチャ

`[[texture]]` で名前を付けた PNG を参照する。`u, v` は 0..1、双線形補間、端はクランプ。

| 関数 | 説明 |
| --- | --- |
| `tex_r("名", u, v)` `tex_g("名", u, v)` `tex_b("名", u, v)` `tex_a("名", u, v)` | 各チャンネルを 0..1 で返す |
| `tex_w("名")` `tex_h("名")` | テクスチャの幅・高さ（画素数、f32） |

#### パラメータ

| 関数 | 説明 |
| --- | --- |
| `param("名")` | `[effect.params]` または `[wallpaper.params]` の値を返す。無い名前はコンパイルエラー |

### 4.5 エラーと予算

- コンパイルエラー・実行時エラーは `ファイル:行:列: メッセージ` で stderr に出る。
- 1 フレームの命令数は `max_steps`（既定 4,000,000、上限 16,000,000）で打ち切られる。超えるとそのフレームは失敗する。
- 重いループは `max_steps` を上げるか、内部解像度（エフェクトの `scale`、壁紙の `size`）・fps・式を見直す。
- 画素ごとのループは、`for x in 0..w` の本体が次を守ると数倍速い: 外で宣言した変数に代入しない、`break` や `return` でそのループを抜けない、内側の `for` は 64 回以下の定数の範囲にする。`if`・`continue`・`while`・自作関数は使ってよい。
- エフェクトのエラーでプロセスは落ちない。そのエフェクトだけ止まり、壁紙と他のエフェクトは残る。
- 壁紙プログラムのエラーは `pack` / `check` が失敗させる。実行時はエラーをログしてその出力の壁紙を表示しない。

---

## 5. 書き方の例

### 5.1 静止画壁紙＋エフェクト

`examples/kumiko/` に完全な見本があります。

- `examples/kumiko/theme.toml`
- `examples/kumiko/effects/lantern.kaze`: `fbm2` でゆっくり流れる光の帯
- `examples/kumiko/effects/pulse.kaze`: テクスチャと `disc` / `line` の脈打つ光

### 5.2 kaze 壁紙プログラム

`examples/flow/` に完全な見本があります。静かな格子を `line` で描き、`disc` の灯りを `t` に対して周期的に動かします。

```text
// flow.kaze
const TAU = 6.2831853
const DURATION = 10.0

fn frame(t, w, h) {
    clear(0.035, 0.045, 0.075, 1)

    let nx = 12
    for i in 1..nx {
        let x = i * w / nx
        line(x, 0, x, h, 2.0, 0.16, 0.20, 0.28, 0.35)
    }
    let ny = 7
    for j in 1..ny {
        let y = j * h / ny
        line(0, y, w, y, 2.0, 0.16, 0.20, 0.28, 0.35)
    }

    let ph = t * TAU / DURATION
    for k in 0..3 {
        let ang = ph + k * TAU / 3.0
        let cx = w * 0.5 + cos(ang) * w * 0.33
        let cy = h * 0.5 + sin(ang * 2.0) * h * 0.26
        let pulse = 0.88 + 0.12 * sin(ph * 2.0 + k)
        let r = h * 0.13 * pulse
        disc(cx, cy, r, 1.0, 0.72, 0.35, 0.07)
        disc(cx, cy, r * 0.68, 1.0, 0.72, 0.35, 0.10)
        disc(cx, cy, r * 0.38, 1.0, 0.80, 0.48, 0.18)
    }
}
```

`examples/flow/theme.toml`:

```toml
format = 1
name = "flow"
version = "1.0"

[wallpaper]
program = "wallpaper.kaze"
size = [480, 270]
fit = "cover"
backdrop = "#101014"
fps = 30
duration = 10
max_steps = 16000000
```

壁紙の描画は静止画より予算を多く使うので、`max_steps` を上げないと `step budget exceeded` になることがあります。

### 5.3 電力効率のコツ

- 動く面積を小さくする。kaze 壁紙はフレーム間差分だけを再生時に適用するので、**止まっている部分は実質ゼロコスト**になる。静的な背景・格子を描いた上で、小さい光や線だけを動かすのが最も軽い。
- `size` を出力解像度より小さくする（例: 480×270）。`cover` なら `wp_viewporter` で拡大され、描画・差分・キャッシュ・転送が大幅に減る。
- 4K の出力でも、ぼんやりした光やグラデーションは小さい `size` のまま拡大するのが一番軽い。合成する GPU の負荷は内部解像度でほとんど変わらず、減るのは CPU と転送量。細い線や文字の輪郭を 1 画素単位で見せたいときだけ `size = [3840, 2160]` にする（`examples/flow` で再生 CPU は約 4 倍、転送する画素は約 49 倍）。
- `max_steps` の上限は 4K でも 16,000,000 なので、4K の全画素を `for` で回す書き方は予算を超える。4K では `line` / `disc` / `rect` で描き、画素ごとの計算は小さい `size` で行う。
- 回数や fps を下げる（壁紙は 30fps 上限、エフェクトは 15fps 上限）。
- 迷ったら `render --time` で 1 フレームの時間を測る。実機では `top -p $(pgrep okibi)` や `ps -p $(pgrep -x okibi) -o pcpu,rss` で確認する。

---

## 6. CLI 一覧

| コマンド | 説明 |
| --- | --- |
| `okibi run [--pack <file.okb>]` | Wayland デーモンとして動く。`--pack` が無ければ設定の theme |
| `okibi pack <dir> [-o <out.okb>]` | 素材ディレクトリを検証し、kaze をコンパイルして `.okb` を書き出す。`-o` 省略時は `<dir>.okb` |
| `okibi check <file.okb>` | パックを検証し、壁紙とエフェクトのコンパイル結果を表示する |
| `okibi render <file.okb> [--effect <名>] --size WxH --t <秒> -o <out.png> [--time]` | Wayland 無しで 1 フレームを PNG に描く。`--effect` 省略時は壁紙。`--time` で描画時間を stderr に出す |
| `okibi --version` | バージョン表示 |

`run` 中のシグナル:

- `SIGUSR1`: 設定とパックを読み直す（フレーム番号は 0 に戻る）
- `SIGTERM` / `SIGINT`: 終了

---

## 7. トラブルシューティング

| 症状 | 確認すること |
| --- | --- |
| `invalid pack: ...` | パックの上限超過、`format != 1`、パスの不正、参照ファイルの欠落 |
| `ファイル:行:列: unknown texture 'x'` | `[[texture]] name = "x"` があるか、`tex_r("x", ...)` の第 1 引数が文字列か |
| `ファイル:行:列: unknown parameter 'x'` | そのエフェクト/壁紙の `params` テーブルに `x` があるか |
| `ファイル:行:列: step budget exceeded` | ループが重い。`max_steps` を上げるか `scale` / `size` / fps を下げる |
| `ファイル:行:列: recursive call ...` | 関数の再帰呼び出しをやめる |
| エフェクトが表示されない | `check` でコンパイルエラーを確認。実行時のエラーは stderr に出る |
| 壁紙が真っ暗・表示されない | `okibi check` と `render`（`--effect` なし）で壁紙プログラムを確認。背景レイヤーは出力ごとに作られる |
| CPU が高い | `size` を下げる、静的部分を増やして差分を減らす、fps を下げる。キャッシュを消すと初回だけ生成が走る |
| キャッシュが古い | `rm -f ~/.cache/okibi/wall-v1-*.bin` で消すと次回再生成 |
| `wp_viewporter` / `zwlr_layer_shell_v1` が無い | Hyprland など wlr-layer-shell 対応コンポジタで実行する |

---

## 8. 参考ファイル

- `docs/design_jp.md`: 設計の全体像、性能計測、v2 以降の予定
- `examples/kumiko/`: 静止画壁紙、テクスチャ、2 種類のエフェクト
- `examples/flow/`: kaze 壁紙プログラムの見本
- `tests/kaze.rs`, `tests/cli.rs`: 言語仕様・CLI・描画の期待値（仕様の一部）
