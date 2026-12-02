# 路線圖

## 已定的決定

- 名稱：Sideinstall Web（2026-11-30）。程式裡的 `siw-` 前綴沿用。
- 授權：MIT（2026-11-30）。網頁內 anisette 的模擬器模組因為 unicorn 是 GPLv2，放在另一個 repo。
- Repo（GitHub 組織 `sideinstall`）：[SideInstall](https://github.com/sideinstall/SideInstall) 放原始碼（網頁、engine、工具、文件）；[sideinstall.github.io](https://github.com/sideinstall/sideinstall.github.io) 放建置好的網站（先在本機 `scripts/publish-site.sh` 建置、複製後 push，之後再改成 GitHub Actions）；[AnisetteEngine](https://github.com/sideinstall/AnisetteEngine) 放網頁內 anisette 模組（GPLv2，S5 暫停中）。2026-11-30 再加兩條：
  - [WISPProxy](https://github.com/sideinstall/WISPProxy)：通用的 Wisp proxy（模式 B），放在任何 iPhone 連得到、又能上網的網路上（家裡的 Linux、VM、VPS、tailnet）。原本在 SideInstall 的 `relay/` 都搬過去。2026-12-02：`--tailnet`、`--lan` 和出口（local 或 `--exit-node` 指定的 tailnet 出口節點）改成三個獨立的設定；relay 保持通用，加上 Wisp v2 的 socket 擴充（listen、UDP、網卡列表，由 `allow.listen`／`allow.udp` 規則把關）和 WebRTC 入口（`--rtc`，不用憑證），網頁「無線配對 › 直接」用這些通用操作配對。網頁跟 relay 之間只走 Wisp（WebSocket 或 WebRTC），主機清單和狀態也改走 Wisp 的「relay 資訊」擴充，不用 HTTP API。`--pairing` 是只給配對用的模式，取代 Rust 版小幫手；`swift/wisp-relay.swift` 是 iPad 版（只給配對／完整 relay），取代 Swift 版小幫手；relay 那台擋掉連入時，網頁顯示 answer，讓 relay 先打洞。
  - [PairingHelper](https://github.com/sideinstall/PairingHelper)（2026-12-02 退役，由 WISPProxy 的 `--pairing` 和 Swift relay 取代）：mDNS relay（配對小幫手），必須跟 iPhone 在同一個 L2 網路。2026-12-01 加了 Rust 版（用網頁連進來的網卡、過濾不能用的位址、印出 QR code），網頁第 1 步用它；Windows 版點兩下執行。同一天連同 Swift 版（Mac、iPad，原本在網站 repo）搬到自己的 repo，連歷史一起；執行檔放在它的 GitHub release，網站只留 `helper.sh`（安裝腳本）和 `pair-helper.swift` 兩個短網址。iOS（rootshell）版不做。
  - 2026-12-01：掃 QR code 打開的網頁經 WebRTC 直接在區網連小幫手（小幫手是 ICE-lite，offer 放在 QR code 裡，answer 不用送回去），配對不再需要 Tailscale 或 Wisp。tailscale-web 走不通的原因：iPhone 當出口節點時，Tailscale 一定會擋掉私有 IPv4 和出口節點自己所在的網段（[architecture.md](architecture.md) 第 5.4 節）。同一天砍掉 shell 版 `pair-helper.sh`（沒有用得到的情境）；Swift 版要跟著改成 WebRTC。極簡模式（iOS 上用發包 App 送 mDNS、加一個跑 socat 的 App）保留，它走輸入位址的 TCP 路線。
- 網頁也做配對（「取得 pairing file」分頁，2026-11-30 決定，取代原本「網頁不做配對」的決定）：區網裡要有一台電腦、VM 或 iPad 跑一個 relay，網頁經它廣播 mDNS、等 iPhone 連進來，其他都在網頁裡（[architecture.md](architecture.md) 第 5.4 節）。
- 主要路線只依賴 Apple 內建 App 加 VPN 類 App。rootshell、iSH 這類會執行程式碼的 App 只當備案。
- 連線方式：
  - 模式 A：瀏覽器內的 Tailscale（tailscale-web）。預設選項。
  - 模式 B：Wisp relay。網頁和 relay 之間走 L4 的 Wisp；relay 用自己寫的輕量 TCP 堆疊和連線表連 iPhone。
  - 模式 C：以後再做的本機 App。
  - 自架 DERP 不放進網頁設定，只寫在文件裡。
- 狀態能存 localStorage 就存，另外提供「匯出狀態」和「匯入狀態」。
- 大檔案要先提醒：用預估時間當門檻，並且支援續傳。
- 開源。網域的續費每年不超過 20 美元。
- 程式架構（[code-architecture.md](code-architecture.md)）：
  - 核心用 Rust 編成 WASM，跑在 engine Worker 裡：裝置協定用 idevice 的 `wasm` feature，Apple API 用 isideload 的 `wasm` feature。
  - Wisp 自己寫（`wisp-proto`，MIT），網頁和 relay 共用。
  - Apple 流量在 Worker 裡攔截 `fetch`，改走 Wisp，在網頁裡做 TLS。不用會解開 TLS 的 CORS 代理。
  - UI 用 Svelte 5，依視窗寬度切換手機、平板、電腦的版面（[code-architecture.md](code-architecture.md) 第 10 節）。
- anisette 是一個設定：填 anisette 伺服器的網址（預設 `new.ani.sidestore.io`），或選「在本機算」再填 Apple 函式庫和模擬器的網址（預設分別是 Apple 自己的 APK 和我們 fork 的模擬器）。「在本機算」目前標成不能用。
- WISPProxy 內建一份給本專案用的放行範本（`sideinstall`），用 build tag 控制，預設帶（`-tags no_sideinstall_template` 拿掉）；以後 iOS 上架版的 relay 不帶。

## 待決定

| 項目 | 選項 | 建議 |
|---|---|---|
| 網域 | 見 [architecture.md](architecture.md) 第 13 節 | 程式沒有寫死（2026-12-01），換網域只要重新發佈 |
| 獨立的配對工具（Swift Playgrounds、rootshell 腳本） | 還做／不做 | 網頁能配對之後可能用不到，先不做 |
| relay 先做哪個版本 | Go tsnet 原型／直接寫 Rust 可攜版 | 先做 Go 原型驗證模式 B，再寫 Rust 版 |
| 公開的 Wisp 中繼 | Cloudflare Worker／VPS | Cloudflare Worker，網際網路規則跟 `sideinstall` 範本一樣，放在子網域 |
| anisette | 公開的 v3 伺服器／自架 anisette v3 伺服器／anisette-js（在瀏覽器裡模擬） | M1 先用公開的 Mac 版 v3 伺服器（預設 `new.ani.sidestore.io`），設定裡可以改成自架的網址。失敗時要不要改試非 SideStore 的 Mac 版伺服器還沒定。在網頁裡算技術上可行（Apple 的檔案從 Apple 的 CDN 分段下載，模擬器做成 GPLv2 的獨立模組），但它跑的是 Android 版函式庫，Apple 從 2026-11-25 起不給這種 anisette 開發者權限，S5 暫停到 Apple 重新接受為止（[code-architecture.md](code-architecture.md) 第 8、14 節） |
| 虛擬 iPhone | 重建 vphone／只用真機 | 先用真機。vphone 等確認網路和簽章行為後再說 |

## 里程碑

每個里程碑都要先達到「完成條件」才往下做。

2026-11-30：M0–M3、M5、M6 和 M4 的 tailscale-web 部分，程式都先寫好了，接下來逐一在真機、真 Apple ID 上除錯，對完成條件。還沒寫的是 M4 的串流簽署和續傳、大檔案提醒，以及 M7。進度見 [code-architecture.md](code-architecture.md) 第 14 節。

### M0 骨架和裝置路線

- 先做 spike S1–S3（[code-architecture.md](code-architecture.md) 第 14 節）。任何一項失敗，都要先回頭改架構。
- 取得 pairing file：在網頁裡配對，開發時用這台 Mac 當區網小幫手。手上還沒有測試機的 pairing file，所以先做這個，S1 的真機測試再用它產生的檔案。
- 建立專案骨架：網頁、Rust workspace，Rust 加上 `wasm32` target 和 wasm-pack。
- 定義 `Dialer`，先接開發橋接（只綁 localhost 的 Wisp 伺服器）。
- 用 idevice 的 `wasm` feature 把配對驗證、tunnel、RSD 編成 WASM。
- 實作找配對埠（先試 49152，被拒就往上逐一試）。
- **完成條件**：iPhone 的 Safari 經開發橋接和 Mac 小幫手完成配對、拿到 pairing file，再用它完成配對驗證，列出 RSD 的服務清單。

### M1 Apple 帳號

- 登入、雙重認證、anisette v3、開發憑證、App ID、描述檔。
- 開發時在本機跑 Wisp 伺服器，只放行 Apple 主機。
- 要用測試專用的 Apple ID。
- **完成條件**：在 Mac Safari 裡登入，並下載到一份描述檔。

### M2 簽署和安裝

- 在 WASM 裡簽署 IPA，先只處理小檔。
- AFC 上傳到 `/PublicStaging`，用 installation_proxy 安裝。
- 只換描述檔的續簽（misagent）。
- **完成條件**：從 Mac Safari 經開發橋接，把一個小 IPA 裝到真 iPhone 上並能打開；再只換描述檔把到期日延後。

### M3 狀態和提醒

- vault（加密）、匯出和匯入、App 清單、到期倒數、`.ics`、捷徑提醒。
- 呼叫 `navigator.storage.persist()`，並提醒使用者定期匯出。
- **完成條件**：匯出後清掉網站資料，再匯入，不用重新登入就能續簽。

### M4 模式 A 和大檔案

- tailscale-web 後端：登入、從 netmap 選裝置、診斷頁顯示走哪條路。
- 在 iPhone 的 Safari 上自己連自己，跑完整流程。
- 串流簽署器：可以重現輸出、支援續傳，並讀寫 OPFS。
- 大檔案提醒：測速、預估時間、門檻、Screen Wake Lock。
- **完成條件**：只用 iPhone 的 Safari 和 Tailscale App，裝好一個 500 MB 以上的 IPA；中途斷線一次後能續傳完成。

### M5 模式 B：Go 原型

- [WISPProxy](https://github.com/sideinstall/WISPProxy)（Go、tsnet）。已寫好：Wisp v1／v2、設定檔白名單（tailnet 用 IP、網際網路用網域）、`--acme`、`--tailnet`、`--tls-cert`、反向代理後面、`--dev`、`/api/status`、`/api/peers`（tailnet 節點，或用 mDNS 找區網裡的 Apple 裝置；網頁拿來填 iPhone 的 IP 選單）。還沒做：Wisp v2 的密碼驗證、speedtest、設定連結和 QR code。
- relay 不含本專案專用的邏輯；Apple 主機清單只放在內建的 `sideinstall` 範本裡，用 build tag 控制。設定檔格式和 WISPProxy 裡的 Rust 版 `relay-config` 一樣。
- **完成條件**：relay 跑在 Mac 或 VPS 上，iPhone 的 Safari 經由 relay 完成安裝，並量到直連時的速度。

### M6 來源和更新

- 讀 AltStore / SideStore 的 source JSON、比對版本、下載、更新。
- 處理 GitHub Releases 沒有 CORS 的情況。
- **完成條件**：加一個 source，偵測到新版並更新成功。

### M7 Rust 可攜 relay

- sans-IO 核心：控制協定、DERP、disco、WireGuard、TCP、ACME、TLS、Wisp。
- 轉接層：iOS App（`BGContinuedProcessingTask`）、iSH（`i586-unknown-linux-musl`）、WASM。
- **完成條件**：relay 跑在同一支 iPhone 上，經直連完成一次安裝。

### 之後

- 模式 C 的本機 App：要組織帳號，還要先決定憑證方案。
- 增量安裝（`ShadowParentKey`）的逆向研究。

## 待驗證

| 項目 | 在哪裡測 | 影響 |
|---|---|---|
| 同一支 iPhone 上兩個 tailnet 節點能不能直連 | M7，真機 | 模式 B 在 iPhone 上跑時的速度 |
| tailscale-rs 的 disco 夠不夠讓 Tailscale App 改走直連 | M7 | 同上 |
| tailscale-web 在瀏覽器裡怎麼選 home region | M4 | 模式 A 配自架 DERP 的效果 |
| DERP 實際速度、jktcp 的視窗大小 | M4 | 大檔案的預估時間 |
| `BGContinuedProcessingTask` 送出後開回 Safari，任務還在不在；進度停住多久會被收回 | M7 | iOS relay App 能不能成立 |
| 捷徑自動化叫起 App，算不算使用者操作 | M7 | 半自動續簽 |
| iPhone 當出口節點，給同一支手機的網頁轉送 Apple 流量 | M4 | 模式 A 能不能完全不用我們的伺服器 |
| Safari 接不接受 Let's Encrypt 的 IP 憑證 | M5 | 沒網域時的 relay 和 DERP |
| installation_proxy 能不能直接安裝 `.app` 資料夾 | M2 | 上傳方式的選擇 |
| 網頁經 Wisp 探測配對埠的速度 | M5 | 要不要做 relay 的通用探測 API |
| iSH 裡 relay 的速度 | M7 | iSH 值不值得支援 |
| relay App 的審查 | M7 | 上架 |
| vphone 能不能當 Stage 2 的測試目標 | 有需要時 | 少拿真機 |
