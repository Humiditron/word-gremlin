import { ACTION_STATES, type ConfigHandlers, makeCollapsibleSection } from "./ui_helpers";

export class SpeedsSection {
  public readonly details: HTMLDetailsElement;
  private speedsEl!: HTMLDivElement;
  private stateFpsMap: Record<string, number> = {};

  private handlers: ConfigHandlers;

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

  private fpsReqSeq = new Map<string, number>();

  public setStateFpsMap(map: Record<string, number>): void {
    this.stateFpsMap = { ...map };
    this.renderSpeedSliders();
  }

  private renderSpeedSliders(): void {
    if (!this.speedsEl) {
      return;
    }
    this.speedsEl.innerHTML = "";
    for (const st of ACTION_STATES) {
      const row = document.createElement("div");
      row.className = "speed-row";
      const label = document.createElement("span");
      label.textContent = st;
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

      row.appendChild(label);
      row.appendChild(slider);
      row.appendChild(valEl);
      this.speedsEl.appendChild(row);
    }
  }
}
