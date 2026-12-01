# 架構

## 1. 範圍

**做的事：**
- 取得 pairing file：在網頁裡配對，區網上另一台電腦或 VM 只負責廣播和轉送（第 5.4 節）。也可以匯入別的工具產生的檔案。
- 經由 VPN 類 App 連到 iPhone 自己的 remotepairingd。
- 登入 Apple 帳號、管理開發憑證、App ID 和描述檔。
- 在網頁裡簽署 IPA，上傳並安裝。
- 續簽（優先只換描述檔）、到期提醒、來源（source）和更新檢查。
- 狀態存在瀏覽器裡，可以匯出、匯入。

**不做的事：**
- 不依賴任何會執行程式碼的 App 當主要路線（見下一節）。

## 2. 設計原則

1. **主要路線只依賴 Apple 內建 App（Safari、設定、檔案、捷徑）加 VPN 類 App**（Tailscale、NetBird、WireGuard、LocalDevVPN 這類）。rootshell、iSH 這類會執行程式碼的 App 隨時可能因為 App Store 審查準則 2.5.2 被下架，只能當備案。
2. **pairing file 來源不限。** 除了網頁自己配對，也接受 idevice_pair、iLoader、SideStore 匯出的檔案。
3. **中繼不碰機密。** 中繼只看得到加密過的資料：配對驗證本身是加密的，tunnel 是 TLS-PSK，Apple 的流量在網頁裡自己做 TLS。pairing file、Apple 帳號和憑證私鑰都不離開網頁。
4. **網域一旦定了就不換。** 儲存空間和 passkey 都綁在 origin 上，換網域等於所有使用者的資料歸零。
5. **Safari 分頁是基準。** 加到主畫面是加分項，不能是必要條件。

## 3. 系統架構

```mermaid
flowchart LR
  subgraph phone[iPhone]
    S["Safari 網頁<br/>UI・簽署・裝置協定"]
    T["Tailscale App<br/>（Network Extension）"]
    R[remotepairingd]
  end
  D[("DERP")]
  W["Wisp relay<br/>（另一個 tailnet 節點）"]
  P["Wisp 中繼<br/>（Apple 主機白名單）"]
  A[Apple 伺服器]

  S -- "模式 A：tailscale-web 走 WebSocket" --> D --> T
  S -- "模式 B：wss 連 relay 的 100.y" --> T
  T <-- WireGuard --> W
  T --> R
  S -- "Apple API（Wisp）" --> P --> A
  W -. "模式 B 也可代轉 Apple 流量" .-> A
```

網頁內的主要模組：

| 模組 | 內容 | 可沿用的程式 |
|---|---|---|
| UI 與狀態 | App 清單、到期日、來源、設定、匯出匯入 | — |
| 保險箱（vault） | 加密保存 pairing file、Apple 工作階段、憑證私鑰、relay 金鑰 | WebCrypto |
| webtun connector（程式裡叫 `Dialer`） | 統一的 `dialTCP`，底下接各種連線後端（第 4 節） | tailscale-web、自己寫的 `wisp-proto` |
| 裝置協定 | RPPairing 配對驗證、tunnel、RSD、AFC、installation_proxy、misagent | idevice（MIT，Rust 編成 WASM） |
| Apple API | 登入、anisette、憑證、App ID、描述檔 | isideload（MIT，有 `wasm` feature）、SideImpactor 的 altsign.js、anisette-js |
| 簽署器 | 串流式重簽 IPA | isideload、zsign-wasm |
| HTTPS over Wisp | 在網頁裡做 TLS，繞過 CORS | libcurl.js 或 epoxy-tls |

## 4. 連線（webtun connector）

### 4.1 介面

```ts
interface WebTun {
  dialTCP(host: string, port: number): Promise<DuplexStream>;
  // 以下選用，後端做得到才提供
  listDevices?(): Promise<Device[]>;          // tailnet 上的 iOS 裝置
  probe?(spec: ProbeSpec): AsyncIterable<ProbeResult>; // 後端的通用探測，只用來加速
  speedTest?(): Promise<{ up: number; rtt: number }>;
  route?(): Promise<RouteInfo>;               // 走哪條路、直連還是 DERP
}
```

L3 的細節（WireGuard、TCP/IP 堆疊）都藏在後端裡面，網頁其他部分只看到 TCP 串流。

斷線時要回錯誤，不能讓操作一直等（2026-12-01）：

- 撥號前先看路通不通：目的地是 tailnet 節點時，那個節點要在線上；在 subnet route 裡時，subnet router 要在線上；其他（網際網路、出口節點那一側的區網）要有出口節點，而且它在線上。不通就立刻失敗並說明（例如「出口節點 iphone 離線：那台的 Tailscale 有開嗎？」），不用等 15 秒的撥號逾時。只有控制伺服器有回報上線狀態時才這樣判斷（`worker/tailnet-peers.ts` 的 `routeProblem`）。
- tailscale-web：Go 程式停了（panic 之類），或節點的狀態離開 Running（NeedsLogin、Stopped 等立刻；重連中的 Starting 等 20 秒），所有經 tailnet 的連線和進行中的撥號立刻失敗，錯誤寫明「Tailscale disconnected…到設定 › 連線重新連線」；恢復前的撥號也直接失敗。一次寫入 60 秒都送不出去，就當成連線斷了。
- Wisp：WebSocket 關掉時本來就會讓所有 stream 失敗。
- 頁面：會自己結束的操作（裝置、Apple、下載、安裝、續簽、網路除錯）超過 20 秒沒有任何進度，就顯示提示和「取消」（`app/StallBanner.svelte`）。取消會讓 Worker 裡所有網路連線立刻失敗（`cancelNetwork`）；3 秒後還沒結束，就重開 engine Worker，再送一次連線設定（Tailscale 用存好的節點狀態自己重連）。配對、登入、Tailscale 登入這些在等使用者的操作不算。

### 4.2 模式 A：Tailscale（瀏覽器內）

給普通使用者，預設選這個。

- 網頁用 tailscale-web 自己成為一個 tailnet 節點。瀏覽器送不了 UDP，所以資料一定經過 DERP。
- 設定只有三項：
  1. 控制伺服器：預設 Tailscale，也可以填 Headscale 網址。
  2. 登入：互動登入，或貼一次 auth key。節點狀態存進 vault，下次不用重登。
  3. 目標裝置：從 netmap 列出 iOS 節點讓使用者選，不用打 IP。
