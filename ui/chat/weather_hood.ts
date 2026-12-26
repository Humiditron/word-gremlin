/*
######################################################
||                                                  ||
||  File:       weather_hood.ts                     ||
||  Abstract:   Weather hood badge chat widget.     ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

import { Icons } from "../icons";
import { ScopedTimer } from "../lifecycle";
import type { ExternalBadge, WeatherBadgeDetails, WeatherForecastDay } from "../types";

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

function parseWeatherCoreFields(rec: Record<string, unknown>): WeatherBadgeDetails | null {
  const { place, schema_version, stale, fetched_at_unix_s, unit } = rec;
  if (
    typeof place !== "string" ||
    place.length === 0 ||
    typeof schema_version !== "number" ||
    !Number.isFinite(schema_version) ||
    typeof stale !== "boolean" ||
    typeof fetched_at_unix_s !== "number" ||
    !Number.isFinite(fetched_at_unix_s) ||
    typeof unit !== "string"
  ) {
    return null;
  }
  return { schema_version, place, stale, fetched_at_unix_s, unit };
}

function hasValidOptionalWeatherFields(rec: Record<string, unknown>): boolean {
  if (rec.symbol_code !== undefined && typeof rec.symbol_code !== "string") {
    return false;
  }
  if (
    rec.wmo_code !== undefined &&
    (typeof rec.wmo_code !== "number" || !Number.isFinite(rec.wmo_code))
  ) {
    return false;
  }
  return true;
}

export function parseWeatherBadgeDetails(raw: unknown): WeatherBadgeDetails | null {
  if (!isRecord(raw) || !hasValidOptionalWeatherFields(raw)) {
    return null;
  }
  const details = parseWeatherCoreFields(raw);
  if (!details) {
    return null;
  }
  const rec = raw;
  if (typeof rec.symbol_code === "string") {
    details.symbol_code = rec.symbol_code;
  }
  if (typeof rec.wmo_code === "number") {
    details.wmo_code = rec.wmo_code;
  }
  if (rec.air_quality === null) {
    details.air_quality = null;
  } else if (typeof rec.air_quality === "object") {
    details.air_quality = rec.air_quality;
  }
  if (Array.isArray(rec.forecast_3day)) {
    details.forecast_3day = rec.forecast_3day.filter(
      (item): item is WeatherForecastDay => typeof item === "object" && item !== null,
    );
  }
  if (typeof rec.attribution === "string") {
    details.attribution = rec.attribution;
  }
  if (typeof rec.attribution_url === "string") {
    details.attribution_url = rec.attribution_url;
  }
  if (typeof rec.license === "string") {
    details.license = rec.license;
  }
  return details;
}

export function formatStaleAge(fetchedAtUnixS: number): string {
  const nowS = Math.floor(Date.now() / 1000);
  const ageS = Math.max(0, nowS - fetchedAtUnixS);
  if (ageS < 60) {
    return `${ageS}s`;
  }
  const mins = Math.floor(ageS / 60);
  if (mins < 60) {
    return `${mins}m`;
  }
  const hrs = Math.floor(mins / 60);
  const remM = mins % 60;
  return remM > 0 ? `${hrs}h ${remM}m` : `${hrs}h`;
}

function formatForecastDayLabel(dateIso: string): string {
  const [year, month, day] = dateIso.split("-").map(Number);
  if (
    year === undefined ||
    month === undefined ||
    day === undefined ||
    !Number.isFinite(year) ||
    !Number.isFinite(month) ||
    !Number.isFinite(day)
  ) {
    return dateIso;
  }
  const dt = new Date(Date.UTC(year, month - 1, day));
  const weekday = dt.toLocaleDateString(undefined, { weekday: "short", timeZone: "UTC" });
  return `${weekday} ${month}/${day}`;
}

/**
 * Expandable top weather forecast hood attached to the top of `ChatDrawer`.
 * Owns hover open/hide timers and 3-day forecast + AQI rendering.
 */
export class WeatherHood {
  public readonly el: HTMLElement;
  private readonly onVisibilityChange: (visible: boolean, changed: boolean) => void;
  private open = false;
  private readonly hideTimer = new ScopedTimer();
  private badge: ExternalBadge | null = null;

  constructor(onVisibilityChange: (visible: boolean, changed: boolean) => void) {
    this.onVisibilityChange = onVisibilityChange;
    this.el = document.createElement("div");
    this.el.className = "chat-weather-popover hidden";
    this.el.addEventListener("mouseenter", () => this.show());
    this.el.addEventListener("mouseleave", () => this.scheduleHide());
  }

  public getBadge(): ExternalBadge | null {
    return this.badge;
  }

  public isVisible(): boolean {
    return !this.el.classList.contains("hidden");
  }

  public show(): void {
    this.hideTimer.clear();
    this.setVisible(true);
  }

