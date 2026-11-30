import type { LexicalReport } from "./types";

export interface BubbleHandlers {
  onAcceptFix: (corrected: string) => Promise<void>;
  onAddWord: (word: string) => Promise<void>;
  onDismiss: () => void;
}

export class DiffBubble {
  private el: HTMLElement;
  private handlers: BubbleHandlers;
  private offsetX = -260;
  private offsetY = -90;

  constructor(el: HTMLElement, handlers: BubbleHandlers) {
    this.el = el;
    this.handlers = handlers;
  }

  public setOffset(dx: number, dy: number): void {
    this.offsetX = dx;
    this.offsetY = dy;
  }

  public anchorTo(mascotX: number, mascotY: number): void {
    const left = Math.max(8, Math.min(mascotX + this.offsetX, window.innerWidth - 270));
    const top = Math.max(8, Math.min(mascotY + this.offsetY, window.innerHeight - 160));
    this.el.style.left = `${left}px`;
    this.el.style.top = `${top}px`;
  }

  public isVisible(): boolean {
    return !this.el.classList.contains("hidden");
  }

  public containsPoint(clientX: number, clientY: number): boolean {
    if (!this.isVisible()) {
      return false;
    }
    const r = this.el.getBoundingClientRect();
    return clientX >= r.left && clientX <= r.right && clientY >= r.top && clientY <= r.bottom;
  }

  public hide(): void {
    this.el.classList.add("hidden");
    this.el.classList.remove("alert-mode");
    this.el.innerHTML = "";
  }

  public showAlert(title: string, detail: string): void {
    this.el.innerHTML = "";
    this.el.classList.add("alert-mode");

    const header = document.createElement("div");
    header.className = "bubble-header";
    header.textContent = `ALERT: ${title}`;
    this.el.appendChild(header);

    const body = document.createElement("div");
    body.className = "diff-preview";
    body.textContent = detail;
    this.el.appendChild(body);

    const actions = document.createElement("div");
    actions.className = "bubble-actions";
    const dismissBtn = document.createElement("button");
    dismissBtn.className = "gremlin-btn";
    dismissBtn.textContent = "Acknowledge";
    dismissBtn.onclick = () => this.handlers.onDismiss();
    actions.appendChild(dismissBtn);
    this.el.appendChild(actions);

    this.el.classList.remove("hidden");
  }

  public showReport(report: LexicalReport): void {
    this.el.classList.remove("alert-mode");
    this.el.innerHTML = "";

    const header = document.createElement("div");
    header.className = "bubble-header";
    const tierLabel = report.tier_used === 1 ? "Tier 1 (<2ms)" : "Tier 2 (Harper)";
    header.textContent = `Word Gremlin • ${tierLabel} • ${(report.elapsed_micros / 1000).toFixed(1)}ms`;
    this.el.appendChild(header);

    const preview = document.createElement("div");
    preview.className = "diff-preview";

    if (report.dict_entry) {
      const title = document.createElement("div");
      title.innerHTML = `<strong>${this.escapeHtml(report.dict_entry.word)}</strong> <em>(${this.escapeHtml(report.dict_entry.pos)})</em> ${this.escapeHtml(report.dict_entry.ipa)}`;
      const def = document.createElement("div");
      def.textContent = report.dict_entry.definition;
      preview.appendChild(title);
      preview.appendChild(def);
    } else if (report.issues.length > 0) {
      const first = report.issues[0];
      const oldSpan = document.createElement("span");
      oldSpan.className = "diff-old";
      oldSpan.textContent = first.original;
      const newSpan = document.createElement("span");
      newSpan.className = "diff-new";
      newSpan.textContent = first.suggestion;
      const msgDiv = document.createElement("div");
      msgDiv.style.marginTop = "4px";
      msgDiv.textContent = first.message;
      preview.appendChild(oldSpan);
      preview.appendChild(newSpan);
      preview.appendChild(msgDiv);
    }
    this.el.appendChild(preview);

    const actions = document.createElement("div");
    actions.className = "bubble-actions";

    if (report.issues.length > 0 && report.corrected !== report.original) {
      const acceptBtn = document.createElement("button");
      acceptBtn.className = "gremlin-btn primary";
      acceptBtn.textContent = "Accept Fix";
      acceptBtn.onclick = async () => {
        await this.handlers.onAcceptFix(report.corrected);
        this.hide();
      };
      actions.appendChild(acceptBtn);

      const firstWord = report.issues[0]?.original.trim() ?? "";
      if (/^[a-zA-Z-]{2,48}$/.test(firstWord)) {
        const dictBtn = document.createElement("button");
        dictBtn.className = "gremlin-btn";
        dictBtn.textContent = "+ Dict";
        dictBtn.onclick = async () => {
          await this.handlers.onAddWord(firstWord);
          this.hide();
        };
        actions.appendChild(dictBtn);
      }
    }

    const dismissBtn = document.createElement("button");
    dismissBtn.className = "gremlin-btn";
    dismissBtn.textContent = "Dismiss";
    dismissBtn.onclick = () => this.handlers.onDismiss();
    actions.appendChild(dismissBtn);

    this.el.appendChild(actions);
    this.el.classList.remove("hidden");
  }

  private escapeHtml(raw: string): string {
    return raw
      .replaceAll("&", "&amp;")
      .replaceAll("<", "&lt;")
      .replaceAll(">", "&gt;");
  }
}
