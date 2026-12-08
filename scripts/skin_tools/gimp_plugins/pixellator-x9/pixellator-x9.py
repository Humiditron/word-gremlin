#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""GIMP 3 Plug-in: Configurable Grid Pixelation & Palette Quantization."""

import json
import os
import re
import sys

import gi

gi.require_version("Gimp", "3.0")
from gi.repository import Gimp

gi.require_version("Gegl", "0.4")
from gi.repository import Gegl, Gio, GLib, GObject

PLUG_IN_PROC = "plug-in-pixellator-x9"
PLUG_IN_BINARY = "pixellator-x9"
DEFAULT_PALETTE_DIR = r"C:\Users\Matt\Documents\GitHub\word-gremlin\work\palettes"
DEFAULT_EXPORT_DIR = r"C:\Users\Matt\Documents\GitHub\word-gremlin\work\exports"

ALGORITHMS = ("nearest", "cubic", "average", "dominant")
ALPHA_MODES = ("hard", "preserve")
OUTPUT_MODES = ("new_layer", "replace_layer", "new_image_1px")

HEX_RE = re.compile(r"^#?([0-9a-fA-F]{6})$")


# ─── Pure-Python Color, Palette & Grid Engine ─────────────────────────────────


def parse_hex_color(value):
    """Parse '#RRGGBB' or 'RRGGBB' into (r, g, b) ints, or raise ValueError."""
    if not isinstance(value, str):
        raise ValueError(f"Expected hex string, got {type(value).__name__}")
    m = HEX_RE.match(value.strip())
    if not m:
        raise ValueError(f"Invalid hex color '{value}' (expected #RRGGBB)")
    h = m.group(1)
    return (int(h[0:2], 16), int(h[2:4], 16), int(h[4:6], 16))


def format_hex_color(rgb):
    r, g, b = rgb
    return f"#{max(0, min(255, int(r))):02X}{max(0, min(255, int(g))):02X}{max(0, min(255, int(b))):02X}"


def redmean_dist_sq(c1, c2):
    """Perceptual Redmean squared RGB distance (fast, accurate for sprites)."""
    r1, g1, b1 = c1
    r2, g2, b2 = c2
    rm = (r1 + r2) * 0.5
    dr = r1 - r2
    dg = g1 - g2
    db = b1 - b2
    return (2.0 + rm / 256.0) * dr * dr + 4.0 * dg * dg + (2.0 + (255.0 - rm) / 256.0) * db * db


def nearest_palette_color(rgb, palette, cache=None):
    """Return closest (r, g, b) in palette using perceptual Redmean distance."""
    if not palette:
        return rgb
    if cache is not None and rgb in cache:
        return cache[rgb]

    best = palette[0]
    best_d = redmean_dist_sq(rgb, best)
    for cand in palette[1:]:
        d = redmean_dist_sq(rgb, cand)
        if d < best_d:
            best_d = d
            best = cand

    if cache is not None:
        cache[rgb] = best
    return best


