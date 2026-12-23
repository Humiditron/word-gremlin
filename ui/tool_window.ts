import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { applyThemeColorVars, clearThemeColorVars } from "./theme_color";
import type { ThemeColorSettings } from "./types";
import { type PanelWidget, WIDGET_REGISTRY, type WindowHostContext } from "./windowing/widget";

// Keep in sync with MAX_TOOL_WINDOW_ID_LEN and find_tool_window_spec in crates/gremlin-app/src/commands/windows.rs.
const MAX_WIDGET_ID_LEN = 32;

function isValidWidgetId(id: string): boolean {
  return id.length >= 1 && id.length <= MAX_WIDGET_ID_LEN && /^[a-z0-9-]+$/.test(id);
}

function renderHostError(root: HTMLElement, message: string): void {
  root.innerHTML = "";
  const card = document.createElement("div");
  card.className = "about-card tool-window-card";
  const title = document.createElement("h2");
  title.className = "chat-title";
  title.textContent = "Tool Window Error";
  const body = document.createElement("p");
  body.textContent = message;
  card.appendChild(title);
  card.appendChild(body);
  root.appendChild(card);
}

async function applySavedTheme(): Promise<void> {
  try {
    const themeColor = await invoke<ThemeColorSettings>("get_theme_color");
    if (themeColor.custom_enabled) {
      applyThemeColorVars(themeColor.hue, themeColor.saturation, themeColor.value);
    } else {
      clearThemeColorVars();
    }
  } catch (err) {
    console.warn("Tool window theme load failed; using defaults:", err);
  }
}

async function bootstrapToolWindow(): Promise<void> {
  const root = document.getElementById("tool-root");
  if (!root) {
    return;
  }

  const injectedId: unknown = Reflect.get(window, "__WG_WIDGET_ID__");
  const widgetId =
    typeof injectedId === "string" && injectedId.trim().length > 0
      ? injectedId.trim()
      : (new URLSearchParams(window.location.search).get("widget")?.trim() ?? "");
  if (!isValidWidgetId(widgetId)) {
    renderHostError(root, `Invalid or missing widget id: "${widgetId}"`);
    return;
  }

  const factory = WIDGET_REGISTRY[widgetId];
  if (!factory) {
    renderHostError(root, `Unknown tool window widget: "${widgetId}"`);
    return;
  }

  await applySavedTheme();

  const currentWindow = getCurrentWindow();
  let widget: PanelWidget | null = null;
  let disposed = false;
  let closing = false;

  const disposeOnce = async (): Promise<void> => {
    if (disposed || !widget) {
      return;
    }
    disposed = true;
    await widget.dispose();
  };

  const finishClose = async (): Promise<void> => {
    if (closing) {
      return;
    }
    closing = true;
    try {
      await disposeOnce();
    } catch (err) {
      console.warn(`Widget "${widgetId}" dispose failed on close:`, err);
    } finally {
      await currentWindow.destroy();
    }
  };

  const ctx: WindowHostContext = {
    mode: "window",
    close: finishClose,
    setTitle: async (title: string) => {
      document.title = title;
      await currentWindow.setTitle(title);
    },
    setBusy: (busy: boolean) => {
      root.dataset.busy = busy ? "true" : "false";
    },
  };

  try {
    widget = await factory();
    document.title = widget.defaultTitle;
    await widget.mount(root, ctx);
  } catch (err) {
    const msg = err instanceof Error ? err.message : String(err);
    renderHostError(root, `Failed to load widget "${widgetId}": ${msg}`);
    return;
  }

  await currentWindow.onCloseRequested(async (event) => {
    if (closing) {
      return;
    }
    event.preventDefault();
    await finishClose();
  });
}

void bootstrapToolWindow();
