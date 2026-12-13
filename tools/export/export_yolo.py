"""Export YOLO26-seg (COCO, AGPL-3.0) to ONNX for football-notes.

Input: `images` [1, 3, 736, 1280] RGB in 0..1 (a 16:9 frame letterboxed to 1280x720 plus 8 px
padding top and bottom). The YOLO26 one-to-one head is kept (`nms=False`), so
the output is the top 1000 detections as [x1, y1, x2, y2, score, class, 32 mask coefficients]
and needs no NMS.

    uv run --project tools/export tools/export/export_yolo.py
"""

import json
import os
import shutil
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
CACHE = HERE / ".cache"
os.environ.setdefault("YOLO_CONFIG_DIR", str(CACHE / "ultralytics"))  # keep settings out of %APPDATA%
os.environ.setdefault("YOLO_AUTOINSTALL", "false")

import onnx  # noqa: E402
from ultralytics import YOLO  # noqa: E402

WEIGHTS = CACHE / "weights" / "yolo26l-seg.pt"
OUT = ROOT / "models" / "yolo26"
SIZE = (736, 1280)


def main() -> None:
    if not WEIGHTS.exists():
        sys.exit(f"missing {WEIGHTS}; see docs/dev-setup.md")
    model = YOLO(str(WEIGHTS))
    exported = Path(model.export(format="onnx", imgsz=list(SIZE), dynamic=False, simplify=False, opset=17, half=False, nms=False))
    OUT.mkdir(parents=True, exist_ok=True)
    target = OUT / "yolo26l-seg.onnx"
    shutil.move(str(exported), target)

    m = onnx.load(str(target))
    describe = lambda vs: {v.name: [d.dim_value or d.dim_param for d in v.type.tensor_type.shape.dim] for v in vs}
    info = {"inputs": describe(m.graph.input), "outputs": describe(m.graph.output),
            "metadata": {p.key: p.value for p in m.metadata_props}}
    print(json.dumps(info, indent=2))
    (OUT / "README.md").write_text(
        "# YOLO26-seg (large, COCO)\n\n"
        "Exported by `tools/export/export_yolo.py` from Ultralytics `yolo26l-seg.pt` (release v8.4.0).\n"
        "Licence: AGPL-3.0 (Ultralytics). Generated file, git-ignored.\n\n"
        f"```json\n{json.dumps(info, indent=2)}\n```\n",
        encoding="utf-8",
    )


if __name__ == "__main__":
    main()
