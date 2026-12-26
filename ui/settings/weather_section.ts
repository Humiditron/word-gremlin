/*
######################################################
||                                                  ||
||  File:       weather_section.ts                  ||
||  Abstract:   Weather MCP settings section.       ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

import { Icons } from "../icons";
import { LatestRequestGate } from "../lifecycle";
import type { GeocodeCandidate, WeatherSettings } from "../types";
import { type ConfigHandlers, makeCollapsibleSection } from "./ui_helpers";

export class WeatherSection {
  public readonly details: HTMLDetailsElement;

  private queryEl!: HTMLInputElement;
  private lookupBtn!: HTMLButtonElement;
  private resultsEl!: HTMLDivElement;
  private placeEl!: HTMLInputElement;
  private latEl!: HTMLInputElement;
  private lonEl!: HTMLInputElement;
  private unitEl!: HTMLSelectElement;
  private clearBtn!: HTMLButtonElement;
  private statusEl!: HTMLDivElement;

  private handlers: ConfigHandlers;

  constructor(handlers: ConfigHandlers) {
    this.handlers = handlers;
    const { details, body } = makeCollapsibleSection(
      "Weather (MET Norway)",
      false,
      () => this.handlers.onLayoutChange?.(),
      Icons.weather("cloud-sun", 13),
    );
    this.details = details;
    this.render(body);
  }

  public setWeatherSettings(settings: WeatherSettings): void {
    this.placeEl.value = settings.place_label;
    this.latEl.value = settings.latitude !== null ? String(settings.latitude) : "";
    this.lonEl.value = settings.longitude !== null ? String(settings.longitude) : "";
    this.unitEl.value = settings.unit?.toLowerCase() === "celsius" ? "celsius" : "fahrenheit";

    if (settings.latitude !== null && settings.longitude !== null) {
      const place =
        settings.place_label !== ""
          ? settings.place_label
          : `${settings.latitude.toFixed(2)}, ${settings.longitude.toFixed(2)}`;
      const webHint = settings.allow_web
        ? ""
        : " · Enable Allow Web in MCP & Tools to fetch live weather";
      this.statusEl.textContent = `Configured: ${place}${webHint}`;
    } else {
      this.statusEl.textContent =
        "Enter a ZIP code or city and click Lookup, or set lat/lon manually.";
    }
  }

  private render(body: HTMLElement): void {
    const lookupRow = document.createElement("div");
    lookupRow.className = "config-row";
    lookupRow.style.gap = "6px";

    this.queryEl = document.createElement("input");
    this.queryEl.type = "text";
    this.queryEl.className = "config-input";
    this.queryEl.placeholder = "ZIP / postal code or city (e.g. Tokyo, Japan or 10001)";
    this.queryEl.addEventListener("keydown", (ev) => {
      if (ev.key === "Enter") {
        ev.preventDefault();
        void this.runLookup();
      }
    });

    this.lookupBtn = document.createElement("button");
    this.lookupBtn.type = "button";
    this.lookupBtn.className = "gremlin-btn";
    this.lookupBtn.textContent = "Lookup";
    this.lookupBtn.title = "Resolve a postal/ZIP code or city name via OpenStreetMap Nominatim";
    this.lookupBtn.onclick = () => void this.runLookup();

    lookupRow.appendChild(this.queryEl);
    lookupRow.appendChild(this.lookupBtn);
    body.appendChild(lookupRow);

    this.resultsEl = document.createElement("div");
    this.resultsEl.className = "weather-lookup-results hidden";
    body.appendChild(this.resultsEl);

    const placeRow = document.createElement("div");
    placeRow.className = "config-row";
    this.placeEl = document.createElement("input");
    this.placeEl.type = "text";
    this.placeEl.className = "config-input";
    this.placeEl.placeholder = "Display label (e.g. Tokyo, Japan)";
    this.placeEl.onchange = () => void this.persistSettings();
    placeRow.appendChild(this.placeEl);
    body.appendChild(placeRow);

    const coordRow = document.createElement("div");
    coordRow.className = "config-row";
    coordRow.style.gap = "6px";

    this.latEl = document.createElement("input");
    this.latEl.type = "number";
    this.latEl.step = "any";
    this.latEl.className = "config-input";
    this.latEl.placeholder = "Latitude (-90..90)";
    this.latEl.onchange = () => void this.persistSettings();

    this.lonEl = document.createElement("input");
    this.lonEl.type = "number";
    this.lonEl.step = "any";
    this.lonEl.className = "config-input";
    this.lonEl.placeholder = "Longitude (-180..180)";
    this.lonEl.onchange = () => void this.persistSettings();

    coordRow.appendChild(this.latEl);
    coordRow.appendChild(this.lonEl);
    body.appendChild(coordRow);

    const unitRow = document.createElement("div");
    unitRow.className = "config-row";
    unitRow.style.gap = "6px";
    unitRow.style.alignItems = "center";

    const unitLabel = document.createElement("span");
    unitLabel.textContent = "Units";
    unitLabel.style.fontSize = "11px";
    unitLabel.style.opacity = "0.85";

    this.unitEl = document.createElement("select");
    this.unitEl.className = "config-input";
    const optF = document.createElement("option");
    optF.value = "fahrenheit";
    optF.textContent = "Fahrenheit (°F / mph)";
    const optC = document.createElement("option");
    optC.value = "celsius";
    optC.textContent = "Celsius (°C / km/h)";
    this.unitEl.appendChild(optF);
    this.unitEl.appendChild(optC);
    this.unitEl.onchange = () => void this.persistSettings();

    unitRow.appendChild(unitLabel);
    unitRow.appendChild(this.unitEl);
    body.appendChild(unitRow);

    const btnRow = document.createElement("div");
    btnRow.className = "config-row";
    btnRow.style.width = "100%";

    this.clearBtn = document.createElement("button");
    this.clearBtn.type = "button";
    this.clearBtn.className = "gremlin-btn";
    this.clearBtn.style.width = "100%";
    this.clearBtn.style.flex = "1";
    this.clearBtn.textContent = "Clear Location";
    this.clearBtn.title = "Clear saved weather coordinates and hide the header chip";
    this.clearBtn.onclick = () => {
      this.placeEl.value = "";
      this.latEl.value = "";
      this.lonEl.value = "";
      this.clearResults();
      void this.persistSettings();
    };

    btnRow.appendChild(this.clearBtn);
    body.appendChild(btnRow);

    this.statusEl = document.createElement("div");
    this.statusEl.className = "config-hint";
    this.statusEl.textContent =
      "Enter a ZIP code or city and click Lookup, or set lat/lon manually.";
    body.appendChild(this.statusEl);
  }

  private clearResults(): void {
    this.resultsEl.innerHTML = "";
    this.resultsEl.classList.add("hidden");
  }

  private applyCandidate(cand: GeocodeCandidate): void {
    this.placeEl.value = cand.label !== "" ? cand.label : cand.name;
    this.latEl.value = String(Number(cand.latitude.toFixed(4)));
    this.lonEl.value = String(Number(cand.longitude.toFixed(4)));
    this.clearResults();
    void this.persistSettings();
  }

  private readonly lookupGate = new LatestRequestGate();
  private readonly saveGate = new LatestRequestGate();

  private async runLookup(): Promise<void> {
    const query = this.queryEl.value.trim();
    if (query.length < 2) {
      this.statusEl.textContent = "Enter at least 2 characters (e.g. a 5-digit ZIP or city).";
      return;
    }
    const reqId = this.lookupGate.next();
    this.lookupBtn.disabled = true;
    this.statusEl.textContent = `Looking up "${query}"...`;
    this.clearResults();
    try {
      const results = await this.handlers.onLookupWeatherLocation(query);
      if (!this.lookupGate.isCurrent(reqId)) {
        return;
      }
      if (results.length === 0) {
        this.statusEl.textContent = `No matches found for "${query}".`;
        return;
      }
      if (results.length === 1 && results[0] !== undefined) {
        this.applyCandidate(results[0]);
        return;
      }
      this.resultsEl.classList.remove("hidden");
      for (const cand of results) {
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = "gremlin-btn weather-candidate-btn";
        btn.textContent = `${cand.label} (${cand.latitude.toFixed(2)}, ${cand.longitude.toFixed(2)})`;
        btn.onclick = () => this.applyCandidate(cand);
        this.resultsEl.appendChild(btn);
      }
      this.statusEl.textContent = `Select a location (${results.length} matches):`;
      this.handlers.onLayoutChange?.();
    } catch (err) {
      if (!this.lookupGate.isCurrent(reqId)) {
        return;
      }
      this.statusEl.textContent = `Lookup error: ${String(err)}`;
    } finally {
      if (this.lookupGate.isCurrent(reqId)) {
        this.lookupBtn.disabled = false;
      }
    }
  }

  private async persistSettings(): Promise<void> {
    const latRaw = this.latEl.value.trim();
    const lonRaw = this.lonEl.value.trim();
    let lat: number | null = null;
    let lon: number | null = null;

    if (latRaw !== "" || lonRaw !== "") {
      lat = Number(latRaw);
      lon = Number(lonRaw);
      if (!Number.isFinite(lat) || !Number.isFinite(lon)) {
        this.statusEl.textContent = "Enter valid numeric latitude and longitude.";
        return;
      }
    }

    const reqId = this.saveGate.next();
    this.clearBtn.disabled = true;
    try {
      const saved = await this.handlers.onSaveWeatherSettings(
        lat,
        lon,
        this.placeEl.value.trim(),
        this.unitEl.value,
      );
      if (!this.saveGate.isCurrent(reqId)) {
        return;
      }
      this.setWeatherSettings(saved);
    } catch (err) {
      if (!this.saveGate.isCurrent(reqId)) {
        return;
      }
      this.statusEl.textContent = `Save failed: ${String(err)}`;
    } finally {
      if (this.saveGate.isCurrent(reqId)) {
        this.clearBtn.disabled = false;
      }
    }
  }
}
