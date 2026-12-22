import { Icons } from "../icons";
import type { ExternalBadge, WeatherBadgeDetails } from "../types";

export function formatStaleAge(fetchedAtUnixS: number): string {
  const nowS = Math.floor(Date.now() / 1000);
  const ageS = Math.max(0, nowS - fetchedAtUnixS);
  if (ageS < 60) return `${ageS}s`;
  const mins = Math.floor(ageS / 60);
  if (mins < 60) return `${mins}m`;
  const hrs = Math.floor(mins / 60);
  const remM = mins % 60;
  return remM > 0 ? `${hrs}h ${remM}m` : `${hrs}h`;
}

function formatForecastDayLabel(dateIso: string): string {
  const parts = dateIso.split("-").map(Number);
  if (parts.length !== 3 || parts.some((n) => !Number.isFinite(n))) {
    return dateIso;
  }
  const dt = new Date(Date.UTC(parts[0], parts[1] - 1, parts[2]));
  const weekday = dt.toLocaleDateString(undefined, { weekday: "short", timeZone: "UTC" });
  return `${weekday} ${parts[1]}/${parts[2]}`;
}

/**
 * Expandable top weather forecast hood attached to the top of `ChatDrawer`.
 * Owns hover open/hide timers and 3-day forecast + AQI rendering.
 */
export class WeatherHood {
  public readonly el: HTMLElement;
  private readonly onVisibilityChange: (visible: boolean, changed: boolean) => void;
  private open = false;
  private hideTimer: number | null = null;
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
    if (this.hideTimer !== null) {
      window.clearTimeout(this.hideTimer);
      this.hideTimer = null;
    }
    this.setVisible(true);
  }

  public scheduleHide(): void {
    if (this.hideTimer !== null) {
      window.clearTimeout(this.hideTimer);
    }
    this.hideTimer = window.setTimeout(() => {
      this.hideTimer = null;
      this.setVisible(false);
    }, 200);
  }

  public setBadge(badge: ExternalBadge | null): void {
    this.badge = badge;
    if (!badge) {
      this.setVisible(false);
      return;
    }

    const details = (badge.details ?? null) as WeatherBadgeDetails | null;
    const stale = Boolean(details?.stale);
    const place = details?.place || "Local Weather";
    const iconKey = badge.icon || details?.symbol_code || "thermometer";

    this.el.innerHTML = "";
    this.el.classList.toggle("stale", stale);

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
      stale && details?.fetched_at_unix_s
        ? ` · ${formatStaleAge(details.fetched_at_unix_s)} old`
        : "";
    nowPill.textContent = `${badge.text}${ageSuffix}`;

    const headerRight = document.createElement("div");
    headerRight.className = "weather-hood-right";
    headerRight.appendChild(nowPill);

    headerRow.appendChild(titleWrap);
    headerRow.appendChild(headerRight);
    this.el.appendChild(headerRow);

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
        const card = document.createElement("div");
        card.className = "weather-day-card";

        const dateEl = document.createElement("div");
        dateEl.className = "weather-day-date";
        dateEl.textContent = formatForecastDayLabel(day.date);

        const iconRow = document.createElement("div");
        iconRow.className = "weather-day-cond";
        iconRow.appendChild(Icons.weather(day.symbol_code || "cloud", 14));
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
        grid.appendChild(card);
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
