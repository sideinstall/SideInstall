# 測試計畫

## 1. 開發環境

| 項目 | 需求 |
|---|---|
| 系統 | macOS。只改網頁和 Rust 的話 Linux 也可以，但 iOS 模擬器和 Safari 要在 Mac 上 |
| Rust | 用 rustup 裝，加上 `wasm32-unknown-unknown` target；`wasm-bindgen-cli` 的版本要跟 `Cargo.lock` 裡的 wasm-bindgen 一樣（目前 0.2.130） |
| Node | 20.19 以上（Vite 7 的要求），開發時用 24 和 npm 11 |
| Python | 3，跑區網配對小幫手用 |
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

在 iPhone 的 Safari 上跑「裝置」頁的配對，這台 Mac 同時當區網小幫手和開發用的 Wisp relay。iPhone 和 Mac 要連同一個 Wi-Fi。三個 repo（SideInstall、WISPProxy、sideinstall.github.io）放在同一個資料夾下。

1. 建置 engine（同第 9 節）。
2. 在 Mac 上開三個程式（`.claude/launch.json` 裡有 `pair-helper`、`wispproxy-dev`、`web-lan`）：

   ```bash
   swift ../sideinstall.github.io/pair-helper.swift
   ```

   ```bash
   go -C ../WISPProxy run ./cmd/wispproxy --dev
   ```

   ```bash
   npm --workspace web run dev -- --host 0.0.0.0
   ```

   - 小幫手在 [PairingHelper](https://github.com/sideinstall/PairingHelper)：Rust 版在它的 clone 裡 `cargo run -- --site http://<Mac 的 IP>:5173/`（QR code 才會指向開發用網站），或 Swift 版 `swift swift/pair-helper.swift --site …`（Mac、iPad）。都聽 50891 等網頁連進來，啟動時會印出這台電腦的 IP。掃 Rust 版的 QR code 會經 WebRTC 直接連，不經 Wisp（第 15 節）；這一節測的是輸入位址、經 Wisp 的路線。
   - `wispproxy --dev` 聽 `0.0.0.0:8790`，放行這台 Mac 所在的私有網段（49152–65535 埠：小幫手和 iPhone）、Apple 和 anisette 主機；只接受從 localhost 或 `http://<這台 Mac 的私有 IP>:5173` 載入的網頁。它不放行 127.0.0.1，小幫手的 IP 要填區網 IP。
3. iPhone 的 Safari 打開 `http://<Mac 的 IP>:5173/#/settings`，連線方式選「開發用」，網址填 `ws://<Mac 的 IP>:8790/wisp/`。
4. 到「裝置 › 加入 iPhone › 無線配對 › 配對小幫手」，在「連線網址」只填小幫手的 IP，按「開始配對」，會跳出小視窗。到「設定 › 隱私權與安全性 › 開發者模式」，點「與 Sideinstall Web 配對」，輸入 iPhone 密碼，再輸入小視窗上的配對碼。
5. 配對完成後 iPhone 會加進「裝置」頁，也可以下載 pairing file。

沒有 iPhone 時，可以用假 iPhone 測前半段。Rust 版小幫手的 iPhone 埠是 50890（被佔走時會印出改用的埠）；Swift 版的埠由系統決定，先用 `dns-sd -B _remotepairing-pairable-host._tcp local.` 找到執行個體，再用 `dns-sd -L <執行個體> _remotepairing-pairable-host._tcp local.` 查埠：

```bash
cargo run -p siw-engine --example fake_iphone -- 127.0.0.1:50890
```

它扮演 iPhone 那一方，跑 idevice 的 pair-setup，配對碼從標準輸入讀（或加 `--pin-file <檔案>`，等檔案出現再讀）。目前只能跑到 M4：idevice 的客戶端在 M5 送的是電腦的資料，沒有真 iPhone 會帶的 `remotepairing_udid`，網頁會顯示 `missing string field remotepairing_udid`。到這一步就表示網頁 → Wisp → 小幫手 → iPhone 整條路和配對碼都對了。

## 11. 模式 A：Tailscale

在 iPhone 的 Safari 上開 https://sideinstall.github.io （或第 10 節的開發伺服器），iPhone 同時開著 Tailscale App。

1. 「設定 › 連線」選 Tailscale。控制伺服器可以不填（預設用 Tailscale 的）。下面只有一個主按鈕，一路按下去：「連上 Tailscale」→（連線中…）→「登入 Tailscale」（開新分頁登入，完成後回到原本的分頁）→「前往加入裝置」。失敗時同一個按鈕變成「重試」（換一個新的 engine Worker 重來）。登入過之後，重新載入網頁會自動連回 tailnet。
2. 連上之後選出口節點。清單顯示 tailnet 上的機器名稱（MagicDNS 名稱，例如 `iphone171`，跟管理後台一樣），不是節點自己回報的 hostname。
3. 主按鈕下面的「中斷 Tailscale 連線」會停掉這個網頁的節點（換一個新的 engine Worker，因為 tailscale-web 沒有關閉的呼叫），登入資料保留；之後重新載入也不會自動連，直到再按「連上 Tailscale」。
4. 「裝置」頁、匯入配對和無線配對的 IP 欄是選單：tailnet 上同類的節點（iPhone／iPad 是 `iOS`，Apple TV 是 `tvOS`，看裝置型號決定）列在前面，其他主機另一組，也可以自己輸入。位址是空的時候，預設填出口節點（如果它是同類的 Apple 裝置，也就是 iPhone 自己當出口節點的情況），否則填最可能的在線節點。選擇不會連線，按「連線測試」才會連。

節點清單來自 tailscale-web 的 `getRoutes()`（每個節點自己的 100.x/32 和名稱）和 `status()` 的文字（OS、在不在線）。`status()` 的格式沒有文件，只照 `tailscale status` 的欄位寬鬆地讀；讀不到任何 OS 時就列出所有節點。Wisp 和開發模式改從 relay 的 `GET /api/peers` 拿清單（WISPProxy；舊版 relay 沒有這個 API，就只能自己輸入）。

還沒驗證：iPhone 的配對埠會不會在 Tailscale 的介面上回應（網頁經 tailnet 連同一支 iPhone 的 100.x）。連線測試在 100.x 上一直失敗的話，多半就是這裡不通，這時改用出口節點或 subnet router 連 iPhone 的區網 IP。

### 配對時連不到小幫手

「無線配對」會分階段顯示：連小幫手（目標 IP:埠、經哪條路、秒數）→ 小幫手開始廣播（小窗依序亮起「設定 › 隱私權與安全性 › 開發者模式 › 與 Sideinstall Web 配對」）→ iPhone 連上（輸入密碼）→ 配對碼。卡在第一步，就是網頁連不到小幫手：

- 看「經哪條路」：顯示「經 WebRTC，直接在區網」時看第 15 節。模式 A 要顯示「經 subnet router …」才連得到小幫手的區網 IP。顯示「只有出口節點」或「沒有 subnet router 涵蓋」的話，讓小幫手那台裝 Tailscale 並 `tailscale set --advertise-routes=<網段>`，再到 admin console 核准。出口節點不會轉送到它自己那一側的區網（第 13 節）。
- 在小幫手那台抓包：`sudo tcpdump -ni any 'tcp port 50891 or udp port 5353'`（小幫手聽別的埠就換成那個埠）。網頁的連線是 TCP，mDNS 廣播是 UDP 5353。
- 小幫手位址可以寫成 `IP:埠`；只填 IP 就是 50891。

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

沒有進度超過 20 秒，頁面上方會出現提示和「取消」。測法：寫一個完成 Wisp 握手後就不再回應的假 relay（回一個 stream 0 的 CONTINUE，之後什麼都不回），「設定 › 連線 › 開發用」指向它，再用「網路除錯 › curl」發一個請求。第 20 秒出現提示，按「取消」不到 1 秒就結束並顯示「已取消。」（2026-12-01 在內建瀏覽器測過）。tailscale-web 斷線的情形由 `tailscale-dialer.test.ts` 測（Go 程式停掉、取消）。

## 13. 經出口節點連小幫手（輸入位址時）

iPhone 自己當出口節點時，網頁經 tailscale-web 連不到小幫手的區網位址：出口節點一定會擋掉私有 IPv4，也會擋掉它自己網卡上的網段，IPv6 的 /64 也算（tailscale.com 的 `ipn/ipnlocal/local.go`，`shrinkDefaultRoute`；細節見 architecture.md 第 5.4 節）。所以經 iPhone 出口節點只連得到不在 iPhone 同一個網段的小幫手，例如另一個 IPv6 前綴上的 VM。一般家裡只有一個 /64，這條路不通：

- 掃小幫手的 QR code，經 WebRTC 直接連（第 15 節），不經 Tailscale。
- 或讓小幫手那台裝 Tailscale 當 subnet router（第 11 節）。

確認的方法：網路除錯 › ping › ICMP，打小幫手的位址。不要用公網 IPv6 位址判斷：iOS 出口節點的 ICMP 回覆是 iPhone 自己代 ping 的，公網 ping 不通只說明 iPhone 自己出不去。

## 14. Rust 版小幫手

原始碼、測試和建置都在 [PairingHelper](https://github.com/sideinstall/PairingHelper)（它的 README 有怎麼測）。在它的 clone 裡：

```bash
cargo test
```

```bash
sh scripts/build.sh
```

- 建好的檔案在 `dist/`，發佈時放進 GitHub release（`gh release create`）。網站的 `helper.sh` 從最新的 release 下載。
- 在本機試安裝腳本，不從 release 下載：`SIW_HELPER_BASE=file://$PWD/dist sh install.sh --version`。
- QR code：小幫手啟動時印出的連結（QR code 下面那行）可以直接在瀏覽器打開，應該會打開「裝置 › 無線配對 › 配對小幫手」，「連線網址」填好這個連結。開發用網站加 `--site http://<Mac 的 IP>:5173/`。
- Linux 版可以在 Docker 裡跑（要把 50890、50891 對應出來；容器裡的 mDNS 到不了實體網路，只能測連線那一段）。Docker Desktop 沒有分享專案所在的磁碟時（掛進去會是空資料夾），用 `docker create` 加 `docker cp` 把執行檔放進去。
- Windows：這裡沒有 Windows 可以測，由 PairingHelper 的 GitHub Actions（`.github/workflows/ci.yml`）在 Linux、macOS、Windows（MSVC，和網站上 exe 用的 GNU 工具鏈）跑 `cargo test` 和 clippy。`tests/session.rs` 會啟動建好的執行檔，在 loopback 上走完一次：網頁的 hello、`SIWA`、iPhone 連進來、`SIWD`、兩個方向互傳資料。真的在 Windows 上點兩下、防火牆、SmartScreen 和多播到 iPhone，要在實機上測。本機要建 Windows 版得先裝 mingw-w64（`brew install mingw-w64`）。
- WebRTC 的部分（`src/rtc`）：`cargo test` 裡的 `rtc::tests::a_browser_stack_connects_and_talks` 用 str0m 扮演瀏覽器，走完 ICE-lite、DTLS、SCTP，兩個方向各送幾 KB。str0m 會編 aws-lc（要 cmake），所以只在 Linux 和 macOS 跑，Windows 的 CI 跳過這個測試。瀏覽器上的測試見第 15 節。
- 位址過濾：容器加 `--cap-add NET_ADMIN --sysctl net.ipv6.conf.default.disable_ipv6=0`，建兩張 dummy 網卡：一張 `multicast on`，加一個穩定的 IPv6、一個 `preferred_lft 0`（deprecated）的 IPv6 和一個 169.254 位址；另一張不開 multicast。小幫手只應該印出第一張的 IPv4 和穩定的 IPv6。2026-12-01 在 Debian 容器（x86_64 版）和 Mac 上測過。

## 15. 經 WebRTC 連小幫手（掃 QR code）

Rust 版小幫手的 QR code 帶著 WebRTC 的 offer（`rtc=`），掃描打開的網頁直接經區網連小幫手，不需要 Tailscale 或 Wisp（architecture.md 第 5.4 節）。

沒有 iPhone 時，在 Mac 上測：

1. `npm --workspace web run dev`，再在 PairingHelper 的 clone 裡執行 `cargo run -- --site http://localhost:5173/`。
2. 在瀏覽器打開小幫手印出的連結（QR code 下面那行），或把它貼進「無線配對 › 配對小幫手」的「連線網址」。欄位下面應該顯示「會經 WebRTC 直接在區網連小幫手」和位址清單。連結裡的位址要用區網 IP：Chromium 的 WebRTC 不會連 127.0.0.1。
3. 按「開始配對」。小幫手印出 `Page connected from … (WebRTC).` 和 `Announcing on …`，網頁顯示「已開始廣播」。
4. 用第 10 節的假 iPhone 接著跑（`fake_iphone 127.0.0.1:50890 --pin-file <檔案>`，把網頁上的配對碼寫進那個檔案），應該跑到 M4（`missing string field remotepairing_udid`）。

2026-12-01 Rust 版和 Swift 版（`swift pair-helper.swift --site http://localhost:5173`）各在內建瀏覽器（Chromium）和 iOS 模擬器的 Safari（`open_url` 打開同一個連結）上跑到 M4。Swift 版的 iPhone 埠由系統決定，見第 10 節。

網頁已經開著時再掃一次 QR code（小幫手重新執行，offer 換了），網址只有 `#` 後面變，網頁不會重新載入：「裝置」頁收到 `hashchange` 會重開配對、讀新的 offer。在模擬器上先開舊的連結、再開新的連結就能測。

真 iPhone：在同一個 Wi-Fi 的電腦上跑小幫手，用 iPhone 的相機掃 QR code，在打開的頁面按「開始配對」，再照小視窗到「設定」配對。還沒在真 iPhone 上測過，要確認的有：

- 連得上（iPhone 和小幫手在同一個區網、防火牆放行 UDP 50891）。
- 切到「設定」輸入配對碼時（PiP 和聲音讓網頁繼續跑），WebRTC 連線不會斷。

連不上時：

- 小幫手每次執行的 QR code 都不一樣（ICE 密碼和憑證都是新的）；重新執行後要重新掃。
- 在小幫手那台抓包：`sudo tcpdump -ni any 'udp port 50891'`。看得到 iPhone 送來的 STUN（binding request）卻沒有後續，多半是密碼不對（舊的 QR code）；完全沒有封包，就是 iPhone 到不了這台（不同網段、防火牆、AP isolation）。
- 也可以在「連線網址」只填小幫手的 IP，改經 Tailscale 或 Wisp 連（第 10、11 節）。

## 16. 在網頁裡掃 QR code

「連線網址」旁的相機按鈕開 `app/QrScanner.svelte`。內建瀏覽器沒有相機，會顯示「找不到可以用的相機」；讀 QR code 的部分可以在主控台測：把 QR code 畫在 canvas 上，交給 `lib/qr-scan.ts` 的 `readQr`（瀏覽器有 `BarcodeDetector` 時用它），或直接呼叫 engine 的 `decodeQr`（rqrr），正反色各一次。`readQrFile` 用 canvas 轉成的 PNG 測「從照片選」。engine 這邊的 `cargo test` 也有正反色的測試（`qr::tests`）。真 iPhone 上要確認：Safari 會問相機權限、掃得到終端機和 Swift Playgrounds 顯示的 QR code，以及加到主畫面的網頁 App 也能開相機。

## 17. 手動轉送（socat）

沒有 iPhone 時，在 Mac 上用 socat 和假 iPhone 測：

1. 開發用網站和 `wispproxy --dev`（第 10 節），連線方式選「開發用」。`--dev` 不放行 127.0.0.1，轉送的 IP 要填 Mac 的區網 IP。
2. `socat TCP4-LISTEN:50891,reuseaddr TCP4-LISTEN:50890,reuseaddr`
3. 「無線配對 › 手動轉送」填 Mac 的區網 IP，看封包（hex 裡應該有那個 IP 的 4 個位元組，例如 127.0.0.1 是 `7f 00 00 01`）和 socat 指令，按「開始配對」，網頁顯示「已連上轉送」。
4. `fake_iphone 127.0.0.1:50890 --pin-file <檔案>`，把配對碼寫進檔案，應該跑到 M4（`missing string field remotepairing_udid`）。socat 配對一次就結束。

2026-12-01 在內建瀏覽器上跑到 M4。真的在 iPhone 上用發包 App 和 socat 還沒測過。
