# 程式架構

這份文件講程式怎麼切：哪些東西跑在哪裡、模組邊界、介面、資料格式。產品層面的設計見 [architecture.md](architecture.md)。

## 1. 總覽

```mermaid
flowchart TB
  subgraph main["主執行緒"]
    UI["UI"]
    ST["狀態（localStorage）"]
    VK["vault 金鑰<br/>（WebAuthn PRF／密碼）"]
  end

  subgraph worker["engine Worker"]
    EN["siw-engine（Rust → WASM）<br/>安裝、續簽、更新流程"]
    DEV["siw-device<br/>idevice：RPPairing、tunnel、RSD、AFC、安裝、misagent"]
    APL["siw-apple<br/>isideload：登入、anisette、憑證、App ID、描述檔"]
    SIG["siw-signer<br/>簽署"]
    NET["siw-net<br/>Dialer：Wisp／tailscale-web"]
    SHIM["fetch 攔截<br/>Apple 主機改走 Wisp，在網頁裡做 TLS"]
    TSW["tailscale-web（Go → WASM）<br/>只有模式 A 才載入"]
    STO["OPFS（IPA）、IndexedDB（加密的 vault）"]
  end

  UI <-- "RPC：指令、工作事件" --> EN
  VK -- "CryptoKey" --> EN
  EN --- DEV & APL & SIG
  DEV --> NET
  APL --> SHIM --> NET
  NET --> TSW
  EN --- STO
  NET -- "WebSocket（Wisp）" --> R["relay／開發橋接／公開 Wisp 中繼"]
  TSW -- "WebSocket" --> D[(DERP)]
```

## 2. 執行環境

| 地方 | 放什麼 | 為什麼 |
|---|---|---|
| 主執行緒 | UI、非機密的狀態（localStorage）、檔案選擇、WebAuthn、Screen Wake Lock、`.ics` 和捷徑連結 | localStorage 和 WebAuthn 只能在主執行緒用 |
| engine Worker（module worker） | Rust 核心、連線、Apple API、簽署、OPFS、vault | OPFS 的 `createSyncAccessHandle` 只能在 Worker 用；長時間的運算不卡 UI；解密後的機密只放在 Worker 記憶體裡 |
| Service Worker | 快取網站外殼和 WASM 檔案 | tailscale-web 的 WASM 很大，不要每次都重新下載。Cache Storage 一樣適用 ITP 清除規則 |
| signer Worker（之後才做，M4） | 大檔案的雜湊運算 | 只有在量過、確定 CPU 是瓶頸時才拆出來 |

- `wasm32-unknown-unknown` 是單執行緒的；非同步靠 `wasm-bindgen-futures`。
- 不用 SharedArrayBuffer，所以不需要 COOP/COEP 標頭。Worker 之間用 transfer 傳 `ArrayBuffer`。
- tailscale-web 預設把狀態存在 localStorage，但 Worker 裡沒有 localStorage。所以要傳一個 storage adapter 給它：初始化時從 IndexedDB 載入到記憶體，寫入時再非同步寫回。

## 3. 目錄結構

```
SideInstall/
├── Cargo.toml                 # Rust workspace
├── package.json               # npm workspaces
├── crates/
│   ├── siw-net/               # Dialer；把 JS 的連線接成 idevice 用的串流
│   ├── siw-http/              # HTTP/1.1 + TLS（rustls）+ WebSocket，連線由 JS 提供
│   ├── siw-apple/             # Apple ID 登入、anisette v3、開發者服務（移植自 BariStore）
│   ├── siw-sign/              # 讀 IPA、簽署、CSR、PKCS#12（移植自 BariStore）
│   └── siw-engine/            # wasm-bindgen 匯出：配對、裝置工作階段、安裝和續簽流程；examples/fake_iphone.rs 是測試用的假 iPhone
├── web/                       # Vite + TypeScript + Svelte 5
│   └── src/
│       ├── app/               # 頁面、actions.ts（每個使用者動作一個函式）
│       ├── state/             # StateV1（types.ts）、IndexedDB、vault、匯出入、來源、提醒
│       ├── engine-client/     # 給 UI 用的 RPC（protocol.ts 是合約）
│       ├── worker/            # Worker 進入點；Wisp、tailscale-web、開發橋接三種 dialer
│       └── lib/               # 共用元件、i18n、子母畫面小窗
├── tools/
│   ├── dev-bridge/            # 開發用：WebSocket→TCP 橋接；--lan 讓同一個 Wi-Fi 的 iPhone 也能用
│   └── bg-test/               # Safari 背景執行測試（音訊、子母畫面）
└── docs/
```

- relay 已經是獨立的 repo（WISPProxy），不依賴任何 `siw-*` crate；iOS 上架的 relay App 也要從那裡做，跟本專案無關。
- `siw-*` 是 Sideinstall Web 的縮寫。

## 4. Rust crates

2026-11-30 改了做法：Apple 登入、簽署和安裝流程不用 isideload，改移植 BariStore（MIT）的實作。它是一支完整、在 iOS 27 真機上驗證過的 Rust 側載程式，而且跟著 Apple 10–11 月的改動更新過（第 8 節的變化表）。isideload 停在 0.5.2，要補的地方太多。Wisp 客戶端改用 TypeScript 寫在 Worker 裡（`web/src/worker/wisp-dialer.ts`），不另做 `wisp-proto` crate。

