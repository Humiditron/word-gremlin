/*
######################################################
||                                                  ||
||  File:       speeds_section.ts                   ||
||  Abstract:   Animation speed settings UI.        ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

import { ACTION_STATES, type ConfigHandlers, makeCollapsibleSection } from "./ui_helpers";

export class SpeedsSection {
  public readonly details: HTMLDetailsElement;
  private readonly speedsEl: HTMLDivElement;
  private stateFpsMap: Record<string, number> = {};
  private readonly fpsReqSeq = new Map<string, number>();

  private readonly handlers: ConfigHandlers;

  constructor(handlers: ConfigHandlers) {
    this.handlers = handlers;
    const { details, body } = makeCollapsibleSection("Action Speeds (FPS)", false, () =>
      this.handlers.onLayoutChange?.(),
    );
    this.details = details;
    this.speedsEl = document.createElement("div");
    this.speedsEl.className = "speed-sliders-panel";
    this.renderSpeedSliders();
    body.appendChild(this.speedsEl);
  }

  public setStateFpsMap(map: Record<string, number>): void {
    this.stateFpsMap = { ...map };
    this.renderSpeedSliders();
  }

  private renderSpeedSliders(): void {
    this.speedsEl.innerHTML = "";
    for (const st of ACTION_STATES) {
      const row = document.createElement("div");
      row.className = "speed-row";
      const labelBtn = document.createElement("button");
      labelBtn.type = "button";
      labelBtn.className = "speed-label-btn";
      labelBtn.textContent = st;
      labelBtn.title = `Click to demo ${st} 3×`;
      labelBtn.setAttribute("aria-label", `Demo ${st} animation 3 times`);
      labelBtn.onclick = () => {
        this.handlers.onDemoState?.(st, 3);
      };
      const slider = document.createElement("input");
      slider.type = "range";
      slider.min = "1";
      slider.max = "24";
      const cur = this.stateFpsMap[st] ?? 8;
      slider.value = String(cur);
      const valEl = document.createElement("span");
      valEl.textContent = `${cur} fps`;

      slider.oninput = () => {
        const nextFps = Number(slider.value);
        valEl.textContent = `${nextFps} fps`;
        this.stateFpsMap[st] = nextFps;
      };
      slider.onchange = async () => {
        const reqId = (this.fpsReqSeq.get(st) ?? 0) + 1;
        this.fpsReqSeq.set(st, reqId);
        const nextFps = Number(slider.value);
        valEl.textContent = `${nextFps} fps`;
        this.stateFpsMap[st] = nextFps;
        try {
          await this.handlers.onSetStateFps(st, nextFps);
        } catch (err) {
          if (this.fpsReqSeq.get(st) !== reqId) {
            return;
          }
          console.error(`Failed to update FPS for ${st}:`, err);
        }
      };

      row.appendChild(labelBtn);
      row.appendChild(slider);
      row.appendChild(valEl);
      this.speedsEl.appendChild(row);
    }
  }
}