- **網頁上沒有 DERP 欄位。** 用哪個 DERP 是控制伺服器發的 DERP 設定決定的。想加速的人可以自架 DERP，寫在文件裡就好：
  - derper：有網域時用預設的 Let's Encrypt；沒網域時用 `--hostname=<公網 IP> --acme-ip-certs`。內網的 Pi 要用自己的網域加 DNS-01，搭配 `--certmode=manual`。
  - 上傳方向走的是 **iPhone 的** home region（往某節點的封包會送到那個節點的 home region）。要強制走自架 DERP，得設 `OmitDefaultRegions: true`，但會影響整個 tailnet，建議另開 tailnet 或用 Headscale。
  - 公網上的 derper 要加 `--verify-clients`。
- 已知限制：DERP 會限速求公平。Tailscale 部落格一個跨洲例子只有約 2.2 Mbit/s。同一支 iPhone 自己連自己，流量算兩倍。

### 4.3 模式 B：Wisp relay

給有 VPS、Raspberry Pi、Mac，或之後在 iPhone 上跑 relay 的使用者。實作是 [WISPProxy](https://github.com/sideinstall/WISPProxy)，規格見它的 [docs/spec.zh-TW.md](https://github.com/sideinstall/WISPProxy/blob/main/docs/spec.zh-TW.md)。

- relay 是另一個 tailnet 節點，自己拿 `relay名.tailnet.ts.net` 的憑證。Safari 用一般的 `wss://` 連它，經由 iPhone 上 Tailscale App 的 WireGuard，可以直連、不經 DERP。
- relay 用自己的 tailnet IP 連 iPhone 的 tailnet IP，所以在 iPhone 看來是外部連線。
- 網頁裡不需要跑 tailscale-web。
- 設定方式：relay 印出 `https://<網站>/#gw=wss://...&key=...` 的連結和 QR code。`#` 後面的參數不會送到我們的伺服器；網頁讀到後存進 vault，再用 `history.replaceState` 清掉網址。

### 4.4 模式 C（未來）：本機 App（LocalDevVPN-WS）

iPhone 上自己的 App 當 Wisp 伺服器，完全不經中繼。

- 背景要能一直跑，就得用 Network Extension：審查準則 5.4 規定 VPN App 要用 NEVPNManager，而且要組織帳號。同時也會占掉唯一的 VPN 名額。
- https 網頁連 `ws://127.0.0.1` 會被 WebKit 當混合內容擋掉（bug 171934）。可行做法：
  - 每台裝置一張正式憑證：`<隨機>.我們的網域` 指向 127.0.0.1，私鑰在 App 裡產生，DNS-01 由我們的 API 幫忙設 TXT。Let's Encrypt 每個註冊網域每週上限 50 張。
  - WebTransport 加 `serverCertificateHashes`（iOS 26.4 起）：憑證最多 14 天，雜湊要從 App 交給網頁。
- 不要發一把所有人共用的私鑰，也不要讓網頁從 `http://127.0.0.1` 開（origin 會跟著埠號變）。

### 4.5 Apple API 的流量

Apple 的開發者 API 沒有 CORS 標頭，網頁必須用 Wisp 中繼，在網頁裡自己做 TLS：
- 模式 A：用我們的公開 Wisp 中繼（SideImpactor 的做法：Cloudflare Worker，只放行 Apple 主機的 443 埠，禁止直接 IP 和私有 IP）。另一個選項是走 tailnet 的出口節點，iPhone 自己也能當出口節點，但同一支手機上的網頁走它這條路還沒驗證。
- 模式 B、C：relay 依設定檔的網域白名單代轉。relay 是通用工具，Apple 主機清單只放在 relay 內建的 `sideinstall` 範本裡，用編譯選項決定帶不帶；iOS 上架版不帶（WISPProxy 規格第 6 節）。

### 4.6 第一次設定和診斷

1. 第一次打開只問一題：「你有自己的 VPS 或 Raspberry Pi 嗎？」沒有就走模式 A；有就顯示 relay 的安裝指令。
2. 之後安裝、續簽等畫面都不提連線方式。
3. 診斷頁顯示：走哪條路（例如「DERP 東京」或「relay pi，直連」）、量到的速度、最近一次找到的配對埠。

## 5. 裝置協定

### 5.1 pairing file

- 主要格式是 RPPairing：`public_key`、`private_key`、`identifier`、`alt_irk`。
- iLoader 匯出的檔案把 lockdown 和 RPPairing 合在一起，要能讀。
- 只有 lockdown 記錄的檔案：iOS 26.4 起，lockdown 經由 VPN 或 loopback 已經不能用，要提示使用者改用 RPPairing 檔。
- pymobiledevice3 `remote pair` 產生的檔案沒有 `identifier`，idevice 讀不了，要說明原因。
- 要保存 host 端的 `alt_irk`。依 SideInstaller 筆記，iOS 27.2 每個 host 要固定一個 RSD handshake UUID，也要一起保存。

### 5.2 連線步驟

1. **找配對埠**：在網頁裡做。模式 A 沒有 relay，本來就要網頁自己做，模式 B 沿用同一套。
   - 先試這台裝置上次找到的埠，再試 49152。埠只有在 iPhone 重開機後才會變，所以通常一次就連上，掃描很少發生。
   - 都被拒的話，往上逐一試到 65535，跳過 lockdownd 的 62078。iOS 的 TCP 埠是從 49152 依序發的，不是隨機的；remotepairingd 比較晚綁定時會拿到下一個空埠。tailnet 上看不到 `_remotepairing._tcp` 的 mDNS 廣告。
   - 每個埠開一條連線（模式 B 是一條 Wisp stream），連上後立刻送出 RPPairing 的第一則 handshake：回 RPPairing 的就是它；被拒（Wisp CLOSE `0x44`）就跳過；連上了但 3 秒內沒回應也跳過。
   - 照 siboot 的參數：同時探測 32 個，連線逾時 2 秒；連續 64 個既不拒絕也沒連上就停。
   - **速度**：siboot 從 Mac 經 Wi-Fi 實測，同時 32 個，16,382 個關閉的埠在 24 秒內全部被拒，沒有被限速。SideInstaller 在 iPhone 上找到 55021 埠，試了 5,869 個，花 9.2 秒。網頁經 relay 探測，每一輪會多一段 Safari 到 relay 的往返：relay 在同一支手機或同一個區網時幾乎沒差；在 VPS 上估計慢 1.5 倍左右（沒量過），把同時探測數加倍就能補回來。
   - 真的不夠快，再做 relay 的通用探測 API（見 WISPProxy 規格第 5 節）。
2. **RPPairing 配對驗證**（pair-verify）：網頁是 host 端。平常只做 pair-verify；pair-setup 只在取得 pairing file 時做（第 5.4 節）。
3. **建立 TLS-PSK tunnel**，裡面跑 userspace TCP（idevice 的 jktcp）。
4. **RSD**：取得服務清單和埠號。
5. **服務**：AFC（上傳到 `/PublicStaging`）、installation_proxy（安裝、列出 App）、misagent（安裝、刪除描述檔）。

### 5.3 必要條件（要在 UI 上檢查並說明）

- 開發者模式已開啟。
- iPhone 連著 Wi-Fi，或開了飛航模式。只連行動數據時，iOS 會關掉 remote pairing 的監聽，每條連線都會被拒（SideInstaller 在 2026-11-26 用 iOS 27.2.1 量到）。
- Tailscale App 沒有開 Shields Up（封鎖傳入連線），tailnet 的 ACL 也允許來源節點連 iPhone 的配對埠。

### 5.4 取得 pairing file（配對）

2026-11-30 決定做進網頁（「取得 pairing file」分頁）。iOS 27 的「設定 › 隱私權與安全性 › 開發者模式 › 與…配對」只列出同一個 Wi-Fi 上廣播 `_remotepairing-pairable-host._tcp` 的主機，而且是 iPhone 主動連到那台主機。Safari 送不了多播，也收不了連入的連線，所以只有這兩件事交給區網裡的一台電腦或 VM，其他都在網頁裡。

- **mDNS relay（配對小幫手）**：一定要跟 iPhone 在同一個 L2 網路（同一個 Wi-Fi／區網），多播才到得了。[sideinstall/PairingHelper](https://github.com/sideinstall/PairingHelper) 有兩個版本（2026-12-01 從這個 repo 和網站 repo 搬過去，連歷史一起），網頁第 1 步給的是 Rust 版（shell 版 `pair-helper.sh` 在 2026-12-01 砍掉：沒有用得到的情境）：
  - Rust 版（2026-12-01）：一個免安裝的靜態執行檔，`curl -fsSL https://sideinstall.github.io/helper.sh | sh` 會依系統從 PairingHelper 最新的 release 下載 `pair-helper-linux-x86_64`、`-linux-aarch64` 或 `-macos`（universal）再執行；網站上的 `helper.sh` 是它的 `install.sh` 的副本。用 50891 給網頁（TCP，和 WebRTC 用的 UDP）、50890 給 iPhone：
    - 在網頁連進來的那張網卡上廣播；那張是 Tailscale 這類通道時，改用所有區網網卡。不讓使用者選網卡（2026-12-01 決定：連進來的那張就對了，也就不用為了選網卡改協定）。
    - 「區網網卡」是 up、有 MULTICAST 旗標、名字不是 lo、utun、tailscale、docker 這類的網卡。給出去的位址（啟動時印的、QR code 裡的、A／AAAA）不含 169.254.0.0/16、fe80::/10，也不含 deprecated、tentative、duplicated 的 IPv6；穩定的 IPv6 排在暫時（隱私）位址前面。IPv6 位址的狀態在 Linux 讀 `/proc/net/if_inet6`，macOS 用 `SIOCGIFAFLAG_IN6`。
    - mDNS 封包自己產生，不送網頁給的那包：A／AAAA 放那張網卡的 IPv4 和最多 2 個 IPv6（網頁連進來的那個排第一），埠是真的聽到的埠（50890 被佔走時改用系統給的）。網頁給的那包只用來取服務名稱和 TXT。結束時（含 Ctrl+C）送 goodbye。
    - 啟動時印出 QR code：`https://sideinstall.github.io/#/devices?pair&helper=<IPv4>,<IPv6>…&rtc=<ufrag>.<密碼>.<憑證指紋>`（位址最多 2 個 IPv6，埠不是 50891 時才寫）。用 iPhone 的相機掃描就會在 Safari 打開配對頁，並經 WebRTC 直接連小幫手（見下面）。按「改成輸入位址」可以改經 Tailscale 或 Wisp 連：經 Tailscale 時預填 subnet route 涵蓋的位址，沒有就填 IPv6（只有小幫手不在出口節點同一個 /64 時才會通，見下面「網頁連到小幫手」）；經 Wisp 時填 IPv4；其他位址列成按鈕可以換。`--site` 改 QR code 指向的網站。
    - 每張網卡各送一次：IPv4 用 `IP_MULTICAST_IF`，IPv6 用網卡 index 送 ff02::fb，TTL／hop limit 255。
    - Windows 版（2026-12-01）：PairingHelper release 裡的 `pair-helper-windows-x86_64.exe`，下載後點兩下執行，不用開命令提示字元。網卡用 `GetAdaptersAddresses` 讀（up、多播、網卡類型、IPv6 位址的 DAD 狀態）；Hyper-V／WSL 的 vEthernet、VirtualBox、VMware、VPN 這類主機端的虛擬網卡不算區網，VM 自己的 Hyper-V 網卡算。Windows 分不出暫時和穩定的 IPv6，照系統的順序。點兩下開的視窗出錯時會等按 Enter 才關，關掉視窗也會送 goodbye。exe 沒有簽章，第一次執行 SmartScreen 會擋（「其他資訊 › 仍要執行」），Windows 防火牆也會問一次；Windows on ARM 用 x64 模擬執行。
    - 網頁經 WebRTC 直接連小幫手（2026-12-01，`src/rtc`）：Safari 不能開 TCP，但能開 WebRTC 的 data channel，而且從 https 網頁連區網 IP 不需要憑證。小幫手是 ICE-lite 端點：offer 的內容（位址、UDP 埠，也就是 50891、ICE 的 ufrag 和密碼、DTLS 憑證的 SHA-256）放在 QR code 裡，網頁用它組出 SDP offer（`a=ice-lite`、`a=setup:passive`），`setRemoteDescription` 後產生 answer 就開始連。answer 不用送回小幫手：ICE-lite 只回應不發起，瀏覽器的 check 用小幫手的密碼簽，小幫手從 STUN 的 USERNAME 讀出瀏覽器的 ufrag 就能回；DTLS 由小幫手當伺服器；data channel 是預先約定的（`negotiated`、id 0），不用 DCEP。上面跑跟 TCP 一樣的第 1 版協定，每條 channel 由小幫手轉成一條 loopback TCP 交給原本的流程。
      - 只用標準 API，不改 SDP 裡的 ufrag／密碼（libp2p 的 WebRTC Direct 要改，Chrome 已經公告要限制這種做法）。
      - 小幫手驗不了瀏覽器的 DTLS 憑證（指紋在 answer 裡）。誰能連由 QR code 裡的 ICE 密碼決定：只有通過 STUN 驗證的位址送來的 DTLS 才收。上面的 RemotePairing 本來就有端對端加密，配對碼也只在網頁和 iPhone 之間。
      - 自己寫，不用 str0m 或 webrtc-rs：str0m 的純 Rust 加密版做憑證時還是會拉進 aws-lc（C），musl 和 Windows 的交叉編譯環境編不了；webrtc-rs 太大。實作只有需要的部分：ICE-lite 的 STUN 回應；DTLS 1.2 伺服器，只有 TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256（P-256），有 extended master secret，不要客戶端憑證；SCTP 只有伺服器端、一條可靠有序的 stream，會重送和回報缺漏（gap）。加密用 RustCrypto（p256、aes-gcm、sha1、sha2、hmac）。
      - 測試：`cargo test` 裡用 str0m 當瀏覽器（只在測試用，Windows 不跑），兩個方向各送幾 KB；2026-12-01 在內建瀏覽器（Chromium）和 iOS 模擬器的 Safari 上跑「網頁 → WebRTC → 小幫手 → 假 iPhone」到 M4。還沒在真 iPhone 上測，也還沒確認切到「設定」時（PiP 和聲音讓網頁繼續跑）WebRTC 會不會斷。
    - 依賴：socket2、qrcodegen、ctrlc，WebRTC 用的 RustCrypto（p256、aes-gcm、sha1、sha2、hmac）和 getrandom，加上 libc（Linux、macOS）或 windows-sys（Windows）。Linux x86_64 版約 790 KB，Windows 版約 580 KB，macOS universal 約 1.2 MB。Linux 版用 musl 靜態連結（rustup 附的 rust-lld，不用另裝交叉編譯工具），Windows 版用 mingw-w64 交叉編譯（靜態 CRT，只依賴系統 DLL）。PairingHelper 的 `scripts/build.sh` 建置，放進它的 GitHub release。
  - Swift 版在 PairingHelper 的 `swift/`，網站上放一份副本（`https://sideinstall.github.io/pair-helper.swift`），複製貼上就能用：
    - `pair-helper.swift`：Network.framework。給 Mac（`swift pair-helper.swift`）和 iPad 的 Swift Playgrounds（還沒在 iPad 上測過）。改用系統的 Bonjour 廣播：從網頁的封包取出服務名稱和 TXT，位址和埠由系統決定。2026-12-01 也加上 WebRTC，做法跟 Rust 版一樣（ICE-lite、DTLS 1.2 伺服器、SCTP），加密用 CryptoKit，UDP 用 Network.framework；QR code 用 Core Image 產生，在終端機印成方塊字，在 Playgrounds 裡顯示成圖片。單一檔案，不用任何套件。
  - 流程：
    1. 開 50891 給網頁連（TCP；Rust 版也收 UDP 的 WebRTC）。Rust 版另開 50890 給 iPhone 連；Swift 版的埠由系統決定。
    2. 網頁連上之後，送來整包 mDNS 封包。封包由網頁產生，內容都是公開的：identifier、authTag、小幫手的 IP 和給 iPhone 連的埠。Rust 版每 2 秒廣播一次；Apple 的 mDNSResponder 收多播回應時不檢查來源埠，所以不必佔用 5353。
    3. iPhone 連進來後，把兩條連線接起來，並把 iPhone 的 IP 告訴網頁。小幫手只經手 SRP 交換的資料，拿不到配對碼和金鑰。
  - 兩個版本都在 Mac 上用假 iPhone 測過（`examples/pair_page.rs` 加 `fake_iphone.rs`）；Rust 的 Linux aarch64 版在 Debian 容器裡跑到 M4。Rust 版在 Termux（Android 的 musl 靜態執行檔、列網卡）和 WSL1 上還沒測過。
  - 協定（第 1 版，`pair_host.rs` 開頭有格式）：網頁連上後先送 `SIWH`、版本、網卡 IPv4、announce 和 goodbye 兩包 mDNS；小幫手開始廣播時回 `SIWA` 加版本字串（Swift 版是 `1`，Rust 版是 `rust <版本>`），iPhone 連進來時回 `SIWD` 加 iPhone 的 IP，之後原樣互轉，出錯回 `SIWE` 加訊息。Rust 版不用網頁給的網卡 IPv4。
- **網頁連到小幫手**：掃 QR code 開的頁面經 WebRTC 直接在區網連（上面）。輸入位址時經由 Dialer：模式 A 是 tailscale-web 加上區網裡的子網路由；模式 B 是 WISPProxy（任何 iPhone 連得到、又能上網的網路都行，見 [sideinstall/WISPProxy](https://github.com/sideinstall/WISPProxy)）。兩種都是可靠的位元組串流（TCP，或 WebRTC 上 SCTP 的可靠 channel）：iPhone 的 TCP 在小幫手那裡就結束了，掉的資料要有人重送。
- **小幫手那台要同時滿足兩個條件**：① 網頁連得到它（L3 就夠：Tailscale 的 subnet router 涵蓋它的 IP，或 Wisp relay 連得到）；② 跟 iPhone 在同一個 L2 網路（mDNS 才到得了 iPhone）。
  - 模式 A 要靠 subnet router：出口節點不會轉送到自己那一側的區網，所以 iPhone 自己當出口節點也到不了小幫手。2026-12-01 在 tailscale.com 的原始碼確認：節點廣告 `0.0.0.0/0`／`::/0` 時（`ipn/ipnlocal/local.go` 的 `updateFilterLocked`、`shrinkDefaultRoute`），它接收的目的地是整個網路扣掉自己網卡上的所有網段（IPv6 的 /64 也算，只留自己的位址），再扣掉 `removeFromDefaultRoute`（RFC 1918、169.254/16、多播、100.64/10、fe80::/10、ff00::/8、Tailscale 的 ULA）；`wgengine/filter` 在交給 netstack 之前就把其他的丟掉（"destination not allowed"），ACL 開成全部允許也沒用，只有另外廣告成 subnet route 才會放行，而 iOS 的 App 不能廣告 subnet route。iOS 出口節點也沒有 NAT66：TCP／UDP 由 netstack 收下再用 iPhone 自己的 socket 連出去，ICMP echo 是 iPhone 自己 ping 目標、成功後代為回覆。最簡單的是小幫手那台 Linux 也裝 Tailscale，`tailscale set --advertise-routes=<它的網段>`，再到 admin console 核准這個 route；預設的 policy（全部允許）不用另外加規則。網頁的 tailscale-web 已經開著 accept-routes。
  - 「無線配對」會從 tailscale-web 的路由表判斷小幫手的 IP 由哪個 subnet router 涵蓋，沒有的話直接說出來。
  - Wisp relay 不內建配對小幫手（2026-12-02 決定）：relay 保持通用，提供 Wisp v2 的 socket 擴充（`0xF0`，規格在 WISPProxy 的 `docs/sockets.md`）：在主機上 listen TCP（可以收很多條連入連線）、不綁定對象的 UDP socket（每個封包帶位址，可以設定多播網卡、TTL、加入群組）、列出主機的網卡。能做什麼由 relay 設定檔的 `allow.listen`、`allow.udp` 規則決定，等於 relay 的防火牆。配對只是網頁用這些通用操作做出來的（見下面「直接」）。
  - 評估過的其他協定：SOCKS5 的 BIND 一次只收一條連線、埠由伺服器挑，UDP ASSOCIATE 要瀏覽器送不了的 UDP，也不能設定多播；SSH 的 remote forward 沒有 UDP；MASQUE 要 HTTP/3（瀏覽器只能經 WebTransport）。所以沿用已經有客戶端和伺服器的 Wisp，加自己的擴充。
  - relay 也可以經 WebRTC 連（`--rtc`）：relay 是 ICE-lite，印出 `…#/settings?relay=<ip:埠>,…&rtc=<ufrag>.<密碼>.<憑證指紋>` 的連結和 QR code，網頁照小幫手的做法連上，在 data channel 上跑 Wisp（一則訊息一個封包）。憑證指紋在連結裡，所以只在區網用的 relay 不用自己準備 Safari 信任的憑證；連結裡的密碼就是通行證。網頁（`lib/relay-rtc.ts`）在主執行緒開 `RTCPeerConnection`，把 channel 當 MessagePort 交給 Worker；Worker 要連線時送 `rtcOpen` 事件，主執行緒回 `rtcPort`。主執行緒負責 data channel 的流量控制。打開 relay 的 QR code 會直接把連結存成 Wisp relay。經 WebRTC 時拿不到 `/api/peers`。
  - WISPProxy 的 tailnet、區網和出口是三個獨立的設定（2026-12-02）：
    - 屬於 tailnet 的目的地（100.64.0.0/10、fd7a:115c:a1e0::/48，和其他節點廣告的 subnet route）在 `--tailnet` 時一律走它自己的 tsnet 節點。
    - 其他目的地（區網的 iPhone、Apple 等網際網路主機）走「出口」：預設是主機自己的網路（local），`--exit-node <節點>` 改走 tailnet 的出口節點（要 `--tailnet`）。
    - `--lan` 不影響撥號，只管區網的 mDNS 列表和配對。
    - 只開 `--tailnet`：iPhone 開 Tailscale App，Safari 經它連 `wss://<名字>.<tailnet>.ts.net/wisp/`（Tailscale 的憑證）；relay 經 tailnet 到 iPhone。能安裝，不能配對。
    - 只開 `--lan`：Safari 直接連 relay 自己的 listener，憑證要自己準備（`--tls-cert`、`--acme` 或前面的反向代理）。relay 跟 iPhone 之間沒有 NAT 就能安裝；在同一個 Wi-Fi 也能配對。
    - 兩個都開：iPhone 開 Tailscale，Safari 經它連 ts.net 的 listener；relay 經 tailnet 到 iPhone 安裝，在 iPhone 的 Wi-Fi 上就經區網配對。
- **網頁的配對頁**（2026-12-01 改版）：「裝置 › 加入 iPhone」分成「無線配對」和「匯入配對」兩個分頁。無線配對裡有三種方式：
  - **配對小幫手**：上面的 PairingHelper。依系統分 Windows（下載 exe）、Linux／macOS（一行指令）、Swift（整份程式碼放在文字框裡，複製貼進 iPad 的 Swift Playgrounds；Mac 也可以跑指令）。下面是「連線網址」欄和相機按鈕：掃小幫手的 QR code，或貼上它印的網址，就經 WebRTC 連；只填 IP（或 `IP:埠`）就經網頁的連線方式（Tailscale 的 subnet router、Wisp）連。網址只看 `?` 後面的 `helper=`、`rtc=`，哪個網域的都行。
  - **手動轉送**（以前叫極簡模式）：小幫手的兩件事使用者自己湊，例如在另一支 iPhone 上用能背景執行、有多播權限的發包 App 一直送 mDNS 封包，再用 socat 把兩條 TCP 接起來。網頁要使用者填轉送那台的 IP 和 socat 給網頁連的埠（預設 50891），然後顯示 mDNS 封包（hex 或 base64，送到 224.0.0.251:5353，也附上 goodbye）和 socat 指令（`socat TCP4-LISTEN:50891,reuseaddr TCP4-LISTEN:50890,reuseaddr`：先等網頁、再等 iPhone，配對一次就結束）。網頁經自己的連線方式連到 socat。因為封包裡有這次配對的 identifier，engine 先用 `pairPrepare` 產生身分和封包（身分含私鑰，只留在網頁的記憶體裡），按開始時再用同一個身分跑 `pairRaw`：連線上不跑小幫手的 SIWH 協定，iPhone 一送來資料就當成它連上了。socat 不會說 iPhone 的 IP，所以配對後用哪個位址連要自己填。iPhone 連的位址跟網頁連的不同時（網頁經 Tailscale 連轉送那台的 100.x），可以另外填封包裡的位址。
  - **直接**：不用另外的機器。
    - 連線方式是 Wisp relay，而它有 socket 擴充（worker 的 `pairDirectWisp`）：問 relay 主機的網卡（INTERFACES），在 50890 listen（被拒或被占用就讓系統挑埠），每張 `lan` 網卡開一個 UDP socket、多播網卡設成它、TTL 255，送那張網卡自己的 IPv4 的公告（同一個身分，engine 的 `pairPackets` 依位址產生封包），每 2 秒一次；收到的第一條連線交給 `pairRaw`，並帶上 iPhone 的 IP。結束時每張網卡送 goodbye。relay 要跟 iPhone 在同一個 Wi-Fi，規則要允許（`sideinstall` 範本已經有：TCP listen 埠 0 和 50890、只收區網來的連線；UDP 送到 224.0.0.251:5353 和 ff02::fb）。
    - 連線方式是 Tailscale：網頁自己的連線聽 iPhone 的連線、並把 mDNS 封包送進 iPhone 的 Wi-Fi（worker 的 `pairDirect`：在連線上 listen，每 2 秒把封包送到 224.0.0.251:5353，收到的連線交給 `pairRaw`）。要改過、會把多播送到所在區網的 Tailscale 客戶端，或之後自己寫的 localdevvpn-wss；一般的客戶端不會把多播送進區網，所以這條還用不了。
  - **在網頁裡掃 QR code**：用 iPhone 的「相機」App 掃，連結一定在 Safari 打開；加到主畫面的網頁 App 跟 Safari 的儲存空間是分開的，配對結果會存進 Safari 那邊。所以「連線網址」旁邊有相機按鈕，在網頁裡掃（`app/QrScanner.svelte`）：`getUserMedia` 開後鏡頭，瀏覽器有讀得了 QR code 的 `BarcodeDetector` 就用它，沒有就把畫面轉成灰階交給 engine 的 `decodeQr`（rqrr，quirc 的 Rust 版），正反色都試（深色背景的終端機印的是反色）。沒有相機或不給權限時，可以選一張照片或截圖。
  - **iOS 版本**：只有 iOS 27 起的「開發者模式」有「與…配對」。網頁從 Safari 的 `Version/NN` 判斷（Safari 的主版本跟 iOS 一樣；iOS 26 起 UA 裡的 `iPhone OS 18_6` 是凍結的，不能用）。iOS 26 以前預設打開「匯入配對」，建議用電腦和 USB 線以 iLoader、idevice_pair 產生 pairing file；看不出版本（Chrome、Firefox 這些 iOS 瀏覽器沒有 `Version/`）時只提醒一句。
- **配對後用哪個位址連 iPhone**：小幫手看到的是 iPhone 的 Wi-Fi IP，但模式 A 之後通常走 iPhone 在 tailnet 上的 100.x。「無線配對」可以先選好（預設是出口節點，如果它是 iOS 節點），沒選就存 Wi-Fi IP。
- **網頁做的事**：產生 host 身分（Ed25519 金鑰、identifier、alt_irk）和配對碼，跑 pair-setup（SRP、TLV8、OPACK、金鑰交換），存成 RPPairing 檔（idevice 的格式，另外存 `peer_*` 欄位）。
- **使用者在「設定」裡時，網頁要繼續跑**：從使用者的點擊開一個子母畫面小窗（canvas 畫面轉成 `<video>`），上面顯示配對碼和進度。
  - 2026-11-30 在 iOS 27.2 實測（`tools/bg-test`）：開著小窗時，Safari 把網頁當成前景，使用者在「設定」待了 59 秒，計時器、Worker、WebSocket 都照常運作。什麼都不開的話，大約 1 秒就被暫停，WebSocket 也會斷。
  - 播放 `<audio>`（無聲也行）一樣能撐住，只是主執行緒的計時器會放慢到 2 秒一次，當備案。
  - 小窗被使用者關掉，或待在「設定」超過 1 分鐘的情況還沒測。
- **參考**：BariStore（MIT）在 rootshell 裡做同一件事，它的配對主機、mDNS、TLV8、OPACK 和 SRP 程式可以參考。

## 6. Apple 帳號與簽署

- **登入**：GSA SRP 加上雙重認證。工作階段存進 vault，使用者選了 pairing file 和憑證就能直接用，不必每次重新登入。
- **多個 Apple ID**（2026-12-01，像 iLoader）：在「裝置」頁的「Apple ID」清單加入、選預設、登出；每支裝置的卡片上可以選用哪個 Apple ID 簽署，沒選的用預設。續簽用當初安裝那個 App 的帳號。新帳號登入時沿用目前的 anisette 身分，就像同一台 Mac 登入好幾個 Apple ID。
- **anisette**：Apple 登入時要附上的裝置證明（`X-Apple-I-MD`、`X-Apple-I-MD-M` 等標頭），只有 Apple 自己的程式算得出來。
  - 網頁不能直接跑 Apple 的程式。M1 先向 anisette v3 伺服器取得，預設用公開的，設定裡可以改成自架的。
  - 設定 › Anisette 有兩個選項：「anisette 伺服器」填網址；「在本機算」填 Apple 函式庫的來源（預設是 Apple 自己的 APK）和模擬器的網址（預設是本站提供的版本）。
  - 之後可以在網頁裡用 ARM64 模擬器跑 Apple 的程式自己算，Apple 的檔案由瀏覽器直接從 Apple 下載，就完全不需要 anisette 伺服器（spike S5）。不過那是 Android 版的程式，Apple 從 2026 年 11 月下旬起不給它算的 anisette 開發者權限，所以這條路先暫停；伺服器也要用跑 Mac 或 Windows 版的（[code-architecture.md](code-architecture.md) 第 8 節）。
  - anisette 伺服器看不到 Apple ID、密碼和 token，只看到一組隨機的裝置識別碼。
  - 同一組 anisette 身分要一直沿用：存在 vault，跟著匯出。換了身分，Apple 會當成新裝置，又要雙重認證。
  - 細節見 [code-architecture.md](code-architecture.md) 第 8 節。
- **憑證**：一直沿用同一張開發憑證，私鑰放在 vault。偵測到憑證被撤銷時，要提醒「所有 App 都要重簽重傳」，並列出總大小。
- **App ID**：免費帳號每 7 天最多 10 個。extension 也會吃額度，所以安裝時可以選擴充功能怎麼處理（2026-12-02）：
  - 保留，各用一個 App ID（原本的做法）。
  - 保留，共用主程式的描述檔：跟 SideStore 0.6.2 的「Use Main Profile」一樣（SideStore #1012、#1013，AltSign 改成接受 bundle id 不符的描述檔）。只註冊主程式的 App ID；擴充功能的 bundle id 照樣改成「主程式新 ID.後綴」，但嵌入主程式的描述檔、用它的 entitlement 原樣簽（`application-identifier` 是主程式的），所以在 iOS 看來是主程式的身分。紀錄存 `sharesMainProfile`；只換描述檔的續簽本來就只要主程式的 App ID。
  - 移除。
- **權限（entitlement）**（2026-12-02）：簽章裡的 entitlement 一律來自描述檔，IPA 自己宣告的只拿來對照。
  - 安裝前，engine 的 `entitlementOutlook` 列出 IPA 要的 capability 和這個團隊拿不拿得到（`siw-apple` 的 `capabilities.rs`），安裝頁先顯示。
  - 安裝時自動在 App ID 上打開：免費帳號開得了的（Apple「Supported capabilities (iOS)」表的免費欄：HealthKit、HomeKit、Inter-App Audio、Wireless Accessory Configuration、Data Protection，加上 Increased Memory Limit），付費帳號再加 Network Extensions、Personal VPN、推播、Associated Domains、Siri 等。順序是 Increased Memory Limit（v1 API）、`updateAppId` 的 feature、App Groups。Apple 拒絕的只記下來，照樣安裝。
  - 要另外設定的（iCloud、Sign in with Apple、Apple Pay、Wallet）、要 Apple 核准的（multicast、Family Controls）、私有 entitlement 都不做。
  - 安裝後拿新描述檔的 entitlement 跟 IPA 要的比，結果（開了、Apple 拒絕、要付費帳號……）放在安裝結果和 App 紀錄的 `capabilities`。
  - feature key 是 `updateAppId` 用的：App Groups、Inter-App Audio 照 AltSign，其他照 fastlane spaceship；除了 App Groups、Inter-App Audio、Increased Memory Limit，都還沒對 Apple 實測過。
- **描述檔**：`downloadTeamProvisioningProfile`。
- **簽署器**（大檔案的處理見第 8 節）：
  - 用 `File.slice` 讀檔，不要整包讀進記憶體。
  - 先讀 zip 的 central directory；沒改過的檔案直接沿用原本壓縮好的資料，只重新壓縮有改的檔案。
  - Mach-O 一個一個簽：先改 header，再用串流算雜湊。不要把整個執行檔讀進記憶體。
  - 輸出要可以重現：固定簽章時間，固定 zip 參數。Apple 開發憑證是 RSA，PKCS#1 v1.5 簽章每次結果都一樣，所以重產的檔案會完全相同，斷線可以續傳。
  - 可選加上 Increased Memory Limit（`com.apple.developer.kernel.increased-memory-limit`）。

## 7. 安裝、續簽、更新

| 操作 | 傳輸量 | 做法 |
|---|---|---|
| 安裝 | 約一個 IPA | 簽署 → 串流寫成 .ipa → AFC 寫入 `/PublicStaging` → installation_proxy 安裝 |
| 續簽（一般情況） | 幾十 KB | 只換描述檔：listAppIds / addAppId → downloadTeamProvisioningProfile → misagent 安裝 |
| 續簽（完整重簽） | 約一個 IPA | 只有這三種情況才需要：憑證換了；權限對不上（例如重新註冊的 App ID 掉了 app group）；App 要更新 |
| 更新 | 約一個 IPA | 來源有新版 → 下載 → 簽署 → 安裝 |

- **接手別的工具裝的 App**（2026-12-01）：SideStore、AltStore、Xcode 用這裡登入的 Apple ID 簽的 App，可以在「App」頁的「其他工具裝的 App」交給這裡續簽。只換描述檔的續簽只要三樣東西，iPhone 上的描述檔全都寫著：團隊（TeamIdentifier）、App ID（主 App 和擴充功能的 application-identifier）、簽它的憑證（DeveloperCertificates，描述檔允許的那幾張之一）。所以條件是：
  - 同一個團隊，也就是同一個 Apple ID（這裡要登入它）。跟 pairing file 無關，哪個工具配對的都行；也不需要安裝當時的其他資料。
  - 簽它的那張開發憑證還沒被撤銷。iPhone 不說是哪一張，所以記下描述檔允許、而且還在團隊上的全部，續簽時有一張還在就行。在「裝置 › Apple ID」撤銷 SideStore 的憑證，它裝的 App 就打不開了，只換描述檔救不回來。
  - App ID 還在 Apple 上。
  - 這裡沒有它的 IPA，所以不能完整重簽；需要的時候要回原本的工具重裝，或在「安裝」頁用 IPA 重裝。
- 上傳 .ipa，不要上傳展開的資料夾：位元組比較少，AFC 來回次數也少很多，中繼延遲高的時候差別很大。
- 待研究：Xcode 和 ios-deploy 的增量安裝（`--app_deltas`，用 `ShadowParentKey`）只傳有改的檔案。idevice 沒有實作，協定要自己逆向。

## 8. 大檔案

目前所有能用的後端都要經過中繼：模式 A 經過 DERP，模式 B 經過 relay。只有模式 C 完全不經中繼。

1. **只有三種操作要提醒**：安裝、更新、完整重簽。只換描述檔的續簽不用提醒。
2. **用預估時間當門檻，不用固定大小**：
   - 每個後端記住最近量到的速度（跟著狀態一起匯出）。沒有紀錄的話，用前幾 MB 實測。
   - 不到 1 分鐘：不提醒。1 到 5 分鐘：顯示預估時間。超過 5 分鐘：跳出確認框，選項是「繼續」、「換後端」、「稍後」。
3. **提醒內容**：
   - 檔案大小、走哪個中繼、預估時間。
   - iPhone 的流量大約是檔案的兩倍。Safari 讀不到是不是行動網路（不支援 Network Information API），只能提醒使用 Wi-Fi。
   - 上傳時不要切出 Safari，也不要鎖屏。頁面用 Screen Wake Lock 防止自動鎖定。
4. **續傳**：斷線後，用 AFC 查遠端已收到的檔案大小，從那裡接著寫。前提是重產的內容完全相同（見第 6 節）；不想重產的話，就先把簽好的檔案寫進 OPFS 再傳，代價是多佔一份空間。
5. **要實測**：資料會疊好幾層 TCP（瀏覽器的 TCP、tunnel 裡的 jktcp）。延遲高的時候，內層 TCP 的視窗大小可能比中繼限速更早成為瓶頸。

## 9. 狀態與儲存

| 資料 | 放哪裡 |
|---|---|
| 設定、App 清單、到期日、來源、測速紀錄 | localStorage（只能存字串，大約 5 MB） |
| vault（pairing file、Apple 工作階段、憑證私鑰、relay 金鑰、tailscale-web 節點狀態） | localStorage 或 IndexedDB，內容先加密 |
| IPA | OPFS（在 Worker 裡用 `createSyncAccessHandle`），或 IndexedDB 的 Blob |

- **匯出狀態**：一個 JSON，裡面包含 vault 和所有設定，但不含 IPA。每個 App 只記 bundle ID、版本、來源網址和 SHA-256；之後完整重簽時，再請使用者重新選檔或從來源下載。
- **加密**：用 passkey 的 WebAuthn PRF，或使用者自訂的密語（PBKDF2），也可以兩個都設，任一個都能解鎖；匯出檔也一樣可以選（2026-12-01，格式見 code-architecture.md 第 6 節）。passkey 只能保護這個網頁自己存的資料：登入 Apple 一定要用密碼，因為 Xcode 用的 token 只能從 GrandSlam 的 SRP 拿到，而且瀏覽器不讓別的網站用 apple.com 的 passkey。
- **清除風險**：
  - Safari 分頁的 script 可寫儲存空間，有 7 天的 ITP 清除規則。主畫面 App 不受這條限制，但它的儲存空間跟 Safari 分頁是分開的。
  - 要呼叫 `navigator.storage.persist()`。
  - 要提醒使用者定期匯出狀態。
- Safari 17 起，每個 origin 的配額大約是磁碟空間的 60%。

## 10. 到期提醒

- 網頁內的倒數。
- 下載 `.ics`，附 VALARM 提醒。
- 捷徑：`shortcuts://run-shortcut?name=…&input=text&text=<日期>`，寫進「提醒事項」。
- Web Push 只有加到主畫面的 App 能用，而且需要伺服器；Safari 沒有 Notification Triggers。
- Badging API 也只有主畫面 App 能用。
- 半自動續簽：使用者在捷徑設定個人自動化，定時打開 `https://<網站>/#refresh-all`。

## 11. 來源與更新

- 支援 AltStore / SideStore 的 source JSON 格式。
- CORS 實測：apps.altstore.io、SideStore 的 source、raw.githubusercontent.com 都可以直接讀。
- GitHub Releases 的 IPA 下載沒有 CORS：要嘛走中繼，要嘛請使用者先下載到「檔案」再選檔。

## 12. 授權與可沿用的程式

| 專案 | 授權 | 用途 |
|---|---|---|
| SideImpactor | MIT | webmuxd、zsign-wasm、libcurl-wasm、Cloudflare Worker 版 Wisp 中繼、anisette-js、altsign.js |
| isideload | MIT | Apple API 和簽署（有 `wasm` feature） |
| idevice | MIT | 裝置協定 |
| tailscale-rs | BSD-3 | relay 的控制協定、DERP、WireGuard |
| SideStore、SideStep | AGPL-3.0 | 只參考。沿用它們的程式碼，整個專案就要改成 AGPL |

## 13. 網域

- 名稱已定：Sideinstall Web（2026-11-30）。注意已經有一個叫 SideInstaller 的側載工具（FrizzleM/SideInstaller），說明文字裡要講清楚兩者無關。

- 規則：不含「pair」，續費每年 20 美元以內，開自動續費、預付多年、註冊商帳號開 2FA 和網域鎖。中繼放子網域。
- 避開 sidepair（已有人用）、商標名稱，以及 .zip、.mov、.top、.xyz、.icu、.click、.win 這些常被濫用的頂級網域。
- 候選（Porkbun 的續費價）：sideload.page（可能是溢價網域）、sideship.app / .dev、ipahop.app / .dev / .com、sidehop.app / .dev、weeklysign.app / .dev / .com、resign.ing。.app 每年 14.93 美元，.dev 12.87，.com 11.81，.page 和 .ing 10.81。
- 還沒註冊。
- 程式沒有寫死網域（2026-12-01），之後可以同時或改放在自己的網域：
  - 網頁用自己的網址（`web/src/lib/site.ts`）；只有開發伺服器（http）才用 `vite.config.ts` 裡的預設網站去連 helper.sh 這類只在正式網站上的檔案。passkey 的 RP ID 用網頁自己的網域。
  - 配對小幫手的 QR code 指向它來自的網站：網站上的 `helper.sh` 和 `pair-helper.swift` 是發佈時寫入該網站網址的副本（`scripts/publish-site.sh`，依序看 `SITE_URL`、網站 clone 的 `CNAME`、`*.github.io` 資料夾名稱）；Windows 的 exe 讀瀏覽器在下載檔上留下的 Zone.Identifier 裡的 ReferrerUrl；`--site` 和 `SIW_SITE` 可以覆寫；都沒有時才用 sideinstall.github.io。
  - WISPProxy 的 `allowed_origins` 要加上新網域。
- 換網域時要注意：儲存空間和 passkey 都綁在 origin 上，新網域看不到舊網域的資料，要先在舊網域匯出、再到新網域匯入。匯出要用密語加密：passkey 綁在網域（RP ID）上，用它加密的檔案到了新網域打不開。
- `github.io` 在 Public Suffix List 上，所以每個 `<名稱>.github.io` 都是獨立的網站，別人的 `xxx.github.io` 讀不到我們的資料，也用不了我們的 passkey。但同一個 org 的其他 repo 一旦開了 GitHub Pages，網址是 `sideinstall.github.io/<repo>/`，跟網站同源，讀得到所有資料，所以 org 裡的其他 repo 不要開 Pages（2026-12-01 確認只有網站 repo 開著）。
