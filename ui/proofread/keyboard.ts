/*
######################################################
||                                                  ||
||  File:       keyboard.ts                         ||
||  Abstract:   Proofread keyboard shortcuts.       ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

/** @fileoverview Keyboard-first shortcut controller for the Proofread Review dialog. */

import type { DocPaneMode } from "./types";

export interface ProofreadKeyActions {
  onNextIssue: () => void;
  onPrevIssue: () => void;
  onAcceptActive: () => void;
  onDismissActive: () => void;
  onPickAlt: (index: number) => void;
  onFocusCustomWriteIn: () => void;
  onUndo: () => void;
  onSwitchMode: (mode: DocPaneMode) => void;
  onApplyPrimary: () => void;
  onCancelOrClose: () => void;
}

const MODE_KEYS: Readonly<Record<string, DocPaneMode>> = {
  "1": "edit",
  "2": "diff",
  "3": "preview",
};

function isEditableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) {
    return false;
  }
  const tag = target.tagName;
  return tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || target.isContentEditable;
}

function handleCtrlShortcut(ev: KeyboardEvent, actions: ProofreadKeyActions): boolean {
  const lower = ev.key.toLowerCase();
  if (lower === "s" || ev.key === "Enter") {
    ev.preventDefault();
    actions.onApplyPrimary();
    return true;
  }
  const mode = !ev.shiftKey ? MODE_KEYS[ev.key] : undefined;
  if (mode !== undefined) {
    ev.preventDefault();
    actions.onSwitchMode(mode);
    return true;
  }
  return false;
}

function handleSingleKey(ev: KeyboardEvent, actions: ProofreadKeyActions): void {
  const lower = ev.key.toLowerCase();
  if (ev.key === "ArrowDown" || lower === "j") {
    ev.preventDefault();
    actions.onNextIssue();
    return;
  }
  if (ev.key === "ArrowUp" || lower === "k") {
    ev.preventDefault();
    actions.onPrevIssue();
    return;
  }
  if (lower === "a" || ev.key === "Enter") {
    ev.preventDefault();
    actions.onAcceptActive();
    return;
  }
  if (lower === "d") {
    ev.preventDefault();
    actions.onDismissActive();
    return;
  }
  if (lower === "e") {
    ev.preventDefault();
    actions.onFocusCustomWriteIn();
    return;
  }
  if (ev.key >= "1" && ev.key <= "4") {
    ev.preventDefault();
    actions.onPickAlt(Number(ev.key) - 1);
  }
}

/**
 * Bind Proofread Review keyboard shortcuts to `window` with clean `AbortSignal` teardown.
 *
 * @param actions - Callbacks invoked for each shortcut.
 * @param signal - AbortSignal that unregisters the listener on widget dispose.
 */
export function bindProofreadKeyboard(actions: ProofreadKeyActions, signal: AbortSignal): void {
  window.addEventListener(
    "keydown",
    (ev: KeyboardEvent) => {
      const ctrl = ev.ctrlKey || ev.metaKey;
      if (ctrl && handleCtrlShortcut(ev, actions)) {
        return;
      }

      const editable = isEditableTarget(ev.target);
      if (ev.key === "Escape") {
        if (editable && ev.target instanceof HTMLElement) {
          ev.target.blur();
          return;
        }
        ev.preventDefault();
        actions.onCancelOrClose();
        return;
      }

      if (editable) {
        return;
      }
      if (ctrl && ev.key.toLowerCase() === "z") {
        ev.preventDefault();
        actions.onUndo();
        return;
      }
      handleSingleKey(ev, actions);
    },
    { signal },
  );
}
