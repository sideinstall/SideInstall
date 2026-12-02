# 測試計畫

## 1. 開發環境

| 項目 | 需求 |
|---|---|
| 系統 | macOS。只改網頁和 Rust 的話 Linux 也可以，但 iOS 模擬器和 Safari 要在 Mac 上 |
| Rust | 用 rustup 裝，加上 `wasm32-unknown-unknown` target；`wasm-bindgen-cli` 的版本要跟 `Cargo.lock` 裡的 wasm-bindgen 一樣（目前 0.2.130） |
| Node | 20.19 以上（Vite 7 的要求），開發時用 24 和 npm 11 |
| Go | 1.27.4 以上，跑 WISPProxy（配對用的 relay、開發用的 Wisp relay）用 |
| 選用 | Xcode 和 iOS 模擬器、`idevice_id` |

- Homebrew 的 rustc 可能會壞（Homebrew 升級 LLVM 之後找不到符號）。`scripts/build-engine.sh` 會優先用 `~/.cargo/bin` 裡 rustup 的工具鏈。

## 2. 模擬器

- 用一台專用的模擬器，例如：

  ```bash
  xcrun simctl create "Sideinstall Web" com.apple.CoreSimulator.SimDeviceType.iPhone-16-Pro com.apple.CoreSimulator.SimRuntime.iOS-27-2
  ```

- 大的測試 IPA 從 Mac 的 Safari 測，不要拖進模擬器：那會複製一份到系統碟。
- 模擬器測不了配對和真機連線，那些要用真 iPhone（第 10 節）。
- 虛擬 iPhone（vphone）能不能當測試目標還沒確認：它的網路能不能從 Mac 連到、檢查 App 簽章的行為和真機一不一樣、能不能裝 App Store 的 Tailscale。

## 3. 哪些部分在哪裡測

| 部分 | Mac 的 Safari | 模擬器的 Safari | 真機 |
|---|---|---|---|
| UI、狀態匯出匯入、vault、source、`.ics` | ✅ | ✅（iOS 版的 WebKit，也能加到主畫面） | 最後確認一次 |
| Apple 登入、anisette、憑證、App ID、描述檔 | ✅ | ✅ | — |
| IPA 簽署 | ✅（輸出用 `codesign --verify` 或 rcodesign 檢查） | ✅ | — |
| Safari 的 7 天清除、儲存配額 | 部分 | 部分（模擬器用的是 Mac 的磁碟） | ✅ |
| 大 IPA 的記憶體上限 | ❌ | ❌ | ✅ |
| RPPairing、tunnel、RSD、AFC、安裝、misagent | 用開發橋接接真機（第 4 節） | 用開發橋接接真機 | ✅ |
| tailscale-web 經 DERP | ✅ 連真機的 100.x | ✅ | ✅ |
| 同一支手機自己連自己（模式 A、B） | ❌ | ❌ | ✅ 只能真機 |
| Wisp relay（模式 B） | relay 跑在 Mac 上，連真機 | 同左 | relay 跑在 iPhone 上要真機 |

## 4. 開發用的本機橋接後端

webtun connector 多做一個只在開發時用的後端，讓 Mac 上的瀏覽器直接操作真 iPhone，大部分裝置協定的測試不用拿著手機：

