/*
######################################################
||                                                  ||
||  File:       proofread_section.ts                ||
||  Abstract:   Proofread & ranker settings UI.     ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

/** @fileoverview Settings accordion for Proofread Review & Tier 1.5 ONNX Smart Ranking. */

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { DEFAULT_PROOFREAD_HOTKEY } from "../default_config";
import { Icons } from "../icons";
import { logIpcError } from "../ipc_errors";
import { DisposableBag } from "../lifecycle";
import type {
  DecisionDownloadProgress,
  ProofreadConfig,
  RankerModelStatus,
  SmartRankingConfig,
} from "../proofread/types";
import {
  hideProgressBar,
  makeCollapsibleSection,
  makeProgressBar,
  makeToggle,
  makeTuningSliderRow,
  setProgressBar,
  setStatusWithSpinner,
} from "./ui_helpers";

export class ProofreadSection {
  public readonly details: HTMLDetailsElement;
  private bag = new DisposableBag();

  private config: ProofreadConfig | null = null;
  private models: RankerModelStatus[] = [];

  private enabledToggle: HTMLInputElement = document.createElement("input");
  private autoPromoteToggle: HTMLInputElement = document.createElement("input");
  private controlsWrapEl: HTMLDivElement = document.createElement("div");
  private escalateSlider: HTMLInputElement = document.createElement("input");
  private escalateValEl: HTMLSpanElement = document.createElement("span");
  private hotkeyInput: HTMLInputElement = document.createElement("input");
  private phoneticToggle: HTMLInputElement = document.createElement("input");
  private autoPasteToggle: HTMLInputElement = document.createElement("input");
  private pollWgbToggle: HTMLInputElement = document.createElement("input");

  private smartEnabledToggle: HTMLInputElement = document.createElement("input");
  private hotfixRankToggle: HTMLInputElement = document.createElement("input");
  private gecIdleUnloadToggle: HTMLInputElement = document.createElement("input");
  private modelSelectEl: HTMLSelectElement = document.createElement("select");
  private statusEl: HTMLDivElement = document.createElement("div");
  private progressTrackEl: HTMLDivElement = document.createElement("div");
  private progressFillEl: HTMLDivElement = document.createElement("div");
  private smartBusy = false;

  constructor() {
    const { details, body } = makeCollapsibleSection(
      "Proofread & Smart Ranking",
      Icons.proofread(12),
    );
    this.details = details;
    this.build(body);
    void this.init();
  }

  public dispose(): void {
    this.bag.dispose();
  }

  private async init(): Promise<void> {
    try {
      const unlisten = await listen<DecisionDownloadProgress>(
        "proofread:model-download-progress",
        (ev) => {
          const p = ev.payload;
          const modelLabel =
            this.models.find((m) => m.id === p.model_id)?.label ??
            (p.model_id !== "" ? p.model_id : "Smart Ranking model");
          if (p.stage === "verifying") {
            setProgressBar(this.progressTrackEl, this.progressFillEl, null);
            setStatusWithSpinner(this.statusEl, `Verifying ${modelLabel} checksums...`, true);
            return;
          }
          if (p.stage === "complete") {
            hideProgressBar(this.progressTrackEl, this.progressFillEl);
            setStatusWithSpinner(this.statusEl, `Loading ${modelLabel}...`, true);
            return;
          }
          const pct = p.total_bytes > 0 ? p.percent : null;
          setProgressBar(this.progressTrackEl, this.progressFillEl, pct);
          const target = p.file_name !== "" ? p.file_name : modelLabel;
          const pctLabel = p.total_bytes > 0 ? ` (${Math.round(p.percent)}%)` : "";
          setStatusWithSpinner(this.statusEl, `Downloading ${target}${pctLabel}...`, true);
        },
      );
      this.bag.add(unlisten);
    } catch (err) {
      logIpcError("listen(proofread:model-download-progress)", err);
    }

    await this.refresh();
  }

  public async refresh(): Promise<void> {
    try {
      const [cfg, models] = await Promise.all([
        invoke<ProofreadConfig>("proofread_get_settings"),
        invoke<RankerModelStatus[]>("proofread_list_ranker_models"),
      ]);
      this.config = cfg;
      this.models = models;
      this.syncUi();
    } catch (err) {
      logIpcError("proofread_get_settings", err);
    }
  }