| crate | 負責 | 主要依賴 |
|---|---|---|
| `siw-net` | `Dialer`；`JsDialer`（呼叫 JS 的 Wisp、tailscale-web 或開發橋接）；把 JS 串流轉成 idevice 的 `ReadWrite` | wasm-bindgen |
| `siw-http` | HTTP/1.1 客戶端，TLS 在 WASM 裡自己做（rustls + rustls-rustcrypto，根憑證是 webpki-roots 加 Apple Root CA）；下載串流；WebSocket（anisette v3 的 provisioning） | rustls、tokio-rustls |
| `siw-apple` | GrandSlam 登入、雙重認證、anisette v3、開發者服務（團隊、裝置、憑證、App ID、app group、描述檔、Increased Memory Limit）、哪個 entitlement 由哪個 capability 給（`capabilities.rs`）。狀態全部放在 `AppleState`，由網頁存進 vault | siw-http |
| `siw-sign` | 讀 IPA（bundle、權限、圖示）、在記憶體裡重新簽署（CodeDirectory、CMS、CodeResources）、金鑰和 CSR、PKCS#12 | rsa、zip |
| `siw-engine` | 對外的 API：配對（`pair_host.rs`）、裝置工作階段（`device.rs`：配對驗證、tunnel、RSD、AFC、installation_proxy、misagent、找配對埠）、安裝和續簽流程（`flows.rs`，App ID 命名規則照 BariStore 的 install.rs） | 上面全部、idevice |

