/** @fileoverview Single shared window/panel DOM shell (.wg-window) for standalone tool windows and docked overlay panels. */

import { getCurrentWindow } from "@tauri-apps/api/window";
import { Icons } from "../icons";
import { DisposableBag } from "../lifecycle";
import type { HostMode } from "./widget";

export interface WindowShellOptions {
  readonly mode: HostMode;
  readonly title: string;
  readonly icon?: SVGSVGElement | null | undefined;
  readonly leadingControl?: HTMLElement | null | undefined;
  readonly titleExtra?: HTMLElement | null | undefined;
  readonly headerActions?: readonly HTMLElement[] | undefined;
  readonly closeTitle?: string | undefined;
  readonly onClose: () => void | Promise<void>;
}

export interface WindowShell {
  readonly rootEl: HTMLDivElement;
  readonly titlebarEl: HTMLDivElement;
  readonly titleEl: HTMLSpanElement;
  readonly ctrlsEl: HTMLDivElement;
  readonly closeBtn: HTMLButtonElement;
  readonly bodyEl: HTMLDivElement;
  setTitle(title: string): void;
  dispose(): void;
}

/**
 * Builds the canonical `.wg-window` DOM chrome shared across standalone Tauri
 * tool windows (`mode: "window"`) and docked overlay panels (`mode: "docked"`).
 */
export function createWindowShell(options: WindowShellOptions): WindowShell {
  const bag = new DisposableBag();
  const isWindow = options.mode === "window";

  const rootEl = document.createElement("div");
  rootEl.className = "wg-window";
  rootEl.dataset.host = options.mode;

  const titlebarEl = document.createElement("div");
  titlebarEl.className = "wg-window-titlebar";

  const titleLeft = document.createElement("div");
  titleLeft.className = "wg-window-title-left";

  if (options.leadingControl) {
    titleLeft.appendChild(options.leadingControl);
  }

  if (options.icon) {
    titleLeft.appendChild(options.icon);
  }

  const titleEl = document.createElement("span");
  titleEl.className = "wg-window-title-text";
  titleEl.textContent = options.title;
  titleLeft.appendChild(titleEl);

  if (options.titleExtra) {
    titleLeft.appendChild(options.titleExtra);
  }

  if (isWindow) {
    titlebarEl.setAttribute("data-tauri-drag-region", "");
    titleLeft.setAttribute("data-tauri-drag-region", "");
    titleEl.setAttribute("data-tauri-drag-region", "");
  }

  const ctrls = document.createElement("div");
  ctrls.className = "wg-window-ctrls";

  if (options.headerActions) {
    for (const action of options.headerActions) {
      ctrls.appendChild(action);
    }
  }

  if (isWindow) {
    const win = getCurrentWindow();

    const minBtn = document.createElement("button");
    minBtn.type = "button";
    minBtn.className = "wg-win-ctrl";
    minBtn.title = "Minimize";
    minBtn.setAttribute("aria-label", "Minimize window");
    minBtn.appendChild(Icons.minimize(12));
    minBtn.onclick = () => void win.minimize();

    const maxBtn = document.createElement("button");
    maxBtn.type = "button";
    maxBtn.className = "wg-win-ctrl";
    maxBtn.title = "Maximize / Restore";
    maxBtn.setAttribute("aria-label", "Toggle maximize");
    maxBtn.appendChild(Icons.maximize(12));

    const syncMaxIcon = async (): Promise<void> => {
      try {
        const maxed = await win.isMaximized();
        maxBtn.innerHTML = "";
        maxBtn.appendChild(maxed ? Icons.restore(12) : Icons.maximize(12));
      } catch {
        // Window may already be closing.
      }
    };

    maxBtn.onclick = () => {
      void win.toggleMaximize().then(() => syncMaxIcon());
    };

    void win
      .onResized(() => {
        void syncMaxIcon();
      })
      .then((unlisten) => bag.add(unlisten));

    ctrls.append(minBtn, maxBtn);
  }

  const closeLabel = options.closeTitle ?? "Close";
  const closeBtn = document.createElement("button");
  closeBtn.type = "button";
  closeBtn.className = "wg-win-ctrl wg-win-ctrl-close";
  closeBtn.title = closeLabel;
  closeBtn.setAttribute("aria-label", closeLabel);
  closeBtn.appendChild(Icons.close(12));
  closeBtn.onclick = () => void options.onClose();
  ctrls.appendChild(closeBtn);

  titlebarEl.append(titleLeft, ctrls);

  const bodyEl = document.createElement("div");
  bodyEl.className = "wg-window-body";

  rootEl.append(titlebarEl, bodyEl);

  return {
    rootEl,
    titlebarEl,
    titleEl,
    ctrlsEl: ctrls,
    closeBtn,
    bodyEl,
    setTitle(title: string): void {
      titleEl.textContent = title;
    },
    dispose(): void {
      bag.dispose();
      rootEl.remove();
    },
  };
}
