# Sideinstall Web

在 iPhone 的 Safari 裡取得 pairing file，然後簽署並安裝 IPA、續簽、提醒到期、檢查來源更新的網頁工具。目標是 iOS 27，不需要越獄。

配對也在網頁裡做：同一個 Wi-Fi 上要有一台電腦或 VM 跑一行指令，只負責廣播 mDNS 和轉送一條連線；金鑰、配對碼和 SRP 都在網頁裡（[docs/architecture.md](docs/architecture.md) 第 5.4 節）。也可以匯入 idevice_pair、iLoader、SideStore 這些工具產生的 pairing file。

## 文件

| 文件 | 內容 |
|---|---|
| [docs/architecture.md](docs/architecture.md) | 範圍、原則、系統架構、連線模式、裝置協定、簽署、儲存、提醒、來源、大檔案 |
| [docs/code-architecture.md](docs/code-architecture.md) | 程式架構：執行緒、目錄、crate、介面、資料格式、建置、授權、spike |
| [docs/wisp-relay.md](docs/wisp-relay.md) | Wisp relay（模式 B）已搬到 [sideinstall/WISPProxy](https://github.com/sideinstall/WISPProxy) |
| [docs/testing.md](docs/testing.md) | 測試計畫和開發環境 |
| [docs/roadmap.md](docs/roadmap.md) | 里程碑、已定的決定、待驗證事項 |
| [docs/competition.md](docs/competition.md) | 競品比較、優勢與劣勢、目標使用者 |

## 開發

需要 rustup（含 `wasm32-unknown-unknown` target）、wasm-bindgen-cli（版本要跟 `Cargo.lock` 裡的 wasm-bindgen 一樣）、Go（`third_party/tailscale-web/go.mod` 寫的版本以上，編模式 A 用的 tailscale-web）、Node 20.19 以上。

```bash
npm install
```

```bash
npm run build:engine
```

```bash
npm run build:tailscale
```

```bash
npm --workspace web run dev
```

打開 `http://127.0.0.1:5173`。用 iPhone 配對、連線的測試步驟見 [docs/testing.md](docs/testing.md) 第 9、10 節。

建置網站並複製到 sideinstall.github.io 的本機 clone（之後在那邊 commit、push）：

```bash
sh scripts/publish-site.sh ../sideinstall.github.io
```

| 路徑 | 內容 |
|---|---|
| `crates/siw-net` | 把 JS 的連線接成 idevice 用的串流 |
| `crates/siw-http` | HTTP/1.1、TLS（rustls）、WebSocket，連線由 JS 提供 |
| `crates/siw-apple` | Apple ID 登入、雙重認證、anisette v3、開發者服務 |
| `crates/siw-sign` | 讀 IPA、簽署、CSR、PKCS#12 |
| `crates/siw-engine` | 編成 WASM 的核心：配對、裝置工作階段、安裝和續簽流程 |
| `web/` | Vite + Svelte 5 網頁，engine 跑在 Worker 裡 |
| `third_party/tailscale-web` | 我們自己編的 tailscale-web（MIT）：多了 UDP、ICMP echo、traceroute 探測和結構化的節點清單，見它的 README |
| `tools/dev-bridge` | 開發用的 WebSocket 轉 TCP 橋接（不會上線） |
| `tools/bg-test` | Safari 背景執行測試（不會上線） |

## 狀態

配對、Apple 登入、簽署、安裝、續簽、來源、狀態和兩種連線方式（tailscale-web、Wisp relay）的程式都寫好了，正在真機和真 Apple ID 上除錯。目前測過的只有單元測試、和假 iPhone 跑到配對的 M4。進度見 [docs/code-architecture.md](docs/code-architecture.md) 第 14 節。

## 相關 repo

| Repo | 內容 |
|---|---|
| [sideinstall/SideInstall](https://github.com/sideinstall/SideInstall) | 這個 repo：網頁、engine、工具、文件 |
| [sideinstall/sideinstall.github.io](https://github.com/sideinstall/sideinstall.github.io) | 建置好的網站，https://sideinstall.github.io （`scripts/publish-site.sh` 產生），也放配對小幫手的安裝腳本 `helper.sh` 和 Swift 版的副本 |
| [sideinstall/PairingHelper](https://github.com/sideinstall/PairingHelper) | 配對用的區網小幫手：Rust 版和 Swift 版的原始碼，執行檔放在它的 Releases |
| [sideinstall/WISPProxy](https://github.com/sideinstall/WISPProxy) | Wisp relay（模式 B）：放在 iPhone 連得到、又能上網的網路上 |
| [sideinstall/AnisetteEngine](https://github.com/sideinstall/AnisetteEngine) | 在網頁裡算 anisette 的選用模組（GPLv2，暫停中） |

## 授權

MIT，見 [LICENSE](LICENSE)。從其他專案改寫的程式碼列在 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。
