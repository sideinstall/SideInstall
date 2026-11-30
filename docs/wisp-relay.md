# Wisp relay（模式 B）

已經搬到自己的 repo：[sideinstall/WISPProxy](https://github.com/sideinstall/WISPProxy)（2026-11-30）。

- 用法、指令、設定檔格式、部署方式：見它的 [README](https://github.com/sideinstall/WISPProxy#readme)。
- 原本的設計文件（含第 5 節的探測 API、第 6 節的設定檔和內建範本）在它的 [docs/spec.zh-TW.md](https://github.com/sideinstall/WISPProxy/blob/main/docs/spec.zh-TW.md)。
- 給本專案用的放行範本是它的 `templates/sideinstall.toml`。
- 網頁這邊的 Wisp 客戶端在 `web/src/worker/wisp-dialer.ts`；兩邊的相容性測試是 WISPProxy 的 `interop/interop.mts`（要把本 repo clone 在它旁邊）。
