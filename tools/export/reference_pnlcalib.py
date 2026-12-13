"""Run the original PnLCalib pipeline on sample frames and save reference outputs for the Rust port.

    uv run --project tools/export tools/export/reference_pnlcalib.py [frames_dir ...]

Writes samples/reference/pnlcalib/<stem>.json and <stem>-overlay.png (git-ignored with samples/).
"""

import copy
import json
import sys
import time
from pathlib import Path

import cv2
import numpy as np
import torch

from pnlcalib_common import REPO, frame_tensor, load_models

from utils.utils_calib import FramebyFrameCalib  # noqa: E402  (PnLCalib, via sys.path)
from utils.utils_heatmap import (  # noqa: E402
    complete_keypoints,
    coords_to_dict,
    get_keypoints_from_heatmap_batch_maxpool,
    get_keypoints_from_heatmap_batch_maxpool_l,
)
import inference as pnl_inference  # noqa: E402  (projection_from_cam_params, project)

KP_THRESHOLD = 0.3434
LINE_THRESHOLD = 0.7867
OUT = REPO / "samples" / "reference" / "pnlcalib"


def to_py(o):
    if isinstance(o, dict):
        return {str(k): to_py(v) for k, v in o.items()}
    if isinstance(o, (list, tuple)):
        return [to_py(v) for v in o]
    if isinstance(o, (np.floating, np.integer)):
        return o.item()
    if isinstance(o, np.ndarray):
        return o.tolist()
    if isinstance(o, torch.Tensor):
        return o.tolist()
    return o


def run_frame(path, model, model_l):
    x, (w_orig, h_orig) = frame_tensor(path)
    _, _, h, w = x.size()
    with torch.no_grad():
        heatmaps = model(x)
        heatmaps_l = model_l(x)

    kp_coords = get_keypoints_from_heatmap_batch_maxpool(heatmaps[:, :-1, :, :])
    line_coords = get_keypoints_from_heatmap_batch_maxpool_l(heatmaps_l[:, :-1, :, :])

    raw_kps = [
        {"index": c + 1, "x": kp_coords[0, c, 0, 0].item(), "y": kp_coords[0, c, 0, 1].item(),
         "score": kp_coords[0, c, 0, 2].item()}
        for c in range(kp_coords.size(1))
    ]
    raw_lines = [
        {"index": c + 1,
         "x1": line_coords[0, c, 0, 0].item(), "y1": line_coords[0, c, 0, 1].item(), "p1": line_coords[0, c, 0, 2].item(),
         "x2": line_coords[0, c, 1, 0].item(), "y2": line_coords[0, c, 1, 1].item(), "p2": line_coords[0, c, 1, 2].item()}
        for c in range(line_coords.size(1))
    ]

    kp_dict = coords_to_dict(kp_coords, threshold=KP_THRESHOLD)
    lines_dict = coords_to_dict(line_coords, threshold=LINE_THRESHOLD)
    kp_thresholded = copy.deepcopy(kp_dict[0])
    lines_thresholded = copy.deepcopy(lines_dict[0])
    kp_done, lines_done = complete_keypoints(kp_dict[0], lines_dict[0], w=w, h=h, normalize=True)

    result = {
        "frame": path.name,
        "image_size": [w_orig, h_orig],
        "network_size": [w, h],
        "thresholds": {"keypoints": KP_THRESHOLD, "lines": LINE_THRESHOLD},
        "raw_keypoints": raw_kps,
        "raw_lines": raw_lines,
        "keypoints_thresholded": kp_thresholded,
        "lines_thresholded": lines_thresholded,
        "keypoints_completed_normalized": copy.deepcopy(kp_done),
        "lines_normalized": copy.deepcopy(lines_done),
        "calibration": {},
    }

    best_P = None
    for refine in (False, True):
        cam = FramebyFrameCalib(iwidth=w_orig, iheight=h_orig, denormalize=True)
        cam.update(copy.deepcopy(kp_done), copy.deepcopy(lines_done))
        t0 = time.perf_counter()
        res = cam.heuristic_voting(refine_lines=refine)
        dt = time.perf_counter() - t0
        key = "pnl_refine" if refine else "base"
        if res is None:
            result["calibration"][key] = None
            continue
        P = pnl_inference.projection_from_cam_params(res)
        result["calibration"][key] = {
            "mode": res["mode"], "use_ransac": res["use_ransac"], "rep_err": res["rep_err"],
            "calib_plane": res["calib_plane"], "cam_params": res["cam_params"], "P": P,
            "solve_seconds": dt,
        }
        best_P = P

    frame = cv2.imread(str(path))
    if best_P is not None:
        frame = pnl_inference.project(frame, best_P)
    cv2.imwrite(str(OUT / f"{path.stem}-overlay.png"), frame)
    return to_py(result)


def main():
    dirs = [Path(a) for a in sys.argv[1:]] or [REPO / "samples" / "frames", REPO / "samples" / "frames-negative"]
    OUT.mkdir(parents=True, exist_ok=True)
    model, model_l = load_models()
    for d in dirs:
        for path in sorted(d.glob("*.png")):
            r = run_frame(path, model, model_l)
            (OUT / f"{path.stem}.json").write_text(json.dumps(r, indent=1), encoding="utf-8")
            n_kp = len(r["keypoints_thresholded"])
            n_l = len(r["lines_thresholded"])
            parts = []
            for key in ("base", "pnl_refine"):
                c = r["calibration"].get(key)
                if c is None:
                    parts.append(f"{key}: none")
                else:
                    cp = c["cam_params"]
                    pos = ", ".join(f"{v:.1f}" for v in cp["position_meters"])
                    parts.append(f"{key}: {c['mode']}/{c['use_ransac']} err {c['rep_err']:.2f} "
                                 f"f {cp['x_focal_length']:.0f} pos ({pos}) {c['solve_seconds']:.2f}s")
            print(f"{path.stem}: kps {n_kp}, lines {n_l} | " + " | ".join(parts), flush=True)


if __name__ == "__main__":
    main()