  public scheduleHide(): void {
    this.hideTimer.schedule(200, () => {
      this.setVisible(false);
    });
  }

  private renderHeaderRow(
    badge: ExternalBadge,
    details: WeatherBadgeDetails | null,
    stale: boolean,
  ): HTMLDivElement {
    const place =
      details?.place !== undefined && details.place !== "" ? details.place : "Local Weather";
    const iconKey =
      badge.icon !== ""
        ? badge.icon
        : details?.symbol_code !== undefined && details.symbol_code !== ""
          ? details.symbol_code
          : "thermometer";
    const headerRow = document.createElement("div");
    headerRow.className = "weather-hood-header";

    const titleWrap = document.createElement("div");
    titleWrap.className = "weather-hood-title-wrap";
    titleWrap.appendChild(Icons.weather(iconKey, 15));

    const titleText = document.createElement("span");
    titleText.className = "weather-hood-place";
    titleText.textContent = place;
    titleWrap.appendChild(titleText);

    const nowPill = document.createElement("span");
    nowPill.className = stale ? "weather-hood-now stale" : "weather-hood-now";
    const ageSuffix =
      stale && details?.fetched_at_unix_s !== undefined && details.fetched_at_unix_s > 0
        ? ` · ${formatStaleAge(details.fetched_at_unix_s)} old`
        : "";
    nowPill.textContent = `${badge.text}${ageSuffix}`;

    const headerRight = document.createElement("div");
    headerRight.className = "weather-hood-right";
    headerRight.appendChild(nowPill);

    headerRow.appendChild(titleWrap);
    headerRow.appendChild(headerRight);
    return headerRow;
  }

  private renderDayCard(
    day: NonNullable<WeatherBadgeDetails["forecast_3day"]>[number],
    unitSym: string,
  ): HTMLDivElement {
    const card = document.createElement("div");
    card.className = "weather-day-card";

    const dateEl = document.createElement("div");
    dateEl.className = "weather-day-date";
    dateEl.textContent = formatForecastDayLabel(day.date);

    const iconRow = document.createElement("div");
    iconRow.className = "weather-day-cond";
    iconRow.appendChild(
      Icons.weather(
        day.symbol_code !== undefined && day.symbol_code !== "" ? day.symbol_code : "cloud",
        14,
      ),
    );
    const condSpan = document.createElement("span");
    condSpan.textContent = day.label;
    condSpan.title = day.label;
    iconRow.appendChild(condSpan);

    const tempEl = document.createElement("div");
    tempEl.className = "weather-day-temps";
    tempEl.textContent = `${day.hi}° / ${day.lo}${unitSym}`;

    const metaEl = document.createElement("div");
    metaEl.className = "weather-day-meta";
    metaEl.textContent =
      day.precip_mm != null && day.precip_mm > 0
        ? `${day.precip_mm.toFixed(1)} mm`
        : day.precip_pct != null
          ? `${day.precip_pct}%`
          : "Dry";

    card.appendChild(dateEl);
    card.appendChild(iconRow);
    card.appendChild(tempEl);
    card.appendChild(metaEl);
    return card;
  }

  public setBadge(badge: ExternalBadge | null): void {
    this.badge = badge;
    if (!badge) {
      this.setVisible(false);
      return;
    }

    const details = parseWeatherBadgeDetails(badge.details);
    const stale = Boolean(details?.stale);
    this.el.innerHTML = "";
    this.el.classList.toggle("stale", stale);
    this.el.appendChild(this.renderHeaderRow(badge, details, stale));

    if (details?.air_quality?.us_aqi != null) {
      const aqRow = document.createElement("div");
      aqRow.className = "weather-popover-row weather-popover-aq";
      const pm25 =
        details.air_quality.pm2_5 != null ? ` · PM2.5 ${details.air_quality.pm2_5.toFixed(1)}` : "";
      aqRow.textContent = `Air Quality: US AQI ${Math.round(details.air_quality.us_aqi)}${pm25}`;
      this.el.appendChild(aqRow);
    }

    const unitSym = details?.unit === "celsius" ? "°C" : "°F";
    const days = details?.forecast_3day ?? [];
    if (days.length > 0) {
      const grid = document.createElement("div");
      grid.className = "weather-hood-grid";
      for (const day of days) {
        grid.appendChild(this.renderDayCard(day, unitSym));
      }
      this.el.appendChild(grid);
    } else {
      const emptyRow = document.createElement("div");
      emptyRow.className = "weather-popover-row";
      emptyRow.textContent = badge.text;
      this.el.appendChild(emptyRow);
    }

    this.el.classList.toggle("hidden", !this.open);
  }

  private setVisible(visible: boolean): void {
    const wasHidden = this.el.classList.contains("hidden");
    this.open = visible;
    this.el.classList.toggle("hidden", !visible);
    this.onVisibilityChange(visible, wasHidden !== !visible);
  }
}
