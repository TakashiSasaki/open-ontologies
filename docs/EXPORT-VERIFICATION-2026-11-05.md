# 閲覧用エクスポートの公開・検証記録 — 2026-11-05 UTC

Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)

公開URL: https://open-ontologies.moukaeritai.work/ontologies/

## 固定した実装とデータ

- 生成コード: `1d2623e45ad404b346292e4bbf6037dfcbef801a`。
- 生成物のGitコミット: `b842a88e3d1be6713e1184b5d8dfbf6d6cf7bbb6`。
- RDF SHA-256: `6cd3b3d0ac4643c4c94c09894bbaa12650615bbe9c23f64f347343bef7392e07`。
- 選択範囲: デフォルトグラフ。3,881クワッド、881項目（匿名ノードを含む）。
- N-Quads: 497,535バイト。名前付きグラフはこの本番スナップショットにはない。
- 本体: `2.1.0+local.a74f122c8826`、Arm64イメージID
  `sha256:93989cb0f72dc52eb46d32ccfd0b0203e7a6e6fc1b609cd2920da7eadb23e4b0`。
- ホスト: Ubuntu / aarch64、Linux `6.17.0-1011-oracle`、glibc 2.39。
- 生成環境: CPython 3.14.6、PyOxigraph 0.5.13、RDFC-1.0。
- ブラウザ: Playwright 1.64.1、Chromium `151.0.7922.34`。

作業開始時の簡単な確認では141件だったが、実出力の前の取得時点では3,881件になっていた。
実出力前後の読み取り結果と、公開HTTPSから取得したRDFを正規化して照合し、
すべて上記のハッシュに一致した。この作業の生成処理は読み取り専用である。

## 検証結果

- `make check` 成功。Python構文、JS構文、12件の独立した合成データテスト。
- 合成データでは、名前付きグラフ、空白ノードの再ラベル、言語/型付きリテラル、
  危険なHTML/URL、変更・削除、同一入力、取得エラー、制限超過、未コミット変更、
  リンク/アンカー欠損、不変リリースの改変検出、公開前の履歴競合を確認。
- 公開N-Quadsの内容は選択した本番RDF全件と一致。グラフ別TurtleとN-Quadsの
  トリプル一致も検証。内部リンク、アンカー、全出力ファイルのハッシュも検証。
- 同一内容を再出力し、変更ファイル0、新規コミットなし、公開コミットも同一。
- 最終の変更出力は約5.26秒、再出力は約5.11秒。ホスト負荷とデータ内容で変動する。
  これは3,881件での実測であり、大規模データの性能保証ではない。
- HTTPSでHTML、RDF、マニフェスト、サイトマップ、robotsの応答とMIMEを確認。
  `/ontologies` は `/ontologies/` へリダイレクト。
- `/ontologies/.git/config`、生成コード、実行設定、`/api/stats` は404。
- デスクトップと390pxモバイルで検索・詳細遷移・横方向のはみ出しなしを確認。
  最初のモバイル検証で長い名前空間リンクのはみ出しを検出し、折り返しを修正。
- ブラウザ検証の待機処理が既存CSPのeval制限に抵触したため、検証側を修正。
  サイトのCSPを緩めずに全ブラウザ検証を完了した。
- 既存PWAのオフライン表示、クリップボード、インストール案内を確認。
  エクスポートをPWAキャッシュへ保存せず、閲覧ページから生のAPI/MCPを呼ばない。
  最終ブラウザ実行のコンソールエラーなし。全ブラウザのインストール保証ではない。
- Caddyは全体設定を検証してreloadのみ。本体・アダプター・プロキシ・トンネルは
  再起動・変更せず、各サービスのactiveとコンテナの継続稼働を確認。

## 運用と残る範囲

生成コードはこのサイトリポジトリ、出力履歴は
`/data/open-ontologies-exports/main/content/`、配信コピーは
`/data/service-exports/open-ontologies/releases/<export-commit>/`。
`current` のリンク切り替えで完成済み内容だけを公開する。

実行設定: `/home/ubuntu/mcp-services/open-ontologies/export-web.json`。
公開状態記録: `/home/ubuntu/mcp-services/open-ontologies/WEB-EXPORT.json`。
検証証拠: `/data/service-builds/open-ontologies-web-export-evidence/`。
本体のSQLite・RocksDB、認証情報、ログは出力履歴へ含めていない。

起動スケジュールとGitHubへのpushは未設定。手動コマンドはREADME参照。
クローラーには `/ontologies/` を許可して子サイトマップを案内し、API/MCP等は除外。
検索エンジンによる実際の巡回・インデックス登録までは確認していない。

初版の取得は選択グラフの全件読み取りであり、変更フィードではない。
構造変更による空白ノードIDの変化、推論済み/明示トリプルの区別、
取得間隔の途中の変更の完全追跡をこの出力履歴が保証するものではない。
大規模化への本体変更フィードは `EXPORT-PLAN.md` の次段階として残す。
