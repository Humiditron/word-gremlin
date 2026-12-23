#!/usr/bin/env python3
"""GIMP 3 plug-in that clamps alpha channel levels to eliminate extraction haze."""

__all__ = ["ClampConfig", "build_alpha_lut", "clamp_rgba_u8_bytes"]

import sys
from dataclasses import dataclass
from typing import Any


@dataclass(frozen=True, slots=True)
class ClampConfig:
    """Alpha clamping parameters shared across layer processing calls."""

    low_threshold: int = 38
    high_threshold: int = 204
    gamma: float = 1.0
    hard_binary: bool = False
    zero_rgb_when_transparent: bool = True


def build_alpha_lut(
    low_threshold: int = 38,
    high_threshold: int = 204,
    gamma: float = 1.0,
    *,
    hard_binary: bool = False,
) -> list[int]:
    """Build a 256-entry alpha lookup table snapping haze to 0 and solid to 255.

    Args:
        low_threshold: Alpha values at or below this become 0.
        high_threshold: Alpha values at or above this become 255.
        gamma: Gamma exponent applied to intermediate ramp values.
        hard_binary: When True, snap strictly to 0 or 255 at the midpoint.

    Returns:
        256-element list of clamped uint8 alpha values.
    """
    low = max(0, min(254, int(low_threshold)))
    high = max(low + 1, min(255, int(high_threshold)))
    gamma_val = max(0.05, float(gamma))
    inv_gamma = 1.0 / gamma_val
    span = float(high - low)

    if hard_binary:
        midpoint = (low + high) // 2
        return [255 if a >= midpoint else 0 for a in range(256)]

    lut: list[int] = [0] * 256
    for a in range(256):
        if a <= low:
            lut[a] = 0
        elif a >= high:
            lut[a] = 255
        else:
            t = (a - low) / span
            mapped = pow(t, inv_gamma)
            lut[a] = max(0, min(255, round(mapped * 255.0)))
    return lut