  private build(sec: HTMLDivElement): void {
    this.enabledToggle = makeToggle(sec, "Enable Proofread Studio", (val) => {
      if (this.config) {
        void this.saveConfig({ ...this.config, enabled: val });
      }
    });

    const esc = makeTuningSliderRow({
      parent: sec,
      labelText: "Word limit",
      min: 20,
      max: 500,
      step: 10,
      initial: 100,
      formatVal: (v) => `${v} w`,
      onCommit: (v) => {
        if (!this.config) {
          return;
        }
        void this.saveConfig({ ...this.config, auto_escalate_words: v });
      },
    });
    this.escalateSlider = esc.slider;
    this.escalateValEl = esc.valEl;

    this.controlsWrapEl = document.createElement("div");
    sec.appendChild(this.controlsWrapEl);
    const body = this.controlsWrapEl;

    this.autoPromoteToggle = makeToggle(
      body,
      "Auto-promote long clipboard text to Proofread",
      (val) => {
        if (this.config) {
          void this.saveConfig({ ...this.config, auto_escalate_enabled: val });
        }
      },
    );

    const hkRow = document.createElement("div");
    hkRow.className = "config-row";
    const hkLbl = document.createElement("span");
    hkLbl.textContent = "Hotkey";
    this.hotkeyInput = document.createElement("input");
    this.hotkeyInput.type = "text";
    this.hotkeyInput.className = "diff-custom-input";
    this.hotkeyInput.value = DEFAULT_PROOFREAD_HOTKEY;
    this.hotkeyInput.onchange = () => {
      if (!this.config) {
        return;
      }
      const next = this.hotkeyInput.value.trim();
      if (next !== "") {
        void this.saveConfig({ ...this.config, hotkey: next });
      }
    };
    hkRow.appendChild(hkLbl);
    hkRow.appendChild(this.hotkeyInput);
    body.appendChild(hkRow);

    this.phoneticToggle = makeToggle(body, "Phonetic Pass 1 (Double Metaphone)", (val) => {
      if (this.config) {
        void this.saveConfig({ ...this.config, phonetic_enabled: val });
      }
    });
    this.autoPasteToggle = makeToggle(body, "Auto-paste on Apply & Copy", (val) => {
      if (this.config) {
        void this.saveConfig({ ...this.config, auto_paste_on_apply: val });
      }
    });
    this.pollWgbToggle = makeToggle(body, "Recover orphaned .wgb backups on startup", (val) => {
      if (this.config) {
        void this.saveConfig({ ...this.config, poll_wgb_on_startup: val });
      }
    });

    const srTitle = document.createElement("div");
    srTitle.className = "mcp-subsection-title";
    srTitle.textContent = "Tier 1.5 Smart Ranking (ONNX)";
    body.appendChild(srTitle);

    this.smartEnabledToggle = makeToggle(body, "Enable Smart Ranking (0 B RAM when off)", (val) => {
      if (!this.config) {
        return;
      }
      void this.saveSmartRanking({ ...this.config.smart_ranking, enabled: val });
    });
    this.hotfixRankToggle = makeToggle(body, "Auto Smart Rank in Hot-Fix (multi-word)", (val) => {
      if (!this.config) {
        return;
      }
      void this.saveConfig({
        ...this.config,
        smart_ranking: { ...this.config.smart_ranking, rank_hotfix: val },
      });
    });
    this.gecIdleUnloadToggle = makeToggle(body, "Unload GEC worker when idle (300s)", (val) => {
      if (!this.config) {
        return;
      }
      void this.saveConfig({
        ...this.config,
        smart_ranking: { ...this.config.smart_ranking, idle_unload_enabled: val },
      });
    });
    const gecIdleLabel = this.gecIdleUnloadToggle.closest("label");
    if (gecIdleLabel) {
      gecIdleLabel.title =
        "When checked, wg-gec-worker exits after 300 s idle (0 B RAM). Uncheck to keep Ettin-68M warm in RAM (~250-450 MiB, 0 MiB VRAM) with zero cold-start delay.";
    }

    const modelRow = document.createElement("div");
    modelRow.className = "config-row";
    const modelLbl = document.createElement("span");
    modelLbl.textContent = "Model";
    this.modelSelectEl = document.createElement("select");
    this.modelSelectEl.className = "gremlin-select";
    this.modelSelectEl.style.flex = "1";
    this.modelSelectEl.style.minWidth = "0";
    this.modelSelectEl.onchange = () => {
      if (!this.config) {
        return;
      }
      void this.saveSmartRanking({
        ...this.config.smart_ranking,
        model_id: this.modelSelectEl.value,
      });
    };

    modelRow.appendChild(modelLbl);
    modelRow.appendChild(this.modelSelectEl);
    body.appendChild(modelRow);

    this.statusEl = document.createElement("div");
    this.statusEl.className = "config-status-text";
    this.statusEl.textContent =
      "Enabling Smart Ranking auto-downloads Ettin-68M GEC (INT8) if needed and runs it in an isolated worker.";
    const bar = makeProgressBar();
    this.progressTrackEl = bar.trackEl;
    this.progressFillEl = bar.fillEl;
    body.appendChild(this.statusEl);
    body.appendChild(this.progressTrackEl);
  }