def compute_grid_spans(total_len, cell_size, offset):
    """Compute clipped (start, end, center) spans covering [0, total_len) with offset."""
    if total_len <= 0:
        return []
    cell_size = max(1, int(cell_size))
    start_origin = (int(offset) % cell_size) - cell_size
    spans = []
    pos = start_origin
    while pos < total_len:
        x0 = max(0, pos)
        x1 = min(total_len, pos + cell_size)
        if x1 > x0:
            cx = min(total_len - 1, max(0, pos + cell_size // 2))
            spans.append((x0, x1, cx))
        pos += cell_size
    return spans


def _cubic_weights(t):
    """Catmull-Rom cubic interpolation weights for t in [0, 1]."""
    t2 = t * t
    t3 = t2 * t
    return (
        -0.5 * t3 + t2 - 0.5 * t,
        1.5 * t3 - 2.5 * t2 + 1.0,
        -1.5 * t3 + 2.0 * t2 + 0.5 * t,
        0.5 * t3 - 0.5 * t2,
    )


def _sample_cell_nearest(buf, w, h, x0, x1, y0, y1, cx, cy):
    idx = (cy * w + cx) * 4
    return (buf[idx], buf[idx + 1], buf[idx + 2], buf[idx + 3])


def _sample_cell_average(buf, w, h, x0, x1, y0, y1, alpha_threshold):
    cw = x1 - x0
    ch = y1 - y0
    sx = max(1, cw // 8)
    sy = max(1, ch // 8)

    r_acc = g_acc = b_acc = a_acc = 0.0
    w_acc = 0.0
    total_samples = 0

    for y in range(y0, y1, sy):
        row_base = y * w * 4
        for x in range(x0, x1, sx):
            idx = row_base + x * 4
            a = buf[idx + 3]
            a_acc += a
            total_samples += 1
            if a >= alpha_threshold:
                wt = float(a)
                r_acc += buf[idx] * wt
                g_acc += buf[idx + 1] * wt
                b_acc += buf[idx + 2] * wt
                w_acc += wt

    if total_samples == 0 or w_acc <= 0.0:
        avg_a = int(round(a_acc / total_samples)) if total_samples else 0
        return (0, 0, 0, avg_a)

    return (
        int(round(r_acc / w_acc)),
        int(round(g_acc / w_acc)),
        int(round(b_acc / w_acc)),
        int(round(a_acc / total_samples)),
    )


def _sample_cell_dominant(buf, w, h, x0, x1, y0, y1, alpha_threshold):
    cw = x1 - x0
    ch = y1 - y0
    sx = max(1, cw // 8)
    sy = max(1, ch // 8)

    counts = {}
    a_acc = 0
    total_samples = 0
    for y in range(y0, y1, sy):
        row_base = y * w * 4
        for x in range(x0, x1, sx):
            idx = row_base + x * 4
            a = buf[idx + 3]
            a_acc += a
            total_samples += 1
            if a >= alpha_threshold:
                rgb = (buf[idx], buf[idx + 1], buf[idx + 2])
                counts[rgb] = counts.get(rgb, 0) + 1

    if not counts:
        avg_a = int(round(a_acc / total_samples)) if total_samples else 0
        return (0, 0, 0, avg_a)

    dom_rgb = max(counts.items(), key=lambda kv: kv[1])[0]
    return (dom_rgb[0], dom_rgb[1], dom_rgb[2], int(round(a_acc / total_samples)))


def _sample_cell_cubic(buf, w, h, x0, x1, y0, y1, alpha_threshold):
    """Alpha-weighted Catmull-Rom bicubic sample around the cell center."""
    fx = (x0 + x1 - 1) * 0.5
    fy = (y0 + y1 - 1) * 0.5
    ix = int(fx)
    iy = int(fy)
    wx = _cubic_weights(fx - ix)
    wy = _cubic_weights(fy - iy)

    r_acc = g_acc = b_acc = a_acc = 0.0
    rgb_wt_acc = 0.0
    a_wt_acc = 0.0

    for j in range(4):
        sy = min(h - 1, max(0, iy - 1 + j))
        wy_j = wy[j]
        row_base = sy * w * 4
        for i in range(4):
            sx = min(w - 1, max(0, ix - 1 + i))
            wt = wy_j * wx[i]
            idx = row_base + sx * 4
            a = buf[idx + 3]
            a_acc += a * wt
            a_wt_acc += wt
            if a >= alpha_threshold:
                c_wt = wt * (a / 255.0)
                r_acc += buf[idx] * c_wt
                g_acc += buf[idx + 1] * c_wt
                b_acc += buf[idx + 2] * c_wt
                rgb_wt_acc += c_wt

    out_a = max(0, min(255, int(round(a_acc / a_wt_acc)))) if a_wt_acc else 0
    if rgb_wt_acc <= 1e-6:
        idx = (min(h - 1, max(0, iy)) * w + min(w - 1, max(0, ix))) * 4
        return (buf[idx], buf[idx + 1], buf[idx + 2], out_a)

    return (
        max(0, min(255, int(round(r_acc / rgb_wt_acc)))),
        max(0, min(255, int(round(g_acc / rgb_wt_acc)))),
        max(0, min(255, int(round(b_acc / rgb_wt_acc)))),
        out_a,
    )


def sample_cell(buf, w, h, x0, x1, y0, y1, cx, cy, algorithm, alpha_threshold):
    if algorithm == "nearest":
        return _sample_cell_nearest(buf, w, h, x0, x1, y0, y1, cx, cy)
    if algorithm == "cubic":
        return _sample_cell_cubic(buf, w, h, x0, x1, y0, y1, alpha_threshold)
    if algorithm == "average":
        return _sample_cell_average(buf, w, h, x0, x1, y0, y1, alpha_threshold)
    if algorithm == "dominant":
        return _sample_cell_dominant(buf, w, h, x0, x1, y0, y1, alpha_threshold)
    raise ValueError(f"Unknown sampling algorithm: {algorithm}")


def auto_generate_palette(
    rgba_bytes,
    w,
    h,
    cell_w=8,
    cell_h=8,
    offset_x=0,
    offset_y=0,
    alpha_threshold=32,
    palette_size=16,
):
    """Auto-generate a representative palette via Median-Cut + Redmean refinement."""
    palette_size = max(2, min(255, int(palette_size)))
    buf = memoryview(rgba_bytes)
    x_spans = compute_grid_spans(w, cell_w, offset_x)
    y_spans = compute_grid_spans(h, cell_h, offset_y)

    samples = []
    for _, _, cy in y_spans:
        row_base = cy * w * 4
        for _, _, cx in x_spans:
            idx = row_base + cx * 4
            if buf[idx + 3] >= alpha_threshold:
                samples.append((buf[idx], buf[idx + 1], buf[idx + 2]))

    if not samples:
        return [(0, 0, 0), (255, 255, 255)][:palette_size]

    unique = list(dict.fromkeys(samples))
    if len(unique) <= palette_size:
        return unique

    # Median-cut splitting
    buckets = [samples]
    while len(buckets) < palette_size:
        best_idx = -1
        best_range = -1
        best_ch = 0
        for i, b in enumerate(buckets):
            if len(b) < 2:
                continue
            for ch in (0, 1, 2):
                vals = [c[ch] for c in b]
                span = max(vals) - min(vals)
                if span > best_range:
                    best_range = span
                    best_idx = i
                    best_ch = ch
        if best_idx < 0 or best_range == 0:
            break
        b = buckets.pop(best_idx)
        b.sort(key=lambda c: c[best_ch])
        mid = len(b) // 2
        buckets.append(b[:mid])
        buckets.append(b[mid:])

    centroids = []
    for b in buckets:
        n = len(b)
        centroids.append(
            (
                int(round(sum(c[0] for c in b) / n)),
                int(round(sum(c[1] for c in b) / n)),
                int(round(sum(c[2] for c in b) / n)),
            )
        )

    # 3 quick Redmean k-means refinement passes on unique colors
    for _ in range(3):
        clusters = [[] for _ in range(len(centroids))]
        for c in unique:
            best_k = 0
            best_d = redmean_dist_sq(c, centroids[0])
            for k in range(1, len(centroids)):
                d = redmean_dist_sq(c, centroids[k])
                if d < best_d:
                    best_d = d
                    best_k = k
            clusters[best_k].append(c)
        new_centroids = []
        for k, cl in enumerate(clusters):
            if not cl:
                new_centroids.append(centroids[k])
            else:
                n = len(cl)
                new_centroids.append(
                    (
                        int(round(sum(c[0] for c in cl) / n)),
                        int(round(sum(c[1] for c in cl) / n)),
                        int(round(sum(c[2] for c in cl) / n)),
                    )
                )
        centroids = new_centroids

    # Deduplicate while preserving order
    return list(dict.fromkeys(centroids))


def pixelate_and_quantize(
    rgba_bytes,
    w,
    h,
    cell_w=8,
    cell_h=8,
    offset_x=0,
    offset_y=0,
    algorithm="nearest",
    alpha_mode="hard",
    alpha_threshold=32,
    palette=None,
    downscale_1px=False,
):
    """Pixelate RGBA buffer on offset grid and quantize opaque cells to palette."""
    buf = memoryview(rgba_bytes)
    x_spans = compute_grid_spans(w, cell_w, offset_x)
    y_spans = compute_grid_spans(h, cell_h, offset_y)
    cols = len(x_spans)
    rows = len(y_spans)

    cache = {}
    if downscale_1px:
        out = bytearray(cols * rows * 4)
        p = 0
        for y0, y1, cy in y_spans:
            for x0, x1, cx in x_spans:
                r, g, b, a = sample_cell(
                    buf, w, h, x0, x1, y0, y1, cx, cy, algorithm, alpha_threshold
                )
                if a < alpha_threshold:
                    out[p : p + 4] = b"\x00\x00\x00\x00"
                else:
                    out_a = 255 if alpha_mode == "hard" else a
                    if palette:
                        r, g, b = nearest_palette_color((r, g, b), palette, cache)
                    out[p] = r
                    out[p + 1] = g
                    out[p + 2] = b
                    out[p + 3] = out_a
                p += 4
        return bytes(out), cols, rows

    out = bytearray(w * h * 4)
    row_stride = w * 4
    for y0, y1, cy in y_spans:
        row_bytes = bytearray(row_stride)
        for x0, x1, cx in x_spans:
            r, g, b, a = sample_cell(
                buf, w, h, x0, x1, y0, y1, cx, cy, algorithm, alpha_threshold
            )
            if a < alpha_threshold:
                px = b"\x00\x00\x00\x00"
            else:
                out_a = 255 if alpha_mode == "hard" else a
                if palette:
                    r, g, b = nearest_palette_color((r, g, b), palette, cache)
                px = bytes((r, g, b, out_a))
            row_bytes[x0 * 4 : x1 * 4] = px * (x1 - x0)

        row_immutable = bytes(row_bytes)
        for y in range(y0, y1):
            out[y * row_stride : (y + 1) * row_stride] = row_immutable

    return bytes(out), w, h


def load_palette_file(path):
    """Load palette from .json or .gpl file into list of (r, g, b) tuples."""
    ext = os.path.splitext(path)[1].lower()
    with open(path, "r", encoding="utf-8") as fh:
        content = fh.read()

    if ext == ".json":
        data = json.loads(content)
        raw_colors = data["colors"] if isinstance(data, dict) else data
        return [parse_hex_color(c) for c in raw_colors]

    if ext == ".gpl":
        colors = []
        for line in content.splitlines():
            s = line.strip()
            if not s or s.startswith("#") or s.startswith("GIMP") or s.startswith("Name:") or s.startswith("Columns:"):
                continue
            parts = s.split()
            if len(parts) >= 3 and parts[0].isdigit() and parts[1].isdigit() and parts[2].isdigit():
                r, g, b = int(parts[0]), int(parts[1]), int(parts[2])
                colors.append((max(0, min(255, r)), max(0, min(255, g)), max(0, min(255, b))))
        if not colors:
            raise ValueError(f"No RGB entries found in GPL palette: {path}")
        return colors

    raise ValueError(f"Unsupported palette extension '{ext}' (use .json or .gpl)")


def save_palette_file(path, colors, name="Word Gremlin Palette"):
    """Save list of (r, g, b) tuples to .json or .gpl file."""
    parent = os.path.dirname(os.path.abspath(path))
    if parent:
        os.makedirs(parent, exist_ok=True)
    ext = os.path.splitext(path)[1].lower()
    if ext == ".gpl":
        lines = ["GIMP Palette", f"Name: {name}", "Columns: 8", "#"]
        for r, g, b in colors:
            lines.append(f"{r:3d} {g:3d} {b:3d}\t{format_hex_color((r, g, b))}")
        with open(path, "w", encoding="utf-8") as fh:
            fh.write("\n".join(lines) + "\n")
        return

    payload = {"name": name, "colors": [format_hex_color(c) for c in colors]}
    with open(path, "w", encoding="utf-8") as fh:
        json.dump(payload, fh, indent=2)


# ─── GIMP Layer & Export Helpers ──────────────────────────────────────────────


def _buffer_to_bytes(raw):
    if hasattr(raw, "get_data"):
        data = raw.get_data()
        return bytes(data) if data is not None else b""
    return bytes(raw) if raw is not None else b""


def _export_png_lossless(image, out_path):
    gfile = Gio.File.new_for_path(out_path)
    proc = Gimp.get_pdb().lookup_procedure("file-png-export")
    if proc is None:
        raise RuntimeError("Could not locate 'file-png-export' in GIMP PDB.")

    cfg = proc.create_config()
    for prop_name, val in (
        ("run-mode", Gimp.RunMode.NONINTERACTIVE),
        ("image", image),
        ("file", gfile),
        ("interlaced", False),
        ("compression", 9),
        ("bkgd", False),
        ("offs", False),
        ("phys", False),
        ("time", False),
        ("save-transparent", True),
        ("optimize-palette", False),
    ):
        try:
            cfg.set_property(prop_name, val)
        except Exception:
            pass
    res = proc.run(cfg)
    if res.index(0) != Gimp.PDBStatusType.SUCCESS:
        raise RuntimeError(f"file-png-export failed for {out_path}")


def _write_rgba_to_layer(layer, rgba_bytes, w, h):
    if not layer.has_alpha():
        layer.add_alpha()
    buf = layer.get_buffer()
    rect = Gegl.Rectangle.new(0, 0, w, h)
    buf.set(rect, "R'G'B'A u8", rgba_bytes)
    layer.update(0, 0, w, h)


def _create_temp_export_image(rgba_bytes, w, h, name):
    img = Gimp.Image.new(w, h, Gimp.ImageBaseType.RGB)
    lyr = Gimp.Layer.new(
        img, name, w, h, Gimp.ImageType.RGBA_IMAGE, 100.0, Gimp.LayerMode.NORMAL
    )
    img.insert_layer(lyr, None, 0)
    _write_rgba_to_layer(lyr, rgba_bytes, w, h)
    return img


# ─── Interactive GTK3 Dialog ──────────────────────────────────────────────────


def _build_checker_preview_pixbuf(rgba_bytes, w, h, max_w=260, max_h=340, draw_grid=False, cell_w=8, cell_h=8, offset_x=0, offset_y=0):
    gi.require_version("GdkPixbuf", "2.0")
    from gi.repository import GdkPixbuf

    scale = min(max_w / max(1, w), max_h / max(1, h), 1.0)
    pw = max(1, int(round(w * scale)))
    ph = max(1, int(round(h * scale)))

    src = memoryview(rgba_bytes)
    out = bytearray(pw * ph * 4)
    for py in range(ph):
        sy = min(h - 1, int(py / scale))
        row_base = sy * w * 4
        chk_y = (py // 8) & 1
        for px in range(pw):
            sx = min(w - 1, int(px / scale))
            si = row_base + sx * 4
            r, g, b, a = src[si], src[si + 1], src[si + 2], src[si + 3]
            if a < 255:
                bg = 180 if (((px // 8) & 1) ^ chk_y) else 130
                alpha_f = a / 255.0
                r = int(r * alpha_f + bg * (1.0 - alpha_f))
                g = int(g * alpha_f + bg * (1.0 - alpha_f))
                b = int(b * alpha_f + bg * (1.0 - alpha_f))
            if draw_grid and cell_w > 1 and cell_h > 1:
                gx = (sx - offset_x) % cell_w
                gy = (sy - offset_y) % cell_h
                if gx == 0 or gy == 0:
                    r = min(255, r // 2 + 128)
                    g = g // 2
                    b = min(255, b // 2 + 128)
            di = (py * pw + px) * 4
            out[di] = r
            out[di + 1] = g
            out[di + 2] = b
            out[di + 3] = 255

    return GdkPixbuf.Pixbuf.new_from_bytes(
        GLib.Bytes.new(bytes(out)),
        GdkPixbuf.Colorspace.RGB,
        True,
        8,
        pw,
        ph,
        pw * 4,
    )


def _run_interactive_dialog(src_bytes, src_w, src_h, default_export_name):
    gi.require_version("Gtk", "3.0")
    gi.require_version("Gdk", "3.0")
    gi.require_version("GimpUi", "3.0")
    from gi.repository import Gdk, GimpUi, Gtk

    GimpUi.init(PLUG_IN_BINARY)

    dialog = Gtk.Dialog(
        title="Pixellator-X9",
        flags=Gtk.DialogFlags.MODAL,
    )
    GimpUi.window_set_transient(dialog)
    dialog.add_button("_Cancel", Gtk.ResponseType.CANCEL)
    dialog.add_button("_Apply", Gtk.ResponseType.OK)
    dialog.set_default_size(940, 600)

    root_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=12)
    root_box.set_border_width(12)
    dialog.get_content_area().pack_start(root_box, True, True, 0)

    # ── Left Column: Grid, Sampling, Output ───────────────────────────────────
    left_col = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
    left_col.set_size_request(280, -1)
    root_box.pack_start(left_col, False, False, 0)

    grid_frame = Gtk.Frame(label="Grid & Offset")
    grid_tbl = Gtk.Grid(column_spacing=8, row_spacing=6)
    grid_tbl.set_border_width(8)
    grid_frame.add(grid_tbl)
    left_col.pack_start(grid_frame, False, False, 0)

    spin_cw = Gtk.SpinButton.new_with_range(1, 256, 1)
    spin_cw.set_value(12)
    spin_ch = Gtk.SpinButton.new_with_range(1, 256, 1)
    spin_ch.set_value(12)
    chk_square = Gtk.CheckButton(label="Lock Square")
    chk_square.set_active(True)
    spin_ox = Gtk.SpinButton.new_with_range(-256, 256, 1)
    spin_ox.set_value(0)
    spin_oy = Gtk.SpinButton.new_with_range(-256, 256, 1)
    spin_oy.set_value(0)

    def _on_cw_changed(_w):
        if chk_square.get_active():
            spin_ch.set_value(spin_cw.get_value())

    spin_cw.connect("value-changed", _on_cw_changed)

    grid_tbl.attach(Gtk.Label(label="Cell Width:", xalign=0), 0, 0, 1, 1)
    grid_tbl.attach(spin_cw, 1, 0, 1, 1)
    grid_tbl.attach(Gtk.Label(label="Cell Height:", xalign=0), 0, 1, 1, 1)
    grid_tbl.attach(spin_ch, 1, 1, 1, 1)
    grid_tbl.attach(chk_square, 0, 2, 2, 1)
    grid_tbl.attach(Gtk.Label(label="Offset X:", xalign=0), 0, 3, 1, 1)
    grid_tbl.attach(spin_ox, 1, 3, 1, 1)
    grid_tbl.attach(Gtk.Label(label="Offset Y:", xalign=0), 0, 4, 1, 1)
    grid_tbl.attach(spin_oy, 1, 4, 1, 1)

    samp_frame = Gtk.Frame(label="Sampling & Alpha")
    samp_tbl = Gtk.Grid(column_spacing=8, row_spacing=6)
    samp_tbl.set_border_width(8)
    samp_frame.add(samp_tbl)
    left_col.pack_start(samp_frame, False, False, 0)

    cmb_algo = Gtk.ComboBoxText()
    for a_id, a_lbl in (
        ("nearest", "Nearest (Cell Center)"),
        ("cubic", "Cubic (Catmull-Rom)"),
        ("average", "Average (Box Mean)"),
        ("dominant", "Dominant Color"),
    ):
        cmb_algo.append(a_id, a_lbl)
    cmb_algo.set_active_id("cubic")

    cmb_alpha = Gtk.ComboBoxText()
    cmb_alpha.append("hard", "Hard Snap (0 / 255)")
    cmb_alpha.append("preserve", "Preserve Alpha")
    cmb_alpha.set_active_id("hard")

    spin_ath = Gtk.SpinButton.new_with_range(1, 255, 1)
    spin_ath.set_value(64)

    samp_tbl.attach(Gtk.Label(label="Algorithm:", xalign=0), 0, 0, 1, 1)
    samp_tbl.attach(cmb_algo, 1, 0, 1, 1)
    samp_tbl.attach(Gtk.Label(label="Alpha Mode:", xalign=0), 0, 1, 1, 1)
    samp_tbl.attach(cmb_alpha, 1, 1, 1, 1)
    samp_tbl.attach(Gtk.Label(label="Alpha Thresh:", xalign=0), 0, 2, 1, 1)
    samp_tbl.attach(spin_ath, 1, 2, 1, 1)

    out_frame = Gtk.Frame(label="Output & Export")
    out_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6)
    out_box.set_border_width(8)
    out_frame.add(out_box)
    left_col.pack_start(out_frame, False, False, 0)

    cmb_out = Gtk.ComboBoxText()
    cmb_out.append("new_layer", "New Layer (Same Resolution)")
    cmb_out.append("replace_layer", "Replace Active Layer")
    cmb_out.append("new_image_1px", "New Image (1px per Cell)")
    cmb_out.set_active_id("new_layer")
    out_box.pack_start(cmb_out, False, False, 0)

    chk_export = Gtk.CheckButton(label="Also Export PNG to Disk")
    out_box.pack_start(chk_export, False, False, 0)

    os.makedirs(DEFAULT_EXPORT_DIR, exist_ok=True)
    export_entry = Gtk.Entry()
    export_entry.set_text(os.path.join(DEFAULT_EXPORT_DIR, default_export_name))
    out_box.pack_start(export_entry, False, False, 0)

    btn_browse_export = Gtk.Button(label="Choose Export PNG...")
    out_box.pack_start(btn_browse_export, False, False, 0)

    def _on_browse_export(_btn):
        fc = Gtk.FileChooserDialog(
            title="Select Output PNG",
            parent=dialog,
            action=Gtk.FileChooserAction.SAVE,
        )
        fc.add_buttons(
            "_Cancel", Gtk.ResponseType.CANCEL, "_Save", Gtk.ResponseType.OK
        )
        fc.set_current_folder(DEFAULT_EXPORT_DIR)
        fc.set_current_name(default_export_name)
        if fc.run() == Gtk.ResponseType.OK:
            export_entry.set_text(fc.get_filename())
        fc.destroy()

    btn_browse_export.connect("clicked", _on_browse_export)

    # ── Center Column: Live Preview ───────────────────────────────────────────
    mid_col = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
    root_box.pack_start(mid_col, True, True, 0)

    prev_frame = Gtk.Frame(label="Live Preview")
    prev_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6)
    prev_box.set_border_width(8)
    prev_frame.add(prev_box)
    mid_col.pack_start(prev_frame, True, True, 0)

    prev_img = Gtk.Image()
    prev_box.pack_start(prev_img, True, True, 0)

    prev_ctrl = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
    chk_show_grid = Gtk.CheckButton(label="Show Grid")
    btn_refresh = Gtk.Button(label="Update Preview")
    lbl_info = Gtk.Label(label="", xalign=0)
    prev_ctrl.pack_start(chk_show_grid, False, False, 0)
    prev_ctrl.pack_start(btn_refresh, False, False, 0)
    prev_ctrl.pack_start(lbl_info, True, True, 0)
    prev_box.pack_start(prev_ctrl, False, False, 0)

    # ── Right Column: Palette Manager & Hex Editor ────────────────────────────
    pal_frame = Gtk.Frame(label="Color Palette (Editable Hex)")
    pal_col = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6)
    pal_col.set_border_width(8)
    pal_col.set_size_request(280, -1)
    pal_frame.add(pal_col)
    root_box.pack_start(pal_frame, False, False, 0)

    pal_top = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)
    pal_top.pack_start(Gtk.Label(label="Size:"), False, False, 0)
    spin_psize = Gtk.SpinButton.new_with_range(2, 255, 1)
    spin_psize.set_value(16)
    pal_top.pack_start(spin_psize, False, False, 0)
    btn_autogen = Gtk.Button(label="Auto-Gen")
    pal_top.pack_start(btn_autogen, True, True, 0)
    pal_col.pack_start(pal_top, False, False, 0)

    pal_io = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)
    btn_import = Gtk.Button(label="Import...")
    btn_export_pal = Gtk.Button(label="Save/Export...")
    btn_add_color = Gtk.Button(label="+ Add")
    pal_io.pack_start(btn_import, True, True, 0)
    pal_io.pack_start(btn_export_pal, True, True, 0)
    pal_io.pack_start(btn_add_color, False, False, 0)
    pal_col.pack_start(pal_io, False, False, 0)

    chk_use_palette = Gtk.CheckButton(label="Quantize Cells to Palette")
    chk_use_palette.set_active(True)
    pal_col.pack_start(chk_use_palette, False, False, 0)

    scroll = Gtk.ScrolledWindow()
    scroll.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
    pal_list = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4)
    scroll.add(pal_list)
    pal_col.pack_start(scroll, True, True, 0)

    palette_colors = auto_generate_palette(
        src_bytes, src_w, src_h, 12, 12, 0, 0, 64, 16
    )

    def _rebuild_palette_rows():
        for child in pal_list.get_children():
            pal_list.remove(child)

        for idx, rgb in enumerate(palette_colors):
            row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=4)
            rgba = Gdk.RGBA(rgb[0] / 255.0, rgb[1] / 255.0, rgb[2] / 255.0, 1.0)
            cbtn = Gtk.ColorButton.new_with_rgba(rgba)
            entry = Gtk.Entry()
            entry.set_width_chars(8)
            entry.set_text(format_hex_color(rgb))
            btn_del = Gtk.Button(label="×")

            def _on_color_set(btn, i=idx, ent=entry):
                c = btn.get_rgba()
                new_rgb = (
                    int(round(c.red * 255)),
                    int(round(c.green * 255)),
                    int(round(c.blue * 255)),
                )
                palette_colors[i] = new_rgb
                ent.set_text(format_hex_color(new_rgb))

            def _on_hex_activate(ent, i=idx, btn=cbtn):
                try:
                    new_rgb = parse_hex_color(ent.get_text())
                except ValueError:
                    ent.set_text(format_hex_color(palette_colors[i]))
                    return
                palette_colors[i] = new_rgb
                ent.set_text(format_hex_color(new_rgb))
                btn.set_rgba(
                    Gdk.RGBA(
                        new_rgb[0] / 255.0,
                        new_rgb[1] / 255.0,
                        new_rgb[2] / 255.0,
                        1.0,
                    )
                )

            def _on_del(_b, i=idx):
                if len(palette_colors) > 1:
                    palette_colors.pop(i)
                    _rebuild_palette_rows()

            cbtn.connect("color-set", _on_color_set)
            entry.connect("activate", _on_hex_activate)
            entry.connect("focus-out-event", lambda e, _ev, i=idx, b=cbtn: _on_hex_activate(e, i, b))
            btn_del.connect("clicked", _on_del)

            row.pack_start(Gtk.Label(label=f"{idx + 1:03d}", width_chars=3), False, False, 0)
            row.pack_start(cbtn, False, False, 0)
            row.pack_start(entry, True, True, 0)
            row.pack_start(btn_del, False, False, 0)
            pal_list.pack_start(row, False, False, 0)
        pal_list.show_all()

    def _update_preview(*_args):
        cw = int(spin_cw.get_value())
        ch = int(spin_ch.get_value())
        ox = int(spin_ox.get_value())
        oy = int(spin_oy.get_value())
        algo = cmb_algo.get_active_id() or "nearest"
        amode = cmb_alpha.get_active_id() or "hard"
        ath = int(spin_ath.get_value())
        pal = list(palette_colors) if chk_use_palette.get_active() else None

        # Run preview on a downscaled proxy if image is huge so UI stays instant
        p_scale = min(280 / max(1, src_w), 360 / max(1, src_h), 1.0)
        if p_scale < 0.5 and cw >= 2 and ch >= 2:
            out_bytes, ow, oh = pixelate_and_quantize(
                src_bytes, src_w, src_h, cw, ch, ox, oy, algo, amode, ath, pal, downscale_1px=True
            )
            pb = _build_checker_preview_pixbuf(
                out_bytes, ow, oh, 280, 360, False, 1, 1, 0, 0
            )
            lbl_info.set_text(f"Grid: {ow}x{oh} cells")
        else:
            out_bytes, ow, oh = pixelate_and_quantize(
                src_bytes, src_w, src_h, cw, ch, ox, oy, algo, amode, ath, pal, downscale_1px=False
            )
            pb = _build_checker_preview_pixbuf(
                out_bytes, ow, oh, 280, 360, chk_show_grid.get_active(), cw, ch, ox, oy
            )
            cols = len(compute_grid_spans(src_w, cw, ox))
            rows = len(compute_grid_spans(src_h, ch, oy))
            lbl_info.set_text(f"Grid: {cols}x{rows} ({ow}x{oh})")
        prev_img.set_from_pixbuf(pb)

    def _on_autogen(_btn):
        cw = int(spin_cw.get_value())
        ch = int(spin_ch.get_value())
        ox = int(spin_ox.get_value())
        oy = int(spin_oy.get_value())
        ath = int(spin_ath.get_value())
        psize = int(spin_psize.get_value())
        palette_colors[:] = auto_generate_palette(
            src_bytes, src_w, src_h, cw, ch, ox, oy, ath, psize
        )
        _rebuild_palette_rows()
        _update_preview()

    def _on_add_color(_btn):
        if len(palette_colors) < 255:
            palette_colors.append((255, 255, 255))
            _rebuild_palette_rows()

    def _on_import_pal(_btn):
        os.makedirs(DEFAULT_PALETTE_DIR, exist_ok=True)
        fc = Gtk.FileChooserDialog(
            title="Import Palette (.json or .gpl)",
            parent=dialog,
            action=Gtk.FileChooserAction.OPEN,
        )
        fc.add_buttons("_Cancel", Gtk.ResponseType.CANCEL, "_Open", Gtk.ResponseType.OK)
        fc.set_current_folder(DEFAULT_PALETTE_DIR)
        flt = Gtk.FileFilter()
        flt.set_name("Palettes (*.json, *.gpl)")
        flt.add_pattern("*.json")
        flt.add_pattern("*.gpl")
        fc.add_filter(flt)
        if fc.run() == Gtk.ResponseType.OK:
            try:
                loaded = load_palette_file(fc.get_filename())
                palette_colors[:] = loaded[:255]
                spin_psize.set_value(max(2, min(255, len(palette_colors))))
                _rebuild_palette_rows()
                _update_preview()
            except Exception as exc:
                Gimp.message(f"Palette import failed: {exc}")
        fc.destroy()

    def _on_export_pal(_btn):
        os.makedirs(DEFAULT_PALETTE_DIR, exist_ok=True)
        fc = Gtk.FileChooserDialog(
            title="Save Palette (.json or .gpl)",
            parent=dialog,
            action=Gtk.FileChooserAction.SAVE,
        )
        fc.add_buttons("_Cancel", Gtk.ResponseType.CANCEL, "_Save", Gtk.ResponseType.OK)
        fc.set_current_folder(DEFAULT_PALETTE_DIR)
        fc.set_current_name("palette.json")
        if fc.run() == Gtk.ResponseType.OK:
            try:
                save_palette_file(fc.get_filename(), palette_colors)
            except Exception as exc:
                Gimp.message(f"Palette export failed: {exc}")
        fc.destroy()

    btn_autogen.connect("clicked", _on_autogen)
    btn_add_color.connect("clicked", _on_add_color)
    btn_import.connect("clicked", _on_import_pal)
    btn_export_pal.connect("clicked", _on_export_pal)
    btn_refresh.connect("clicked", _update_preview)
    chk_show_grid.connect("toggled", _update_preview)

    _rebuild_palette_rows()
    _update_preview()
    dialog.show_all()

    resp = dialog.run()
    params = None
    if resp == Gtk.ResponseType.OK:
        params = {
            "cell_w": int(spin_cw.get_value()),
            "cell_h": int(spin_ch.get_value()),
            "offset_x": int(spin_ox.get_value()),
            "offset_y": int(spin_oy.get_value()),
            "algorithm": cmb_algo.get_active_id() or "nearest",
            "alpha_mode": cmb_alpha.get_active_id() or "hard",
            "alpha_threshold": int(spin_ath.get_value()),
            "palette": list(palette_colors) if chk_use_palette.get_active() else None,
            "output_mode": cmb_out.get_active_id() or "new_layer",
            "export_png": chk_export.get_active(),
            "export_path": export_entry.get_text().strip(),
        }
    dialog.destroy()
    return params


# ─── GIMP Procedure Entrypoint ────────────────────────────────────────────────


def run_pixelate_palette(procedure, run_mode, image, drawables, config, data):
    Gegl.init(None)

    if not drawables:
        return procedure.new_return_values(
            Gimp.PDBStatusType.CALLING_ERROR,
            GLib.Error("Select an active layer first."),
        )

    layer = drawables[0]
    if not isinstance(layer, Gimp.Drawable):
        return procedure.new_return_values(
            Gimp.PDBStatusType.CALLING_ERROR,
            GLib.Error("Active selection is not a drawable layer."),
        )

    src_w = layer.get_width()
    src_h = layer.get_height()
    if src_w <= 0 or src_h <= 0:
        return procedure.new_return_values(
            Gimp.PDBStatusType.CALLING_ERROR,
            GLib.Error("Active layer has zero dimensions."),
        )

    src_buf = layer.get_buffer()
    rect = Gegl.Rectangle.new(0, 0, src_w, src_h)
    src_bytes = _buffer_to_bytes(
        src_buf.get(rect, 1.0, "R'G'B'A u8", Gegl.AbyssPolicy.CLAMP)
    )

    if run_mode == Gimp.RunMode.INTERACTIVE:
        base = os.path.splitext(layer.get_name() or "pixelated")[0]
        params = _run_interactive_dialog(src_bytes, src_w, src_h, f"{base}_pixelated.png")
        if params is None:
            return procedure.new_return_values(Gimp.PDBStatusType.CANCEL, GLib.Error())
    else:
        cw = config.get_property("cell-width")
        ch = config.get_property("cell-height")
        ox = config.get_property("offset-x")
        oy = config.get_property("offset-y")
        algo = config.get_property("algorithm")
        amode = config.get_property("alpha-mode")
        ath = config.get_property("alpha-threshold")
        pal_file = config.get_property("palette-file")
        psize = config.get_property("palette-size")
        pal = (
            load_palette_file(pal_file.get_path())
            if pal_file and pal_file.get_path()
            else auto_generate_palette(src_bytes, src_w, src_h, cw, ch, ox, oy, ath, psize)
        )
        out_file = config.get_property("export-png-file")
        params = {
            "cell_w": cw,
            "cell_h": ch,
            "offset_x": ox,
            "offset_y": oy,
            "algorithm": algo,
            "alpha_mode": amode,
            "alpha_threshold": ath,
            "palette": pal,
            "output_mode": config.get_property("output-mode"),
            "export_png": bool(out_file and out_file.get_path()),
            "export_path": out_file.get_path() if out_file else "",
        }

    try:
        downscale = params["output_mode"] == "new_image_1px"
        out_bytes, out_w, out_h = pixelate_and_quantize(
            src_bytes,
            src_w,
            src_h,
            cell_w=params["cell_w"],
            cell_h=params["cell_h"],
            offset_x=params["offset_x"],
            offset_y=params["offset_y"],
            algorithm=params["algorithm"],
            alpha_mode=params["alpha_mode"],
            alpha_threshold=params["alpha_threshold"],
            palette=params["palette"],
            downscale_1px=downscale,
        )

        if params["output_mode"] == "new_image_1px":
            new_img = _create_temp_export_image(
                out_bytes, out_w, out_h, f"{layer.get_name()}_pixel"
            )
            if run_mode == Gimp.RunMode.INTERACTIVE:
                Gimp.Display.new(new_img)
            if params["export_png"] and params["export_path"]:
                os.makedirs(os.path.dirname(os.path.abspath(params["export_path"])), exist_ok=True)
                _export_png_lossless(new_img, params["export_path"])
        else:
            image.undo_group_start()
            try:
                if params["output_mode"] == "replace_layer":
                    _write_rgba_to_layer(layer, out_bytes, out_w, out_h)
                else:
                    new_lyr = Gimp.Layer.new(
                        image,
                        f"{layer.get_name()}_px_{params['cell_w']}x{params['cell_h']}",
                        out_w,
                        out_h,
                        Gimp.ImageType.RGBA_IMAGE,
                        100.0,
                        Gimp.LayerMode.NORMAL,
                    )
                    image.insert_layer(
                        new_lyr, layer.get_parent(), image.get_item_position(layer)
                    )
                    _write_rgba_to_layer(new_lyr, out_bytes, out_w, out_h)
            finally:
                image.undo_group_end()

            if params["export_png"] and params["export_path"]:
                os.makedirs(os.path.dirname(os.path.abspath(params["export_path"])), exist_ok=True)
                tmp_img = _create_temp_export_image(out_bytes, out_w, out_h, "export")
                try:
                    _export_png_lossless(tmp_img, params["export_path"])
                finally:
                    tmp_img.delete()

        Gimp.displays_flush()
        msg = f"Pixellator-X9: Pixelated ({params['cell_w']}x{params['cell_h']}, {params['algorithm']}) -> {out_w}x{out_h}"
        if params["export_png"] and params["export_path"]:
            msg += f" | Exported: {params['export_path']}"
        Gimp.message(msg)
        return procedure.new_return_values(Gimp.PDBStatusType.SUCCESS, GLib.Error())
    except Exception as exc:
        return procedure.new_return_values(
            Gimp.PDBStatusType.EXECUTION_ERROR, GLib.Error(str(exc))
        )


class PixellatorX9(Gimp.PlugIn):
    def do_set_i18n(self, name):
        return False

    def do_query_procedures(self):
        return [PLUG_IN_PROC]

    def do_create_procedure(self, name):
        procedure = None
        if name == PLUG_IN_PROC:
            procedure = Gimp.ImageProcedure.new(
                self, name, Gimp.PDBProcType.PLUGIN, run_pixelate_palette, None
            )
            procedure.set_image_types("RGB*, RGBA*")
            procedure.set_sensitivity_mask(Gimp.ProcedureSensitivityMask.DRAWABLE)
            procedure.set_menu_label("_Pixellator-X9...")
            procedure.set_attribution("Word Gremlin", "Word Gremlin", "2026")
            procedure.add_menu_path("<Image>/Word Gremlin")
            procedure.set_documentation(
                "Pixelate on configurable X/Y offset grid and quantize to editable palette",
                "Samples cells on a configurable grid with X/Y offsets using Nearest, Cubic, "
                "Average, or Dominant algorithms, preserves alpha transparency, auto-generates "
                "or loads .json/.gpl palettes, and optionally exports directly to PNG.",
                name,
            )
            procedure.add_int_argument(
                "cell-width", "Cell Width", "Grid cell width in pixels", 1, 256, 12, GObject.ParamFlags.READWRITE
            )
            procedure.add_int_argument(
                "cell-height", "Cell Height", "Grid cell height in pixels", 1, 256, 12, GObject.ParamFlags.READWRITE
            )
            procedure.add_int_argument(
                "offset-x", "Offset X", "Horizontal grid offset", -256, 256, 0, GObject.ParamFlags.READWRITE
            )
            procedure.add_int_argument(
                "offset-y", "Offset Y", "Vertical grid offset", -256, 256, 0, GObject.ParamFlags.READWRITE
            )
            algo_choice = Gimp.Choice.new()
            for idx, aid in enumerate(ALGORITHMS):
                algo_choice.add(aid, idx, aid.title(), "")
            procedure.add_choice_argument(
                "algorithm", "Algorithm", "Sampling algorithm", algo_choice, "cubic", GObject.ParamFlags.READWRITE
            )
            alpha_choice = Gimp.Choice.new()
            alpha_choice.add("hard", 0, "Hard Snap (0/255)", "")
            alpha_choice.add("preserve", 1, "Preserve Alpha", "")
            procedure.add_choice_argument(
                "alpha-mode", "Alpha Mode", "Alpha handling", alpha_choice, "hard", GObject.ParamFlags.READWRITE
            )
            procedure.add_int_argument(
                "alpha-threshold", "Alpha Threshold", "Alpha cutoff (1..255)", 1, 255, 64, GObject.ParamFlags.READWRITE
            )
            procedure.add_int_argument(
                "palette-size", "Palette Size", "Auto-gen palette size", 2, 255, 16, GObject.ParamFlags.READWRITE
            )
            procedure.add_file_argument(
                "palette-file", "Palette File", "Optional .json/.gpl palette file",
                Gimp.FileChooserAction.OPEN, True, None, GObject.ParamFlags.READWRITE
            )
            out_choice = Gimp.Choice.new()
            out_choice.add("new_layer", 0, "New Layer", "")
            out_choice.add("replace_layer", 1, "Replace Layer", "")
            out_choice.add("new_image_1px", 2, "New Image (1px per cell)", "")
            procedure.add_choice_argument(
                "output-mode", "Output Mode", "Output target", out_choice, "new_layer", GObject.ParamFlags.READWRITE
            )
            procedure.add_file_argument(
                "export-png-file", "Export PNG", "Optional PNG export path",
                Gimp.FileChooserAction.SAVE, True, None, GObject.ParamFlags.READWRITE
            )
        return procedure


if __name__ == "__main__" and os.environ.get("WG_SKIP_GIMP_MAIN") != "1":
    Gimp.main(PixellatorX9.__gtype__, sys.argv)
