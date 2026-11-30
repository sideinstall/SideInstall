import type { I18nKey } from "./i18n";

export type Route = "apps" | "install" | "devices" | "sources" | "settings" | "lab";

export interface NavItem {
  id: Route;
  label: I18nKey;
  icon: IconName;
}

export type IconName = "apps" | "install" | "devices" | "sources" | "settings" | "lab";

/** Main destinations: the phone tab bar holds at most five. */
export const mainNav: NavItem[] = [
  { id: "apps", label: "nav.apps", icon: "apps" },
  { id: "install", label: "nav.install", icon: "install" },
  { id: "devices", label: "nav.devices", icon: "devices" },
  { id: "sources", label: "nav.sources", icon: "sources" },
  { id: "settings", label: "nav.settings", icon: "settings" },
];

/** Development pages: sidebar on wide layouts, Settings on phones. */
export const devNav: NavItem[] = [{ id: "lab", label: "nav.lab", icon: "lab" }];

const all = new Set<Route>([...mainNav, ...devNav].map((n) => n.id));

export function parseRoute(hash: string): Route {
  const id = hash.replace(/^#\/?/, "").split(/[/?]/)[0] as Route;
  return all.has(id) ? id : "apps";
}

export function href(route: Route): string {
  return `#/${route}`;
}
