# Nix構成

## flakeの入口

- `flake.nix`をNixのroot entryにする。
- `flake.nix`が`outputs.nix`を読み込む。
- `outputs.nix`を実際のoutputs定義にする。

## flake-file

- flake-fileがrootの`flake.nix`を宣言・生成する。
- `nix/modules/flake-file.nix`をflake-fileの設定にする。
- rootの`flake-file.nix`を生成時のcarrierにする。
- 通常のflake評価ではrootの`flake-file.nix`を評価しない。
- `nix run .#write-flake`でrootの`flake.nix`を再生成する。
- `outputs.nix`が生成されたappsを統合するためだけにrootの`flake-file.nix`を再評価する。

## Blueprint

- `flake.nix`と`nix/modules/flake-file.nix`でBlueprintのflake入力を配線する。
- `outputs.nix`がBlueprintを`prefix = "nix/"`と対象system付きで初期化する。
- Blueprintが`nix/`以下を規約に従って発見する。
- Blueprintがホスト、モジュール、Home設定からflake outputsを組み立てる。
- `outputs.nix`がBlueprintのoutputsに独自のoutputsを追加する。
- Blueprintは評価時のdirectory-to-output mappingを担当する。
- `outputs.nix`が自動発見できないcache bootstrapとconfiguration buildを追加する。

## bootstrap

- `scripts/bootstrap.sh`を初回と2回目以降の共通の入口にする。リポジトリで唯一のシェルスクリプトにする。
- 入口がNixの導入とcheckoutの取得を行い、既存のNixとcheckoutは再取得しない。
- `scripts/bootstrap.sh --install-nix-only`はNixの導入だけで終える。CIのWSLで使う。
- 入口は`nix-command`と`flakes`を有効にする。新規導入時は`NIX_EXTRA_CONF`で`/etc/nix/nix.conf`に書き込む。
- 呼び出し元の`NIX_EXTRA_CONF`は無視し、インストーラーには機能の設定だけを渡す。アクセストークンなどを`/etc/nix/nix.conf`に書き込まないため。
- インストーラーとその取得に使う`curl`には`NIX_CONFIG`を渡さない。プロキシやCA証明書の環境変数はそのまま渡す。
- ScalrとMinecraftメタデータのHTTP取得は`curl`ではなくRustの`ureq`（rustls、`socks-proxy`有効）で行う。ルートCAはOSの検証機構（macOSはSecurity framework、Linuxはシステムのルート証明書）を使う。`CURL_CA_BUNDLE`、`SSL_CERT_FILE`、`NIX_SSL_CERT_FILE`はmacOSでは効かない。Linuxの`SSL_CERT_FILE`と`SSL_CERT_DIR`の扱いはplatform verifierに従う。
- プロキシはureqの標準動作に従う。`ALL_PROXY`、`HTTPS_PROXY`、`HTTP_PROXY`（小文字も可）の順に読み、curlと異なりプロトコル別の変数より`ALL_PROXY`を優先する。`NO_PROXY`の照合はureq標準で、curlのCIDRやドメイン境界の一致とは異なる。設定されたプロキシ変数が不正な値なら直接接続せずに失敗する。`.curlrc`は参照しない。
- Scalr APIはHTTPSのみ、リダイレクトなし、名前解決と接続に各10秒、全体60秒で取得する（curlの接続10秒は名前解決を含むため、最大で合計20秒になりうる）。Minecraftのメタデータもhttpsのみで、リダイレクトを最大50回追う（curlと異なり、httpsからhttpへのダウングレードは失敗させる）。4xx/5xxは本文を読まずに失敗する。本文は64MiBまで読む。
- Linuxでは、x86_64のWSL上でsystemdが動くUbuntuでなければ、Nixの導入より前に停止する。
- ファイルから実行した場合は、そのスクリプトを含むcheckoutを使う。パイプで実行した場合は、ghqの既定のパスを使う。
- Nixの導入後、nixpkgsの`git rev-parse --show-toplevel`でcheckoutのrootを確かめる。
- 既存のcheckoutは自動で更新しない。`nix/bootstrap`がない古いcheckoutでは、更新を促して停止する。
- `--dry-run`や選択の取り消しでも、ツールの起動前にNixの導入、checkoutの取得、ツールのビルドが起こりうる。
- rootの`Cargo.toml`と`src/`をRust製bootstrapツールにする。
- `nix/bootstrap/package.nix`がツールのビルドを定義する。許可リストのファイルだけをNix storeへコピーする。
- `src/`にモジュールを追加したら、`nix/bootstrap/package.nix`の`sourceFiles`も更新する。
- 入口は`nix build --file nix/bootstrap`でツールをビルドする。flakeを評価せず、`flake.lock`のnixpkgsを使う。checkout全体をNix storeへコピーせず、R2の認証前でもビルドできる。
- Blueprintが`nix/packages/bootstrap.nix`を`packages.<system>.bootstrap`として公開する。
- ツールがホスト、ユーザー、ステップを対話的に選ぶ。`--non-interactive`とオプションで選択を非対話にする。ステップ自体はsudoのパスワードやYubiKeyの操作を求めることがある。
- ツールは依存するステップが欠けた選択と、実行中のプラットフォームやユーザーに合わないホストを拒否する。
- ツールは選んだステップを1つのプロセスで順に実行し、認証情報やビルド結果をステップ間で引き継ぐ。
- 認証情報は起動時の環境変数からだけ読み込む。子プロセスには引き継がず、必要なコマンドだけに明示的に渡す。対象は`TF_TOKEN_*`、`NIX_CACHE_PRIVATE_KEY`、`NIX_CACHE_PRIVATE_KEY_FILE`、`GH_TOKEN`、`GITHUB_TOKEN`、`AWS_ACCESS_KEY_ID`、`AWS_SECRET_ACCESS_KEY`、`AWS_SESSION_TOKEN`、`NIX_EXTRA_CONF`。
- `NIX_CONFIG`は`access-tokens`を含みうる。呼び出し元の値は`nix`と`nix-*`だけに渡す。ほかの子プロセスには`extra-experimental-features = nix-command flakes`だけを渡す。
- `bootstrap step <番号|名前>`は、選択や依存の確認なしで1つのステップを実行する。入力は従来のステップと同じ環境変数から読む。確認やホストの検証を省くため、`GITHUB_ACTIONS=true`のときだけ実行する。CIが使う。
- CIは`nix build --no-link --print-out-paths --file ./nix/bootstrap`でツールをビルドし、出力の`bin/bootstrap`を実行する。`nix run --file`は、Nix 2.34では`nix/bootstrap`の関数を呼び出せないため使わない。
- 070の後、ツールは有効化した世代のパッケージディレクトリを`PATH`の先頭に加える。後続のステップが同じ実行の中で`nvim`や`rustup`を使える。macOSではsystemの`etc/profiles/per-user/<user>/bin`と`sw/bin`、WSLではHome Managerの`home-path/bin`を使う。シェルの初期化ファイルは読まない。
- 030と080がsudoで実行するrootの`nix`には`--extra-experimental-features nix-command`を渡す。sudoが`NIX_CONFIG`を引き継がないため。
- 060、080、081は`git+file://`参照でflakeをビルドする。
- CIの`--depth 1`のcheckoutでも評価できる。ただし、flakeで`self.revCount`を参照すると、shallow repositoryではNix 2.36が失敗する。参照を追加するときは`?shallow=1`を検討する。
- Nix storeには、Gitが追跡するファイルだけを取り込む。未コミットの変更と`git add -N`したファイルは含め、未追跡、ignore対象、`.git`は含めない。
- Gitのcheckoutやworktreeのrootでなければ失敗する。新しいファイルは`git add`か`git add -N`してから実行する。
- 080と081は、`NIX_CACHE_TARGET`に`git+file:///<絶対パス>[#<属性>]`と`github:<owner>/<repo>[/<ref>][#<属性>]`だけを受け付ける。認証情報、クエリ、パーセントエンコーディングを含む参照や、`path:`、`git+https://`、`git+ssh://`、tarball、registry名、裸のpathは、Nixを実行する前に拒否する。値は表示しない。

