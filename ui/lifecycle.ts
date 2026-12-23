import { logIpcError } from "./ipc_errors.ts";

/**
 * RAII-style teardown container for DOM listeners, Tauri `UnlistenFn` handles,
 * observers, and timers (WG-PAT-018).
 *
 * Analogous to a C++ scope-exit stack: every registered listener uses a shared
 * `AbortController` signal, and `dispose()` aborts all listeners and runs all
 * registered cleanup callbacks in reverse order (idempotently).
 */
export class DisposableBag {
  private controller = new AbortController();
  private cleanups: Array<() => void> = [];
  private disposed = false;

  public get signal(): AbortSignal {
    return this.controller.signal;
  }

  public add(cleanup: () => void): void {
    if (this.disposed) {
      try {
        cleanup();
      } catch (err) {
        logIpcError("DisposableBag.add(after-dispose)", err);
      }
      return;
    }
    this.cleanups.push(cleanup);
  }

  public listen<K extends keyof WindowEventMap>(
    target: Window,
    type: K,
    handler: (ev: WindowEventMap[K]) => void,
    options?: Omit<AddEventListenerOptions, "signal">,
  ): void;
  public listen<K extends keyof HTMLElementEventMap>(
    target: HTMLElement,
    type: K,
    handler: (ev: HTMLElementEventMap[K]) => void,
    options?: Omit<AddEventListenerOptions, "signal">,
  ): void;
  public listen(
    target: EventTarget,
    type: string,
    handler: EventListenerOrEventListenerObject,
    options?: Omit<AddEventListenerOptions, "signal">,
  ): void;
  public listen(
    target: EventTarget,
    type: string,
    handler: EventListenerOrEventListenerObject,
    options?: Omit<AddEventListenerOptions, "signal">,
  ): void {
    if (this.disposed) {
      return;
    }
    target.addEventListener(type, handler, { ...options, signal: this.controller.signal });
  }

  public dispose(): void {
    if (this.disposed) {
      return;
    }
    this.disposed = true;
    this.controller.abort();
    for (let i = this.cleanups.length - 1; i >= 0; i -= 1) {
      try {
        this.cleanups[i]?.();
      } catch (err) {
        logIpcError("DisposableBag.dispose", err);
      }
    }
    this.cleanups.length = 0;
  }
}
