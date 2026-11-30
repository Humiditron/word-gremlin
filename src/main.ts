import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { SpriteAnimator } from "./animator";
import { DiffBubble } from "./bubble";
import { ChatDrawer } from "./chat";
import type { ChatReply, LexicalReport, LoadedSkin, SidecarStatus } from "./types";

interface HitRect {
  x: number;
  y: number;
  width: number;
  height: number;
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

  const syncHitRegions = () => {
    const rects: HitRect[] = [animator.getBounds()];
    if (!bubbleEl.classList.contains("hidden")) {
      const r = bubbleEl.getBoundingClientRect();
      rects.push({ x: r.left, y: r.top, width: r.width, height: r.height });
    }
    if (!chatEl.classList.contains("hidden")) {
      const r = chatEl.getBoundingClientRect();
      rects.push({ x: r.left, y: r.top, width: r.width, height: r.height });
    }
    const anyDragging = animator.isDragging() || bubble.isDragging() || chat.isDragging();
    void invoke("update_hit_region", {
      rects,
      dragging: anyDragging,
    }).catch(() => {});
  };

  const reanchorPanels = () => {
    const [ox, oy] = animator.getOrigin();
    chat.anchorTo(ox, oy);
    const stackAboveRect = chat.isVisible() ? chatEl.getBoundingClientRect() : null;
    bubble.anchorTo(ox, oy, stackAboveRect);
    syncHitRegions();
  };

  const bubble = new DiffBubble(bubbleEl, {
    onAcceptFix: async (corrected) => {
      await invoke("accept_fix", { corrected });
      animator.setState("fixed");
      syncHitRegions();
    },
    onAddWord: async (word) => {
      await invoke("add_user_word", { word });
      animator.setState("fixed");
      syncHitRegions();
    },
    onDismiss: () => {
      bubble.hide();
      animator.setState("idle");
      syncHitRegions();
    },
    onLayoutChange: () => {
      reanchorPanels();
    },
  });

  let themeStyleEl: HTMLStyleElement | null = null;
  const applyLoadedSkin = async (skin: LoadedSkin, preservePos: boolean) => {
    const prevOrigin = animator.getOrigin();
    activeSystemPrompt = skin.manifest.persona.system_prompt;
    bubble.setOffset(...skin.manifest.anchors.bubble_offset);
    chat.setOffset(...skin.manifest.anchors.chat_offset);
    chat.setActiveSkin(skin.manifest.id);

    if (skin.theme_css) {
      if (!themeStyleEl) {
        themeStyleEl = document.createElement("style");
        document.head.appendChild(themeStyleEl);
      }
      themeStyleEl.textContent = skin.theme_css;
    }
    await animator.loadSkin(skin);
    if (preservePos) {
      animator.setOrigin(prevOrigin[0], prevOrigin[1]);
    }
  };

  const chat = new ChatDrawer(chatEl, {
    onSend: async (prompt): Promise<ChatReply> => {
      animator.setState("thinking");
      try {
        const reply = await invoke<ChatReply>("chat_send", {
          prompt,
          systemPrompt: activeSystemPrompt || null,
        });
        if (reply.used_mcp_tools) {
          animator.setState("casting", "fixed");
        } else {
          animator.setState("fixed");
        }
        return reply;
      } catch (err) {
        animator.setState("idle");
        throw err;
      }
    },
    onRefreshStatus: async (): Promise<SidecarStatus> => {
      return invoke<SidecarStatus>("sidecar_status");
    },
    onQuickInspect: async () => {
      const report = await invoke<LexicalReport>("inspect_text", {
        text: "I recieve teh message.",
      });
      if (report.issues.length > 0 || report.dict_entry) {
        bubble.showReport(report);
        animator.setState("smug");
        reanchorPanels();
      }
    },
    onStopSidecar: async () => {
      await invoke("sidecar_stop");
      animator.setState("idle");
    },
    onQuitApp: async () => {
      await invoke("quit_app");
    },
    onListSkins: async () => {
      return invoke<string[]>("list_skins");
    },
    onSelectSkin: async (skinId: string) => {
      const skin = await invoke<LoadedSkin>("reload_skin", { skinId });
      await applyLoadedSkin(skin, true);
      reanchorPanels();
    },
    onSetStateFps: async (stateName: string, fps: number) => {
      animator.setSingleStateFps(stateName, fps);
      animator.setState(stateName as never);
      await invoke("save_state_fps", { stateName, fps });
    },
    onToggleAllowWeb: async (allow: boolean) => {
      await invoke("set_allow_web", { allow });
    },
    onLayoutChange: () => {
      reanchorPanels();
    },
  });

  canvas.addEventListener("contextmenu", (ev: MouseEvent) => {
    ev.preventDefault();
    void chat.toggle().then(reanchorPanels);
  });

  animator.setCallbacks(
    () => {
      reanchorPanels();
    },
    () => {
      void chat.toggle().then(reanchorPanels);
    },
    (dragging: boolean) => {
      syncHitRegions();
      if (!dragging) {
        const [ox, oy] = animator.getOrigin();
        void invoke("save_mascot_position", {
          x: Math.round(ox),
          y: Math.round(oy),
        }).catch(() => {});
      }
    },
  );

  // Sync hit regions whenever bubble or chat visibility or size mutates
  const observer = new MutationObserver(() => syncHitRegions());
  observer.observe(bubbleEl, { attributes: true, attributeFilter: ["class"] });
  observer.observe(chatEl, { attributes: true, attributeFilter: ["class"] });
  const resizeObserver = new ResizeObserver(() => syncHitRegions());
  resizeObserver.observe(bubbleEl);
  resizeObserver.observe(chatEl);
  window.addEventListener("resize", () => reanchorPanels());

  // Load active skin & saved (x, y) position from Rust backend
  try {
    const skin = await invoke<LoadedSkin>("get_active_skin");
    await applyLoadedSkin(skin, false);
    await chat.refreshSkins();
    chat.setActiveSkin(skin.manifest.id);

    const savedPos = await invoke<{ x: number; y: number } | null>("get_mascot_position");
    if (savedPos) {
      animator.setOrigin(savedPos.x, savedPos.y);
    } else if (window.innerWidth > 900 && window.innerHeight > 700) {
      animator.setOrigin(window.innerWidth - 180, window.innerHeight - 180);
    }

    const savedFps = await invoke<Record<string, number>>("get_state_fps");
    animator.setStateFps(savedFps);
    chat.setStateFpsMap(savedFps);

    const allowWeb = await invoke<boolean>("get_allow_web");
    chat.setAllowWeb(allowWeb);

    reanchorPanels();
  } catch (err) {
    bubble.showAlert("Skin Load Failed", String(err));
    reanchorPanels();
  }

  // Check for startup preflight alerts (e.g. missing server_config.json or model)
  try {
    const startupAlert = await invoke<string | null>("get_startup_alert");
    if (startupAlert) {
      bubble.showAlert("Startup Preflight Failed", startupAlert);
      reanchorPanels();
    }
  } catch (err) {
    bubble.showAlert("Backend IPC Error", String(err));
    reanchorPanels();
  }

  await listen<string>("gremlin://startup-alert", (ev) => {
    bubble.showAlert("Startup Alert", ev.payload);
    reanchorPanels();
  });

  await listen<{ report: LexicalReport }>("gremlin://lexical-finding", (ev) => {
    bubble.showReport(ev.payload.report);
    animator.setState("smug");
    reanchorPanels();
  });

  await listen<void>("gremlin://toggle-chat", () => {
    void chat.toggle().then(reanchorPanels);
  });
}

void bootstrap();
