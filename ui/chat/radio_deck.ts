/*
######################################################
||                                                  ||
||  File:       radio_deck.ts                       ||
||  Abstract:   Pandora radio deck chat widget.     ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

import { Icons } from "../icons";
import { logIpcError } from "../ipc_errors";
import type { RadioPlayerState } from "../types";

export interface RadioDeckCallbacks {
  onControl?: (action: string, value?: string) => Promise<void> | void;
  onOpenSettings?: () => void;
  onStateChange: (active: boolean, notifyLayout: boolean) => void;
}

/**
 * Self-contained Pandora radio deck widget embedded at the bottom of `ChatDrawer`.
 * Owns the HTMLAudioElement, track progress bar, station selector, and TTS squelch state.
 */
export class RadioDeck {
  public readonly el: HTMLElement;
  private readonly callbacks: RadioDeckCallbacks;
  private readonly artEl: HTMLImageElement;
  private readonly artFallbackEl: HTMLElement;
  private readonly titleEl: HTMLElement;
  private readonly timeEl: HTMLElement;
  private readonly stationEl: HTMLSelectElement;
  private readonly progressFillEl: HTMLElement;
  private readonly playBtn: HTMLButtonElement;
  private readonly loveBtn: HTMLButtonElement;
  private readonly volEl: HTMLInputElement;
  private readonly audio = new Audio();
  private lastTrackSeq = 0;
  private state: RadioPlayerState | null = null;
  private squelched = false;

  constructor(callbacks: RadioDeckCallbacks) {
    this.callbacks = callbacks;
    this.el = document.createElement("div");
    this.el.className = "chat-radio-player hidden";

    const mainRow = document.createElement("div");
    mainRow.className = "radio-player-main";

    const artWrap = document.createElement("div");
    artWrap.className = "radio-art-wrap";
    this.artEl = document.createElement("img");
    this.artEl.className = "radio-art hidden";
    this.artEl.alt = "Album art";
    this.artFallbackEl = document.createElement("div");
    this.artFallbackEl.className = "radio-art-fallback";
    this.artFallbackEl.appendChild(Icons.music(18));
    artWrap.appendChild(this.artEl);
    artWrap.appendChild(this.artFallbackEl);

    const metaCol = document.createElement("div");
    metaCol.className = "radio-meta";

    const titleRow = document.createElement("div");
    titleRow.className = "radio-title-row";
    this.titleEl = document.createElement("span");
    this.titleEl.className = "radio-title";
    this.titleEl.textContent = "Pandora Radio";
    this.timeEl = document.createElement("span");
    this.timeEl.className = "radio-time";
    this.timeEl.textContent = "0:00";
    titleRow.appendChild(this.titleEl);
    titleRow.appendChild(this.timeEl);

    this.stationEl = document.createElement("select");
    this.stationEl.className = "gremlin-select radio-station-select";
    this.stationEl.title = "Switch Pandora station";
    this.stationEl.onchange = () => {
      const val = this.stationEl.value;
      if (val !== "") {
        void this.callbacks.onControl?.("play_station", val);
      }
    };

    const progTrack = document.createElement("div");
    progTrack.className = "radio-progress-track";
    this.progressFillEl = document.createElement("div");
    this.progressFillEl.className = "radio-progress-fill";
    progTrack.appendChild(this.progressFillEl);

    metaCol.appendChild(titleRow);
    metaCol.appendChild(this.stationEl);
    metaCol.appendChild(progTrack);

    mainRow.appendChild(artWrap);
    mainRow.appendChild(metaCol);

    const ctrlRow = document.createElement("div");
    ctrlRow.className = "radio-controls-row";

    const mkCtrl = (icon: SVGSVGElement, title: string, fn: () => void): HTMLButtonElement => {
      const b = document.createElement("button");
      b.type = "button";
      b.className = "gremlin-btn radio-ctrl-btn";
      b.appendChild(icon);
      b.title = title;
      b.onclick = (ev) => {
        ev.stopPropagation();
        fn();
      };
      return b;
    };

    this.playBtn = mkCtrl(Icons.play(), "Pause / Play", () => {
      void this.callbacks.onControl?.("toggle");
    });
    const skipBtn = mkCtrl(Icons.forwardStep(), "Skip track", () => {
      void this.callbacks.onControl?.("next");
    });
    this.loveBtn = mkCtrl(Icons.thumbsUp(), "Love track", () => {
      void this.callbacks.onControl?.("love");
    });
    const banBtn = mkCtrl(Icons.thumbsDown(), "Ban track & skip", () => {
      void this.callbacks.onControl?.("ban");
    });

    this.volEl = document.createElement("input");
    this.volEl.type = "range";
    this.volEl.className = "radio-vol-slider";
    this.volEl.min = "0";
    this.volEl.max = "1";
    this.volEl.step = "0.05";
    this.volEl.value = "0.85";
    this.volEl.title = "Volume";
    this.volEl.oninput = () => {
      const v = Number(this.volEl.value);
      this.audio.volume = Math.max(0, Math.min(1, v));
    };
    this.volEl.onchange = () => {
      void this.callbacks.onControl?.("volume", this.volEl.value);
    };

    const settingsBtn = mkCtrl(Icons.gear(12), "Radio & Pandora settings", () => {
      this.callbacks.onOpenSettings?.();
    });
    const quitBtn = mkCtrl(Icons.stop(), "Quit radio player", () => {
      void this.callbacks.onControl?.("quit");
    });

    ctrlRow.appendChild(this.playBtn);
    ctrlRow.appendChild(skipBtn);
    ctrlRow.appendChild(this.loveBtn);
    ctrlRow.appendChild(banBtn);
    ctrlRow.appendChild(this.volEl);
    ctrlRow.appendChild(settingsBtn);
    ctrlRow.appendChild(quitBtn);

    this.el.appendChild(mainRow);
    this.el.appendChild(ctrlRow);

    this.audio.ontimeupdate = () => this.updateTime();
    this.audio.onended = () => {
      void this.callbacks.onControl?.("next");
    };
  }

