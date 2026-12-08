#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""GIMP 3 Plug-in: Clamp alpha channel levels to eliminate extract.py haze and semi-opacity."""

from __future__ import annotations

import sys


def build_alpha_lut(
    low_threshold: int = 38,
    high_threshold: int = 204,
    gamma: float = 1.0,
    hard_binary: bool = False,
) -> list[int]:
    """Build a 256-entry alpha lookup table snapping haze -> 0 and near-opaque -> 255."""
    low = max(0, min(254, int(low_threshold)))
    high = max(low + 1, min(255, int(high_threshold)))
    gamma_val = max(0.05, float(gamma))
    inv_gamma = 1.0 / gamma_val
    span = float(high - low)

    lut: list[int] = [0] * 256
    if hard_binary:
        midpoint = (low + high) // 2
        for a in range(256):
            lut[a] = 255 if a >= midpoint else 0
        return lut

    for a in range(256):
        if a <= low:
            lut[a] = 0
        elif a >= high:
            lut[a] = 255
        else:
            t = (a - low) / span
            mapped = pow(t, inv_gamma)
            lut[a] = max(0, min(255, int(round(mapped * 255.0))))
    return lut


def clamp_rgba_u8_bytes(
    data: bytes | bytearray | memoryview,
    low_threshold: int = 38,
    high_threshold: int = 204,
    gamma: float = 1.0,
    hard_binary: bool = False,
    zero_rgb_when_transparent: bool = True,
) -> bytearray:
    """Apply alpha level clamping to a packed RGBA u8 buffer."""
    lut = build_alpha_lut(
        low_threshold=low_threshold,
        high_threshold=high_threshold,
        gamma=gamma,
        hard_binary=hard_binary,
    )
    out = bytearray(data)
    total = len(out)
    for idx in range(0, total - 3, 4):
        new_a = lut[out[idx + 3]]
        out[idx + 3] = new_a
        if zero_rgb_when_transparent and new_a == 0:
            out[idx] = 0
            out[idx + 1] = 0
            out[idx + 2] = 0
    return out


try:
    import gi

    gi.require_version("Gimp", "3.0")
    from gi.repository import Gimp

    gi.require_version("Gegl", "0.4")
    from gi.repository import Gegl, GLib, GObject

    HAS_GIMP = True
except Exception:
    HAS_GIMP = False


