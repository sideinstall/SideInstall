# 競品與定位（2026-11-29 整理）

## 競品現況

| 競品 | 怎麼運作 | 需要電腦嗎 | Apple 帳號資料在哪 |
|---|---|---|---|
| **AltStore Classic 2.3+** | 2026-09 起有「Remote AltServer」：iPhone 開 LocalDevVPN、連 Wi-Fi，就能在任何地方安裝和續簽。伺服器由官方提供，可以換。第一次設定要先跟電腦配對。2.3.1 修好了背景續簽 | 只有第一次配對要 | iPhone 上。文件沒寫遠端伺服器負責哪些工作 |
| **AltStore（自己的 AltServer）** | 官方 FAQ：AltServer 要跟 iPhone 在同一個 Wi-Fi，不然就用 USB。經 Tailscale 只能靠偽造 Bonjour 加代理這種非官方做法 | 要 | 電腦或 iPhone |
| **SideStore** | iPhone 上的 App，用 pairing file 加 LocalDevVPN 連自己 | 只有第一次安裝要 | iPhone 上 |
| **iLoader** | 桌面 GUI（Windows、Linux、macOS）：安裝 SideStore 或任意 IPA、放 pairing file、管理憑證和 App ID。沒有 CLI，要接 USB | 要 | 電腦上 |
| 伺服器端簽署（例如 Dadoum 的 Sideloader CLI、AltServer-Linux，假設跑在 VPS 上） | VPS 簽署，經 tailnet 裝到 iPhone | VPS | **VPS 上**，連 pairing file 也在那裡 |

真正的對手是 SideStore 和 AltStore Classic 這種裝在 iPhone 上的 App：它們不需要 VPS，走 LocalDevVPN 本機連線，速度快。iLoader 比較像第一次安裝用的工具，跟本專案是互補關係。

## 我們的優勢

1. **不佔 App 名額，也不會自己過期。**
   - 免費帳號同一時間最多 3 個有效的 App。SideStore 和 AltStore 自己就佔掉一個；網頁不佔。
   - SideStore 和 AltStore 本身也是 7 天到期的 App，忘了續簽就得找電腦重裝。網頁不會過期：只要 pairing file 還有效，隨時能從 Safari 救回來。
2. **依賴的 App 比較穩。** 它們依賴 LocalDevVPN，一個專門給自簽用的 App；它被下架，SideStore 和 AltStore 都會一起壞。模式 A 依賴的是 Tailscale 這種主流 App。
3. **可以管好幾台裝置。** tailnet 上任何一個瀏覽器（包括 Mac 或 PC）都能管 tailnet 上所有的 iPhone 和 iPad，例如幫家人的裝置續簽。SideStore 只能管自己那一台。
4. **機密不離開瀏覽器。** 跟伺服器端簽署比：VPS 被入侵的話，Apple 帳號工作階段和 pairing file 都會外洩，而 pairing file 等於這台 iPhone 開發者層級的存取權。我們的 relay 只看得到加密資料。（跟 SideStore 比就沒有這項優勢，因為它的資料也只在 iPhone 上。）
5. **上架的 App 跟自簽無關。** 簽署邏輯留在 Safari，iOS 端只放通用的網路工具（Wisp 或 tailnet 橋接、出口中繼）。它也能給別的用途，例如瀏覽器裡的 VM（v86、WebVM 這類）需要的網路卡。審查風險低；就算被下架，模式 A 也照樣能用。

## 我們的劣勢

| 劣勢 | 說明 | 緩解方式 |
|---|---|---|
| 速度 | 模式 A 走 DERP 會限速；它們走本機 loopback | 模式 B 的 relay 走直連；大檔案先提醒 |
| 設定步驟 | 要有 Tailscale 帳號並登入；LocalDevVPN 不用帳號 | 已經在用 Tailscale 的人沒有這個成本 |
| 背景續簽 | AltStore 有背景續簽；網頁完全不能在背景跑 | 捷徑自動化打開 `#refresh-all` |
| 資料可能被清掉 | Safari 分頁有 7 天的 ITP 清除規則 | 加到主畫面、`navigator.storage.persist()`、定期匯出 |
| 成熟度 | 它們已經有使用者和社群 | — |

兩邊共同的限制：都要連 Wi-Fi（只連行動數據時 iOS 會關掉配對服務的監聽），也都佔掉唯一的 VPN 名額（我們佔 Tailscale，它們佔 LocalDevVPN）。

## 目標使用者

- 已經在用 Tailscale 的人。
- 想把 3 個 App 名額全部留給自己 App 的人。
- 要管好幾台裝置的人（家人、測試機）。
- 不願意把 Apple 帳號和 pairing file 放上伺服器的人。

不適合：只有一台手機、想要最簡單設定和背景續簽的人。這種情況 SideStore 或 AltStore 比較好用。

## 原則

- **簽署邏輯不放進 relay。** relay 保持單純、不存狀態、看不到機密；被入侵也不會外洩任何東西，而且可以給別的專案用。
- **iOS App 的名稱、說明和功能都不提自簽。**

## 參考

- [AltStore Classic release notes](https://faq.altstore.io/release-notes/altstore)
- [AltStore: Remote AltServers](https://faq.altstore.io/altstore-classic/remote-altservers)
- [AltStore troubleshooting guide](https://faq.altstore.io/altstore-classic/troubleshooting-guide)
- [Remote iterate over tailnet (dev.to)](https://dev.to/kvnpt/how-to-remotely-iterate-deploy-your-sideloaded-ios-apps-over-tailnet-jak)
- [iLoader](https://github.com/nab138/iloader)
- [Dadoum/Sideloader](https://github.com/Dadoum/Sideloader)
- [AltServer-Linux](https://github.com/NyaMisty/AltServer-Linux/releases)
