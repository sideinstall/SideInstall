// The site's own address, so the app works on whatever domain it's
// published at (sideinstall.github.io, a custom domain, a subpath): the
// directory of this page, without the file name, query or hash. A dev
// server (http) isn't a published site; it points at the published one
// (vite.config.ts, SIW_PUBLISHED_SITE) for files only that has, such as helper.sh.

declare const __PUBLISHED_SITE__: string;

/** This site, ending in "/". */
export const SITE_URL: string =
  location.protocol === "https:" ? new URL(".", location.href).href : __PUBLISHED_SITE__.replace(/\/?$/, "/");
