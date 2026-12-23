#!/usr/bin/env python3
"""GIMP 3 plug-in: export layers inside named group folders as lossless PNGs."""

__all__ = [
    "DEFAULT_EXPORT_DIR",
    "PLUG_IN_BINARY",
    "PLUG_IN_PROC",
    "UNGROUPED_FOLDER",
    "WgExportLayersByGroup",
    "copy_layer_to_temp_image",
    "count_exportable_layers",
    "export_group_layers",
    "export_png_lossless",
    "run_export_layers",
    "sanitize_name",
]

import os
import re
import sys
from pathlib import Path
from typing import Any

import gi

gi.require_version("Gimp", "3.0")
from gi.repository import Gimp

gi.require_version("Gegl", "0.4")
from gi.repository import Gegl, Gio, GLib, GObject

PLUG_IN_PROC = "plug-in-wg-export-layers-by-group"
PLUG_IN_BINARY = "wg-export-layers-by-group"
DEFAULT_EXPORT_DIR = r"C:\Users\Matt\Documents\GitHub\word-gremlin\work\exports"
UNGROUPED_FOLDER = "ungrouped"


def sanitize_name(name: str) -> str:
    """Replace filesystem-unsafe characters with underscores.

    Args:
        name: Raw GIMP layer or group name.

    Returns:
        Sanitized filename stem, falling back to ``"unnamed"``.
    """
    cleaned = re.sub(r'[<>:"/\\|?*\x00-\x1f]', "_", name).strip()
    return cleaned or "unnamed"


def copy_layer_to_temp_image(src_layer: Any) -> Any:
    """Copy a single layer into a standalone RGBA temporary GIMP image.

    Args:
        src_layer: Source GIMP layer object.

    Returns:
        New temporary GIMP image containing the layer, or ``None`` if empty.
    """
    w = src_layer.get_width()
    h = src_layer.get_height()
    if w <= 0 or h <= 0:
        return None

    temp_img = Gimp.Image.new(w, h, Gimp.ImageBaseType.RGB)
    temp_layer = Gimp.Layer.new(
        temp_img,
        src_layer.get_name(),
        w,
        h,
        Gimp.ImageType.RGBA_IMAGE,
        100.0,
        Gimp.LayerMode.NORMAL,
    )
    temp_img.insert_layer(temp_layer, None, 0)

    src_buf = src_layer.get_buffer()
    dst_buf = temp_layer.get_buffer()
    rect = Gegl.Rectangle.new(0, 0, w, h)
    raw = src_buf.get(rect, 1.0, "R'G'B'A u8", Gegl.AbyssPolicy.CLAMP)
    dst_buf.set(rect, "R'G'B'A u8", bytes(raw))
    temp_layer.update(0, 0, w, h)
    return temp_img


def export_png_lossless(
    temp_img: Any, out_path: str, *, compression_level: int
) -> None:
    """Export a temporary GIMP image to a lossless PNG file via PDB.

    Args:
        temp_img: Temporary GIMP image to save.
        out_path: Destination PNG file path.
        compression_level: PNG zlib compression level (0..9).

    Raises:
        RuntimeError: If ``file-png-export`` is missing or fails.
    """
    gfile = Gio.File.new_for_path(out_path)
    proc = Gimp.get_pdb().lookup_procedure("file-png-export")
    if proc is None:
        raise RuntimeError("Could not locate 'file-png-export' in GIMP PDB.")

    config = proc.create_config()
    props = (
        ("run-mode", Gimp.RunMode.NONINTERACTIVE),
        ("image", temp_img),
        ("file", gfile),
        ("interlaced", False),
        ("compression", int(compression_level)),
        ("bkgd", False),
        ("offs", False),
        ("phys", False),
        ("time", False),
        ("save-transparent", True),
        ("optimize-palette", False),
    )
    for prop_name, val in props:
        try:
            config.set_property(prop_name, val)
        except Exception as exc:
            sys.stderr.write(
                f"wg-export-layers-by-group: skipped PNG property '{prop_name}': {exc}\n"
            )

    status = proc.run(config).index(0)
    if status != Gimp.PDBStatusType.SUCCESS:
        raise RuntimeError(
            f"file-png-export failed with status {status} for {out_path}"
        )