  public isActive(): boolean {
    return Boolean(this.state?.active);
  }

  public isPlaying(): boolean {
    return this.state?.active === true && this.state.playing && !this.state.paused;
  }

  public isVisible(): boolean {
    return !this.el.classList.contains("hidden");
  }

  private syncArtwork(artworkUrl?: string | null): void {
    if (artworkUrl === null || artworkUrl === undefined || artworkUrl === "") {
      this.artEl.classList.add("hidden");
      this.artFallbackEl.classList.remove("hidden");
      return;
    }
    if (this.artEl.src !== artworkUrl) {
      this.artEl.src = artworkUrl;
    }
    this.artEl.classList.remove("hidden");
    this.artFallbackEl.classList.add("hidden");
  }

  private syncStations(state: RadioPlayerState): void {
    if (document.activeElement === this.stationEl) {
      return;
    }
    this.stationEl.innerHTML = "";
    for (const st of state.available_stations ?? []) {
      const opt = document.createElement("option");
      opt.value = st.id;
      opt.textContent = st.name;
      if (st.id === state.station_id || st.name === state.station) {
        opt.selected = true;
      }
      this.stationEl.appendChild(opt);
    }
  }

  private syncAudioPlayback(state: RadioPlayerState): void {
    if (state.track_seq !== this.lastTrackSeq && state.stream_url !== "") {
      this.lastTrackSeq = state.track_seq;
      this.audio.pause();
      this.audio.src = state.stream_url;
      this.audio.load();
      this.scheduleTrackPlay(state);
      return;
    }
    if (this.audio.src === "") {
      return;
    }
    if ((state.paused || this.squelched) && !this.audio.paused) {
      this.audio.pause();
    } else if (
      !state.paused &&
      !this.squelched &&
      this.audio.paused &&
      this.audio.readyState >= 2
    ) {
      void this.audio.play().catch((err) => logIpcError("radioAudio.play(resume)", err));
    }
  }