  private syncUi(): void {
    if (!this.config) {
      return;
    }
    const on = this.config.enabled;
    this.enabledToggle.checked = on;
    this.autoPromoteToggle.checked = this.config.auto_escalate_enabled;
    this.controlsWrapEl.style.opacity = on ? "" : "0.48";
    this.controlsWrapEl.style.pointerEvents = on ? "" : "none";
    this.autoPromoteToggle.disabled = !on;
    this.hotkeyInput.disabled = !on;
    this.phoneticToggle.disabled = !on;
    this.autoPasteToggle.disabled = !on;
    this.pollWgbToggle.disabled = !on;
    this.smartEnabledToggle.disabled = !on;
    this.hotfixRankToggle.disabled = !on || !this.config.smart_ranking.enabled;
    this.gecIdleUnloadToggle.disabled = !on || !this.config.smart_ranking.enabled;
    this.modelSelectEl.disabled = !on;
    this.escalateSlider.value = String(this.config.auto_escalate_words);
    this.escalateValEl.textContent = `${this.config.auto_escalate_words} w`;
    this.hotkeyInput.value = this.config.hotkey;
    this.phoneticToggle.checked = this.config.phonetic_enabled;
    this.autoPasteToggle.checked = this.config.auto_paste_on_apply;
    this.pollWgbToggle.checked = this.config.poll_wgb_on_startup;
    this.smartEnabledToggle.checked = this.config.smart_ranking.enabled;
    this.hotfixRankToggle.checked = this.config.smart_ranking.rank_hotfix;
    this.gecIdleUnloadToggle.checked = this.config.smart_ranking.idle_unload_enabled;

    this.modelSelectEl.innerHTML = "";
    for (const m of this.models) {
      const opt = document.createElement("option");
      opt.value = m.id;
      const prefix = m.downloaded ? "[ready] " : "[auto] ";
      opt.textContent = `${prefix}${m.label} (${m.size_hint})`;
      this.modelSelectEl.appendChild(opt);
    }
    this.modelSelectEl.value = this.config.smart_ranking.model_id;
    this.syncSmartStatusText();
  }

  private syncSmartStatusText(): void {
    if (!this.config || this.smartBusy) {
      return;
    }
    const { enabled, model_id } = this.config.smart_ranking;
    const selected = this.models.find((m) => m.id === model_id);
    const label = selected?.label ?? model_id;
    const isDownloaded = selected?.downloaded === true;
    if (enabled) {
      this.statusEl.textContent = isDownloaded
        ? `Loaded ${label} (active).`
        : `${label} enabled (will download on first run).`;
      return;
    }
    this.statusEl.textContent = isDownloaded
      ? `Smart Ranking off (${label} ready on disk, 0 B RAM).`
      : "Smart Ranking off (0 B RAM). Enabling auto-downloads Ettin-68M GEC (INT8).";
  }

  private async saveConfig(next: ProofreadConfig): Promise<void> {
    try {
      this.config = await invoke<ProofreadConfig>("proofread_save_settings", { settings: next });
      this.syncUi();
    } catch (err) {
      this.statusEl.textContent = `Save failed: ${String(err)}`;
    }
  }

  private async saveSmartRanking(next: SmartRankingConfig): Promise<void> {
    const wasEnabled = this.config?.smart_ranking.enabled ?? false;
    const selected = this.models.find((m) => m.id === next.model_id);
    const label = selected?.label ?? next.model_id;
    this.smartBusy = true;
    if (!next.enabled) {
      if (wasEnabled) {
        setStatusWithSpinner(this.statusEl, "Unloading Smart Ranking model...", true);
      } else {
        setStatusWithSpinner(this.statusEl, "Saving Smart Ranking preference...", true);
      }
    } else if (selected?.downloaded === true) {
      setStatusWithSpinner(this.statusEl, `Loading ${label}...`, true);
    } else {
      setStatusWithSpinner(this.statusEl, `Downloading ${label}...`, true);
      setProgressBar(this.progressTrackEl, this.progressFillEl, null);
    }
    this.smartEnabledToggle.disabled = true;
    this.modelSelectEl.disabled = true;
    try {
      const saved = await invoke<SmartRankingConfig>("proofread_set_smart_ranking", {
        config: next,
      });
      if (this.config) {
        this.config = { ...this.config, smart_ranking: saved };
      }
      hideProgressBar(this.progressTrackEl, this.progressFillEl);
      this.models = await invoke<RankerModelStatus[]>("proofread_list_ranker_models");
      this.smartBusy = false;
      this.syncUi();
      const activeModel = this.models.find((m) => m.id === saved.model_id);
      if (!saved.enabled) {
        this.statusEl.textContent = "Smart Ranking off (model unloaded, 0 B RAM).";
      } else {
        this.statusEl.textContent = `Loaded ${activeModel?.label ?? saved.model_id} (active).`;
      }
    } catch (err) {
      hideProgressBar(this.progressTrackEl, this.progressFillEl);
      this.smartBusy = false;
      this.syncUi();
      this.statusEl.textContent = `Smart Ranking update failed: ${String(err)}`;
    } finally {
      this.smartBusy = false;
      this.smartEnabledToggle.disabled = false;
      this.modelSelectEl.disabled = false;
    }
  }
}