def _export_single_layer(
    layer: Any,
    out_path: str,
    *,
    compression_level: int,
    state: dict[str, int],
) -> None:
    temp_img = copy_layer_to_temp_image(layer)
    if temp_img is None:
        return
    try:
        export_png_lossless(temp_img, out_path, compression_level=compression_level)
        state["exported"] += 1
        if state["total"] > 0:
            Gimp.progress_update(min(1.0, state["exported"] / state["total"]))
    finally:
        temp_img.delete()


def export_group_layers(
    group: Any,
    folder_path: str,
    *,
    compression_level: int,
    state: dict[str, int],
) -> None:
    """Recursively export all layers inside a GIMP group folder as PNGs.

    Args:
        group: GIMP ``GroupLayer`` instance.
        folder_path: Parent output directory path.
        compression_level: PNG zlib compression level (0..9).
        state: Mutable progress dictionary with ``exported`` and ``total`` keys.
    """
    group_dir = Path(folder_path) / sanitize_name(group.get_name())
    group_dir.mkdir(parents=True, exist_ok=True)

    seen_names: dict[str, int] = {}
    for child in group.get_children():
        if isinstance(child, Gimp.GroupLayer):
            export_group_layers(
                child,
                str(group_dir),
                compression_level=compression_level,
                state=state,
            )
            continue
        if child.get_width() <= 0 or child.get_height() <= 0:
            continue

        base_name = sanitize_name(child.get_name())
        count = seen_names.get(base_name, 0)
        seen_names[base_name] = count + 1
        file_stem = base_name if count == 0 else f"{base_name}_{count:02d}"
        out_path = str(group_dir / f"{file_stem}.png")
        _export_single_layer(
            child, out_path, compression_level=compression_level, state=state
        )


def count_exportable_layers(items: Any, *, export_ungrouped: bool) -> int:
    """Count exportable layers recursively across a layer list.

    Args:
        items: Iterable of GIMP layers and group layers.
        export_ungrouped: Whether to count non-group layers at the current level.

    Returns:
        Total number of exportable layers.
    """
    total = 0
    for item in items:
        if isinstance(item, Gimp.GroupLayer):
            total += count_exportable_layers(item.get_children(), export_ungrouped=True)
        elif export_ungrouped and item.get_width() > 0 and item.get_height() > 0:
            total += 1
    return total


def _export_image_layers(
    img: Any,
    output_dir: str,
    *,
    compression_level: int,
    export_ungrouped: bool,
    state: dict[str, int],
) -> None:
    for item in img.get_layers():
        if isinstance(item, Gimp.GroupLayer):
            export_group_layers(
                item,
                output_dir,
                compression_level=compression_level,
                state=state,
            )
            continue
        if not export_ungrouped or item.get_width() <= 0 or item.get_height() <= 0:
            continue
        ungrouped_dir = Path(output_dir) / UNGROUPED_FOLDER
        ungrouped_dir.mkdir(parents=True, exist_ok=True)
        out_path = str(ungrouped_dir / f"{sanitize_name(item.get_name())}.png")
        _export_single_layer(
            item, out_path, compression_level=compression_level, state=state
        )


