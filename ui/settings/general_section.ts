/*
######################################################
||                                                  ||
||  File:       general_section.ts                  ||
||  Abstract:   General & hotkey settings UI.       ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

import { logIpcError } from "../ipc_errors";
import { DisposableBag, LatestRequestGate } from "../lifecycle";
import type { SkinPreview } from "../types";
import { type ConfigHandlers, makeCollapsibleSection, makeToggle } from "./ui_helpers";

export class GeneralSection {
  public readonly details: HTMLDetailsElement;
  private skinPickerBtnEl: HTMLButtonElement = document.createElement("button");
  private skinPickerMenuEl: HTMLDivElement = document.createElement("div");
  private skinPreviewEl: HTMLDivElement = document.createElement("div");
  private skinPreviewCanvasEl: HTMLCanvasElement = document.createElement("canvas");
  private skinPreviewNameEl: HTMLDivElement = document.createElement("div");
  private skinPreviewDimsEl: HTMLDivElement = document.createElement("div");
  private sizeSliderEl: HTMLInputElement = document.createElement("input");
  private sizeMetricEl: HTMLSpanElement = document.createElement("span");
  private clipWatchInput: HTMLInputElement = document.createElement("input");
  private autoPasteInput: HTMLInputElement = document.createElement("input");
  private hideSliderEl: HTMLInputElement = document.createElement("input");
  private hideMetricEl: HTMLSpanElement = document.createElement("span");

  private skinList: string[] = [];
  private activeSkinId = "";
  private skinScales: Record<string, number> = {};
  private nativeWidth = 128;
  private nativeHeight = 128;
  private highlightedSkinIdx = -1;
  private readonly previewGate = new LatestRequestGate();
  private readonly skinsGate = new LatestRequestGate();
  private previewCache = new Map<string, SkinPreview>();
  private previewImageCache = new Map<string, HTMLImageElement>();
  private bodyEl: HTMLDivElement;
  private bag = new DisposableBag();

  private handleSkinPickerKeydown(ev: KeyboardEvent): void {
    if (ev.key === "ArrowDown" || ev.key === "ArrowUp") {
      ev.preventDefault();
      if (!this.isSkinMenuOpen()) {
        this.openSkinPicker();
        return;
      }
      if (this.skinList.length === 0) {
        return;
      }
      const delta = ev.key === "ArrowDown" ? 1 : -1;
      const next = (this.highlightedSkinIdx + delta + this.skinList.length) % this.skinList.length;
      void this.highlightSkinIndex(next);
      return;
    }
    if (!this.isSkinMenuOpen()) {
      return;
    }
    if (ev.key === "Enter" && this.highlightedSkinIdx >= 0) {
      ev.preventDefault();
      const picked = this.skinList[this.highlightedSkinIdx];
      if (picked !== undefined) {
        void this.selectSkinFromPicker(picked);
      }
    } else if (ev.key === "Escape") {
      ev.preventDefault();
      this.closeSkinPicker();
    }
  }

  public dispose(): void {
    this.bag.dispose();
  }

  private handlers: ConfigHandlers;

  constructor(handlers: ConfigHandlers) {
    this.handlers = handlers;
    const { details, body } = makeCollapsibleSection("General & Skin");
    this.details = details;
    this.bodyEl = body;
    this.build(body);
  }

  private build(genSec: HTMLDivElement): void {
    const skinRow = document.createElement("div");
    skinRow.className = "config-row";
    const skinLbl = document.createElement("span");
    skinLbl.textContent = "Skin";
    this.skinPickerBtnEl = document.createElement("button");
    this.skinPickerBtnEl.type = "button";
    this.skinPickerBtnEl.className = "gremlin-select skin-picker-btn";
    this.skinPickerBtnEl.setAttribute("aria-haspopup", "listbox");
    this.skinPickerBtnEl.setAttribute("aria-expanded", "false");
    this.skinPickerBtnEl.textContent =
      this.activeSkinId !== "" ? this.activeSkinId : "Select skin...";
    this.skinPickerBtnEl.onclick = (ev) => {
      ev.stopPropagation();
      if (this.isSkinMenuOpen()) {
        this.closeSkinPicker();
      } else {
        this.openSkinPicker();
      }
    };
    this.skinPickerBtnEl.onkeydown = (ev) => this.handleSkinPickerKeydown(ev);
    skinRow.appendChild(skinLbl);
    skinRow.appendChild(this.skinPickerBtnEl);
    genSec.appendChild(skinRow);

    const mountRoot = document.getElementById("overlay-root") ?? document.body;
    this.skinPickerMenuEl = document.createElement("div");
    this.skinPickerMenuEl.className = "skin-picker-menu hidden";
    this.skinPickerMenuEl.setAttribute("role", "listbox");

    this.skinPreviewEl = document.createElement("div");
    this.skinPreviewEl.className = "skin-preview-popover hidden";
    this.skinPreviewCanvasEl = document.createElement("canvas");
    this.skinPreviewCanvasEl.className = "skin-preview-canvas";
    const meta = document.createElement("div");
    meta.className = "skin-preview-meta";
    this.skinPreviewNameEl = document.createElement("div");
    this.skinPreviewNameEl.className = "skin-preview-name";
    this.skinPreviewDimsEl = document.createElement("div");
    this.skinPreviewDimsEl.className = "skin-preview-dims";
    meta.appendChild(this.skinPreviewNameEl);
    meta.appendChild(this.skinPreviewDimsEl);
    this.skinPreviewEl.appendChild(this.skinPreviewCanvasEl);
    this.skinPreviewEl.appendChild(meta);
    mountRoot.appendChild(this.skinPickerMenuEl);
    mountRoot.appendChild(this.skinPreviewEl);

    this.bag.listen(window, "mousedown", (ev: MouseEvent) => {
      if (!this.isSkinMenuOpen()) {
        return;
      }
      const target = ev.target instanceof Node ? ev.target : null;
      if (
        target &&
        (this.skinPickerBtnEl.contains(target) ||
          this.skinPickerMenuEl.contains(target) ||
          this.skinPreviewEl.contains(target))
      ) {
        return;
      }
      this.closeSkinPicker();
    });

    const sizeRow = document.createElement("div");
    sizeRow.className = "size-row";
    const sizeLbl = document.createElement("span");
    sizeLbl.textContent = "Size";
    this.sizeSliderEl = document.createElement("input");
    this.sizeSliderEl.type = "range";
    this.sizeSliderEl.min = "0.1";
    this.sizeSliderEl.max = "3.0";
    this.sizeSliderEl.step = "0.05";
    this.sizeSliderEl.value = "1.00";
    this.sizeMetricEl = document.createElement("span");
    this.sizeMetricEl.className = "size-metric";
    this.sizeMetricEl.textContent = "100% (128×128px)";

    this.sizeSliderEl.oninput = () => {
      if (this.activeSkinId === "") {
        return;
      }
      const val = Number(this.sizeSliderEl.value);
      this.skinScales[this.activeSkinId] = val;
      this.syncSizeControls();
      void this.handlers.onSetSkinScale(this.activeSkinId, val, false);
    };
    this.sizeSliderEl.onchange = () => {
      if (this.activeSkinId === "") {
        return;
      }
      const val = Number(this.sizeSliderEl.value);
      this.skinScales[this.activeSkinId] = val;
      this.syncSizeControls();
      void this.handlers.onSetSkinScale(this.activeSkinId, val, true);
    };

    sizeRow.appendChild(sizeLbl);
    sizeRow.appendChild(this.sizeSliderEl);
    sizeRow.appendChild(this.sizeMetricEl);
    genSec.appendChild(sizeRow);

    this.clipWatchInput = makeToggle(genSec, "Clipboard Inspector", (v) =>
      this.handlers.onSetClipboardWatch(v),
    );
    this.autoPasteInput = makeToggle(genSec, "Auto-paste on Accept (Ctrl+V)", (v) =>
      this.handlers.onSetAutoPaste(v),
    );

    const hideRow = document.createElement("div");
    hideRow.className = "auto-hide-row";
    const hideLbl = document.createElement("span");
    hideLbl.textContent = "Auto-hide";
    this.hideSliderEl = document.createElement("input");
    this.hideSliderEl.type = "range";
    this.hideSliderEl.min = "0";
    this.hideSliderEl.max = "60";
    this.hideSliderEl.step = "1";
    this.hideSliderEl.value = "0";
    this.hideMetricEl = document.createElement("span");
    this.hideMetricEl.className = "size-metric";
    this.hideMetricEl.textContent = "Off";
    this.hideSliderEl.oninput = () => {
      const val = Number(this.hideSliderEl.value);
      this.hideMetricEl.textContent = val === 0 ? "Off" : `${val}s`;
    };
    this.hideSliderEl.onchange = () => {
      const val = Number(this.hideSliderEl.value);
      this.hideMetricEl.textContent = val === 0 ? "Off" : `${val}s`;
      void this.handlers.onSetBubbleAutoHide(val);
    };
    hideRow.appendChild(hideLbl);
    hideRow.appendChild(this.hideSliderEl);
    hideRow.appendChild(this.hideMetricEl);
    genSec.appendChild(hideRow);
  }

  public getExtraHitRects(): { x: number; y: number; width: number; height: number }[] {
    const extra: { x: number; y: number; width: number; height: number }[] = [];
    for (const el of [this.skinPickerMenuEl, this.skinPreviewEl]) {
      if (!el.classList.contains("hidden")) {
        const r = el.getBoundingClientRect();
        extra.push({ x: r.left, y: r.top, width: r.width, height: r.height });
      }
    }
    return extra;
  }

  public closeSkinPicker(notify = true): void {
    this.skinPickerMenuEl?.classList.add("hidden");
    this.skinPreviewEl?.classList.add("hidden");
    this.skinPickerBtnEl?.setAttribute("aria-expanded", "false");
    this.highlightedSkinIdx = -1;
    if (notify) {
      this.handlers.onLayoutChange?.();
    }
  }

  public setActiveSkin(skinId: string): void {
    this.activeSkinId = skinId;
    if (skinId !== "") {
      this.skinPickerBtnEl.textContent = skinId;
    }
    this.renderSkinMenuOptions();
    this.syncSizeControls();
  }

  public setSkinScalesMap(scales: Record<string, number>): void {
    this.skinScales = { ...scales };
    this.syncSizeControls();
  }

  public setSkinMetrics(skinId: string, nativeWidth: number, nativeHeight: number): void {
    this.activeSkinId = skinId;
    this.nativeWidth = nativeWidth;
    this.nativeHeight = nativeHeight;
    this.syncSizeControls();
  }

  public setClipboardWatch(enabled: boolean): void {
    this.clipWatchInput.checked = enabled;
  }

  public setAutoPaste(enabled: boolean): void {
    this.autoPasteInput.checked = enabled;
  }

  public setBubbleAutoHide(seconds: number): void {
    const clamped = Math.max(0, Math.min(60, Math.round(seconds)));
    this.hideSliderEl.value = String(clamped);
    this.hideMetricEl.textContent = clamped === 0 ? "Off" : `${clamped}s`;
  }

  public async refreshSkins(): Promise<void> {
    const reqId = this.skinsGate.next();
    try {
      const skins = await this.handlers.onListSkins();
      if (!this.skinsGate.isCurrent(reqId)) {
        return;
      }
      this.skinList = skins;
      if (this.activeSkinId !== "") {
        this.skinPickerBtnEl.textContent = this.activeSkinId;
      } else if (skins.length > 0) {
        this.skinPickerBtnEl.textContent = skins[0] ?? "";
      }
      this.renderSkinMenuOptions();
    } catch (err) {
      if (this.skinsGate.isCurrent(reqId)) {
        logIpcError("refreshSkins", err);
      }
    }
  }

  private syncSizeControls(): void {
    const scale = this.skinScales[this.activeSkinId] ?? 1.0;
    const clamped = Math.max(0.1, Math.min(3.0, scale));
    this.sizeSliderEl.value = clamped.toFixed(2);
    const dw = Math.max(16, Math.round(this.nativeWidth * clamped));
    const dh = Math.max(16, Math.round(this.nativeHeight * clamped));
    this.sizeMetricEl.textContent = `${Math.round(clamped * 100)}% (${dw}×${dh}px)`;
  }

  private isSkinMenuOpen(): boolean {
    return !this.skinPickerMenuEl.classList.contains("hidden");
  }

  private openSkinPicker(): void {
    this.highlightedSkinIdx = Math.max(0, this.skinList.indexOf(this.activeSkinId));
    this.renderSkinMenuOptions();
    this.skinPickerMenuEl.classList.remove("hidden");
    this.skinPickerBtnEl.setAttribute("aria-expanded", "true");
    this.positionSkinMenu();
    if (this.skinList.length > 0) {
      void this.highlightSkinIndex(this.highlightedSkinIdx);
    }
    this.handlers.onLayoutChange?.();
  }

  private renderSkinMenuOptions(): void {
    this.skinPickerMenuEl.innerHTML = "";
    this.skinList.forEach((id, idx) => {
      const opt = document.createElement("button");
      opt.type = "button";
      opt.className = "skin-picker-option";
      opt.setAttribute("role", "option");
      const isSelected = id === this.activeSkinId;
      opt.setAttribute("aria-selected", String(isSelected));
      if (isSelected) {
        opt.classList.add("selected");
      }
      if (idx === this.highlightedSkinIdx) {
        opt.classList.add("highlighted");
      }
      opt.textContent = id;
      opt.onmouseenter = () => void this.highlightSkinIndex(idx);
      opt.onclick = () => void this.selectSkinFromPicker(id);
      this.skinPickerMenuEl.appendChild(opt);
    });
  }

  private positionSkinMenu(): void {
    const btnRect = this.skinPickerBtnEl.getBoundingClientRect();
    const menuW = Math.max(160, btnRect.width);
    const menuH =
      this.skinPickerMenuEl.offsetHeight > 0
        ? this.skinPickerMenuEl.offsetHeight
        : Math.min(200, this.skinList.length * 28 + 8);
    const left = Math.max(8, Math.min(btnRect.left, window.innerWidth - menuW - 8));
    let top = btnRect.bottom + 4;
    if (top + menuH > window.innerHeight - 8) {
      top = Math.max(8, btnRect.top - menuH - 4);
    }
    this.skinPickerMenuEl.style.left = `${left}px`;
    this.skinPickerMenuEl.style.top = `${top}px`;
    this.skinPickerMenuEl.style.minWidth = `${menuW}px`;
  }

  private positionSkinPreview(): void {
    const menuRect = this.skinPickerMenuEl.getBoundingClientRect();
    const prevW = this.skinPreviewEl.offsetWidth > 0 ? this.skinPreviewEl.offsetWidth : 168;
    const prevH = this.skinPreviewEl.offsetHeight > 0 ? this.skinPreviewEl.offsetHeight : 220;
    let left = menuRect.right + 8;
    if (left + prevW > window.innerWidth - 8) {
      left = Math.max(8, menuRect.left - prevW - 8);
    }
    const top = Math.max(8, Math.min(menuRect.top, window.innerHeight - prevH - 8));
    this.skinPreviewEl.style.left = `${left}px`;
    this.skinPreviewEl.style.top = `${top}px`;
  }

  private async highlightSkinIndex(idx: number): Promise<void> {
    if (idx < 0 || idx >= this.skinList.length) {
      return;
    }
    this.highlightedSkinIdx = idx;
    this.skinPickerMenuEl.querySelectorAll(".skin-picker-option").forEach((el, i) => {
      el.classList.toggle("highlighted", i === idx);
    });
    const skinId = this.skinList[idx];
    if (skinId === undefined) {
      return;
    }
    const reqId = this.previewGate.next();
    let preview = this.previewCache.get(skinId);
    if (!preview) {
      try {
        preview = await this.handlers.onGetSkinPreview(skinId);
        this.previewCache.set(skinId, preview);
      } catch (err) {
        logIpcError(`get_skin_preview(${skinId})`, err);
        return;
      }
    }
    if (!this.previewGate.isCurrent(reqId) || !this.isSkinMenuOpen()) {
      return;
    }
    const resolvedPreview = preview;
    let img = this.previewImageCache.get(skinId);
    if (!img) {
      try {
        img = await new Promise<HTMLImageElement>((resolve, reject) => {
          const decoded = new Image();
          decoded.crossOrigin = "anonymous";
          decoded.onload = () => resolve(decoded);
          decoded.onerror = () => reject(new Error(`Failed to decode idle preview for ${skinId}`));
          decoded.src = resolvedPreview.idle_frame_url;
        });
        this.previewImageCache.set(skinId, img);
      } catch (err) {
        logIpcError(`decodeSkinPreview(${skinId})`, err);
        return;
      }
    }
    if (!this.previewGate.isCurrent(reqId) || !this.isSkinMenuOpen()) {
      return;
    }
    const scale = Math.min(1.0, 148 / preview.frame_width, 168 / preview.frame_height);
    const drawW = Math.max(16, Math.round(preview.frame_width * scale));
    const drawH = Math.max(16, Math.round(preview.frame_height * scale));
    this.skinPreviewCanvasEl.width = drawW;
    this.skinPreviewCanvasEl.height = drawH;
    const ctx = this.skinPreviewCanvasEl.getContext("2d");
    if (ctx) {
      ctx.clearRect(0, 0, drawW, drawH);
      ctx.imageSmoothingEnabled = false;
      ctx.drawImage(img, 0, 0, preview.frame_width, preview.frame_height, 0, 0, drawW, drawH);
    }
    this.skinPreviewNameEl.textContent = preview.name;
    this.skinPreviewDimsEl.textContent = `${preview.frame_width}×${preview.frame_height}px`;
    this.skinPreviewEl.classList.remove("hidden");
    this.positionSkinPreview();
    this.handlers.onLayoutChange?.();
  }

  private async selectSkinFromPicker(skinId: string): Promise<void> {
    this.closeSkinPicker(false);
    this.setActiveSkin(skinId);
    this.bodyEl.classList.add("config-section-busy");
    this.bodyEl.setAttribute("aria-busy", "true");
    try {
      await this.handlers.onSelectSkin(skinId);
    } finally {
      this.bodyEl.classList.remove("config-section-busy");
      this.bodyEl.setAttribute("aria-busy", "false");
    }
  }
}
