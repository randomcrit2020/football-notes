"""Export PnLCalib's keypoint and line HRNets to ONNX and check them against PyTorch.

    uv run --project tools/export tools/export/export_pnlcalib.py
"""

import hashlib
import sys

import numpy as np
import onnxruntime as ort
import torch

from pnlcalib_common import MODELS_OUT, REPO, load_models, frame_tensor


def export(model, path, n_out):
    dummy = torch.zeros(1, 3, 540, 960)
    kwargs = dict(input_names=["image"], output_names=["heatmaps"], opset_version=17)
    try:
        torch.onnx.export(model, dummy, str(path), dynamo=False, **kwargs)
    except TypeError:
        torch.onnx.export(model, dummy, str(path), **kwargs)
    print(f"exported {path.name}: {path.stat().st_size / 2**20:.1f} MiB, expected output [1,{n_out},270,480]")


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def main():
    MODELS_OUT.mkdir(parents=True, exist_ok=True)
    model, model_l = load_models()
    kp_path, lines_path = MODELS_OUT / "pnlcalib_kp.onnx", MODELS_OUT / "pnlcalib_lines.onnx"
    export(model, kp_path, 58)
    export(model_l, lines_path, 24)

    sample = sorted((REPO / "samples" / "frames").glob("*.png"))
    if not sample:
        sys.exit("no sample frames to verify with")
    x, _ = frame_tensor(sample[0])
    report = []
    for name, m, path in [("kp", model, kp_path), ("lines", model_l, lines_path)]:
        with torch.no_grad():
            ref = m(x).numpy()
        sess = ort.InferenceSession(str(path), providers=["CPUExecutionProvider"])
        out = sess.run(["heatmaps"], {"image": x.numpy()})[0]
        diff = float(np.abs(out - ref).max())
        argmax_same = float((out[0, :-1].reshape(out.shape[1] - 1, -1).argmax(1) ==
                             ref[0, :-1].reshape(ref.shape[1] - 1, -1).argmax(1)).mean())
        print(f"{name}: shape {out.shape}, max abs diff vs torch {diff:.3e}, per-channel argmax agreement {argmax_same:.2%}")
        report.append((name, path, out.shape, diff))

    readme = MODELS_OUT / "README.md"
    rows = "\n".join(
        f"| `{p.name}` | `[1,3,540,960]` | `{list(s)}` | {p.stat().st_size / 2**20:.0f} MiB | `{sha256(p)}` |"
        for _, p, s, _ in report
    )
    readme.write_text(f"""# PnLCalib ONNX models

Exported by `tools/export/export_pnlcalib.py` from the PnLCalib single-view weights.

- Source: https://github.com/mguti97/PnLCalib (weights: release v1.0.0, `SV_kp` and `SV_lines`)
- Weights licence: **CC BY 4.0**. Attribution: Marc Gutiérrez-Pérez and Antonio Agudo,
  "PnLCalib: Sports Field Registration via Points and Lines Optimization", arXiv:2404.08401.
- PnLCalib code is GPL-2.0-or-later; it is only imported by the export script, not shipped.

## Interface

- Input `image`: float32 `[1,3,540,960]`, RGB, values 0..1 (no mean/std normalisation).
  Frames of other sizes are resized to 960x540 first (bilinear).
- Output `heatmaps`: float32 `[1,C,270,480]`, softmax over channels (last channel = background).
  - `pnlcalib_kp.onnx`: C = 58 (57 keypoints + background)
  - `pnlcalib_lines.onnx`: C = 24 (23 line classes + background); each line channel has two
    peaks, one per extremity.
- Heatmap pixel (row, col) maps to 960x540 image coordinates (2*col, 2*row).

| File | Input | Output | Size | sha256 |
|---|---|---|---|---|
{rows}
""", encoding="utf-8")
    print(f"wrote {readme}")


if __name__ == "__main__":
    main()