if HAS_GIMP:
    PLUG_IN_PROC = "plug-in-wg-alpha-level-clamp"
    PLUG_IN_BINARY = "wg-alpha-level-clamp"

    def _buffer_to_bytes(raw):
        if hasattr(raw, "get_data"):
            data = raw.get_data()
            return memoryview(data) if data is not None else b""
        return memoryview(raw) if raw is not None else b""

    def _clamp_layer(
        layer,
        low_threshold: int,
        high_threshold: int,
        gamma: float,
        hard_binary: bool,
        zero_rgb_when_transparent: bool,
    ) -> bool:
        if layer.get_lock_content():
            return False
        if not layer.has_alpha():
            return False

        w = layer.get_width()
        h = layer.get_height()
        if w <= 0 or h <= 0:
            return False

        buf = layer.get_buffer()
        rect = Gegl.Rectangle.new(0, 0, w, h)
        raw = buf.get(rect, 1.0, "RGBA u8", Gegl.AbyssPolicy.CLAMP)
        data = _buffer_to_bytes(raw)
        if len(data) < w * h * 4:
            return False

        clamped = clamp_rgba_u8_bytes(
            data,
            low_threshold=low_threshold,
            high_threshold=high_threshold,
            gamma=gamma,
            hard_binary=hard_binary,
            zero_rgb_when_transparent=zero_rgb_when_transparent,
        )
        buf.set(rect, "RGBA u8", bytes(clamped))
        buf.flush()
        layer.update(0, 0, w, h)
        return True

    def _collect_group_layers(items) -> list:
        layers = []
        for item in items:
            if isinstance(item, Gimp.GroupLayer):
                layers.extend(_collect_group_layers(item.get_children()))
            elif isinstance(item, Gimp.Layer):
                layers.append(item)
        return layers

    def _process_image(
        img,
        drawables,
        low_threshold: int,
        high_threshold: int,
        gamma: float,
        hard_binary: bool,
        zero_rgb_when_transparent: bool,
        apply_to_group_layers: bool,
    ) -> int:
        if apply_to_group_layers:
            targets = []
            for top in img.get_layers():
                if isinstance(top, Gimp.GroupLayer):
                    targets.extend(_collect_group_layers(top.get_children()))
            if not targets:
                targets = [ly for ly in img.get_layers() if isinstance(ly, Gimp.Layer)]
        else:
            targets = []
            for d in drawables or img.get_selected_layers():
                if isinstance(d, Gimp.GroupLayer):
                    targets.extend(_collect_group_layers(d.get_children()))
                elif isinstance(d, Gimp.Layer):
                    targets.append(d)

        updated = 0
        img.undo_group_start()
        try:
            for layer in targets:
                if _clamp_layer(
                    layer,
                    low_threshold=low_threshold,
                    high_threshold=high_threshold,
                    gamma=gamma,
                    hard_binary=hard_binary,
                    zero_rgb_when_transparent=zero_rgb_when_transparent,
                ):
                    updated += 1
        finally:
            img.undo_group_end()
        return updated

    def run_alpha_level_clamp(procedure, run_mode, image, drawables, config, data):
        Gegl.init(None)

        if run_mode == Gimp.RunMode.INTERACTIVE:
            gi.require_version("GimpUi", "3.0")
            from gi.repository import GimpUi

            GimpUi.init(PLUG_IN_BINARY)
            dialog = GimpUi.ProcedureDialog.new(
                procedure, config, "Word Gremlin: Alpha Level Clamp"
            )
            dialog.fill(None)
            if not dialog.run():
                dialog.destroy()
                return procedure.new_return_values(
                    Gimp.PDBStatusType.CANCEL, GLib.Error()
                )
            dialog.destroy()

        low_threshold = config.get_property("low-threshold")
        high_threshold = config.get_property("high-threshold")
        gamma = config.get_property("gamma")
        hard_binary = config.get_property("hard-binary")
        zero_rgb = config.get_property("zero-rgb-when-transparent")
        apply_groups = config.get_property("apply-to-group-layers")
        process_all = config.get_property("process-all-images")

        if low_threshold >= high_threshold:
            return procedure.new_return_values(
                Gimp.PDBStatusType.CALLING_ERROR,
                GLib.Error(
                    f"Low threshold ({low_threshold}) must be strictly less than high threshold ({high_threshold})."
                ),
            )

        targets = list(Gimp.get_images()) if process_all else ([image] if image else [])
        if not targets:
            return procedure.new_return_values(
                Gimp.PDBStatusType.CALLING_ERROR,
                GLib.Error("No open image available to process."),
            )

        try:
            total_layers = 0
            for img in targets:
                img_drawables = drawables if (img == image) else None
                total_layers += _process_image(
                    img,
                    img_drawables,
                    low_threshold=low_threshold,
                    high_threshold=high_threshold,
                    gamma=gamma,
                    hard_binary=hard_binary,
                    zero_rgb_when_transparent=zero_rgb,
                    apply_to_group_layers=apply_groups,
                )
            Gimp.displays_flush()
            Gimp.message(
                f"Word Gremlin: Alpha-clamped {total_layers} layer(s) across {len(targets)} image(s) "
                f"(low={low_threshold}, high={high_threshold}, gamma={gamma:.2f}, binary={hard_binary})."
            )
            return procedure.new_return_values(Gimp.PDBStatusType.SUCCESS, GLib.Error())
        except Exception as exc:
            return procedure.new_return_values(
                Gimp.PDBStatusType.EXECUTION_ERROR, GLib.Error(str(exc))
            )

    class WgAlphaLevelClamp(Gimp.PlugIn):
        def do_set_i18n(self, name):
            return False

        def do_query_procedures(self):
            return [PLUG_IN_PROC]

        def do_create_procedure(self, name):
            procedure = None
            if name == PLUG_IN_PROC:
                procedure = Gimp.ImageProcedure.new(
                    self, name, Gimp.PDBProcType.PLUGIN, run_alpha_level_clamp, None
                )
                procedure.set_image_types("RGBA*")
                procedure.set_sensitivity_mask(Gimp.ProcedureSensitivityMask.ALWAYS)
                procedure.set_menu_label("_Alpha Level Clamp...")
                procedure.set_attribution("Word Gremlin", "Word Gremlin", "2026")
                procedure.add_menu_path("<Image>/Word Gremlin")
                procedure.set_documentation(
                    "Clamp alpha levels to remove extraction haze and solidify foreground",
                    "Snaps alpha <= low-threshold to 0 and alpha >= high-threshold to 255, "
                    "with an optional gamma ramp or hard 1-bit binary mode.",
                    name,
                )
                procedure.add_int_argument(
                    "low-threshold",
                    "_Low threshold (snap to 0)",
                    "Alpha values <= low-threshold become fully transparent (0..254)",
                    0,
                    254,
                    38,
                    GObject.ParamFlags.READWRITE,
                )
                procedure.add_int_argument(
                    "high-threshold",
                    "_High threshold (snap to 255)",
                    "Alpha values >= high-threshold become fully opaque (1..255)",
                    1,
                    255,
                    204,
                    GObject.ParamFlags.READWRITE,
                )
                procedure.add_double_argument(
                    "gamma",
                    "_Edge gamma",
                    "Gamma curve for pixels between low and high thresholds (0.2..5.0)",
                    0.2,
                    5.0,
                    1.0,
                    GObject.ParamFlags.READWRITE,
                )
                procedure.add_boolean_argument(
                    "hard-binary",
                    "Hard _1-bit binary alpha",
                    "Snap all alpha values strictly to 0 or 255 at midpoint",
                    False,
                    GObject.ParamFlags.READWRITE,
                )
                procedure.add_boolean_argument(
                    "zero-rgb-when-transparent",
                    "_Zero RGB where alpha = 0",
                    "Clear hidden RGB values on fully transparent pixels to prevent fringe halos",
                    True,
                    GObject.ParamFlags.READWRITE,
                )
                procedure.add_boolean_argument(
                    "apply-to-group-layers",
                    "Apply to all _group layers (recursive)",
                    "Process every layer inside group folders (falls back to top-level layers if no groups)",
                    True,
                    GObject.ParamFlags.READWRITE,
                )
                procedure.add_boolean_argument(
                    "process-all-images",
                    "Process _all open images",
                    "Process every open image instead of only the active image",
                    False,
                    GObject.ParamFlags.READWRITE,
                )
            return procedure

    if __name__ == "__main__":
        Gimp.main(WgAlphaLevelClamp.__gtype__, sys.argv)
