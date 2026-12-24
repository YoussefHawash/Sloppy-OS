#!/usr/bin/env python3
"""Sloppy Web: a personal web app served by the tablet. See web/README.md."""
import logging
import os
import signal
import sys
import threading
from pathlib import Path

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
import core  # noqa: E402

if __name__ == "__main__":
    logging.basicConfig(level=logging.INFO, format="%(levelname)s %(message)s", stream=sys.stderr)
    state = os.environ.get("STATE_DIRECTORY") or os.environ.get("SLOPPY_WEB_STATE") or str(Path.home() / ".local/state/sloppy-web")
    app = core.App(state, os.environ.get("SLOPPY_WEB_CONTENT"))
    port = int(os.environ.get("PORT", "8080"))
    # Loopback only: tailscaled brings the tailnet's connections here, and the
    # home Wi-Fi can't reach it.
    server = core.serve(app, "127.0.0.1", port)
    signal.signal(signal.SIGTERM, lambda *_: threading.Thread(target=server.shutdown).start())
    core.log.info("listening on 127.0.0.1:%d with %s", port, ", ".join(m["id"] for m in app.modules))
    server.serve_forever()
