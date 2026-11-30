import { SpriteAnimator } from "./animator";
import { DiffBubble } from "./bubble";
import { ChatDrawer } from "./chat";
import type { ChatReply, LexicalReport, LoadedSkin, SidecarStatus } from "./types";

interface TauriInternals {
  invoke: <T>(cmd: string, args?: Record<string, unknown>) => Promise<T>;
}

interface TauriEventApi {
  listen: <T>(event: string, cb: (ev: { payload: T }) => void) => Promise<() => void>;
}

declare global {
  interface Window {
    __TAURI_INTERNALS__?: TauriInternals;
    __TAURI__?: {
      event?: TauriEventApi;
    };
  }
}

async function tauriInvoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  if (window.__TAURI_INTERNALS__?.invoke) {
    return window.__TAURI_INTERNALS__.invoke<T>(cmd, args);
  }
  throw new Error(`Tauri IPC unavailable for command '${cmd}'`);
}

async function tauriListen<T>(event: string, cb: (payload: T) => void): Promise<void> {
  if (window.__TAURI__?.event?.listen) {
    await window.__TAURI__.event.listen<T>(event, (ev) => cb(ev.payload));
  }
}

async function bootstrap(): Promise<void> {
  const canvas = document.getElementById("gremlin-canvas") as HTMLCanvasElement | null;
  const bubbleEl = document.getElementById("diff-bubble");
  const chatEl = document.getElementById("chat-drawer");
  if (!canvas || !bubbleEl || !chatEl) {
    return;
  }

  const animator = new SpriteAnimator(canvas);
  let activeSystemPrompt = "";

  const bubble = new DiffBubble(bubbleEl, {
    onAcceptFix: async (corrected) => {
      await tauriInvoke("accept_fix", { corrected });
      animator.setState("fixed");
    },
    onAddWord: async (word) => {
      await tauriInvoke("add_user_word", { word });
      animator.setState("fixed");
    },
    onDismiss: () => {
      bubble.hide();
      animator.setState("idle");
    },
  });

  const chat = new ChatDrawer(chatEl, {
    onSend: async (prompt): Promise<ChatReply> => {
      animator.setState("thinking");
      try {
        const reply = await tauriInvoke<ChatReply>("chat_send", {
          prompt,
          systemPrompt: activeSystemPrompt || null,
        });
        animator.setState(reply.used_mcp_tools ? "casting" : "fixed");
        return reply;
      } catch (err) {
        animator.setState("idle");
        throw err;
      }
    },
    onRefreshStatus: async (): Promise<SidecarStatus> => {
      return tauriInvoke<SidecarStatus>("sidecar_status");
    },
    onQuickInspect: async () => {
      const report = await tauriInvoke<LexicalReport>("inspect_text", {
        text: "I recieve teh message.",
      });
      if (report.issues.length > 0 || report.dict_entry) {
        const [ox, oy] = animator.getOrigin();
        bubble.anchorTo(ox, oy);
        bubble.showReport(report);
        animator.setState("smug");
      }
    },
    onStopSidecar: async () => {
      await tauriInvoke("sidecar_stop");
      animator.setState("idle");
    },
    onQuitApp: async () => {
      await tauriInvoke("quit_app");
    },
  });

  canvas.addEventListener("contextmenu", (ev: MouseEvent) => {
    ev.preventDefault();
    if (animator.isOpaqueAtClient(ev.clientX, ev.clientY)) {
      void chat.toggle();
    }
  });

  animator.setCallbacks(
    (x, y) => {
      bubble.anchorTo(x, y);
      chat.anchorTo(x, y);
    },
    () => {
      void chat.toggle();
    },
  );

  // Load active skin from Rust backend (fail loudly in UI if missing/invalid)
  try {
    const skin = await tauriInvoke<LoadedSkin>("get_active_skin");
    activeSystemPrompt = skin.manifest.persona.system_prompt;
    bubble.setOffset(...skin.manifest.anchors.bubble_offset);
    chat.setOffset(...skin.manifest.anchors.chat_offset);

    if (skin.theme_css) {
      const styleTag = document.createElement("style");
      styleTag.textContent = skin.theme_css;
      document.head.appendChild(styleTag);
    }
    await animator.loadSkin(skin);
  } catch (err) {
    const [ox, oy] = animator.getOrigin();
    bubble.anchorTo(ox, oy);
    bubble.showAlert("Skin Load Failed", String(err));
  }

  // Check for startup preflight alerts (e.g. missing server_config.json or model)
  try {
    const startupAlert = await tauriInvoke<string | null>("get_startup_alert");
    if (startupAlert) {
      const [ox, oy] = animator.getOrigin();
      bubble.anchorTo(ox, oy);
      bubble.showAlert("Startup Preflight Failed", startupAlert);
    }
  } catch (err) {
    const [ox, oy] = animator.getOrigin();
    bubble.anchorTo(ox, oy);
    bubble.showAlert("Backend IPC Error", String(err));
  }

  await tauriListen<string>("gremlin://startup-alert", (msg) => {
    const [ox, oy] = animator.getOrigin();
    bubble.anchorTo(ox, oy);
    bubble.showAlert("Startup Alert", msg);
  });

  // Click-through hit-testing on transparent overlay background
  let lastIgnore: boolean | null = null;
  window.addEventListener("mousemove", (ev: MouseEvent) => {
    const interactive =
      animator.isOpaqueAtClient(ev.clientX, ev.clientY) ||
      bubble.containsPoint(ev.clientX, ev.clientY) ||
      chat.containsPoint(ev.clientX, ev.clientY);
    const shouldIgnore = !interactive;
    if (shouldIgnore !== lastIgnore) {
      lastIgnore = shouldIgnore;
      void tauriInvoke("set_click_through", { ignore: shouldIgnore }).catch(() => {});
    }
  });

  await tauriListen<{ report: LexicalReport }>("gremlin://lexical-finding", ({ report }) => {
    const [ox, oy] = animator.getOrigin();
    bubble.anchorTo(ox, oy);
    bubble.showReport(report);
    animator.setState("smug");
  });

  await tauriListen<void>("gremlin://toggle-chat", () => {
    void chat.toggle();
  });
}

void bootstrap();
