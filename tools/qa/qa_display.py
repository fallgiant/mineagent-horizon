"""Private agentdesk display allowlist for audited native QA clients."""
import json
import os
from pathlib import Path
import re


def check(ok, message):
    if not ok:
        raise RuntimeError(message)


USER_RUNTIME = Path("/run/user") / str(os.getuid())


def private_display(runtime=USER_RUNTIME):
    """Only accept the live, private Sway desk described by agentdesk env."""
    sway = Path(os.environ.get("SWAYSOCK", ""))
    desk = sway.parent
    check(desk.parent == runtime/"agentdesk" and desk.name.isdecimal()
          and int(desk.name) >= 2 and sway.name == "sway.sock" and desk.resolve() == desk
          and desk.stat().st_uid == os.getuid() and not desk.stat().st_mode & 0o077,
          "Expected private agentdesk environment")
    metadata = desk/"env.json"
    check(metadata.is_file() and not metadata.is_symlink() and metadata.stat().st_uid == os.getuid(),
          "Invalid agentdesk metadata")
    info = json.loads(metadata.read_text())
    display = os.environ.get("DISPLAY", "")
    wayland = os.environ.get("WAYLAND_DISPLAY", "")
    check(info.get("desk") == desk.name and info.get("SWAYSOCK") == str(sway)
          and re.fullmatch(r":[0-9]+", display) and display == info.get("DISPLAY")
          and re.fullmatch(r"wayland-[0-9]+", wayland) and wayland == info.get("WAYLAND_DISPLAY"),
          "Display does not match private agentdesk")
    for path in (sway, runtime/wayland):
        check(path.is_socket() and not path.is_symlink() and path.stat().st_uid == os.getuid(),
              "Missing private agentdesk socket")
    # An absolute Wayland socket preserves the client's isolated XDG_RUNTIME_DIR.
    return dict(WAYLAND_DISPLAY=str(runtime/wayland), DISPLAY=display,
                XDG_SESSION_TYPE="wayland", LP_NUM_THREADS="2", RAYON_NUM_THREADS="2",
                LIBGL_ALWAYS_SOFTWARE="1")
