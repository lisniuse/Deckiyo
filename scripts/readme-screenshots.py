"""Export the English and Chinese README images from the CPUI test renders.

On Windows, with Pillow installed, set PILOTDECK_PREVIEWS to an empty directory,
run cargo test --locked --release, then run this script. Review the resulting
images before publishing. Never include an uncropped executable path.
"""
import os
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
PREVIEWS = Path(os.environ["PILOTDECK_PREVIEWS"])
OUTPUT = ROOT / "docs/screenshots"


def export(lang):
    def shot(name, source, size, crop=None):
        width, height = size
        path = PREVIEWS / f"{source}_{width}_{height}.raw"
        data = path.read_bytes()
        if len(data) != width * height * 4:
            raise ValueError(f"Unexpected dimensions for {source}")
        image = Image.frombytes("RGBA", size, data, "raw", "BGRA").convert("RGB")
        if crop:
            image = image.crop(crop)
        image.save(OUTPUT / f"{name}-{lang}.png", optimize=True)

    # Crop dialogs to keep small controls readable on the repository page.
    standard = (1180, 790)
    split = (1320, 810) if lang == "en" else (1370, 800)
    shot("split", f"split-{lang}", split)
    shot("handoff", f"handoff-{lang}", (1180, 800), (252, 54, 928, 746))
    pull = (900, 690) if lang == "en" else standard
    crop = (24, 30, 876, 660) if lang == "en" else (80, 45, 1100, 745)
    shot("pull-request", f"pull-overview-{lang}", pull, crop)
    shot("cli-updates", f"cli-daily-{lang}", (534, 498), (0, 0, 534, 248))
    for name in ("backends", "fonts", "settings", "output", "themes", "updates"):
        shot(name, f"guide{name}{lang}", standard)
    for name in ("chat", "search"):
        shot(name, f"guide{name}{lang}", (1200, 880))
    shot("home", f"guidehome{lang}", (1180, 860))
    shot("newchat", f"guidenewchat{lang}", (1180, 860), (0, 0, 275, 205))
    shot("folder-menu", f"guideworkspace{lang}", (1180, 860), (800, 0, 1075, 205))
    shot("jobs", f"guidejobs{lang}", (1180, 1280), (568, 0, 1180, 398))
    shot("deliverables", f"delivermenu{lang}", (1080, 780), (267, 227, 1061, 477))
    shot("inbox", f"attention-{lang}", standard)
    shot("workspace", f"workspace-{lang}", standard)
    rewind = (322, 131, 858, 659) if lang == "en" else (322, 144, 858, 646)
    shot("rewind", f"history-rewind-{lang}", standard, rewind)
    shot("skill-scan", f"skillscan{lang}", standard, (429, 139, 1169, 329))
    confirm = "prefs-model-confirm-en" if lang == "en" else "prefs-model-confirm"
    shot("agent-models", confirm, standard, (190, 115, 990, 675))
    shot("pi-chat", f"pi-guide-chat-{lang}", (1200, 840))
    shot("pi-settings", f"pi-guide-settings-{lang}", (1180, 840), (390, 140, 990, 478))
    shot("pi-presets", f"pi-guide-presets-{lang}", (1180, 840), (390, 140, 990, 594))
    shot("pi-model", f"pi-guide-model-{lang}", (1200, 1120), (336, 760, 1112, 1120))


if __name__ == "__main__":
    OUTPUT.mkdir(parents=True, exist_ok=True)
    for language in ("en", "zh"):
        export(language)
