import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { DisposableBag } from "./lifecycle";
import { applyThemeColorVars, clearThemeColorVars } from "./theme_color";
import type { LoadedSkin, PanelsAction, ThemeColorSettings } from "./types";
import { type PanelWidget, WIDGET_REGISTRY, type WindowHostContext } from "./windowing/widget";
import { createWindowShell, type WindowShell } from "./windowing/window_shell";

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

class ToolWindowThemeController {
  private skinStyleEl: HTMLStyleElement | null = null;
  private hueCycleTimer: number | null = null;
  private liveCycleHue = 199;
  private themeColor: ThemeColorSettings = {
    hue_cycle: false,
    custom_enabled: false,
    hue: 199,
    saturation: 78,
    value: 90,
    cycle_seconds: 20,
  };

  public async init(): Promise<void> {
    try {
      const [skin, themeColor] = await Promise.all([
        invoke<LoadedSkin>("get_active_skin"),
        invoke<ThemeColorSettings>("get_theme_color"),
      ]);
      this.applySkinCss(skin);
      this.applyThemeColor(themeColor);
    } catch (err) {
      console.warn("Tool window theme load failed; using defaults:", err);
    }
  }

  public applySkinCss(skin: LoadedSkin): void {
    if (skin.theme_css !== "") {
      if (!this.skinStyleEl) {
        this.skinStyleEl = document.createElement("style");
        this.skinStyleEl.id = "wg-tool-skin-theme";
        document.head.appendChild(this.skinStyleEl);
      }
      this.skinStyleEl.textContent = skin.theme_css;
    } else if (this.skinStyleEl) {
      this.skinStyleEl.remove();
      this.skinStyleEl = null;
    }
    this.applyThemeColor(this.themeColor);
  }

  public applyThemeColor(settings: ThemeColorSettings): void {
    this.themeColor = settings;
    this.stopHueCycle();
    if (settings.hue_cycle) {
      const rawCycle = settings.cycle_seconds > 0 ? settings.cycle_seconds : 360;
      const cycleSecs = Math.max(10, Math.min(600, rawCycle));
      const rawStepMs = Math.round((cycleSecs * 1000) / 360);
      const stepMs = Math.max(50, rawStepMs);
      const hueStep = Math.max(1, Math.round((360 * stepMs) / (cycleSecs * 1000)));
      this.liveCycleHue = ((Math.round(settings.hue) % 360) + 360) % 360;
      applyThemeColorVars(this.liveCycleHue, settings.saturation, settings.value);
      this.hueCycleTimer = window.setInterval(() => {
        this.liveCycleHue = (this.liveCycleHue + hueStep) % 360;
        applyThemeColorVars(this.liveCycleHue, settings.saturation, settings.value);
      }, stepMs);
      return;
    }
    if (settings.custom_enabled) {
      applyThemeColorVars(settings.hue, settings.saturation, settings.value);
      return;
    }
    clearThemeColorVars();
  }

  public dispose(): void {
    this.stopHueCycle();
  }

  private stopHueCycle(): void {
    if (this.hueCycleTimer !== null) {
      window.clearInterval(this.hueCycleTimer);
      this.hueCycleTimer = null;
    }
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

  const bag = new DisposableBag();
  const themeController = new ToolWindowThemeController();
  await themeController.init();
  bag.add(() => themeController.dispose());

  bag.add(
    await listen<PanelsAction>("gremlin://panels-action", (ev) => {
      const act = ev.payload;
      if (act.type === "theme-color") {
        themeController.applyThemeColor(act.themeColor);
      } else if (act.type === "apply-skin") {
        themeController.applySkinCss(act.skin);
      }
    }),
  );

  const currentWindow = getCurrentWindow();
  let widget: PanelWidget | null = null;
  let shell: WindowShell | null = null;
  let disposed = false;
  let closing = false;

  const disposeOnce = async (): Promise<void> => {
    if (disposed) {
      return;
    }
    disposed = true;
    bag.dispose();
    if (widget) {
      await widget.dispose();
    }
    shell?.dispose();
    shell = null;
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

  const requestClose = async (): Promise<void> => {
    if (closing) {
      return;
    }
    if (widget?.onCloseRequested) {
      const allowed = await widget.onCloseRequested();
      if (!allowed) {
        return;
      }
    }
    await finishClose();
  };

  const ctx: WindowHostContext = {
    mode: "window",
    close: finishClose,
    setTitle: async (title: string) => {
      document.title = title;
      shell?.setTitle(title);
      await currentWindow.setTitle(title);
    },
    setBusy: (busy: boolean) => {
      root.dataset.busy = busy ? "true" : "false";
    },
  };

  try {
    widget = await factory();
    document.title = widget.defaultTitle;
    shell = createWindowShell({
      mode: "window",
      title: widget.displayTitle ?? widget.defaultTitle,
      icon: widget.icon?.(),
      onClose: requestClose,
    });
    root.innerHTML = "";
    root.appendChild(shell.rootEl);
    await widget.mount(shell.bodyEl, ctx);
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
    await requestClose();
  });
}

void bootstrapToolWindow();
