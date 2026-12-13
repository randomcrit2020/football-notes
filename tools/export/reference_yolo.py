"""Reference YOLO26-seg detections from Ultralytics, to check the Rust decoder against.

Writes samples/reference/yolo26/<stem>.json with person and sports-ball boxes (source pixels)
and prints the raw ONNX rows for the first frame.

    uv run --project tools/export tools/export/reference_yolo.py samples/frames
"""

import json
import os
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
os.environ.setdefault("YOLO_CONFIG_DIR", str(HERE / ".cache" / "ultralytics"))
os.environ.setdefault("YOLO_AUTOINSTALL", "false")

import numpy as np  # noqa: E402
import onnxruntime as ort  # noqa: E402
from PIL import Image  # noqa: E402
from ultralytics import YOLO  # noqa: E402

ONNX = ROOT / "models" / "yolo26" / "yolo26l-seg.onnx"
OUT = ROOT / "samples" / "reference" / "yolo26"


def letterbox(img: Image.Image, h: int = 736, w: int = 1280):
    s = min(w / img.width, h / img.height)
    nw, nh = round(img.width * s), round(img.height * s)
    canvas = Image.new("RGB", (w, h), (114, 114, 114))
    px, py = (w - nw) // 2, (h - nh) // 2
    canvas.paste(img.resize((nw, nh), Image.BILINEAR), (px, py))
    return np.asarray(canvas, dtype=np.float32).transpose(2, 0, 1)[None] / 255.0, s, px, py


def main() -> None:
    inputs = [Path(a) for a in sys.argv[1:]] or [ROOT / "samples" / "frames"]
    frames = sorted(p for i in inputs for p in (i.glob("*.png") if i.is_dir() else [i]))
    OUT.mkdir(parents=True, exist_ok=True)
    model = YOLO(str(ONNX), task="segment")
    sess = ort.InferenceSession(str(ONNX), providers=["CPUExecutionProvider"])
    for n, f in enumerate(frames):
        res = model.predict(str(f), imgsz=(736, 1280), conf=0.25, classes=[0, 32], verbose=False)[0]
        dets = [{"class": int(c), "score": round(float(s), 4), "box": [round(float(v), 1) for v in b]}
                for b, s, c in zip(res.boxes.xyxy, res.boxes.conf, res.boxes.cls)]
        (OUT / f"{f.stem}.json").write_text(json.dumps(dets, indent=1))
        print(f"{f.stem}: {sum(d['class'] == 0 for d in dets)} people, {sum(d['class'] == 32 for d in dets)} balls")
        if n == 0:
            x, s, px, py = letterbox(Image.open(f).convert("RGB"))
            out0, out1 = sess.run(None, {"images": x})
            print("raw rows (letterbox scale", round(s, 4), "pad", px, py, "):")
            for row in out0[0][:3]:
                print("  ", np.round(row[:6], 2).tolist())
            print("  ultralytics first boxes:", dets[:2])


if __name__ == "__main__":
    main()
