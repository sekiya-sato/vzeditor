# Rust VZ Editor

テキスト編集とファイル管理を 1 つのウィンドウで行う、Rust 製の GUI エディターです。Touryu Tamane 氏の [LZ Editor](https://github.com/TouryuTamane/lz-editor)（Linux 向け）をもとに、Windows 11・Linux・macOS 向けに開発しています。

![VZ Editor の画面](docs/screenshots/editor.png)

機能・キー操作・設定・ビルドの詳細は **[docs/readme_detail.md](docs/readme_detail.md)** を参照してください。

## 画面

### プロジェクトモード

`Alt+E` でフォルダーを選ぶと、左にフォルダツリー、右にエディターを並べたタブを開きます。左の「ファイルを探す…」から、ファイル名や相対パスで開けます。ツリーで `Shift`+クリックすると、`.md`・`.txt` 以外のファイルは OS の関連付けで起動し、`Ctrl`+クリックするとフルパスをコピーします。`Ctrl+W` はファイルだけを閉じ、プロジェクトタブは残します。上の星アイコン「お気に入りプロジェクト」から、登録したルートフォルダーに切り替えられます。Windows では `F4` で右のエディターの下に [agentsview](http://127.0.0.1:8080/sessions) の AI セッションを表示し、開発の様子を見ながら指示を書いて `Alt+C` で送れます。（[詳細](docs/readme_detail.md#プロジェクトモード)）

![プロジェクトモード](docs/screenshots/project.png)

### ターミナル

`Alt+K` で、編集中のファイルのフォルダーでシェルを起動します。Windows は WSL2 の既定のシェルを使います。（[詳細](docs/readme_detail.md#ターミナルと簡易ブラウザ)）

![ターミナル](docs/screenshots/terminal.png)

### ブラウザ

`Alt+B` で簡易ブラウザを開きます。URL・ファイルのパス・`localhost:3000` などを表示でき、編集中の HTML・SVG はそのままプレビューできます。（[詳細](docs/readme_detail.md#ターミナルと簡易ブラウザ)）

![ブラウザ](docs/screenshots/browser.png)

## 主な機能

- **サクラエディタ互換のキー割り当て**、VZ 風の濃紺の画面と F キーのガイド（`F1` で全キー一覧）
- **2画面ファイラー**（`Esc`。長いファイル名は F キー欄の上に全幅で表示）、複数ファイルのタブ（「ファイル」→「タブ一覧」で切り替え）、履歴・お気に入り
- **検索・置換・Grep**（正規表現・複数行。一致件数とスクロールバーの目印を表示）、対括弧の強調と移動、Rhai スクリプトのマクロ（キー操作の記録から自動生成・ファイル名や位置の取得と条件分岐・名前で開いているファイルへ切り替え・ヘルプとチェック付きの編集・ESC で停止・Undo 1 回で戻す。[使い方と全コマンド](docs/マクロの使い方.md)）、選択行の編集
- **シンタックスハイライト**（Rust / C# / Markdown / JSON / TOML / YAML / SQL / Python / XML 系）、Markdown ビュー（`Alt+P`）
- **UTF-8・Shift_JIS** の判定と指定保存、128MB 以上の**巨大ファイル**の編集（10GB も約 0.2 秒で表示）
- **プロジェクトモード・ターミナル・簡易ブラウザ**をタブとして同じウィンドウに
- **透過・最前面固定**、状態を記録して終了（`Alt+Shift+F4`）→ `Shift` 起動で復元、未保存の編集の**自動バックアップ**（異常終了後の起動で復元）
- 「ファイル」→「プロパティ」（`Alt+Enter`）で日時・サイズ・文字コード・改行コード・行数を確認し、フルパスやファイル名をコピー
- A4 印刷（ヘッダー・ページ番号の有無を選択）、Claude Code / Codex への送信など[他アプリ連携](docs/readme_detail.md#他アプリ連携)
- Linux の端末内で使える[端末モード](docs/readme_detail.md#linux-の端末で編集する)（`vz --tm`。GUI を開けない環境では自動で切り替え）

一覧は [docs/readme_detail.md の「主な機能」](docs/readme_detail.md#主な機能)にあります。

## 動作環境

| OS | 確認状況 |
| :--- | :--- |
| Windows 11（x86_64） | 実機で確認 |
| Linux（Ubuntu 22.04 以降、x86_64 / aarch64） | WSL2 で確認 |
| macOS（Apple Silicon） | GitHub Actions でのビルド・テストのみ（実機は未確認） |

## 入手

[Releases](https://github.com/sekiya-sato/vzeditor/releases) に、`v` で始まるタグごとに各 OS 向けのビルドを公開しています（GitHub Actions で自動ビルド）。

| ファイル | 対象 |
| :--- | :--- |
| `vz-windows-x86_64.exe` | Windows 11 |
| `vz-macos-aarch64` | macOS（Apple Silicon） |
| `vz-linux-x86_64` / `vz-linux-aarch64` | Linux |
| `*.deb` / `*.rpm` | Ubuntu・Debian / Fedora など（`/usr/bin/vz` とデスクトップ登録） |
| `SHA256SUMS.txt` | 各ファイルのハッシュ値 |

## 使い方

```text
vz [オプション] [ファイル[:行[:桁]]...]
```

ファイルを省略すると空の編集画面で起動します。ファイル名の後に行・桁（1 始まりの数値）を付けると、その位置を開きます。

| 例 | 開く位置 |
| :--- | :--- |
| `vz a.txt` | `a.txt` |
| `vz a.txt:10` | `a.txt` の 10 行 |
| `vz a.txt:10:23` | `a.txt` の 10 行 23 桁 |
| `vz "b a.txt"` | `b a.txt`（空白を含む名前） |

Windows では `:` を含むファイル名（`b:a.txt` など）は使えません。

`vz --version` でバージョンを表示します。オプションとキー操作は [docs/readme_detail.md](docs/readme_detail.md#起動) を参照してください。

ソースからのビルドは `cargo build --release` です（必要なツールは[ビルドと開発](docs/readme_detail.md#ビルドと開発)）。

## ライセンス

MIT License（[LICENSE](LICENSE)）。同じ表示を About ダイアログにも載せています。

```text
Copyright (c) 2026 Touryu Tamane
Copyright (c) 2026 Sekiya Sato
```

## 謝辞

原作 LZ Editor を開発した Touryu Tamane 氏に感謝します。

Special thanks to Touryu Tamane and the contributors of LZ Editor.
