#!/usr/bin/env python3
"""GIMP 3 plug-in: autocrop and center all layers inside group folders."""

__all__ = [
    "PLUG_IN_BINARY",
    "PLUG_IN_PROC",
    "WgAutocropCenterGroups",
    "crop_and_center_group_children",
    "get_threshold_bounds",
    "process_image",
    "run_autocrop_center",
]

import sys
from typing import Any

import gi

gi.require_version("Gimp", "3.0")
from gi.repository import Gimp

gi.require_version("Gegl", "0.4")
from gi.repository import Gegl, GLib, GObject

PLUG_IN_PROC = "plug-in-wg-autocrop-center-groups"
PLUG_IN_BINARY = "wg-autocrop-center-groups"


def _buffer_to_bytes(raw: Any) -> memoryview | bytes:
    if hasattr(raw, "get_data"):
        data = raw.get_data()
        return memoryview(data) if data is not None else b""
    return memoryview(raw) if raw is not None else b""


def _find_alpha_bbox(
    data: memoryview | bytes, width: int, height: int, *, threshold: int
) -> tuple[int, int, int, int] | None:
    min_x = width
    min_y = height
    max_x = -1
    max_y = -1
    row_stride = width * 4

    for y in range(height):
        row_offset = y * row_stride
        for x in range(width):
            if data[row_offset + x * 4 + 3] <= threshold:
                continue
            min_x = min(min_x, x)
            max_x = max(max_x, x)
            min_y = min(min_y, y)
            max_y = max(max_y, y)

    if max_x < min_x or max_y < min_y:
        return None
    return (min_x, min_y, max_x, max_y)


def get_threshold_bounds(
    layer: Any, threshold: int
) -> tuple[int, int, int, int] | None:
    """Compute the tight bounding box of pixels with alpha above ``threshold``.

    Args:
        layer: GIMP layer instance to inspect.
        threshold: Exclusive lower alpha threshold (0..255).

    Returns:
        Tuple ``(min_x, min_y, max_x, max_y)`` or ``None`` if empty.
    """
    w = layer.get_width()
    h = layer.get_height()
    if w <= 0 or h <= 0:
        return None
    if not layer.has_alpha():
        return (0, 0, w - 1, h - 1)

    buf = layer.get_buffer()
    rect = Gegl.Rectangle.new(0, 0, w, h)
    raw = buf.get(rect, 1.0, "RGBA u8", Gegl.AbyssPolicy.CLAMP)
    data = _buffer_to_bytes(raw)
    if not data or len(data) < w * h * 4:
        return None
    return _find_alpha_bbox(data, w, h, threshold=threshold)


def crop_and_center_group_children(
    group: Any,
    img_cx: float,
    img_cy: float,
    *,
    threshold: int,
) -> int:
    """Recursively autocrop and canvas-center non-locked layers inside a group.

    Args:
        group: GIMP ``GroupLayer`` instance.
        img_cx: Canvas horizontal center in pixels.
        img_cy: Canvas vertical center in pixels.
        threshold: Exclusive lower alpha threshold.

    Returns:
        Number of layers resized and centered.
    """
    aligned = 0
    for child in group.get_children():
        if isinstance(child, Gimp.GroupLayer):
            aligned += crop_and_center_group_children(
                child, img_cx, img_cy, threshold=threshold
            )
            continue
        if child.get_lock_position():
            continue

        bounds = get_threshold_bounds(child, threshold)
        if bounds is None:
            continue
        min_x, min_y, max_x, max_y = bounds
        crop_w = max_x - min_x + 1
        crop_h = max_y - min_y + 1
        if crop_w <= 0 or crop_h <= 0:
            continue

        child.resize(crop_w, crop_h, -min_x, -min_y)
        new_x = round(img_cx - (child.get_width() / 2.0))
        new_y = round(img_cy - (child.get_height() / 2.0))
        child.set_offsets(new_x, new_y)
        aligned += 1
    return aligned