def run_export_layers(
    procedure: Any,
    run_mode: Any,
    image: Any,
    _drawables: Any,
    config: Any,
    _data: Any = None,
) -> Any:
    """Execute the GIMP 3 export-layers-by-group procedure."""
    Gegl.init(None)

    if run_mode == Gimp.RunMode.INTERACTIVE:
        gi.require_version("GimpUi", "3.0")
        from gi.repository import GimpUi

        GimpUi.init(PLUG_IN_BINARY)
        dialog = GimpUi.ProcedureDialog.new(
            procedure, config, "Word Gremlin: Export Layers by Group"
        )
        dialog.fill(None)
        confirmed = dialog.run()
        dialog.destroy()
        if not confirmed:
            return procedure.new_return_values(Gimp.PDBStatusType.CANCEL, GLib.Error())

    output_file = config.get_property("output-dir")
    if output_file is None or not output_file.get_path():
        return procedure.new_return_values(
            Gimp.PDBStatusType.CALLING_ERROR, GLib.Error("Output folder is required.")
        )

    output_dir = output_file.get_path()
    compression_level = config.get_property("compression-level")
    export_all = config.get_property("export-all-images")
    export_ungrouped = config.get_property("export-ungrouped")
    targets = list(Gimp.get_images()) if export_all else ([image] if image else [])
    if not targets:
        return procedure.new_return_values(
            Gimp.PDBStatusType.CALLING_ERROR,
            GLib.Error("No open image available to export."),
        )

    try:
        os.makedirs(output_dir, exist_ok=True)
        total_layers = sum(
            count_exportable_layers(img.get_layers(), export_ungrouped=export_ungrouped)
            for img in targets
        )
        state = {"exported": 0, "total": total_layers}
        Gimp.progress_init("Exporting Word Gremlin group layers...")
        for img in targets:
            _export_image_layers(
                img,
                output_dir,
                compression_level=compression_level,
                export_ungrouped=export_ungrouped,
                state=state,
            )
    except Exception as exc:
        Gimp.progress_end()
        return procedure.new_return_values(
            Gimp.PDBStatusType.EXECUTION_ERROR, GLib.Error(str(exc))
        )
    else:
        Gimp.progress_end()
        Gimp.message(
            f"Word Gremlin: Exported {state['exported']} lossless PNG(s) "
            f"to {output_dir}"
        )
        return procedure.new_return_values(Gimp.PDBStatusType.SUCCESS, GLib.Error())


class WgExportLayersByGroup(Gimp.PlugIn):
    """GIMP 3 plug-in registration wrapper for exporting layers by group."""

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
            self, name, Gimp.PDBProcType.PLUGIN, run_export_layers, None
        )
        procedure.set_image_types("*")
        procedure.set_sensitivity_mask(Gimp.ProcedureSensitivityMask.ALWAYS)
        procedure.set_menu_label("_Export Layers by Group...")
        procedure.set_attribution("Word Gremlin", "Word Gremlin", "2026")
        procedure.add_menu_path("<Image>/Word Gremlin")
        procedure.set_documentation(
            "Export layers inside group folders as lossless PNGs",
            "Exports each layer inside named group folders to subdirectories under "
            "the selected output folder using lossless PNG compression.",
            name,
        )
        procedure.add_file_argument(
            "output-dir",
            "_Output folder",
            "Destination folder for exported group subdirectories",
            Gimp.FileChooserAction.SELECT_FOLDER,
            False,
            Gio.File.new_for_path(DEFAULT_EXPORT_DIR),
            GObject.ParamFlags.READWRITE,
        )
        procedure.add_int_argument(
            "compression-level",
            "PNG _compression",
            "Lossless PNG compression level (0..9)",
            0,
            9,
            9,
            GObject.ParamFlags.READWRITE,
        )
        procedure.add_boolean_argument(
            "export-all-images",
            "Export _all open images",
            "Scan every open image instead of only the active image",
            False,
            GObject.ParamFlags.READWRITE,
        )
        procedure.add_boolean_argument(
            "export-ungrouped",
            "Include _ungrouped layers",
            "Also export top-level layers outside group folders into 'ungrouped/'",
            False,
            GObject.ParamFlags.READWRITE,
        )
        return procedure


Gimp.main(WgExportLayersByGroup.__gtype__, sys.argv)
