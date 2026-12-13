#!/usr/bin/env python3
"""
VoiceClean Developer Offline Tool — Convert an RVC v2 PyTorch (.pth) voice checkpoint to ONNX (.onnx).

NOTE:
- Standalone developer utility ONLY. Never compiled by Rust, never bundled into the installer.
- Run this on your local machine (with PyTorch + RVC repo installed) to convert downloaded
  natural Chinese female `.pth` checkpoints into `.onnx` + sidecar `.json` for VoiceClean's
  `models/voices/` folder.

Usage:
    python3 tools/export_rvc_to_onnx.py \
        --pth /path/to/female_voice.pth \
        --out /path/to/female_voice.onnx \
        --rvc-repo /path/to/Retrieval-based-Voice-Conversion-WebUI \
        --default-pitch 12 \
        --display-name "自然中文女声"
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path


def parse_args() -> argparse.Namespace:
    p = argparse.ArgumentParser(
        description="Export an RVC v2 .pth voice checkpoint to VoiceClean-compatible ONNX + sidecar JSON."
    )
    p.add_argument("--pth", required=True, type=Path, help="Path to source RVC .pth checkpoint")
    p.add_argument("--out", required=True, type=Path, help="Output .onnx file path")
    p.add_argument(
        "--rvc-repo",
        type=Path,
        default=None,
        help="Path to local Retrieval-based-Voice-Conversion-WebUI checkout (for SynthesizerTrnMs*Onnx)",
    )
    p.add_argument("--display-name", default=None, help="Friendly voice name for VoiceClean UI")
    p.add_argument("--default-pitch", type=float, default=12.0, help="Default semitone shift (default: +12)")
    p.add_argument("--opset", type=int, default=17, help="ONNX opset version (default: 17)")
    return p.parse_args()


def main() -> int:
    args = parse_args()
    if not args.pth.is_file():
        print(f"ERROR: checkpoint not found: {args.pth}", file=sys.stderr)
        return 1

    try:
        import torch
    except ImportError:
        print("ERROR: PyTorch is required for offline .pth -> .onnx export.", file=sys.stderr)
        return 1

    if args.rvc_repo is not None:
        sys.path.insert(0, str(args.rvc_repo.resolve()))

    try:
        from infer.lib.infer_pack.models_onnx import (  # type: ignore
            SynthesizerTrnMs256NSFsid as RvcV1Onnx,
            SynthesizerTrnMs768NSFsid as RvcV2Onnx,
        )
    except ImportError as exc:
        print(
            "ERROR: Could not import RVC ONNX model definitions (`infer.lib.infer_pack.models_onnx`).\n"
            "Pass --rvc-repo /path/to/Retrieval-based-Voice-Conversion-WebUI.\n"
            f"Details: {exc}",
            file=sys.stderr,
        )
        return 1

    cpt = torch.load(args.pth, map_location="cpu", weights_only=False)
    config = list(cpt["config"])
    version = str(cpt.get("version", "v2")).lower()
    sr = int(cpt.get("sr", config[-1]))
    f0 = int(cpt.get("f0", 1))
    if f0 != 1:
        print("WARNING: non-f0 checkpoint detected; VoiceClean recommends f0=1 RVC v2 models.")

    is_v2 = version == "v2"
    hidden_dim = 768 if is_v2 else 256
    # Standard RVC ONNX export expects speaker embedding table size = 109 (or config[-3])
    net_g = (RvcV2Onnx if is_v2 else RvcV1Onnx)(*config, is_half=False)
    net_g.load_state_dict(cpt["weight"], strict=False)
    net_g.eval()
    if hasattr(net_g, "remove_weight_norm"):
        net_g.remove_weight_norm()

    test_frames = 200
    phone = torch.randn(1, test_frames, hidden_dim, dtype=torch.float32)
    phone_lengths = torch.tensor([test_frames], dtype=torch.int64)
    pitch = torch.randint(low=5, high=200, size=(1, test_frames), dtype=torch.int64)
    pitchf = torch.rand(1, test_frames, dtype=torch.float32) * 300.0
    ds = torch.tensor([0], dtype=torch.int64)
    rnd = torch.randn(1, 192, test_frames, dtype=torch.float32)

    args.out.parent.mkdir(parents=True, exist_ok=True)
    torch.onnx.export(
        net_g,
        (phone, phone_lengths, pitch, pitchf, ds, rnd),
        str(args.out),
        input_names=["phone", "phone_lengths", "pitch", "pitchf", "ds", "rnd"],
        output_names=["audio"],
        dynamic_axes={
            "phone": {1: "frames"},
            "pitch": {1: "frames"},
            "pitchf": {1: "frames"},
            "rnd": {2: "frames"},
            "audio": {2: "samples"},
        },
        opset_version=args.opset,
        do_constant_folding=True,
    )

    sidecar = {
        "displayName": args.display_name or args.out.stem,
        "defaultPitch": args.default_pitch,
        "sampleRate": sr,
        "notes": f"Exported from {args.pth.name} (RVC {version}, {sr}Hz, dim={hidden_dim})",
    }
    sidecar_path = args.out.with_suffix(".json")
    sidecar_path.write_text(json.dumps(sidecar, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")

    print(f"SUCCESS: Exported {args.out} ({sr}Hz, RVC {version}, dim={hidden_dim})")
    print(f"SUCCESS: Wrote sidecar metadata {sidecar_path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