## agenix

- `flake.nix`と`nix/modules/flake-file.nix`でagenixのflake入力を配線する。
- `nix/modules/darwin/nix-cache.nix`がagenixのDarwin system moduleを読み込む。
- `nix/modules/home/secrets.nix`がagenixのHome Manager moduleを読み込む。
- agenixが`secrets/`の暗号化ファイルを管理する。
- `age-plugin-yubikey`とYubiKey identityで暗号文を復号する。
- `nix/home/k0ch4nx/secrets.nix`が環境変数用の暗号文をHome Managerのsecretへ割り当てる。
- `nix/home/k0ch4nx/ssh.nix`がSSH用の暗号文をHome Managerの配置先へ割り当てる。
- Home Manager activationがagenixを実行し、環境secretをZsh設定へ書き込む。
- Zsh起動時に環境secretをexportする。
- WSLは永続的なagenix systemdサービスを無効にし、Home Managerの対話的activationで実行する。
- agenixはactivation時のsecret handlingを担当する。Blueprintのoutput評価とは分離する。
- 実際の鍵やsecretの値はドキュメントに記載しない。

## ホスト

- `nix/hosts/macbook-pro/`にmacOSホストを定義する。
- DarwinのシステムモジュールとHome Managerのユーザー設定を読み込む。
- `nix/hosts/ubuntu-wsl/`にWSLホストを定義する。
- system-managerのシステム設定とHome Managerのユーザー設定を読み込む。
- `outputs.nix`がホストごとのconfigurationを公開する。

## モジュール

- `nix/modules/darwin/`にDarwin共通モジュールを置く。
- `nix/modules/system-manager/`にWSLのシステム共通モジュールを置く。
- `nix/modules/home/`にHome Manager共通モジュールを置く。
- ホスト固有の設定から共通モジュールを`imports`する。

## 共通Home設定

- `nix/home/k0ch4nx/default.nix`を共通Home設定の入口にする。
- 共通のHome Managerモジュールとユーザー設定を読み込む。
- macOS固有の設定は`nix/modules/home/darwin/`に置く。
- WSL固有の設定は`nix/modules/home/wsl/`に置く。
- 各ホストのHome設定が共通設定とOS固有設定を組み合わせる。

## ライブラリとヘルパー

- `nix/r2-cache.nix`でキャッシュ設定を共有する。
- `nixpkgs.lib`の関数で属性集合や出力を組み立てる。
- モジュールの`lib`で設定の結合と評価順を制御する。
- flake-fileを生成ヘルパー、Blueprintをoutput発見ヘルパーとして使う。