1. Mac 上跑 `wispproxy --dev`（[WISPProxy](https://github.com/sideinstall/WISPProxy)），它放行這台 Mac 所在的私有網段（iPhone 的 Wi-Fi IP）、Apple 和 anisette 主機。這樣開發時走的就是模式 B 同一套 Wisp 程式。S1 連線測試頁還在用舊的 `tools/dev-bridge`（每條 TCP 連線一個 WebSocket）。
2. 網頁從 `http://localhost` 開。這樣連 `ws://localhost` 不算混合內容，不會被擋。模擬器的 localhost 就是 Mac 的 localhost，所以模擬器裡的 Safari 也能用。
3. 整個流程（配對驗證 → tunnel → 上傳 → 安裝 → 續簽）都先在這條路上跑通，再換成 tailscale-web 或 relay。
4. 這個後端只在 `localhost` 上啟用，正式網站要拿掉。

## 5. 測試用的 pairing file

- 用網頁自己產生（第 10 節）：iPhone 不用插線。
- 或者 iPhone 插 USB，用 idevice_pair 的「Remote pairing → Create → Save to file…」產生 `pairingFile.plist`。
- 不要用 pymobiledevice3 `remote pair` 的輸出，它缺 `identifier`。
- pairing file 是機密，不要放進 git，用 `.gitignore` 排除。

## 6. 測試用的 Apple ID

- 一定要另開一個 Apple ID 專門測試。開發時會一直撤銷、重簽憑證，也會很快用完每 7 天 10 個 App ID 的額度。用自己平常的帳號，正在用的 SideStore 會跟著壞掉。
- 帳號由你自己建立。帳號資料不要寫進專案檔案。

## 7. 在 iPhone 上除錯

- iPhone 的「設定 › Safari › 進階」打開「網頁檢閱器」。
- 從 Mac Safari 的「開發」選單檢查 iPhone 上的網頁，加到主畫面的 App 也可以。
- 引擎的日誌以 `[engine]` 開頭印在主控台（debug 等級）。日誌不含 pairing file 和金鑰（`logging.rs`）。
- 讀描述檔（`list_profiles`）失敗時，錯誤會寫 misagent 回了多少：
  - 「misagent sent nothing back」：iPhone 沒回應 CopyAll，問題在 misagent，不在連線。
  - 「N of M bytes」：回覆傳到一半斷了或停了，問題在連線（轉送、Tailscale、使用者空間 TCP）。
  - 日誌會記下回覆大小，大回覆每 256 KB 記一次進度。
  - 每 20 秒內只要有資料進來就繼續等，最多等 5 分鐘。

## 8. CI 不需要裝置

- siboot 和 SideInstaller 的 rust-core 有假裝置（`fake_iphone.rs`、假的 RPPairing listener），可以拿來跑協定的單元測試。
- 簽署器用固定的 IPA 和固定的簽章時間做 golden test，檢查輸出每個位元組都一樣（續傳要靠這一點）。
- relay 的 sans-IO 核心用錄下來的封包重播測試。

## 9. 跑 S1（連線測試）

1. 建置：

   ```bash
   npm install
   ```

   ```bash
   npm run build:engine
   ```

2. 在 Mac 上啟動開發橋接，只放行 iPhone 的 Wi-Fi IP（iPhone 的「設定 › Wi-Fi › (i)」裡看得到）：

   ```bash
   npm run bridge -- --allow 192.168.1.23
   ```

3. 啟動網頁：

   ```bash
   npm --workspace web run dev
   ```

4. 用 Mac 的 Safari 打開 `http://127.0.0.1:5173/#/lab`，填 iPhone 的 IP、配對埠（先試 49152），選 pairing file，按「連線」。
5. 成功的話，會列出 tunnel 的位址和 RSD 服務清單。失敗的話，會顯示卡在哪一步（`dial_pairing`、`handshake`、`pair_verify`、`create_listener`、`dial_tunnel`、`tunnel`、`rsd_connect`、`rsd_handshake`）。

條件：iPhone 開著開發者模式、連著同一個 Wi-Fi、螢幕解鎖。沒有真 pairing file 時，可以按「改用假的測試檔」只測連線和錯誤處理。

本機的錯誤處理可以這樣測（`.claude/launch.json` 裡有現成的設定）：
- 橋接只放行 `127.0.0.1`，配對埠填一個關著的埠，例如 49999 → 應該顯示 `dial_pairing：refused`。
- 跑 `node tools/dev-bridge/silent-server.mjs 50001`，配對埠填 50001 → 大約 10 秒後應該顯示 `handshake：no answer within 10 s`。
- IP 填一個沒放行的位址 → 應該顯示 `dial_pairing：blocked`。

## 10. 取得 pairing file（在網頁裡配對）

在 iPhone 的 Safari 上跑「裝置」頁的配對，這台 Mac 當配對用的 relay（WISPProxy 的 `--out pair`）。iPhone 和 Mac 要連同一個 Wi-Fi。三個 repo（SideInstall、WISPProxy、sideinstall.github.io）放在同一個資料夾下。

1. 建置 engine（同第 9 節）。
2. 在 Mac 上開兩個程式：

   ```bash
   npm --workspace web run dev -- --host 0.0.0.0
   ```

   ```bash
   go -C ../WISPProxy run ./cmd/wispproxy --out pair --site http://<Mac 的 IP>:5173/
   ```

   - `--out pair` 只開 WebRTC 入口（UDP 50891），只套用 `pairing` 範本：TCP listen 50890 或系統挑的埠、只收區網位址；UDP 送到 224.0.0.251:5353 或區網位址的 5353；不替網頁連任何地方。每次執行都印出新的 QR code（`--ice random`）。
   - `--site` 讓 QR code 打開開發用網站。
3. 用 iPhone 的相機掃 relay 印的 QR code：Safari 會打開「裝置 › 加入 iPhone › 無線配對 › 另一個 relay」，「連線網址」已經填好。
4. 按「開始配對」，會跳出小視窗。到「設定 › 隱私權與安全性 › 開發者模式」，點「與 Sideinstall Web 配對」，輸入 iPhone 密碼，再輸入小視窗上的配對碼。
5. 配對完成後 iPhone 會加進「裝置」頁，也可以下載 pairing file。

iPad 的 Swift relay（WISPProxy 的 `swift/wisp-relay.swift`）用法一樣：在 Swift Playgrounds 執行，掃它顯示的 QR code。它在 Mac 上也能跑（`swift wisp-relay.swift --site …`），只拿來開發測試；WISPProxy 的 `interop/swiftrelay` 有它的端對端測試（`SWIFT_RELAY=1 go test ./interop/swiftrelay/`）。

沒有 iPhone 時，可以用假 iPhone 測：

```bash
cargo run -p siw-engine --example fake_iphone -- 127.0.0.1:50890 --pin-file <檔案>
```

它扮演 iPhone 那一方，連到 relay 在 50890 的 listener，跑 idevice 的 pair-setup，配對碼從標準輸入讀（或用 `--pin-file`，等檔案出現再讀）。目前只能跑到 M4：idevice 的客戶端在 M5 送的是電腦的資料，沒有真 iPhone 會帶的 `remotepairing_udid`，網頁會顯示 `missing string field remotepairing_udid`。到這一步就表示網頁 → WebRTC → relay → iPhone 整條路和配對碼都對了。在 Mac 上測時，用內建瀏覽器（Chromium）打開 relay 印的連結即可；連結裡的位址要是區網 IP（Chromium 的 WebRTC 不會連 127.0.0.1）。2026-12-02 用 `wispproxy --pairing`（當時的參數，現在是 `--out pair`；`no_tailnet` 版）在內建瀏覽器上跑到 M4；Swift relay（在 Mac 上用 `swiftc -O` 建置）在 iOS 模擬器的 Safari 上跑到 M4：Safari 的 DTLS 憑證簽章驗過，Bonjour 公告登記在 Safari 連進來的那張網卡，結束時撤銷。

## 11. 模式 A：Tailscale

在 iPhone 的 Safari 上開 https://sideinstall.github.io （或第 10 節的開發伺服器），iPhone 同時開著 Tailscale App。

1. 「設定 › 連線」選 Tailscale。控制伺服器可以不填（預設用 Tailscale 的）。下面只有一個主按鈕，一路按下去：「連上 Tailscale」→（連線中…）→「登入 Tailscale」（開新分頁登入，完成後回到原本的分頁）→「前往加入裝置」。失敗時同一個按鈕變成「重試」（換一個新的 engine Worker 重來）。登入過之後，重新載入網頁會自動連回 tailnet。
2. 連上之後選出口節點。清單顯示 tailnet 上的機器名稱（MagicDNS 名稱，例如 `iphone171`，跟管理後台一樣），不是節點自己回報的 hostname。
3. 主按鈕下面的「中斷 Tailscale 連線」會停掉這個網頁的節點（換一個新的 engine Worker，因為 tailscale-web 沒有關閉的呼叫），登入資料保留；之後重新載入也不會自動連，直到再按「連上 Tailscale」。
4. 「裝置」頁、匯入配對和無線配對的 IP 欄是選單：tailnet 上同類的節點（iPhone／iPad 是 `iOS`，Apple TV 是 `tvOS`，看裝置型號決定）列在前面，其他主機另一組，也可以自己輸入。位址是空的時候，預設填出口節點（如果它是同類的 Apple 裝置，也就是 iPhone 自己當出口節點的情況），否則填最可能的在線節點。選擇不會連線，按「連線測試」才會連。

節點清單來自 tailscale-web 的 `getRoutes()`（每個節點自己的 100.x/32 和名稱）和 `status()` 的文字（OS、在不在線）。`status()` 的格式沒有文件，只照 `tailscale status` 的欄位寬鬆地讀；讀不到任何 OS 時就列出所有節點。Wisp 和開發模式改從 relay 的 PEERS 拿清單（Wisp 連線本身的「relay 資訊」擴充，經 WebSocket 和 WebRTC 都能用；舊版 relay 沒有，就只能自己輸入）。

還沒驗證：iPhone 的配對埠會不會在 Tailscale 的介面上回應（網頁經 tailnet 連同一支 iPhone 的 100.x）。連線測試在 100.x 上一直失敗的話，多半就是這裡不通，這時改用出口節點或 subnet router 連 iPhone 的區網 IP。

### 配對時連不到 relay

「無線配對」會分階段顯示：連 relay（目標、經哪條路、秒數）→ 開始廣播（小窗依序亮起「設定 › 隱私權與安全性 › 開發者模式 › 與 Sideinstall Web 配對」）→ iPhone 連上（輸入密碼）→ 配對碼。卡在第一步，就是網頁連不到 relay：

- 「另一個 relay」經 WebRTC 直接在區網連：iPhone 和 relay 要在同一個區網，relay 那台要讓 UDP 50891 進來。進不來時，幾秒後網頁會顯示一行 `siw-answer:1.…` 和 QR code：貼進 relay 的視窗（WISPProxy 的終端機，按 Enter），或用 iPad 的 Swift relay 掃。relay 會先往網頁送封包，讓自己的防火牆放行，連線就通了（第 15 節）。
- 在 relay 那台抓包：`sudo tcpdump -ni any 'udp port 50891 or udp port 5353 or tcp port 50890'`。看得到 STUN 卻沒有後續，多半是用了舊的 QR code（每次執行都換）；完全沒有封包，就是 iPhone 到不了這台（不同網段、防火牆、AP isolation）。

## 12. 網路除錯（設定 › 網路除錯）

經網頁自己的連線（tailscale-web 或 Wisp relay）測試連不連得到，不用另外開終端機。位址可以是 IPv4、IPv6（`2001:db8::1` 或 `[2001:db8::1]:埠`）或主機名稱：

- **curl**：方法加網址，可加標頭和內容。輸出像 `curl -v`：`*` 連線過程（連線、TLS 版本和加密套件、憑證驗證），`>` 送出的標頭，`<` 收到的標頭，最後是內容。用的是 engine 自己的 HTTP/1.1 和 TLS（`siw-http` 的 `send_traced`），不跟隨轉址，內容最多 4 MB。
- **ping**：
  - 「TCP 連線」量建立 TCP 連線的時間，每種連線方式都能用。
  - 「ICMP（經 tailnet）」只有模式 A：真的 ICMP echo，從網頁自己的 tailnet 節點送出，可以打 tailnet 節點、subnet route 或出口節點後面的任何 IPv4／IPv6 位址。經 iOS 的出口節點時，回覆是 iPhone 自己 ping 成功後代為產生的：ping 不通代表 iPhone 自己到不了那裡，或出口節點擋掉了那個目的地（第 13 節）。
  - 「Tailscale ping」是 Tailscale 自己的節點 ping，只能打 tailnet 節點，會顯示直連還是經 DERP。
- **路徑**：先列出網頁會走的路（這個網頁 → 直連或 DERP → tailnet 節點、subnet router 或出口節點 → 目標），模式 A 再做一次真的 UDP traceroute（TTL 從 1 往上，收 time exceeded 和 port unreachable，最多 20 跳，連續 4 跳沒回應就停）。出口節點或 tailnet 不一定會把 ICMP 錯誤送回來，這時每跳都是 `*`。目標加上 `:埠` 會在最後試連一次 TCP。
- **netcat**：TCP 連到 `IP:埠`；模式 A 也可以用 UDP（每次送出、每則收到都是一個 datagram，對方回 port unreachable 時會報錯結束），或在網頁自己的 100.x 上監聽 TCP 埠讓 tailnet 上的其他機器連進來。可以用文字（選換行）或 hex 送訊息。Wisp 模式沒有 UDP：WISPProxy 關掉了 UDP stream。

ICMP、traceroute 和 UDP 是我們自己編的 tailscale-web 加的（`third_party/tailscale-web`）：ICMP 和 UDP 探測直接用 netstack 裡的 gVisor stack（用 reflection 讀 netstack.Impl 沒匯出的 `ipstack`），換 tailscale 版本時要確認這個欄位還在（找不到會直接報錯，不會亂跑）。

### 操作卡住時

沒有進度超過 20 秒，頁面上方會出現提示和「取消」。測法：寫一個完成 Wisp 握手後就不再回應的假 relay（回一個 stream 0 的 CONTINUE，之後什麼都不回），「設定 › 連線 › Wisp relay」填它的 ws:// 網址，再用「網路除錯 › curl」發一個請求。第 20 秒出現提示，按「取消」不到 1 秒就結束並顯示「已取消。」（2026-12-01 在內建瀏覽器測過）。tailscale-web 斷線的情形由 `tailscale-dialer.test.ts` 測（Go 程式停掉、取消）。

## 13. 配對用的 relay（WISPProxy，當時叫 `--pairing`）

原始碼、測試和建置都在 [WISPProxy](https://github.com/sideinstall/WISPProxy)（它的 README 有怎麼測）。在它的 clone 裡：

```bash
go test ./...
```

```bash
sh scripts/build.sh
```

- 建好的檔案在 `dist/`：完整版 `wispproxy-*` 和不含 tsnet 的 `wispproxy-lite-*`（Linux x86_64、aarch64，macOS universal，Windows exe）。發佈時推一個 `v*` tag，GitHub Actions 的 release workflow 會建置並放進 release；網站的 `relay.sh`（WISPProxy 的 `install.sh`）從最新的 release 下載 lite 版，用預設值執行（當時是 `--pairing`）。
- 在本機試安裝腳本，不從 release 下載：`WISPPROXY_BASE=file://$PWD/dist sh install.sh --version`。
- 不帶參數執行（Windows 點兩下）就是預設的 relay（當時是 `--pairing`，2026-12-03 起是配對加安裝、服務區網）。Windows 這裡沒有機器可以測：CI 在 Linux、macOS、Windows 跑 `go test`；真的點兩下、防火牆、SmartScreen 和多播到 iPhone 要在實機上測。

## 14. 經 WebRTC 連 relay

relay 的 QR code 帶著 WebRTC 需要的東西（`relay=` 的位址和 `rtc=` 的 ufrag、密碼、憑證指紋），掃描打開的網頁直接經區網連 relay，不用憑證（architecture.md 第 5.4 節）。一般的 relay 用 `--rtc` 開這個入口（連結打開「設定」，當主要連線）；`--pairing` 的連結打開配對頁，只給配對用。

- 網頁已經開著時再掃一次 QR code（relay 重新執行，密碼換了），網址只有 `#` 後面變，網頁不會重新載入：「裝置」頁收到 `hashchange` 會重開配對、讀新的連結。
- 真 iPhone 還沒測過，要確認：連得上（同一個區網、防火牆放行 UDP 50891），切到「設定」輸入配對碼時（PiP 和聲音讓網頁繼續跑）WebRTC 不會斷。

## 15. relay 那台擋掉連入時（answer）

relay 那台的防火牆擋掉所有連入的 UDP 時（例如 Windows 防火牆的詢問被按了取消），網頁的 STUN 檢查進不去。網頁連不上約 4 秒後顯示一行 `siw-answer:1.<ufrag>.<密碼>.<指紋>.<候選位址>` 和它的 QR code；relay 從標準輸入（WISPProxy）或相機、輸入欄（iPad 的 Swift relay）收到後，先往網頁的候選位址送 STUN 請求，打開自己的防火牆，網頁接下來的檢查就進得去。候選位址可能是 `<uuid>.local`（瀏覽器在沒有相機、麥克風權限時隱藏本機 IP），relay 用 mDNS 查。

在 Mac 上測：把連結的埠改成沒人聽的埠（例如 50899），網頁的檢查就到不了 relay；按開始配對，約 4 秒後出現 answer 卡片，把那一行寫進 relay 的標準輸入（例如 relay 從 FIFO 讀）。relay 會從真正的埠往網頁的候選位址敲門，網頁把它當成新的 relay 位址回頭檢查，就連上了。

- 2026-12-02 iOS 模擬器的 Safari：在 Safari 已經判定 ICE 失敗之後（開始約 30 秒）才貼上，relay 用 mDNS 查到 Safari 的 `<uuid>.local`，敲門後 38 ms 連上，接著跑到「已開始廣播」。所以 answer 顯示出來之後，網頁不把 ICE 的 failed 當成結束（`lib/relay-rtc.ts`）。
- 內建瀏覽器（Chromium）用自己的 mDNS responder，不回 relay 的 legacy unicast 查詢，relay 查不到它的候選位址；Safari 的名稱是登記在系統的 mDNSResponder，查得到。
- relay 收 answer、打洞的細節由 WISPProxy 和 Swift relay 各自的測試涵蓋（用會丟掉網頁封包、直到 relay 先送封包為止的轉送器模擬防火牆）。真的 Windows 防火牆還沒測過。

## 16. 在網頁裡掃 QR code

「連線網址」旁的相機按鈕開 `app/QrScanner.svelte`。內建瀏覽器沒有相機，會顯示「找不到可以用的相機」；讀 QR code 的部分可以在主控台測：把 QR code 畫在 canvas 上，交給 `lib/qr-scan.ts` 的 `readQr`（瀏覽器有 `BarcodeDetector` 時用它），或直接呼叫 engine 的 `decodeQr`（rqrr），正反色各一次。`readQrFile` 用 canvas 轉成的 PNG 測「從照片選」。engine 這邊的 `cargo test` 也有正反色的測試（`qr::tests`）。真 iPhone 上要確認：Safari 會問相機權限、掃得到終端機和 Swift Playgrounds 顯示的 QR code，以及加到主畫面的網頁 App 也能開相機。

## 17. 手動轉送（socat）

沒有 iPhone 時，在 Mac 上用 socat 和假 iPhone 測：

1. 開發用網站和 `wispproxy --dev`（第 10 節），連線方式選「Wisp relay」，填 `ws://<Mac 的 IP>:8790/wisp/`（2026-12-03 起沒有另外的「開發用」連線方式）。`--dev` 不放行 127.0.0.1，轉送的 IP 要填 Mac 的區網 IP。
2. `socat TCP4-LISTEN:50891,reuseaddr TCP4-LISTEN:50890,reuseaddr`
3. 「無線配對 › 手動轉送」填 Mac 的區網 IP，看封包（hex 裡應該有那個 IP 的 4 個位元組，例如 127.0.0.1 是 `7f 00 00 01`）和 socat 指令，按「開始配對」，網頁顯示「已連上轉送」。
4. `fake_iphone 127.0.0.1:50890 --pin-file <檔案>`，把配對碼寫進檔案，應該跑到 M4（`missing string field remotepairing_udid`）。socat 配對一次就結束。

2026-12-01 在內建瀏覽器上跑到 M4。真的在 iPhone 上用發包 App 和 socat 還沒測過。

## 18. 開發者自己的 build（直接安裝、保留原 bundle ID）

選項出不出現由 `lib/own-build.ts` 決定，`own-build.test.ts` 涵蓋各種描述檔（這台、別台、過期、萬用 App ID、企業版、沒簽名）和團隊判斷。IPA 的 team ID 和內嵌描述檔由 `siw-sign` 的 `inspect` 讀出，`cargo test -p siw-sign` 有測。

畫面可以不接 iPhone 在內建瀏覽器看：用 `siw-sign` 的測試工具簽一個 IPA，內嵌的描述檔加上 `ProvisionedDevices`（假 UDID）和 `ExpirationDate`，bundle ID 保留原本的；在開發用網站的主控台用 `import('/src/state/app-state.svelte.ts')` 暫時加一支同 UDID 的裝置和一個同團隊的 Apple ID（不要存），到「安裝」頁用 `DataTransfer` 把 IPA 放進檔案欄位。

- 2026-12-02 內建瀏覽器：兩個選項都出現；勾「不重簽，直接安裝」後重簽的選項收起來，沒有 Apple ID 也能按安裝；UDID 換掉後只剩「描述檔沒有包含這台 iPhone」的說明；App 頁的原樣安裝紀錄沒有續簽按鈕。
- 還沒在 iPhone 上測：直接安裝 Development／Ad Hoc 匯出的 IPA，以及保留原 bundle ID 重簽（沿用 Xcode 註冊的 App ID、註冊新的、別的團隊擁有時 Apple 的錯誤訊息是否含 "not available"、App group 的建立和指派）。

## 19. 兩種 mDNS 宣告（廣播、投送）

`lib/announce-guess.ts` 的預設猜測、`lib/self-ip.ts` 讀 candidate、`lib/shortcut-ip.ts` 的捷徑網址和分頁交接都有單元測試。

- 2026-12-03 內建瀏覽器（Chromium）：
  - 「配對方式」下面多了「mDNS 宣告」，切到「投送」會出現 iPhone IP 欄位、相機和捷徑按鈕。
  - 沒有相機權限時 `readSelfIp(false)` 回 `masked: true`。
  - 開第二個分頁到 `#/devices?pair&selfip=192.168.1.23`：新分頁說已交回，原分頁的欄位填進了這個 IP。
- iSH 探測程式（linux/386 的 Go，只送兩個位元組的 UDP，不是 DNS 封包）：
  - 確認 Go 能不能在 iSH 裡跑、列網卡會不會失敗、預設路由的位址拿不拿得到；
  - 確認送到自己 Wi-Fi IP 的 5353 和送到 224.0.0.251 各會怎樣；
  - 確認自己連自己時對方看到的位址。
  - 在 Mac 上（同樣是 XNU）跑過：連到自己的 Wi-Fi IP，對方看到的就是那個 Wi-Fi IP，不是 127.0.0.1。
- 還沒在 iPhone 上測：
  - 投送讓「設定」列出「與 Sideinstall Web 配對」：區網另一台 relay、iPad 的 Swift relay、iSH 裡的 relay；
  - 真的 Safari 給相機權限後讀到的 IP；
  - 捷徑在 iOS 上回來時開在哪個分頁；
  - 「取得目前 IP 位址」開著 VPN 時給什麼。

## 20. 在這台上安裝（iSH 或 iPad 的 Swift relay，加 LocalDevVPN）

- 2026-12-03 真 iPhone（iOS 27）：iSH 裡跑 WISPProxy 的 i386 版 `--pairing`，Safari 經 WebRTC 連它，用「投送」宣告到 iPhone 自己的 Wi-Fi IP；「設定 › 開發者模式」列出了「與 Sideinstall Web 配對」，點了之後 iPhone 連進 relay，網頁跳出配對碼（已經配對過，沒有輸入）。
- iSH 的系統呼叫問題可以在 Mac 上用 iSH 的命令列版重現（照 ish-app/ish 的 README 建：meson、ninja、lld、libarchive；`tools/fakefsify` 把 i386 的 Alpine minirootfs 轉成檔案系統，再用 `./ish -f alpine /bin/sh -c …` 跑。剛 kill 掉 ish 之後第一次啟動偶爾會卡住，先跑一次 `/bin/true`）。用它驗證過：relay 退回 0.0.0.0 的 WebRTC、listen、後備的 accept、把連線交給網頁。
- `lib/device-host.ts` 有單元測試。
- 還沒在 iPhone 上測：relay 當連線代理、裝置位址自動用 10.7.0.1、經 LocalDevVPN 列出 App 和安裝、iSH 裡的傳輸速度；iPad 的 Swift relay 全部都還沒在 iPad 上跑過。

## 21. relay 的三個設定（`--out`、`--in`、`--ice`）

- 2026-12-03 在 Mac 上：
  - WISPProxy 的 Go、Rust 測試全過（含 `no_tailnet`、拿掉範本的版本、386 的 vet）；新的測試涵蓋三個參數的解析和預設值、`sign`／`pair`／`full` 的規則、`--in` 的關鍵字和 CIDR、listener 也套用 `--in`。
  - iSH 命令列版：安裝腳本問要不要在打開 iSH 時自動啟動，答「是」後 `~/.profile` 多一段有標記的設定；用 login shell 模擬打開 iSH，relay 在背景啟動，連結是 `#/settings?relay=10.7.0.1:50891,<Wi-Fi IP>:50891`，金鑰從 `rtc.json` 讀回（固定），沒有 QR code，只服務這台。
  - Swift 版：iOS 15（Swift 5、6）和 macOS 型別檢查過；`--in self` 的連結 `10.7.0.1` 排第一、不印 QR、金鑰固定；`--out pair` 開配對頁、印 QR；用 Swift relay 跑的互通測試全過。
- 還沒在實機上測：iPhone 上 Safari 經 LocalDevVPN 連到 `10.7.0.1:50891` 的 WebRTC（網頁存的連線換網路後還能用）、iSH 開啟時自動啟動、`--in self` 擋掉區網別台；iPad 上的 Swift relay。

## 22. 連線面板和「跑一個 relay」

- `lib/relay-command.ts`（指令、Windows 檔名、Swift 開頭兩行）和公網 IP 的區網判斷有單元測試。
- 2026-12-03 內建瀏覽器：「設定 › 連線」只剩 Tailscale 和 Wisp relay 兩個分頁；Wisp 分頁選「只配對＋自己」時，Linux 指令變成 `… | sh -s -- --out pair --in self`，Windows 下載換成 `…-pair.exe` 並附命令列的說明；「配對 › 另一個 relay」沒有 Tailscale 分頁，預設「只配對」。對象選「自己」、平台選 Linux／macOS 時多一排「保活方式」，選 iSH 時指令是 `wget -qO- …/relay.sh | sh -s -- --in self --keepalive ish`，選無時是 `(curl -fsSL … || wget -qO- …) | sh -s -- --in self`。Swift 開頭兩行的改寫要等網站上的 `wisp-relay.swift` 換成新版才看得到（網頁從網站抓它）。
- 還沒測：Windows 上雙擊 `…-pair.exe`；學校那種公網 IP 的區網。
