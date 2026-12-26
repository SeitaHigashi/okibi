# okibi（熾火）

[English](README.md)

Hyprland 向けの動く壁紙アプリです。Rust で書いた 1 つのバイナリで、静止画の壁紙、`kaze` という小さな言語で書くアニメーション壁紙、小さい矩形のエフェクトを描きます。描画は CPU（wl_shm）だけで、GPU は使いません。

**試作版です。** アニメーション壁紙を別の subsurface に置き、変わった部分だけ（最大 8 矩形）をコンポジタに伝える方式を試しています。設定、パックの形式、CLI は予告なく変わることがあります。

## ビルド

Linux と Nix（flakes）を使います。実行には Hyprland が必要です（wlr-layer-shell を使います）。

```bash
nix develop --command cargo build --release
```

## 使い方

壁紙は、素材をまとめた 1 ファイルのパック（`.okb`）で渡します。

```bash
./target/release/okibi pack examples/flow -o flow.okb
./target/release/okibi check flow.okb
./target/release/okibi run --pack flow.okb
```

awww などほかの壁紙デーモンは、重ならないように止めてから動かしてください。終了は Ctrl+C か SIGTERM です。

| コマンド | 内容 |
| --- | --- |
| `okibi run [--pack <file.okb>]` | 壁紙を表示する |
| `okibi pack <dir> [-o <out.okb>]` | 素材ディレクトリを検証してパックにする |
| `okibi check <file.okb>` | パックを検証する |
| `okibi render <file.okb> [--effect <name>] --size WxH --t <秒> -o <out.png>` | Wayland なしで 1 フレームを PNG にする |

### 置き場所

| 場所 | 中身 |
| --- | --- |
| `~/.config/okibi/config.toml` | 設定（`theme`、`max_fps`、出力ごとの `theme`） |
| `~/.local/share/okibi/themes/<名前>.okb` | 名前で指定するパック |
| `~/.cache/okibi/` | アニメーションの差分キャッシュ（消しても作り直される） |

`XDG_CONFIG_HOME`、`XDG_DATA_HOME`、`XDG_CACHE_HOME` があれば、そちらを使います。

パックの作り方と `kaze` の文法は [docs/kaze-guide_jp.md](docs/kaze-guide_jp.md)、設計は [docs/design_jp.md](docs/design_jp.md) にあります。設計書は subsurface の試作より前の内容です。

## 消費電力の測定

ThinkPad L13 Gen 4、1920×1080 の外部モニタ、AC 接続。同じ 1152×720・30fps の絵を使い、60 秒 × 2 回の平均をとった CPU パッケージの電力です。

| 電源プロファイル | 静止画 | awww | okibi（試作版） |
| --- | --- | --- | --- |
| power-saver | 1.25 W | 3.48 W | 2.65 W |
| performance | 1.95 W | 4.67 W | 4.09 W |

この 1 台、この 1 つの絵での結果です。ほかの環境でも同じ差になるとは限りません。

## まだ確認していないこと

- 複数モニタ
- 壁紙アニメーションとエフェクトの併用
- 長い停止（サスペンドや画面オフなど）のあとの再開
- `SIGUSR1` による設定とパックの読み直し

## ライセンス

[MIT](LICENSE-MIT) または [Apache-2.0](LICENSE-APACHE) のどちらかを選べます。
