/** @fileoverview Settings accordion for Proofread Review & Tier 1.5 ONNX Smart Ranking. */

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Icons } from "../icons";
import { logIpcError } from "../ipc_errors";
import { DisposableBag } from "../lifecycle";
import type {
  DecisionDownloadProgress,
  DecisionModelStatus,
  ProofreadConfig,
  SmartRankingConfig,
} from "../proofread/types";
import {
  type ConfigHandlers,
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
  private handlers: ConfigHandlers;

  private config: ProofreadConfig | null = null;
  private models: DecisionModelStatus[] = [];

  private escalateSlider!: HTMLInputElement;
  private escalateValEl!: HTMLSpanElement;
  private hotkeyInput!: HTMLInputElement;
  private phoneticToggle!: HTMLInputElement;
  private autoPasteToggle!: HTMLInputElement;
  private pollWgbToggle!: HTMLInputElement;

  private smartEnabledToggle!: HTMLInputElement;
  private modelSelectEl!: HTMLSelectElement;
  private fetchBtnEl!: HTMLButtonElement;
  private statusEl!: HTMLDivElement;
  private progressTrackEl!: HTMLDivElement;
  private progressFillEl!: HTMLDivElement;

  private customOnnxInput!: HTMLInputElement;
  private customTokInput!: HTMLInputElement;
  private importBtnEl!: HTMLButtonElement;

  constructor(handlers: ConfigHandlers) {
    this.handlers = handlers;
    const { details, body } = makeCollapsibleSection(
      "Proofread & Smart Ranking",
      false,
      () => this.handlers.onLayoutChange?.(),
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
          const pct = p.total_bytes > 0 ? p.percent : null;
          setProgressBar(this.progressTrackEl, this.progressFillEl, pct);
          const pctLabel = p.total_bytes > 0 ? ` (${Math.round(p.percent)}%)` : "";
          setStatusWithSpinner(
            this.statusEl,
            `${p.stage}: ${p.file_name}${pctLabel}`,
            p.stage !== "complete",
          );
          if (p.stage === "complete") {
            hideProgressBar(this.progressTrackEl, this.progressFillEl);
          }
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
        invoke<DecisionModelStatus[]>("proofread_list_decision_models"),
      ]);
      this.config = cfg;
      this.models = models;
      this.syncUi();
    } catch (err) {
      logIpcError("proofread_get_settings", err);
    }
  }

  private build(sec: HTMLDivElement): void {
    const esc = makeTuningSliderRow(
      sec,
      "Escalate",
      50,
      2000,
      50,
      250,
      (v) => `${v} ch`,
      (v) => {
        if (!this.config) {
          return;
        }
        void this.saveConfig({ ...this.config, auto_escalate_chars: v });
      },
    );
    this.escalateSlider = esc.slider;
    this.escalateValEl = esc.valEl;

    const hkRow = document.createElement("div");
    hkRow.className = "config-row";
    const hkLbl = document.createElement("span");
    hkLbl.textContent = "Hotkey";
    this.hotkeyInput = document.createElement("input");
    this.hotkeyInput.type = "text";
    this.hotkeyInput.className = "diff-custom-input";
    this.hotkeyInput.value = "CommandOrControl+Shift+P";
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
    sec.appendChild(hkRow);

    this.phoneticToggle = makeToggle(sec, "Phonetic Pass 1 (Double Metaphone)", (val) => {
      if (this.config) {
        void this.saveConfig({ ...this.config, phonetic_enabled: val });
      }
    });
    this.autoPasteToggle = makeToggle(sec, "Auto-paste on Apply & Copy", (val) => {
      if (this.config) {
        void this.saveConfig({ ...this.config, auto_paste_on_apply: val });
      }
    });
    this.pollWgbToggle = makeToggle(sec, "Recover orphaned .wgb backups on startup", (val) => {
      if (this.config) {
        void this.saveConfig({ ...this.config, poll_wgb_on_startup: val });
      }
    });

    const srTitle = document.createElement("div");
    srTitle.className = "mcp-subsection-title";
    srTitle.textContent = "Tier 1.5 Smart Ranking (ONNX)";
    sec.appendChild(srTitle);

    this.smartEnabledToggle = makeToggle(sec, "Enable Smart Ranking (0 B RAM when off)", (val) => {
      if (!this.config) {
        return;
      }
      void this.saveSmartRanking({ ...this.config.smart_ranking, enabled: val });
    });

    const modelRow = document.createElement("div");
    modelRow.className = "config-row";
    const modelLbl = document.createElement("span");
    modelLbl.textContent = "Model";
    this.modelSelectEl = document.createElement("select");
    this.modelSelectEl.className = "gremlin-select";
    this.modelSelectEl.style.flex = "1";
    this.modelSelectEl.style.minWidth = "0";
    this.modelSelectEl.onchange = () => {
      this.syncFetchButton();
      if (!this.config) {
        return;
      }
      void this.saveSmartRanking({
        ...this.config.smart_ranking,
        model_id: this.modelSelectEl.value,
      });
    };

    this.fetchBtnEl = document.createElement("button");
    this.fetchBtnEl.type = "button";
    this.fetchBtnEl.className = "wg-btn";
    this.fetchBtnEl.textContent = "Fetch";
    this.fetchBtnEl.onclick = () => void this.downloadSelectedModel();

    modelRow.appendChild(modelLbl);
    modelRow.appendChild(this.modelSelectEl);
    modelRow.appendChild(this.fetchBtnEl);
    sec.appendChild(modelRow);

    this.statusEl = document.createElement("div");
    this.statusEl.className = "config-status-text";
    this.statusEl.textContent =
      "Select a decision model to auto-fetch or upload a local ONNX bundle.";
    const bar = makeProgressBar();
    this.progressTrackEl = bar.trackEl;
    this.progressFillEl = bar.fillEl;
    sec.appendChild(this.statusEl);
    sec.appendChild(this.progressTrackEl);

    const importBox = document.createElement("details");
    importBox.className = "mcp-add-box";
    const importSummary = document.createElement("summary");
    importSummary.className = "mcp-add-summary";
    importSummary.textContent = "Upload Local .onnx Model";
    importBox.appendChild(importSummary);

    const onnxRow = document.createElement("div");
    onnxRow.className = "config-row";
    this.customOnnxInput = document.createElement("input");
    this.customOnnxInput.type = "text";
    this.customOnnxInput.className = "diff-custom-input";
    this.customOnnxInput.placeholder = "Path to model.onnx";
    onnxRow.appendChild(this.customOnnxInput);

    const tokRow = document.createElement("div");
    tokRow.className = "config-row";
    this.customTokInput = document.createElement("input");
    this.customTokInput.type = "text";
    this.customTokInput.className = "diff-custom-input";
    this.customTokInput.placeholder = "Path to tokenizer.json";
    this.importBtnEl = document.createElement("button");
    this.importBtnEl.type = "button";
    this.importBtnEl.className = "wg-btn";
    this.importBtnEl.appendChild(Icons.upload(11));
    this.importBtnEl.appendChild(document.createTextNode("Import"));
    this.importBtnEl.onclick = () => void this.importCustomModel();
    tokRow.appendChild(this.customTokInput);
    tokRow.appendChild(this.importBtnEl);

    importBox.appendChild(onnxRow);
    importBox.appendChild(tokRow);
    sec.appendChild(importBox);
  }

  private syncUi(): void {
    if (!this.config) {
      return;
    }
    this.escalateSlider.value = String(this.config.auto_escalate_chars);
    this.escalateValEl.textContent = `${this.config.auto_escalate_chars} ch`;
    this.hotkeyInput.value = this.config.hotkey;
    this.phoneticToggle.checked = this.config.phonetic_enabled;
    this.autoPasteToggle.checked = this.config.auto_paste_on_apply;
    this.pollWgbToggle.checked = this.config.poll_wgb_on_startup;
    this.smartEnabledToggle.checked = this.config.smart_ranking.enabled;

    this.modelSelectEl.innerHTML = "";
    for (const m of this.models) {
      const opt = document.createElement("option");
      opt.value = m.id;
      const prefix = m.downloaded ? "[ready] " : "[fetch] ";
      opt.textContent = `${prefix}${m.label} (${m.size_hint})`;
      this.modelSelectEl.appendChild(opt);
    }
    this.modelSelectEl.value = this.config.smart_ranking.model_id;
    this.syncFetchButton();
  }

  private syncFetchButton(): void {
    const selected = this.models.find((m) => m.id === this.modelSelectEl.value);
    if (!selected || selected.custom) {
      this.fetchBtnEl.disabled = true;
      this.fetchBtnEl.textContent = selected?.downloaded === true ? "Ready" : "Import";
      return;
    }
    this.fetchBtnEl.disabled = false;
    this.fetchBtnEl.textContent = selected.downloaded ? "Re-fetch" : "Fetch";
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
    const selected = this.models.find((m) => m.id === next.model_id);
    if (!next.enabled) {
      setStatusWithSpinner(this.statusEl, "Unloading Smart Ranking model...", true);
    } else if (selected?.downloaded === true) {
      setStatusWithSpinner(this.statusEl, `Loading ${selected.label}...`, true);
    } else {
      this.statusEl.textContent = `Selected ${selected?.label ?? next.model_id} (click Fetch to download).`;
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
      this.syncUi();
      if (!saved.enabled) {
        this.statusEl.textContent = "Smart Ranking off (model unloaded, 0 B RAM).";
      } else if (selected?.downloaded === true) {
        this.statusEl.textContent = `Loaded ${selected.label} (active).`;
      } else {
        this.statusEl.textContent = `Smart Ranking on — click Fetch to download ${selected?.label ?? saved.model_id}.`;
      }
    } catch (err) {
      this.statusEl.textContent = `Smart Ranking update failed: ${String(err)}`;
      this.syncUi();
    } finally {
      this.smartEnabledToggle.disabled = false;
      this.modelSelectEl.disabled = false;
    }
  }

  private async downloadSelectedModel(): Promise<void> {
    const modelId = this.modelSelectEl.value;
    if (modelId === "" || modelId === "custom") {
      return;
    }
    this.fetchBtnEl.disabled = true;
    setStatusWithSpinner(this.statusEl, `Downloading ${modelId}...`, true);
    setProgressBar(this.progressTrackEl, this.progressFillEl, null);
    try {
      const updated = await invoke<DecisionModelStatus>("proofread_download_decision_model", {
        modelId,
      });
      this.statusEl.textContent = `Ready: ${updated.label}`;
      hideProgressBar(this.progressTrackEl, this.progressFillEl);
      await this.refresh();
    } catch (err) {
      this.statusEl.textContent = `Download error: ${String(err)}`;
      hideProgressBar(this.progressTrackEl, this.progressFillEl);
    } finally {
      this.syncFetchButton();
    }
  }

  private async importCustomModel(): Promise<void> {
    const onnxPath = this.customOnnxInput.value.trim();
    const tokenizerPath = this.customTokInput.value.trim();
    if (onnxPath === "" || tokenizerPath === "") {
      this.statusEl.textContent = "Provide both model.onnx and tokenizer.json paths.";
      return;
    }
    this.importBtnEl.disabled = true;
    setStatusWithSpinner(this.statusEl, "Validating and importing custom ONNX bundle...", true);
    try {
      const imported = await invoke<DecisionModelStatus>("proofread_import_decision_model", {
        onnxPath,
        tokenizerPath,
      });
      this.statusEl.textContent = `Imported custom model (${imported.size_hint}).`;
      await this.refresh();
    } catch (err) {
      this.statusEl.textContent = `Import error: ${String(err)}`;
    } finally {
      this.importBtnEl.disabled = false;
    }
  }
}