def process_image(img: Any, threshold: int) -> int:
    """Process all top-level group folders in a GIMP image inside one undo group.

    Args:
        img: GIMP image object.
        threshold: Exclusive lower alpha threshold.

    Returns:
        Total number of aligned layers.
    """
    img_cx = img.get_width() / 2.0
    img_cy = img.get_height() / 2.0
    aligned = 0

    img.undo_group_start()
    try:
        for item in img.get_layers():
            if isinstance(item, Gimp.GroupLayer):
                aligned += crop_and_center_group_children(
                    item, img_cx, img_cy, threshold=threshold
                )
    finally:
        img.undo_group_end()
    return aligned


def run_autocrop_center(
    procedure: Any,
    run_mode: Any,
    image: Any,
    _drawables: Any,
    config: Any,
    _data: Any = None,
) -> Any:
    """Execute the GIMP 3 autocrop-and-center-groups procedure."""
    Gegl.init(None)

    if run_mode == Gimp.RunMode.INTERACTIVE:
        gi.require_version("GimpUi", "3.0")
        from gi.repository import GimpUi

        GimpUi.init(PLUG_IN_BINARY)
        dialog = GimpUi.ProcedureDialog.new(
            procedure, config, "Word Gremlin: Autocrop & Center Groups"
        )
        dialog.fill(None)
        confirmed = dialog.run()
        dialog.destroy()
        if not confirmed:
            return procedure.new_return_values(Gimp.PDBStatusType.CANCEL, GLib.Error())

    threshold = config.get_property("alpha-threshold")
    process_all = config.get_property("process-all-images")
    targets = list(Gimp.get_images()) if process_all else ([image] if image else [])
    if not targets:
        return procedure.new_return_values(
            Gimp.PDBStatusType.CALLING_ERROR,
            GLib.Error("No open image available to process."),
        )

    try:
        total_aligned = sum(process_image(img, threshold) for img in targets)
    except Exception as exc:
        return procedure.new_return_values(
            Gimp.PDBStatusType.EXECUTION_ERROR, GLib.Error(str(exc))
        )
    else:
        Gimp.displays_flush()
        Gimp.message(
            f"Word Gremlin: Autocropped and centered {total_aligned} layer(s) "
            f"across {len(targets)} image(s)."
        )
        return procedure.new_return_values(Gimp.PDBStatusType.SUCCESS, GLib.Error())


class WgAutocropCenterGroups(Gimp.PlugIn):
    """GIMP 3 plug-in registration wrapper for autocrop and center."""

    def do_set_i18n(self, _name: str) -> bool:
        """Disable gettext localization."""
        return False

    def do_query_procedures(self) -> list[str]:
        """Return registered PDB procedure names."""
        return [PLUG_IN_PROC]

    def do_create_procedure(self, name: str) -> Any:
        """Create and configure the PDB procedure descriptor."""
        if name != PLUG_IN_PROC:
            return None
        procedure = Gimp.ImageProcedure.new(
            self, name, Gimp.PDBProcType.PLUGIN, run_autocrop_center, None
        )
        procedure.set_image_types("*")
        procedure.set_sensitivity_mask(Gimp.ProcedureSensitivityMask.ALWAYS)
        procedure.set_menu_label("_Autocrop & Center Group Layers...")
        procedure.set_attribution("Word Gremlin", "Word Gremlin", "2026")
        procedure.add_menu_path("<Image>/Word Gremlin")
        procedure.set_documentation(
            "Autocrop and center all layers inside group folders",
            "Trims transparent margins (alpha <= threshold) on non-locked layers "
            "inside group folders and centers each layer on the image canvas.",
            name,
        )
        procedure.add_int_argument(
            "alpha-threshold",
            "_Alpha threshold",
            "Ignore pixels with alpha <= threshold (0..255)",
            0,
            255,
            32,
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


Gimp.main(WgAutocropCenterGroups.__gtype__, sys.argv)