relay 是獨立的 repo：[sideinstall/WISPProxy](https://github.com/sideinstall/WISPProxy)（Go，tsnet；設定檔的 Rust 版 `relay-config` 也在那裡）。`wispproxy --dev` 不用 Tailscale，給開發時在區網用。

idevice（0.1.68，MIT）已經有 `wasm` feature：用 `rustls-rustcrypto` 當純 Rust 的加密後端，`getrandom` 走 Web Crypto，計時器換成 `wasmtimer`；傳輸層由使用者自己提供 `ReadWrite`。我們要開的 features：

```toml
idevice = { version = "0.1.68", default-features = false, features = [
  "wasm", "remote_pairing", "rsd", "xpc", "tunnel_tcp_stack",
  "afc", "installation_proxy", "misagent",
] }
```


## 5. 介面

### 5.1 Dialer

```rust
// siw-net
#[async_trait(?Send)]
pub trait Dialer {
    async fn dial_tcp(&self, host: &str, port: u16) -> Result<Box<dyn ReadWrite>, DialError>;
}

pub enum DialError {
    Refused,        // Wisp 0x44，或 TCP RST
    TimedOut,       // Wisp 0x43
    Blocked,        // Wisp 0x48，被 relay 的白名單擋
    Throttled,      // Wisp 0x49
    Unreachable,    // Wisp 0x42
    Transport(String),
}
```

| 連線方式 | 裝置流量 | Apple 流量 |
|---|---|---|
| 開發橋接 | `WispDialer` → `ws://localhost` | 同一個 Wisp |
| 模式 A | `JsDialer` → tailscale-web 的 `dialTCP` | `WispDialer` → 公開 Wisp 中繼 |
| 模式 B | `WispDialer` → relay | 同一個 relay |

找配對埠（[architecture.md](architecture.md) 5.2 節）只用 `Dialer`，所以每種連線方式都適用。如果後端有提供 `probe`，就改用它加速。

### 5.2 engine 的 RPC

UI 和 Worker 之間只傳可序列化的資料。需要使用者回答的問題（雙重認證碼、App ID 額度、大檔案提醒）一律做成工作事件，不傳回呼函式。

```ts
interface EngineApi {
  init(cfg: EngineConfig): Promise<void>;
  unlockVault(key: CryptoKey): Promise<void>;   // CryptoKey 可以直接 postMessage
  lockVault(): Promise<void>;

  setConnection(profile: ConnectionProfile): Promise<void>; // devBridge | tailscaleWeb | wispRelay
  listDevices(): Promise<DeviceInfo[]>;
  diagnose(deviceId: string): Promise<RouteReport>;          // 配對埠、路線、速度

  importPairingFile(bytes: Uint8Array, fileName: string): Promise<PairingFileSummary>;

  appleSignIn(appleId: string, password: string): Job<AccountSummary>; // 密碼只用一次，不保存
  appleSignOut(accountId: string): Promise<void>;

  inspectIpa(src: IpaRef): Promise<IpaInfo>;
  planInstall(req: InstallRequest): Promise<InstallPlan>;   // App ID 用量、大小、預估時間、提醒
  install(plan: InstallPlan): Job<InstalledApp>;
  refresh(appKeys: string[]): Job<RefreshReport>;
  listInstalled(deviceId: string): Promise<InstalledApp[]>;

  exportVault(): Promise<Uint8Array>;
  importVault(blob: Uint8Array): Promise<void>;
}

type Job<T> = { id: string };
type JobEvent =
  | { type: "progress"; step: StepId; done: number; total: number }
  | { type: "need"; kind: "twoFactor" | "appIdQuota" | "largeFile" | "trust"; detail: unknown }
  | { type: "log"; level: "info" | "warn"; message: string }
  | { type: "done"; result: unknown }
  | { type: "failed"; error: EngineError };

// 回答 need、取消工作
respond(jobId: string, answer: unknown): void;
cancel(jobId: string): void;
```

### 5.3 錯誤

- Rust 端用一個 enum 表示所有錯誤，每個都有固定的錯誤碼（例如 `device.pairing_port_not_found`、`device.wifi_required`、`apple.app_id_quota`）。
- UI 依錯誤碼查建議文字表，先做 zh-TW 和 en。
- 日誌寫進記憶體裡的環形緩衝區，可以匯出附在問題回報裡。匯出時遮掉 Apple ID、UDID、token 和金鑰。

## 6. 資料格式

```ts
// localStorage：不放機密
interface StateV1 {
  version: 1;
  settings: {
    connection: ConnectionProfileRef; locale: string; warnThresholds: {...};
    anisette: {                         // 第 8 節
      mode: "remote" | "local";
      remote: { serverUrl: string };    // anisette v3 伺服器
      local: { libraryUrl: string; emulatorUrl: string };  // 兩種都記著，切回來不用重填
    };
  };
  devices: Array<{
    id: string; name: string;
    pairingFileId: string;              // 指到 vault
    tailnetIp?: string;
    lastPairingPort?: number;           // 重開機前都有效
  }>;
  accounts: Array<{ id: string; label: string; teamId: string }>;
  apps: Array<{
    key: string; deviceId: string; accountId: string;
    bundleId: string; signedBundleId: string; version: string;
    sourceUrl?: string; ipaSha256: string; ipaSize: number;
    opfsPath?: string;                  // 有存在 OPFS 才有
    appIds: string[]; expiresAt: string; lastRefreshAt?: string;
  }>;
  sources: Array<{ url: string; lastFetchedAt?: string; etag?: string }>;
  stats: { throughput: Record<string, { upBps: number; rttMs: number; at: string }> };
  jobs: Array<{ id: string; kind: string; checkpoint: unknown }>; // 給續傳用
}

// IndexedDB：AES-GCM 加密後才存
interface VaultV1 {
  version: 1;
  pairingFiles: Record<string, { bytes: Uint8Array; hostRsdUuid?: string }>;
  appleSessions: Record<string, unknown>;     // isideload 的 SideloadingStorage 內容
  certificates: Record<string, { certDer: Uint8Array; privateKeyPkcs8: Uint8Array }>;
  relays: Record<string, { url: string; key: string }>;
  tailscaleWeb?: Record<string, string>;      // tailscale-web 的節點狀態
}
```

上面是最早的設計；實際的格式在 `web/src/state/types.ts`。Apple ID 是一個清單（2026-12-01）：`appleAccounts`（每個帳號自己的 siw-apple 狀態、團隊和開發憑證）加上 `currentAppleId`（預設的那個，存 email）；裝置可以用 `appleId` 指定自己的；舊資料只有一個 `apple`，載入時自動轉成清單。每個 App 記下簽署它的 `appleId`，續簽用那個帳號，舊紀錄沒有就用目前的。匯入合併時只加進這裡沒有的帳號，這裡已有的保留自己的登入。從 iPhone 接手的 App（2026-12-01）`origin` 是 `{ kind: "device" }`（沒有 IPA，不能重裝），App ID 沒有 `appIdId`；描述檔允許好幾張憑證、又分不出是哪一張簽的時候，第一張放 `certSerial`，其他的放 `certSerials`。

- **匯出格式**：`{ format: "siw-export", version: 1, encrypted, state: StateV1 }`，或加密時 `vault: <vault 信封>`。不含 IPA。匯出時可選不加密、密語、passkey，或兩者都設（任一個都能打開）。
- **vault 信封**（`state/vault.ts`，2026-12-01 起第 2 版）：資料用一把隨機的 256 位元資料金鑰加密（AES-256-GCM，每次新的 IV）；資料金鑰依每一種解鎖方式各包一份，記在 `keys`（key slot，跟 LUKS 一樣）：
  - 密語：PBKDF2-SHA256（600k 次，16 位元組 salt）推出 AES-GCM 金鑰。
  - passkey：這個網站的 passkey 的 WebAuthn PRF 輸出（`lib/passkey.ts`，要在主執行緒、由使用者點按觸發），經 HKDF-SHA256 推出 AES-GCM 金鑰。slot 記 RP ID、credential ID 和 PRF 的 salt；匯出檔每次用新的 salt。passkey 存在 iCloud 鑰匙圈，所以用它鎖的匯出檔能在同一個 iCloud 帳號的其他 Apple 裝置上、在這個網站打開。Safari 18 起支援 PRF。Safari 建立 passkey 時只回報支援 PRF、不給值（PRF 只在登入時算），而 WebKit 的每個 WebAuthn 請求都要使用者點按，所以在 Safari 上「加上 passkey」要按兩次（建立、啟用），沒有 passkey 時用 passkey 匯出也要按兩次「匯出」。還沒在真的 iPhone 上測過。
  - 新增、更換、移除一種解鎖方式只改它自己的 slot，資料金鑰不換（跟 LUKS 一樣）；拿掉最後一種就改回不加密。
  - 第 1 版（PBKDF2 金鑰直接加密資料）照樣能用密語打開，打開後以第 2 版寫回。
  - 解鎖期間資料金鑰留在主執行緒的記憶體裡，存檔時不用再問。還沒做閒置自動上鎖。
- 每個格式都有 `version` 欄位，載入時依序跑遷移。

## 7. 安裝流程

```mermaid
sequenceDiagram
  participant UI
  participant EN as engine
  participant AP as Apple（經 Wisp）
  participant DV as iPhone（經 Dialer）
  UI->>EN: inspectIpa、planInstall
  EN-->>UI: 方案（App ID 用量、大小、預估時間）
  UI->>EN: install(plan)
  EN->>AP: 確認憑證、App ID、app group，下載描述檔
  AP-->>EN: 描述檔
  EN-->>UI: need: twoFactor／appIdQuota（需要時）
  EN->>DV: 找配對埠 → 配對驗證 → tunnel → RSD
  EN->>EN: 串流簽署
  EN->>DV: AFC 寫入 /PublicStaging（記錄檢查點）
  EN->>DV: installation_proxy 安裝
  EN-->>UI: done（更新到期日）
```

- 檢查點寫進 `StateV1.jobs`。斷線後，用 AFC 查已收到的大小，從那裡接著傳。
- 續簽（只換描述檔）跳過簽署和 AFC，只走 Apple → misagent。`refreshApp` 的 `certSerials` 是「其中一張還在團隊上就行」，憑證序號比對時不分大小寫、忽略開頭的 0。
- 接手別的工具裝的 App（`app/FoundApps.svelte`、`state/adopt.ts`、`actions.ts` 的 `scanDevice`／`adoptApps`）：installation_proxy 列 User App、misagent 列描述檔（`profile_summary` 帶出 `teamName` 和 `DeveloperCertificates` 的序號），每個 App ID 取最新的描述檔；bundle id 完全相同的是主 App，以它開頭（取最長的已安裝 bundle id）的是它的擴充功能。團隊是這裡某個 Apple ID 的才列出來，再問 Apple 哪些憑證還在，全被撤銷的不能選。

## 8. Apple 流量

**問題**：isideload 的 `wasm` 模式是把網址改寫成 `proxy_url + urlencode(原網址)`，交給一個會解開 TLS 的 CORS 代理。代理會看到明文的 Apple 工作階段，違反「中繼不碰機密」。reqwest 在 WASM 上的 `Response` 只能由它內部建立，middleware 沒辦法自己造回應。

**做法**：
1. **先在 Worker 裡攔截 `fetch`**（spike S2）。reqwest 在 WASM 上呼叫的是全域的 `fetch`。攔截後，網址符合 Apple 主機清單的請求，改走 Wisp，在網頁裡自己做 TLS，再用 `new Response(...)` 回傳。TLS 和 HTTP 這層：
   - 先用 libcurl.js（LGPL-3.0，獨立模組載入）。SideImpactor 已經用它連過 Apple 的 API。
   - 之後可以換成 Rust 寫的 rustls 加 HTTP/1.1，跟裝置流量共用同一條 Wisp 連線。
2. **長期**：給 isideload 送一個 PR，讓 HTTP 傳輸層可以替換，就不必再攔截 `fetch`。

**anisette**（用途見 [architecture.md](architecture.md) 第 6 節）。2026-11-29 看 isideload 0.5.2 原始碼的結果：
- 只有遠端 v3 一種來源（`RemoteV3AnisetteProvider`），預設 `https://ani.iloader.app`，可以改網址。沒有內建的產生器。
- `GET /v3/client_info` 和 `POST /v3/get_headers` 走 HTTP，會經過上面的攔截，所以 anisette 主機要列進白名單。
- 第一次 provisioning 用 WebSocket `/v3/provisioning_session`（WebSocket 沒有 CORS，可以直接連）。中間向 Apple 的 `midStartProvisioning` 和 `midFinishProvisioning` 送資料的是網頁自己；anisette 伺服器只負責算出要回給 Apple 的資料。
- 網頁要保存 `anisette_state`：16 位元組的隨機 identifier 加上 `adi_pb`。isideload 透過 `SideloadingStorage` 存取，我們接到 vault，也跟著匯出。弄丟了就要重新 provisioning，Apple 會當成新裝置。
- isideload 最新版還是 0.5.2（2026-10-28），沒跟上之後 Apple 的變化（見下面）。M1 要先 fork 或 vendor 一份補上，Apparition 就是這樣做。

**Apple 那邊的變化（2026 年 10–11 月）**。Apple 改了好幾次，每個工具都在追。整理自 [Ixion 的文章](https://blog.illixion.com/2026/10/sideloading-error-80046/)、Apparition（MIT）的 `core/src/claimed_platform.rs` 和 issue #16、#18，以及 BariStore（MIT）的 `src/apple/anisette.rs`：

| 日期 | 現象 | 對策 |
|---|---|---|
| 10-12 | -80045：`X-Mme-Client-Info` 宣稱的平台要跟 anisette 的來源一致 | 依 anisette 的來源決定宣稱哪個平台 |
| 10-22 | -80046：宣稱 Android 時拿不到 Xcode token（`com.apple.gs.xcode.auth`） | 那時的解法：登入時宣稱 Android，取 token 和之後的開發者 API 改宣稱 Mac |
| 10-29 | Apple 邊緣伺服器看 `Content-Type` 回 HTML 403（gsd 和 gsa 擋的值相反） | 每個 GrandSlam 請求都用 `text/xml` |
| 11-04 | POST 到 `/grandslam/GsService2`（沒有結尾 `/`）被擋，URL bag 給的正好沒有 `/` | 改送到 `GsService2/` |
| 11-19 | client info 寫 `<macOS;` 的回 HTTP 503 | 寫成 `<Mac OS X;`，例如 BariStore 用的 `<MacBookPro18,3> <Mac OS X;26.6;25F84>` |
| 11-25 | Android 版函式庫算的 anisette，上面都做了，取 Xcode token 還是失敗（-22410） | 沒有解法。Apparition 關掉內建的 Android anisette，改成必須有 Mac；BariStore 只用 Mac 或 Windows 版的伺服器 |

其他要注意的：
- **分辨伺服器跑哪一版**：`/v3/client_info` 回 anisette-v3-server 的預設值（`<MacBookPro13,2> <macOS;13.1;22C65>` 或 `<MacBookPro15,1> <Mac OS X;10.15.2;19C57>`），或含 `<Android;` 的，跑的是 Android 版。2026-11-30 量到：SideStore 的 `ani.sidestore.io`、`.app`、`.zip`、`ani.846969.xyz` 都是 Android 版；`new.ani.sidestore.io`、`mac-ani.jkcoxson.com`、`ani.jkcoxson.com`、`ani.iloader.app`、`ani2.stikstore.app`、`ani3.stikstore.app` 回報的是 10.12 的 Mac（`<Mac OS X;10.12.6;16G29>`，跑 Mac 版）；`win.ani.sidestore.io`（Windows 版）回 502。M1 用伺服器之前先查一次，是 Android 版就直接說明原因，不要拿去登入。
- **Mac 版伺服器要宣稱新的 Mac**：照伺服器回報的 10.12 Mac 去登入，密碼和簡訊驗證碼那步會被回 403（Apparition #16、iloader 2.4.1）。BariStore 和 Apparition 都改成宣稱新的 Mac。
- **URL bag 要用登入時同一個宣稱去拿**；GSA 請求每次開新的 HTTP/1.1 連線（重用的連線會拿到 5xx）。
- Apple 還會再改。M1 把「宣稱哪個平台」「Content-Type」「GsService2 的網址」集中在一個地方，方便跟著改。

**在網頁裡自己算 anisette（不用 anisette 伺服器）**：用 WASM 版的 CPU 模擬器跑 Apple Android 版的 `libstoreservicescore.so` 和 `libCoreADI.so`（arm64-v8a）。做法跟 Anisette.py（MIT，Python 加 unicorn）一樣，只是換到瀏覽器裡。spike S5 驗證。
- **現況（2026-11-30）：走不通，S5 暫停。** 算得出來沒問題，但 Apple 現在不給 Android 版函式庫算的 anisette 開發者權限（上表 11-25）。Apparition 原本就在程式裡跑這兩個函式庫，11-25 已經關掉；它的註解說 Apple 開開關關過好幾次，所以程式留著，用一個常數切換。我們也一樣：設定和設計留著，UI 先標明不能用，等 Apple 重新接受再做 S5。
- **另一條路（沒驗證）**：改模擬 Windows 版的 ADI。BariStore 把 Windows 版伺服器當成可用的，但這幾天 `win.ani.sidestore.io` 一直回 502，沒看到最近用它成功的例子。成本也高很多：要模擬 x86-64、載入 PE、補 Windows API，函式庫在 iTunes 或 iCloud for Windows 的安裝檔裡，不能像 APK 那樣用 Range 從 zip 只抓兩個檔。
- **Mac 版不可行**：macOS 27 的 CoreADI.framework 只剩 daemon，沒有函式庫可以載入（Ixion）。
- **模擬器**：unicorn 用 Emscripten 編成 WASM，用 TCI（直譯，WASM 裡不能 JIT）。anisette-js（lbr77，SideImpactor 用的）已經這樣做，但它的 repo 沒有授權檔，不能沿用；我們參考 Anisette.py 自己寫。
- **Apple 的檔案從 Apple 拿**：Provision 和 anisette-v3-server 都從 `https://apps.mzstatic.com/content/android-apple-music-apk/applemusic.apk` 下載。2026-11-29 檢查：
  - 整包 142 MB，最後修改 2025-04-15，有 ETag。
  - 支援 Range（回 206），所以只要抓 zip 結尾的目錄，再抓那兩個 `.so`，不用下載整包。Anisette.py 打包的函式庫大約 3 MB。
  - 沒有 CORS 標頭，所以要走 Wisp，跟其他 Apple 流量一樣（`apps.mzstatic.com` 列進白名單）。
  - 抓下來的檔案存在 OPFS，不進匯出檔，不見了就重抓。我們的網站完全不放 Apple 的檔案。
  - 備案：那個網址失效時，讓使用者填自己的網址（要有 CORS）或直接選檔案。
- **授權**：unicorn 是 GPLv2。模擬器和 ADI 包裝做成獨立的選用模組（自己的 repo：[sideinstall/AnisetteEngine](https://github.com/sideinstall/AnisetteEngine)，GPLv2），在自己的 Worker 裡跑，跟主程式用訊息溝通，主程式維持 MIT。
- **接到 isideload**：`AppleAccountBuilder::anisette_provider(...)` 可以換成自己的 provider，但 `AnisetteData` 沒有公開的建構函式，要先給 isideload 送 PR（或暫時 fork）。provider 要 `Send + Sync`，WASM 上用 `SendWrapper` 包住 JS 物件。登入、雙重認證和每個開發者 API 請求都會帶 anisette，isideload 每 60 秒重算一次。
- **已知問題**：anisette-js 的 README 寫著第二次取 OTP 會出錯（`WRITE UNMAPPED`），要重新初始化才行。速度、記憶體、iPhone Safari 能不能跑，都還沒有人量過。

**設定（設定 › Anisette）**，實作在 `web/src/state/settings.ts` 和 `web/src/app/Settings.svelte`：
- 「anisette 伺服器」：填網址就直接用，預設是 SideStore 的 `https://new.ani.sidestore.io`（SideStore 裡叫「SideStore (New)」，跑 Mac 版；跟 relay 的 `sideinstall` 範本一致）。要 https（只有 localhost 可以用 http），不能帶 `?` 或 `#`。
  - 原本的 `ani.sidestore.io` 跑 Android 版，登得進去但拿不到 Xcode token（見上面）。使用者在 SideStore 也遇到一樣的事：內建伺服器不能用，要改用 New。
  - 現在只有一台可用的預設伺服器。M1 失敗時要能改試其他 Mac 版伺服器（上面量到的那幾台），不過那些不是 SideStore 的，範本沒放行，要另外決定。
  - SideStore 的伺服器沒有 CORS 標頭，所以 `get_headers` 一定要走 Wisp（上面的攔截），不能直接 fetch。
- 「在本機算」：展開兩個欄位。
  - Apple 函式庫來源：預設是 Apple 的 Apple Music APK。也可以填別的 APK 或 zip（裡面要有 `lib/arm64-v8a/` 的那兩個檔），或結尾是 `/` 的資料夾網址（直接讀 `libCoreADI.so` 和 `libstoreservicescore.so`）。不是 Apple 的網址時直接 fetch，那個網站要有 CORS。
  - 模擬器：預設是本站的 `anisette/emulator.wasm`（我們 fork 的 unicorn 編的）。**只接受 `.wasm`，不接受 JS 膠水檔**：模擬器只拿得到我們給的 imports，碰不到網路、DOM 和 vault，所以使用者換成別人的版本，最壞也只是算錯。fork 要用 Emscripten 的 `STANDALONE_WASM` 編，介面由我們定義（S5 時決定）。
- 存在 localStorage 的 `siw.settings`（以後併進 `StateV1.settings`）。輸入就存；要用的時候再檢查一次。M1 之前還沒有程式會讀這個設定。
  - 只存跟預設不同的值，所以之後換預設伺服器，沒自己改過的人會跟著換。舊版會把預設值也存進去，所以讀到以前的預設（`https://ani.sidestore.io`）時當成「用預設」。

## 9. 建置與工具

| 項目 | 選擇 |
|---|---|
| JS 套件管理 | npm workspaces（`web`、`tools/dev-bridge`） |
| 前端 | Vite + TypeScript + Svelte 5 |
| Rust → WASM | `wasm32-unknown-unknown`，用 wasm-bindgen；`wasm-pack build --target web` |
| tailscale-web | 自己的 fork（`third_party/tailscale-web`，第 14 節的 C0），`scripts/build-tailscale.sh` 用 Go 編成 WASM，放在網站上 |
| 配對小幫手 | 在自己的 repo [sideinstall/PairingHelper](https://github.com/sideinstall/PairingHelper)（原生 Rust 和 Swift）。`publish-site.sh` 從旁邊的 clone（`../PairingHelper` 或 `$PAIRING_HELPER`）把 `install.sh` 和 Swift 版複製成網站的 `helper.sh`、`pair-helper.swift`；執行檔是它的 release |
| 開發橋接 | S1 用 `tools/dev-bridge/bridge.mjs`：每條 TCP 連線開一個 WebSocket，只綁 127.0.0.1，只放行命令列給的 IP 和 49152–65535。其他頁面在開發時用 WISPProxy 的 `wispproxy --dev`：「設定 › 連線 › Wisp relay」填它的 `ws://…:8790/wisp/`（Wisp，跟模式 B 同一套程式；2026-12-03 起沒有另外的「開發用」連線方式） |
| 測試 | `cargo test`（原生，用假裝置）；vitest；用 Playwright 的 WebKit 跑端對端測試（跟 Safari 接近，但不完全一樣） |
| 部署 | 靜態網站（Cloudflare Pages 或 GitHub Pages）。公開的 Wisp 中繼放在子網域的 Cloudflare Worker |
| relay 範本 | 在 WISPProxy：Go 用 build tag `no_sideinstall_template` 拿掉；Rust 的 `relay-config` 用 cargo feature `template-sideinstall` |

## 10. UI 版面

手機、平板、電腦都要能用，排版依視窗寬度切換，不看裝置種類。這樣 iPad 的分割畫面、Slide Over、台前調度都會自動套用對的版面。

| 寬度 | 對應情境 | 版面 |
|---|---|---|
| 小於 768 px | iPhone；iPad 的 Split View、Slide Over | 底部分頁列，最多 5 個；單欄 |
| 768 px 起 | iPad 全螢幕或較寬的分割畫面；電腦 | 左側側邊欄；內容最寬 760 px |
| 1100 px 起 | iPad 橫向、電腦 | 適合的頁面分成兩欄（例如表單和日誌） |

規則：
- 可以點的東西至少 44 px 高。
- 文字輸入框的字級至少 16 px，不然 iOS 一聚焦就放大畫面。
- 用 `viewport-fit=cover` 加 `env(safe-area-inset-*)` 處理瀏海、Home 指示條和橫向的兩側。
- 觸控裝置用 `font: -apple-system-body`，跟著 iOS 的文字大小設定（Dynamic Type）走，尺寸都用 rem。
- 跟著系統的淺色或深色模式。
- 開發用的頁面在寬版放在側邊欄的「開發」區；在手機上從「設定 › 開發者工具」進入，分頁列不放。
- 實作在 `web/src/app.css` 和 `web/src/App.svelte`。

## 11. 安全

- 所有 WASM 和 JS 都放在自己的網站上，不從 esm.sh 這類 CDN 載入。
- 嚴格的 CSP：不允許 inline script，`connect-src` 只列自己的中繼、DERP 和控制伺服器。
- 機密只在 engine Worker 裡解密；UI 拿到的只有摘要。
- Apple 密碼只用來登入一次，不保存；保存的是工作階段。
- 日誌匯出前先遮蔽敏感資料。
- pairing file 和測試帳號一律不進 git。

## 12. 授權

| 依賴 | 授權 | 注意 |
|---|---|---|
| idevice、jktcp、isideload、tailscale-web、Impactor | MIT | — |
| wasm-streams、rustls-rustcrypto、isideload-vfs | MIT／Apache-2.0 | rustls-rustcrypto 還是 pre-release（0.1.0-pre.0） |
| apple-codesign-quick（isideload 依賴它） | LGPL-2.1-or-later | 會靜態連結進 WASM。專案本身開源、附上原始碼和建置方式，就符合重新連結的要求 |
| libcurl.js、wisp-js、wisp-mux | LGPL-3.0 | libcurl.js 當獨立模組載入。Wisp 自己寫（`wisp-proto`，MIT），因為 relay 也要用，不用 wisp-mux |
| SideStore、SideStep | AGPL-3.0 | 只參考，不沿用程式碼 |
| unicorn（網頁內 anisette 用） | GPLv2 | 做成獨立的選用模組，主程式不連結它（第 8 節；[sideinstall/AnisetteEngine](https://github.com/sideinstall/AnisetteEngine)） |
| BariStore | MIT | `mdns.rs` 和小幫手的 `dns.rs` 參考它的 mDNS 封包格式，授權文字在 `THIRD_PARTY_NOTICES.md` |
| rqrr | (MIT OR Apache-2.0) AND ISC | 網頁裡掃 QR code（`qr.rs`），沒有 `BarcodeDetector` 時用；ISC 的部分來自 quirc |
| Anisette.py | MIT | 網頁內 anisette 的參考實作 |
| anisette-js | 沒有授權檔 | 只能參考，不沿用程式碼 |
| Apple 的 `libCoreADI.so`、`libstoreservicescore.so` | Apple 專有 | 不放在我們的網站上；由使用者的瀏覽器直接從 Apple 下載 |

## 13. 待決定

| 項目 | 建議 |
|---|---|
| HTTPS over Wisp | 先用 libcurl.js，之後再考慮 Rust 版 |
| anisette | M1 先用公開的 Mac 版 v3 伺服器（預設 `new.ani.sidestore.io`），設定裡可以改成自架的。「在網頁裡算」要等 Apple 重新接受 Android 版函式庫的 anisette，之後才做 S5（見第 8 節） |
| relay 什麼時候拆 repo | iOS relay App 送審之前 |

## 14. 前置驗證（spike）

M0 開始寫正式程式前，先用最少的程式碼確認這幾件事。任何一項失敗都會改變架構。

| 編號 | 要確認的事 | 通過條件 |
|---|---|---|
| S1 | idevice 用上面的 features 編成 `wasm32-unknown-unknown`，在 Safari 的 Worker 裡跑 | 經開發橋接連到真 iPhone，完成配對驗證、建立 tunnel、列出 RSD 服務 |
| S2 | isideload 的 `wasm` 版加上 `fetch` 攔截，Apple 流量走 Wisp，TLS 在網頁裡做 | Mac Safari 裡登入測試帳號，列出 App ID；中繼只看得到加密資料 |
| S3 | tailscale-web 在 iPhone Safari 的 Worker 裡跑 | 能登入、記住狀態、`dialTCP` 連到自己的 100.x；記下載入時間和記憶體用量 |
| S4（M4 前） | isideload 會把 IPA 整包解開；確認串流簽署器的記憶體上限 | 1 GB 的 IPA 在 iPhone Safari 裡簽完不會被系統殺掉 |
| S5（暫停，等 Apple 重新接受 Android 版的 anisette） | 在網頁裡算 anisette：unicorn（WASM、TCI）跑 Apple 的 `.so`，檔案用 Range 從 Apple 下載 | 開始前先用現成的 Android 版伺服器確認 Apple 又肯發 Xcode token。之後：iPhone Safari 裡完成 provisioning，連續取 10 次 OTP 都成功，並用測試帳號拿到 Xcode token；記下下載量、載入時間、每次 OTP 的時間和記憶體用量 |

### 全部功能進度（2026-11-30）

程式都先寫好了，下面分成「測過」和「還沒在真東西上跑過」。

| 部分 | 寫好的 | 測過的 | 還沒驗證 |
|---|---|---|---|
| 配對（M0） | `pairViaHelper`、兩個小幫手、手動轉送和直接配對（`pairPrepare`、`pairRaw`、worker 的 `pairDirect`）、網頁裡掃 QR code（`decodeQr`）、找配對埠（`findPairingPort`）、`DeviceSession`（RSD、列 App、描述檔） | 假 iPhone 到 M4（上一段）：經小幫手（WebRTC）和經 socat 的手動轉送都跑過；QR code 正反色都讀得出來 | 真 iPhone 的 M5、M6 和之後的連線；直接配對（要能 listen 和送多播的連線）；iPhone 上的相機掃描 |
| Apple 帳號（M1） | `siw-apple`：GrandSlam 登入、雙重認證（信任裝置、簡訊、語音、重送）、anisette v3、團隊、憑證、App ID、App Group、描述檔 | 單元測試；原生跑過幾個連 Apple 的測試（不登入） | 用測試 Apple ID 真的登入 |
| 簽署和安裝（M2） | `siw-sign`：IPA 簽署（SHA-1 + SHA-256 CodeDirectory、CMS 加 WWDR 鏈）、CSR、p12；`installApp`、`refreshApp`（只換描述檔）；接手別的工具裝的 App | 單元測試；簽出來的檔案 `codesign` 結構檢查通過；接手的畫面在瀏覽器裡用假的 engine 回應走過 | 裝到真 iPhone、打開、續簽；接手 SideStore 裝的 App 再續簽 |
| 狀態和提醒（M3） | vault、匯出匯入、App 清單和到期倒數、`.ics`、`navigator.storage.persist()` | vitest 67 項 | Safari 上的 IndexedDB、OPFS |
| 模式 A（M4 的一部分） | tailscale-web 0.1.18 在 Worker 裡跑，節點狀態存進 StateV1，出口節點選單，登入過就自動連回；IP 欄是選單（`app/HostPicker.svelte`）：模式 A 列 tailnet 節點（`worker/tailnet-peers.ts`，依裝置型號把 `iOS` 或 `tvOS` 節點排前面，預設填出口節點），Wisp／開發模式列 relay 的 `GET /api/peers`；不自動掃描；「中斷連線」換一個新的 Worker | 編譯、型別檢查 | 在 Safari 裡登入 Tailscale、經 DERP 連 iPhone |
| 模式 B（M5） | WISPProxy：`--listen`、`--tls-cert`、`--acme`、`--tailnet`、`--dev` | `go test`、和 Rust `relay-config` 對同一份設定的互通測試 14 項、本機 `--dev` 端對端 | `--acme`、`--tailnet`、iPhone Safari 經 relay 安裝 |
| 來源（M6） | AltStore／SideStore source、版本比較、更新偵測 | vitest | 真的來源和下載（GitHub Releases 沒有 CORS 時改走 engine） |

另外有「設定 › 網路除錯」（curl、ping、路徑、netcat，經網頁自己的連線；`app/settings/NetDebug.svelte`，engine 的 `httpDebug`），用來查網頁連不連得到某台機器。

還沒寫：M4 的串流簽署和續傳、大檔案提醒（目前 IPA 整包放在記憶體裡簽），M7。

### 換掉 gVisor 的評估（2026-12-01）

目標：網頁的 Tailscale 連線能直接收發 TCP、UDP、ICMP，能設 TTL，收得到 ICMP unreachable 和 RST；最好也更小。現在的 tailscale-web 0.1.18 只開放 `dialTCP`、`listenTCP`、`fetch` 和 Tailscale 自己的 ICMP ping，netstack 是 gVisor。

**A：改用 tailscale-rs（Tailscale 官方的 Rust 實作，BSD-3，0.7.1）。目前不行。**
- README 明列不支援出口節點和 subnet router（使用和提供都不支援），也沒有 MagicDNS。模式 A 正好靠這兩個：Apple 的流量走出口節點，小幫手和 iPhone 的區網走 subnet route。
- 逐一對 wasm32 編譯（getrandom 開好 `js`／`wasm_js` 之後）：`ts_keys`、`ts_noise`、`ts_tunnel`（WireGuard）、`ts_netstack_smoltcp`、`ts_control_serde`、`ts_transport` 可以；`ts_control_noise`、`ts_dataplane` 只是 workspace 的 tokio 開了 `rt-multi-thread`；`ts_derp`、`ts_control`、`ts_runtime`、`tailscale` 用了 `tokio::net`、hyper-util、aws-lc-rs 和 async-io，上不了 wasm。
- 程式結構其實適合換傳輸：DERP 的 client 對 IO 是泛型，frame 編解碼獨立；控制平面的撥號集中在 `control_dialer.rs`，Noise 握手吃一般串流。等它支援出口節點和 subnet router 再回頭看。

**C：Go 保留 Tailscale 和 WireGuard，netstack 換掉。** 實測 tailscale-web（GitHub 版，原版 tailscale.com v1.102.3，拿掉作者 fork 才有的 WebRTC）：

| 編法 | 大小 | gzip |
|---|---|---|
| 原樣 | 32.3 MB | 7.5 MB |
| 拿掉 `netstack.Create`（gVisor 的 netstack） | 28.0 MB | 6.6 MB |

- 只省 13%：gVisor 的核心（`tcpip/stack` 等）還被 tailscale 的 `tstun`、`ipnlocal`、`netstack/gro` 引用，要完全拿掉得改 tailscale 本體。大小主要在 tailscale 的 LocalBackend、Go 的 runtime、加密和 net/http。
- 換掉的方法：給 `wgengine` 一個自訂的 tun 裝置，IP 封包經 JS 交給 engine 裡的 smoltcp（`ts_netstack_smoltcp` 能編成 wasm32）。出口節點和 subnet route 是 WireGuard 依 AllowedIPs 做的路由，不靠 netstack，所以都還在。要另外處理 DNS（現在網際網路主機名稱是 Go 的 resolver 經 netstack 查的）。
- smoltcp 有 TCP、UDP、ICMP、raw socket，每個 socket 可設 hop limit（TTL）；ICMP socket 綁在 `IcmpEndpoint::Udp(port)` 就收得到那個 UDP 埠的 ICMP 錯誤（traceroute 用）；TCP 收到 RST 會進 Closed。
- 另一條便宜的路（C0）：保留 gVisor，只 fork tailscale-web 開放更多 API。Go 那邊 `dialer.NetstackDialUDP` 已經接好，只差 JS 綁定；ICMP、TTL 和錯誤事件要直接用 gVisor 的 tcpip API 寫。

**決定（2026-12-01）：C0。** tailscale-web 的 Go 原始碼放進 `third_party/tailscale-web` 自己編（`scripts/build-tailscale.sh`，不再用 npm 套件），多開放 `dialUDP`、`peers()`（結構化，取代解析 `status()` 文字）、`icmpEcho`（任意 IPv4／IPv6，可設 TTL）和 `udpProbe`（TTL ＋ IP_RECVERR，收 time exceeded／unreachable，做 traceroute）；連線的 `write()` 依序完成並回傳 Promise，另有 `onClose` 回報 RST 這類結束原因。gVisor 的 ICMP socket 收不到 ICMP 錯誤，所以 traceroute 用 UDP 探測。

### 取得 pairing file 進度（2026-11-30）

- [x] engine：`pairViaHelper`（`pair_host.rs`）用 idevice 0.1.68 的 `PairableHost` 跑 pair-setup。idevice 已經有完整的 responder（handshake、SRP 伺服器端、M1–M6、TXT 記錄、authTag），不用自己移植。mDNS 封包（`mdns.rs`）參考 BariStore 的格式（MIT）。
- [x] 區網小幫手（網站 repo 的 `pair-helper.swift`，取代早期的 `pair-helper.py`；2026-12-01 加了 Rust 版，同一天加上 WebRTC、砍掉 shell 版 `pair-helper.sh`，再連同 Swift 版搬到 [sideinstall/PairingHelper](https://github.com/sideinstall/PairingHelper)）、「裝置」頁（`Pair.svelte`，配對碼顯示在子母畫面小窗，`lib/pip.ts`）。
- [x] 在 Mac 上用假 iPhone 跑通「網頁 → 橋接 → 小幫手」：macOS 的 mDNSResponder 收得到廣播，名稱、TXT、埠都對（`dns-sd -L`）；SRP 的 M1–M4 用網頁顯示的配對碼成功。
- [x] 在 Mac 上用假 iPhone 跑通「網頁 → Worker → `wispproxy --dev` → Swift 小幫手」（內建瀏覽器，2026-11-30）。
- [x] 在 Mac 上用假 iPhone 跑通「網頁 → WebRTC → Rust 小幫手」，內建瀏覽器（Chromium）和 iOS 模擬器的 Safari 都跑到 M4（2026-12-01）。
- [ ] 真 iPhone：M5、M6，拿到 pairing file，再用它跑 S1。

注意：
- `RpPairingFile::generate(name)` 的 identifier 是 `UUIDv3(name)`，同一個名字永遠一樣。所以每次配對都用帶隨機字尾的名字產生，避免不同次配對撞在同一個 identifier 上。
- idevice 的 responder 要求 M5 裡一定要有 `remotepairing_udid`（真 iPhone 會帶）；idevice 自己的客戶端不會帶，所以假 iPhone 只能測到 M4。
- 配對碼由 idevice 在收到 M1 時產生，經 `on_event` 傳到 UI 和小窗。

### S1 進度（2026-11-29）

- [x] idevice 用上面的 features 編成 `wasm32-unknown-unknown`，第一次就編過。WASM 1.2 MB，gzip 後 366 KB。
- [x] 測試頁 `#/lab` 跑通了「網頁 → Worker → WASM → JS dialer → 開發橋接 → TCP」，用的是內建瀏覽器（Chromium 核心）。被拒、被擋、連上但不回應（10 秒逾時）三種情況都分類正確，逾時後連線也有關掉。
- [ ] 在 Safari（WebKit）上跑：模擬器的存取權限還沒給。
- [ ] 連真 iPhone 完成配對驗證、tunnel、RSD：需要 pairing file 和 iPhone 的 Wi-Fi IP。

實作時發現的事：
- idevice 的 `connect()` 驗證失敗時，會自動改做 pair-setup。我們只呼叫 `attempt_pair_verify` 和 `validate_pairing`。
- idevice 本身沒有逾時，每一步都要自己加（`siw-engine` 的 `step()`）。
- `RpPairingFile::from_bytes` 會在 debug 日誌印出整個檔案，包括私鑰。日誌過濾已把那個模組壓在 info。
- tunnel 要開第二條 TCP 連線，連到 `createListener` 回傳的埠，所以一次流程會撥號兩次。
- idevice 的 `ReadWrite` 要求 `Send + Sync`，JS 物件做不到，所以用 `tokio::io::duplex` 接一對串流（`siw-net`）。
