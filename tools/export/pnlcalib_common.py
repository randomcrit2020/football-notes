"""Shared helpers: import PnLCalib from its git checkout in .cache (GPL-2.0-or-later, not vendored)."""

import sys
from pathlib import Path

import torch
import yaml

HERE = Path(__file__).resolve().parent
PNLCALIB = HERE / ".cache" / "PnLCalib"
WEIGHTS = HERE / ".cache" / "weights"
REPO = HERE.parent.parent
MODELS_OUT = REPO / "models" / "pnlcalib"

if not PNLCALIB.exists():
    sys.exit(f"PnLCalib checkout missing: git clone https://github.com/mguti97/PnLCalib {PNLCALIB}")
sys.path.insert(0, str(PNLCALIB))


def load_models():
    """Build both HRNets exactly as PnLCalib's inference.py does, on CPU, in eval mode."""
    from model.cls_hrnet import get_cls_net
    from model.cls_hrnet_l import get_cls_net as get_cls_net_l

    cfg = yaml.safe_load(open(PNLCALIB / "config" / "hrnetv2_w48.yaml"))
    cfg_l = yaml.safe_load(open(PNLCALIB / "config" / "hrnetv2_w48_l.yaml"))

    model = get_cls_net(cfg)
    model.load_state_dict(torch.load(WEIGHTS / "SV_kp", map_location="cpu"))
    model.eval()

    model_l = get_cls_net_l(cfg_l)
    model_l.load_state_dict(torch.load(WEIGHTS / "SV_lines", map_location="cpu"))
    model_l.eval()
    return model, model_l


def frame_tensor(path):
    """inference.py preprocessing: RGB, to_tensor (0..1), Resize((540, 960)) when not already 960 wide."""
    import torchvision.transforms as T
    import torchvision.transforms.functional as f
    from PIL import Image

    img = Image.open(path).convert("RGB")
    t = f.to_tensor(img).float().unsqueeze(0)
    if t.size()[-1] != 960:
        t = T.Resize((540, 960))(t)
    return t, img.size  # (W, H)
