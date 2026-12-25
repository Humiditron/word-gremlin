/*
######################################################
||                                                  ||
||  File:       windows.rs                          ||
||  Abstract:   Reusable tool-window registry,      ||
||              spawn IPC, and OS window snapping.  ||
||  Date:       12/21/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Declarative registry, idempotent spawner, and magnetic OS-window snapping
//! for decorated tool windows.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use tauri::{
    AppHandle, Manager, PhysicalPosition, Position, WebviewUrl, WebviewWindowBuilder, WindowEvent,
};

#[cfg(target_os = "windows")]
use crate::win32_ffi::apply_rounded_corners;

/// Maximum length for a tool-window registry identifier / Tauri window label.
/// Keep in sync with `MAX_WIDGET_ID_LEN` / `isValidWidgetId` in `ui/tool_window.ts`.
pub const MAX_TOOL_WINDOW_ID_LEN: usize = 32;

/// Magnetic snap threshold in logical pixels (`T_snap` from `SPEC-WG-WIN-001`).
pub const SNAP_THRESHOLD_PX: i32 = 12;

/// Re-entrancy suppression window after programmatic `set_position()` (`t_cooldown`).
pub const SNAP_COOLDOWN_MS: u64 = 120;

/// Static specification for a decorated secondary tool window hosted by `tool_window.html`.
#[derive(Debug, Clone, Copy)]
pub struct ToolWindowSpec {
    pub id: &'static str,
    pub window_label: &'static str,
    pub title: &'static str,
    pub inner_width: f64,
    pub inner_height: f64,
    pub min_width: f64,
    pub min_height: f64,
    pub resizable: bool,
    pub decorations: bool,
    pub transparent: bool,
    pub always_on_top: bool,
}

/// Registered tool windows. Every `window_label` must also appear in `capabilities/default.json`.
pub const TOOL_WINDOWS: &[ToolWindowSpec] = &[
    ToolWindowSpec {
        id: "benchmark",
        window_label: "benchmark",
        title: "Word Gremlin — Runtime Benchmarks",
        inner_width: 780.0,
        inner_height: 620.0,
        min_width: 520.0,
        min_height: 420.0,
        resizable: true,
        decorations: false,
        transparent: false,
        always_on_top: false,
    },
    ToolWindowSpec {
        id: "proofread",
        window_label: "proofread",
        title: "Word Gremlin — Proofread Review",
        inner_width: 1120.0,
        inner_height: 700.0,
        min_width: 780.0,
        min_height: 520.0,
        resizable: true,
        decorations: false,
        transparent: false,
        always_on_top: false,
    },
];

/// Cardinal snap edge relative to an anchor window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapEdge {
    Top,
    Bottom,
    Left,
    Right,
}

/// Axis-aligned rectangle in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WinRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// Persistent directional bond between an anchor window and a docked child window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WinSnapBond {
    pub anchor_label: String,
    pub child_label: String,
    pub edge: SnapEdge,
    pub gap_px: i32,
}

#[derive(Default)]
struct WindowSnapState {
    last_rects: HashMap<String, WinRect>,
    last_snap_at: HashMap<String, Instant>,
    bonds: Vec<WinSnapBond>,
}

fn snap_state() -> &'static Mutex<WindowSnapState> {
    static STATE: OnceLock<Mutex<WindowSnapState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(WindowSnapState::default()))
}

fn in_cooldown(last_snap_at: &HashMap<String, Instant>, label: &str, now: Instant) -> bool {
    last_snap_at
        .get(label)
        .is_some_and(|t| now.duration_since(*t) < Duration::from_millis(SNAP_COOLDOWN_MS))
}

const fn try_axis(delta: i32, current: Option<i32>, threshold_px: i32) -> Option<i32> {
    let abs = delta.saturating_abs();
    if abs > threshold_px {
        return current;
    }
    match current {
        None => Some(delta),
        Some(prev) if abs < prev.saturating_abs() => Some(delta),
        Some(prev) => Some(prev),
    }
}

/// Evaluates X and Y edge snapping independently against `targets`.
#[must_use]
pub fn solve_os_snap(
    candidate: WinRect,
    targets: &[WinRect],
    threshold_px: i32,
) -> (i32, i32, bool, bool) {
    let mut best_dx: Option<i32> = None;
    let mut best_dy: Option<i32> = None;

    for t in targets {
        best_dx = try_axis(t.x - candidate.x, best_dx, threshold_px);
        best_dx = try_axis(t.x + t.w - candidate.x, best_dx, threshold_px);
        best_dx = try_axis(t.x - (candidate.x + candidate.w), best_dx, threshold_px);
        best_dx = try_axis(
            t.x + t.w - (candidate.x + candidate.w),
            best_dx,
            threshold_px,
        );

        best_dy = try_axis(t.y - candidate.y, best_dy, threshold_px);
        best_dy = try_axis(t.y + t.h - candidate.y, best_dy, threshold_px);
        best_dy = try_axis(t.y - (candidate.y + candidate.h), best_dy, threshold_px);
        best_dy = try_axis(
            t.y + t.h - (candidate.y + candidate.h),
            best_dy,
            threshold_px,
        );
    }

    (
        best_dx.map_or(candidate.x, |dx| candidate.x + dx),
        best_dy.map_or(candidate.y, |dy| candidate.y + dy),
        best_dx.is_some(),
        best_dy.is_some(),
    )
}

/// Detects whether `child` sits flush (within `threshold_px`) along any cardinal edge of `anchor`.
#[must_use]
pub fn detect_os_bond(
    anchor_label: &str,
    anchor: WinRect,
    child_label: &str,
    child: WinRect,
    threshold_px: i32,
) -> Option<WinSnapBond> {
    if anchor_label == child_label {
        return None;
    }
    let overlap_x = (anchor.x + anchor.w).min(child.x + child.w) - anchor.x.max(child.x);
    let overlap_y = (anchor.y + anchor.h).min(child.y + child.h) - anchor.y.max(child.y);

    let candidates = [
        (
            SnapEdge::Top,
            (child.y + child.h - anchor.y).saturating_abs(),
            overlap_x > 0,
        ),
        (
            SnapEdge::Bottom,
            (child.y - (anchor.y + anchor.h)).saturating_abs(),
            overlap_x > 0,
        ),
        (
            SnapEdge::Left,
            (child.x + child.w - anchor.x).saturating_abs(),
            overlap_y > 0,
        ),
        (
            SnapEdge::Right,
            (child.x - (anchor.x + anchor.w)).saturating_abs(),
            overlap_y > 0,
        ),
    ];

    let mut best: Option<(SnapEdge, i32)> = None;
    for (edge, dist, valid) in candidates {
        if !valid || dist > threshold_px {
            continue;
        }
        if best.is_none_or(|(_, prev)| dist < prev) {
            best = Some((edge, dist));
        }
    }

    best.map(|(edge, gap_px)| WinSnapBond {
        anchor_label: anchor_label.to_string(),
        child_label: child_label.to_string(),
        edge,
        gap_px,
    })
}

/// Returns `true` if adding `anchor_label -> child_label` would create a cycle in the bond DAG.
#[must_use]
pub fn would_create_cycle(bonds: &[WinSnapBond], anchor_label: &str, child_label: &str) -> bool {
    if anchor_label == child_label {
        return true;
    }
    let mut visited = HashSet::new();
    let mut stack = vec![child_label];
    while let Some(cur) = stack.pop() {
        if cur == anchor_label {
            return true;
        }
        if !visited.insert(cur) {
            continue;
        }
        for b in bonds {
            if b.anchor_label == cur {
                stack.push(b.child_label.as_str());
            }
        }
    }
    false
}

/// Recomputes a bonded child window's origin after its anchor moves or resizes.
#[must_use]
pub const fn resolve_os_bond(
    anchor: WinRect,
    child: WinRect,
    edge: SnapEdge,
    gap_px: i32,
) -> (i32, i32) {
    match edge {
        SnapEdge::Top => (child.x, anchor.y - child.h - gap_px),
        SnapEdge::Bottom => (child.x, anchor.y + anchor.h + gap_px),
        SnapEdge::Left => (anchor.x - child.w - gap_px, child.y),
        SnapEdge::Right => (anchor.x + anchor.w + gap_px, child.y),
    }
}

/// Returns all peer window labels connected to `root_label` (excluding `root_label` itself).
#[must_use]
pub fn cluster_peers(bonds: &[WinSnapBond], root_label: &str) -> Vec<String> {
    let mut visited = HashSet::new();
    visited.insert(root_label.to_string());
    let mut queue = VecDeque::new();
    queue.push_back(root_label.to_string());
    let mut peers = Vec::new();

    while let Some(cur) = queue.pop_front() {
        for b in bonds {
            let next = if b.anchor_label == cur {
                Some(&b.child_label)
            } else if b.child_label == cur {
                Some(&b.anchor_label)
            } else {
                None
            };
            let Some(peer) = next else {
                continue;
            };
            if visited.insert(peer.clone()) {
                peers.push(peer.clone());
                queue.push_back(peer.clone());
            }
        }
    }
    peers
}

fn read_window_rect(app: &AppHandle, label: &str) -> Option<(WinRect, f64)> {
    let win = app.get_webview_window(label)?;
    let pos = win.outer_position().ok()?;
    let size = win.outer_size().ok()?;
    let scale = win.scale_factor().unwrap_or(1.0);
    let w = i32::try_from(size.width).unwrap_or(i32::MAX);
    let h = i32::try_from(size.height).unwrap_or(i32::MAX);
    Some((
        WinRect {
            x: pos.x,
            y: pos.y,
            w,
            h,
        },
        scale,
    ))
}

fn handle_window_moved(app: &AppHandle, label: &str, new_x: i32, new_y: i32) {
    let Some((cur_rect, scale)) = read_window_rect(app, label) else {
        return;
    };
    let updated = WinRect {
        x: new_x,
        y: new_y,
        w: cur_rect.w,
        h: cur_rect.h,
    };
    let threshold = (f64::from(SNAP_THRESHOLD_PX) * scale).round() as i32;
    let now = Instant::now();

    let mut moves: Vec<(String, i32, i32)> = Vec::new();
    {
        let Ok(mut st) = snap_state().lock() else {
            return;
        };
        if in_cooldown(&st.last_snap_at, label, now) {
            st.last_rects.insert(label.to_string(), updated);
            return;
        }
        let prev_rect = st.last_rects.insert(label.to_string(), updated);

        // If bonded to a cluster, translate peers rigidly by (dx, dy).
        if let Some(prev) = prev_rect {
            let (dx, dy) = (updated.x - prev.x, updated.y - prev.y);
            let peers = if dx != 0 || dy != 0 {
                cluster_peers(&st.bonds, label)
            } else {
                Vec::new()
            };
            if !peers.is_empty() {
                translate_cluster_peers(&mut st, &peers, (dx, dy), now, &mut moves);
                // Release lock before calling OS set_position.
                drop(st);
                apply_window_moves(app, moves);
                return;
            }
        }

        // Otherwise check magnetic snapping against other open tool windows.
        let targets: Vec<(String, WinRect)> = st
            .last_rects
            .iter()
            .filter(|(k, _)| k.as_str() != label)
            .map(|(k, v)| (k.clone(), *v))
            .collect();
        let target_rects: Vec<WinRect> = targets.iter().map(|(_, r)| *r).collect();
        let (sx, sy, snapped_x, snapped_y) = solve_os_snap(updated, &target_rects, threshold);
        if snapped_x || snapped_y {
            let snapped_rect = WinRect {
                x: sx,
                y: sy,
                ..updated
            };
            st.last_rects.insert(label.to_string(), snapped_rect);
            st.last_snap_at.insert(label.to_string(), now);
            st.bonds.retain(|b| b.child_label != label);
            attach_first_valid_bond(&mut st, &targets, label, snapped_rect, threshold);
            moves.push((label.to_string(), sx, sy));
        }
    }

    for (target_label, px, py) in moves {
        if let Some(win) = app.get_webview_window(&target_label) {
            let _ = win.set_position(Position::Physical(PhysicalPosition::new(px, py)));
        }
    }
}

fn handle_window_resized(app: &AppHandle, label: &str) {
    let Some((updated, _)) = read_window_rect(app, label) else {
        return;
    };
    let now = Instant::now();
    let mut moves: Vec<(String, i32, i32)> = Vec::new();
    {
        let Ok(mut st) = snap_state().lock() else {
            return;
        };
        st.last_rects.insert(label.to_string(), updated);

        let mut visited = HashSet::new();
        visited.insert(label.to_string());
        let mut queue = VecDeque::new();
        queue.push_back(label.to_string());

        while let Some(anchor_label) = queue.pop_front() {
            let Some(anchor_rect) = st.last_rects.get(&anchor_label).copied() else {
                continue;
            };
            let outgoing: Vec<WinSnapBond> = st
                .bonds
                .iter()
                .filter(|b| b.anchor_label == anchor_label)
                .cloned()
                .collect();
            propagate_outgoing_bonds(
                &mut st,
                anchor_rect,
                outgoing,
                now,
                &mut visited,
                &mut queue,
                &mut moves,
            );
        }
    }

    for (peer_label, px, py) in moves {
        if let Some(win) = app.get_webview_window(&peer_label) {
            let _ = win.set_position(Position::Physical(PhysicalPosition::new(px, py)));
        }
    }
}

fn apply_window_moves(app: &AppHandle, moves: Vec<(String, i32, i32)>) {
    for (peer_label, px, py) in moves {
        if let Some(win) = app.get_webview_window(&peer_label) {
            let _ = win.set_position(Position::Physical(PhysicalPosition::new(px, py)));
        }
    }
}

fn translate_cluster_peers(
    st: &mut WindowSnapState,
    peers: &[String],
    (dx, dy): (i32, i32),
    now: Instant,
    moves: &mut Vec<(String, i32, i32)>,
) {
    for peer in peers {
        if let Some(peer_rect) = st.last_rects.get_mut(peer) {
            peer_rect.x += dx;
            peer_rect.y += dy;
            let (px, py) = (peer_rect.x, peer_rect.y);
            st.last_snap_at.insert(peer.clone(), now);
            moves.push((peer.clone(), px, py));
        }
    }
}

fn attach_first_valid_bond(
    st: &mut WindowSnapState,
    targets: &[(String, WinRect)],
    label: &str,
    snapped_rect: WinRect,
    threshold: i32,
) {
    for (anchor_label, anchor_rect) in targets {
        let Some(bond) = detect_os_bond(anchor_label, *anchor_rect, label, snapped_rect, threshold)
        else {
            continue;
        };
        if !would_create_cycle(&st.bonds, &bond.anchor_label, &bond.child_label) {
            st.bonds.push(bond);
            break;
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "BFS propagation helper updates visited set, queue, and pending OS moves in place"
)]
fn propagate_outgoing_bonds(
    st: &mut WindowSnapState,
    anchor_rect: WinRect,
    outgoing: Vec<WinSnapBond>,
    now: Instant,
    visited: &mut HashSet<String>,
    queue: &mut VecDeque<String>,
    moves: &mut Vec<(String, i32, i32)>,
) {
    for bond in outgoing {
        let Some(child_rect) = st.last_rects.get(&bond.child_label).copied() else {
            continue;
        };
        let (nx, ny) = resolve_os_bond(anchor_rect, child_rect, bond.edge, bond.gap_px);
        if nx != child_rect.x || ny != child_rect.y {
            st.last_rects.insert(
                bond.child_label.clone(),
                WinRect {
                    x: nx,
                    y: ny,
                    ..child_rect
                },
            );
            st.last_snap_at.insert(bond.child_label.clone(), now);
            moves.push((bond.child_label.clone(), nx, ny));
        }
        if visited.insert(bond.child_label.clone()) {
            queue.push_back(bond.child_label);
        }
    }
}

fn handle_window_destroyed(label: &str) {
    if let Ok(mut st) = snap_state().lock() {
        st.last_rects.remove(label);
        st.last_snap_at.remove(label);
        st.bonds
            .retain(|b| b.anchor_label != label && b.child_label != label);
    }
}

/// Validates `id` and resolves its matching `ToolWindowSpec`.
pub fn find_tool_window_spec(id: &str) -> Result<&'static ToolWindowSpec, String> {
    if id.is_empty()
        || id.len() > MAX_TOOL_WINDOW_ID_LEN
        || !id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(format!("Invalid tool window id: '{id}'"));
    }
    TOOL_WINDOWS
        .iter()
        .find(|spec| spec.id == id)
        .ok_or_else(|| format!("Unknown tool window id: '{id}'"))
}

/// Breaks all active snap bonds connected to `label` so it can move independently.
#[tauri::command]
pub fn detach_tool_window_bonds(label: String) -> Result<(), String> {
    let mut st = snap_state()
        .lock()
        .map_err(|_| "Window snap state lock poisoned".to_string())?;
    st.bonds
        .retain(|b| b.anchor_label != label && b.child_label != label);
    Ok(())
}

/// Opens a registered tool window, or focuses and unminimizes it if already open.
///
/// Must be called off the Windows `WebView2` UI thread (e.g. from an `async` Tauri
/// command or background task) to avoid `WebView2` creation deadlocks.
pub fn open_tool_window_sync(app: &AppHandle, id: &str) -> Result<(), String> {
    let spec = find_tool_window_spec(id)?;

    if let Some(existing) = app.get_webview_window(spec.window_label) {
        let _ = existing.show();
        let _ = existing.unminimize();
        existing.set_focus().map_err(|e| e.to_string())?;
        return Ok(());
    }

    let init_script = format!(
        "window.__WG_WIDGET_ID__ = {};",
        serde_json::to_string(spec.id).map_err(|e| e.to_string())?
    );
    let mut builder = WebviewWindowBuilder::new(
        app,
        spec.window_label,
        WebviewUrl::App("tool_window.html".into()),
    )
    .title(spec.title)
    .inner_size(spec.inner_width, spec.inner_height)
    .min_inner_size(spec.min_width, spec.min_height)
    .resizable(spec.resizable)
    .decorations(spec.decorations)
    .transparent(spec.transparent)
    .always_on_top(spec.always_on_top)
    .initialization_script(&init_script);
    if !spec.transparent {
        builder = builder.background_color(tauri::window::Color(22, 20, 31, 255));
    }
    let win = builder
        .build()
        .map_err(|e| format!("Failed to open tool window '{}': {e}", spec.id))?;

    #[cfg(target_os = "windows")]
    if !spec.decorations
        && !spec.transparent
        && let Ok(hwnd) = win.hwnd()
    {
        apply_rounded_corners(hwnd.0 as isize);
    }

    let app_handle = app.clone();
    let label = spec.window_label.to_string();
    if let Some((rect, _)) = read_window_rect(app, &label)
        && let Ok(mut st) = snap_state().lock()
    {
        st.last_rects.insert(label.clone(), rect);
    }
    win.on_window_event(move |event| {
        #[expect(
            clippy::wildcard_enum_match_arm,
            reason = "Only window movement, resize, and destruction affect snap tracking"
        )]
        match event {
            WindowEvent::Moved(pos) => handle_window_moved(&app_handle, &label, pos.x, pos.y),
            WindowEvent::Resized(_) => handle_window_resized(&app_handle, &label),
            WindowEvent::Destroyed => handle_window_destroyed(&label),
            _ => {}
        }
    });

    Ok(())
}

/// Opens a registered tool window, or focuses and unminimizes it if already open.
#[tauri::command]
pub async fn open_tool_window(app: AppHandle, id: String) -> Result<(), String> {
    open_tool_window_sync(&app, &id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_registered_benchmark_window() {
        let spec = find_tool_window_spec("benchmark").expect("benchmark spec should exist");
        assert_eq!(spec.window_label, "benchmark");
        assert!(spec.inner_width >= spec.min_width);
        assert!(spec.inner_height >= spec.min_height);
    }

    #[test]
    fn rejects_invalid_or_unknown_ids() {
        assert!(find_tool_window_spec("").is_err());
        assert!(find_tool_window_spec("Benchmark").is_err());
        assert!(find_tool_window_spec("../escape").is_err());
        assert!(find_tool_window_spec("nonexistent").is_err());
    }

    #[test]
    fn snaps_within_threshold_and_ignores_outside() {
        let anchor = WinRect {
            x: 100,
            y: 200,
            w: 300,
            h: 200,
        };
        let close = WinRect {
            x: 408,
            y: 205,
            w: 200,
            h: 150,
        };
        let (sx, sy, fx, fy) = solve_os_snap(close, &[anchor], SNAP_THRESHOLD_PX);
        assert!(fx && fy);
        assert_eq!((sx, sy), (400, 200));

        let far = WinRect {
            x: 430,
            y: 230,
            w: 200,
            h: 150,
        };
        let (sx2, sy2, fx2, fy2) = solve_os_snap(far, &[anchor], SNAP_THRESHOLD_PX);
        assert!(!fx2 && !fy2);
        assert_eq!((sx2, sy2), (430, 230));
    }

    #[test]
    fn top_bond_tracks_upward_expansion_and_prevents_cycles() {
        let base_expanded = WinRect {
            x: 100,
            y: 150,
            w: 300,
            h: 250,
        };
        let top_child = WinRect {
            x: 100,
            y: 100,
            w: 200,
            h: 100,
        };
        assert_eq!(
            resolve_os_bond(base_expanded, top_child, SnapEdge::Top, 0),
            (100, 50)
        );

        let bonds = vec![
            WinSnapBond {
                anchor_label: "a".into(),
                child_label: "b".into(),
                edge: SnapEdge::Top,
                gap_px: 0,
            },
            WinSnapBond {
                anchor_label: "b".into(),
                child_label: "c".into(),
                edge: SnapEdge::Right,
                gap_px: 0,
            },
        ];
        assert!(would_create_cycle(&bonds, "c", "a"));
        assert!(!would_create_cycle(&bonds, "a", "d"));
        let mut peers = cluster_peers(&bonds, "c");
        peers.sort();
        assert_eq!(peers, vec!["a".to_string(), "b".to_string()]);
    }
}