def clamp_rgba_u8_bytes(
    data: bytes | bytearray | memoryview,
    low_threshold: int = 38,
    high_threshold: int = 204,
    *,
    config: ClampConfig | None = None,
    zero_rgb_when_transparent: bool = True,
) -> bytearray:
    """Apply alpha level clamping to a packed RGBA u8 buffer.

    Args:
        data: Packed RGBA uint8 pixel bytes.
        low_threshold: Alpha values at or below this become 0 when ``config`` is None.
        high_threshold: Alpha values at or above this become 255 when ``config`` is None.
        config: Optional ``ClampConfig`` overriding threshold, gamma, and RGB flags.
        zero_rgb_when_transparent: When True and ``config`` is None, zero RGB at alpha 0.

    Returns:
        Clamped RGBA uint8 bytearray.
    """
    cfg = config or ClampConfig(
        low_threshold=low_threshold,
        high_threshold=high_threshold,
        zero_rgb_when_transparent=zero_rgb_when_transparent,
    )
    lut = build_alpha_lut(
        low_threshold=cfg.low_threshold,
        high_threshold=cfg.high_threshold,
        gamma=cfg.gamma,
        hard_binary=cfg.hard_binary,
    )
    out = bytearray(data)
    for idx in range(0, len(out) - 3, 4):
        new_a = lut[out[idx + 3]]
        out[idx + 3] = new_a
        if cfg.zero_rgb_when_transparent and new_a == 0:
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

    def _buffer_to_bytes(raw: Any) -> memoryview | bytes:
        if hasattr(raw, "get_data"):
            data = raw.get_data()
            return memoryview(data) if data is not None else b""
        return memoryview(raw) if raw is not None else b""

    def _clamp_layer(layer: Any, cfg: ClampConfig) -> bool:
        if layer.get_lock_content() or not layer.has_alpha():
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

        clamped = clamp_rgba_u8_bytes(data, config=cfg)
        buf.set(rect, "RGBA u8", bytes(clamped))
        buf.flush()
        layer.update(0, 0, w, h)
        return True

    def _collect_group_layers(items: Any) -> list[Any]:
        layers: list[Any] = []
        for item in items:
            if isinstance(item, Gimp.GroupLayer):
                layers.extend(_collect_group_layers(item.get_children()))
            elif isinstance(item, Gimp.Layer):
                layers.append(item)
        return layers

    def _resolve_target_layers(
        img: Any, drawables: Any, *, apply_to_group_layers: bool
    ) -> list[Any]:
        targets: list[Any] = []
        if apply_to_group_layers:
            for top in img.get_layers():
                if isinstance(top, Gimp.GroupLayer):
                    targets.extend(_collect_group_layers(top.get_children()))
            if not targets:
                return [ly for ly in img.get_layers() if isinstance(ly, Gimp.Layer)]
            return targets

        for item in drawables or img.get_selected_layers():
            if isinstance(item, Gimp.GroupLayer):
                targets.extend(_collect_group_layers(item.get_children()))
            elif isinstance(item, Gimp.Layer):
                targets.append(item)
        return targets

    def _process_image(
        img: Any,
        drawables: Any,
        cfg: ClampConfig,
        *,
        apply_to_group_layers: bool,
    ) -> int:
        targets = _resolve_target_layers(
            img, drawables, apply_to_group_layers=apply_to_group_layers
        )
        updated = 0
        img.undo_group_start()
        try:
            for layer in targets:
                if _clamp_layer(layer, cfg):
                    updated += 1
        finally:
            img.undo_group_end()
        return updated

    def run_alpha_level_clamp(
        procedure: Any,
        run_mode: Any,
        image: Any,
        drawables: Any,
        config: Any,
        _data: Any = None,
    ) -> Any:
        """Execute the GIMP 3 alpha level clamp procedure."""
        Gegl.init(None)

        if run_mode == Gimp.RunMode.INTERACTIVE:
            gi.require_version("GimpUi", "3.0")
            from gi.repository import GimpUi

            GimpUi.init(PLUG_IN_BINARY)
            dialog = GimpUi.ProcedureDialog.new(
                procedure, config, "Word Gremlin: Alpha Level Clamp"
            )
            dialog.fill(None)
            confirmed = dialog.run()
            dialog.destroy()
            if not confirmed:
                return procedure.new_return_values(
                    Gimp.PDBStatusType.CANCEL, GLib.Error()
                )

        cfg = ClampConfig(
            low_threshold=config.get_property("low-threshold"),
            high_threshold=config.get_property("high-threshold"),
            gamma=config.get_property("gamma"),
            hard_binary=config.get_property("hard-binary"),
            zero_rgb_when_transparent=config.get_property("zero-rgb-when-transparent"),
        )
        apply_groups = config.get_property("apply-to-group-layers")
        process_all = config.get_property("process-all-images")

        if cfg.low_threshold >= cfg.high_threshold:
            msg = (
                f"Low threshold ({cfg.low_threshold}) must be strictly less than "
                f"high threshold ({cfg.high_threshold})."
            )
            return procedure.new_return_values(
                Gimp.PDBStatusType.CALLING_ERROR, GLib.Error(msg)
            )

        targets = list(Gimp.get_images()) if process_all else ([image] if image else [])
        if not targets:
            return procedure.new_return_values(
                Gimp.PDBStatusType.CALLING_ERROR,
                GLib.Error("No open image available to process."),
            )

        try:
            total_layers = sum(
                _process_image(
                    img,
                    drawables if img == image else None,
                    cfg,
                    apply_to_group_layers=apply_groups,
                )
                for img in targets
            )
        except Exception as exc:
            return procedure.new_return_values(
                Gimp.PDBStatusType.EXECUTION_ERROR, GLib.Error(str(exc))
            )
        else:
            Gimp.displays_flush()
            Gimp.message(
                f"Word Gremlin: Alpha-clamped {total_layers} layer(s) across "
                f"{len(targets)} image(s) (low={cfg.low_threshold}, "
                f"high={cfg.high_threshold}, gamma={cfg.gamma:.2f}, "
                f"binary={cfg.hard_binary})."
            )
            return procedure.new_return_values(Gimp.PDBStatusType.SUCCESS, GLib.Error())

    class WgAlphaLevelClamp(Gimp.PlugIn):
        """GIMP 3 plug-in registration wrapper for alpha level clamping."""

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
                "Clear hidden RGB values on transparent pixels to prevent fringe halos",
                True,
                GObject.ParamFlags.READWRITE,
            )
            procedure.add_boolean_argument(
                "apply-to-group-layers",
                "Apply to all _group layers (recursive)",
                "Process every layer inside group folders",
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
