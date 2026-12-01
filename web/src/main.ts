import { mount } from "svelte";
import "./app.css";
import App from "./App.svelte";
import { locale } from "./lib/i18n";

// The language the UI shows, for hyphenation and screen readers.
document.documentElement.lang = locale() === "en" ? "en" : "zh-Hant";

const app = mount(App, { target: document.getElementById("app")! });

export default app;