  private scheduleTrackPlay(state: RadioPlayerState): void {
    if (state.paused || this.squelched) {
      return;
    }
    const tryPlay = () => {
      if (
        !this.squelched &&
        this.state &&
        !this.state.paused &&
        this.state.track_seq === state.track_seq
      ) {
        void this.audio.play().catch((err) => logIpcError("radioAudio.play(track)", err));
      }
    };
    if (this.audio.readyState >= 2) {
      tryPlay();
    } else {
      this.audio.addEventListener("canplay", tryPlay, { once: true });
    }
  }

  public setState(state: RadioPlayerState, notifyLayout = true): void {
    this.state = state;
    if (!state.active) {
      this.audio.pause();
      if (this.audio.hasAttribute("src")) {
        this.audio.removeAttribute("src");
        this.audio.load();
      }
      this.lastTrackSeq = 0;
      this.el.classList.add("hidden");
      this.callbacks.onStateChange(false, notifyLayout);
      return;
    }

    this.el.classList.remove("hidden");
    const trackText = [state.title, state.artist].filter((s) => s !== "").join(" • ");
    const displayTrack = trackText !== "" ? trackText : "Pandora Ready • Press Play";
    this.titleEl.textContent = displayTrack;
    this.titleEl.title = state.album !== "" ? `${displayTrack} (${state.album})` : displayTrack;

    this.syncArtwork(state.artwork_url);
    this.syncStations(state);

    this.playBtn.replaceChildren(state.paused ? Icons.play() : Icons.pause());
    this.playBtn.title = state.paused ? "Resume playback" : "Pause playback";
    this.loveBtn.classList.toggle("primary", Boolean(state.loved));

    if (document.activeElement !== this.volEl) {
      this.volEl.value = String(state.volume ?? 0.85);
    }
    this.audio.volume = Math.max(0, Math.min(1, state.volume ?? 0.85));

    this.syncAudioPlayback(state);
    this.updateTime();
    this.callbacks.onStateChange(true, notifyLayout);
  }

  /**
   * Temporarily pauses radio audio while TTS is speaking without mutating
   * the user's paused state in the Pandora daemon (WG-PAT-009 / WG-PAT-015).
   */
  public setSquelched(squelched: boolean): void {
    if (this.squelched === squelched) {
      return;
    }
    this.squelched = squelched;
    if (squelched) {
      if (!this.audio.paused) {
        this.audio.pause();
      }
      return;
    }
    if (
      this.state &&
      !this.state.paused &&
      this.audio.src !== "" &&
      this.audio.paused &&
      this.audio.readyState >= 2
    ) {
      void this.audio.play().catch((err) => logIpcError("radioAudio.play(unsquelch)", err));
    }
  }

  private formatSec(sec: number): string {
    if (!Number.isFinite(sec) || sec < 0) {
      return "0:00";
    }
    const s = Math.floor(sec);
    const m = Math.floor(s / 60);
    const rem = s % 60;
    return `${m}:${rem < 10 ? "0" : ""}${rem}`;
  }

  private updateTime(): void {
    const cur = Number.isFinite(this.audio.currentTime) ? this.audio.currentTime : 0;
    const dur =
      Number.isFinite(this.audio.duration) && this.audio.duration > 0
        ? this.audio.duration
        : (this.state?.duration_sec ?? 0);
    this.timeEl.textContent =
      dur > 0 ? `${this.formatSec(cur)} / ${this.formatSec(dur)}` : this.formatSec(cur);
    const pct = dur > 0 ? Math.min(100, Math.max(0, (cur / dur) * 100)) : 0;
    this.progressFillEl.style.width = `${pct.toFixed(1)}%`;
  }
}
