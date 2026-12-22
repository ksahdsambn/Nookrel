import "./styles/tokens.css";
import "./styles/liquid-glass.css";
import "./styles/motion.css";
import { mount } from "svelte";
import App from "./App.svelte";
import { getTheme, setTheme } from "./ui/theme";

setTheme(getTheme());
document.body.classList.add("liquid-glass-backdrop");

const target = document.getElementById("app");
if (!target) {
  throw new Error("Missing #app mount container");
}

mount(App, { target });
