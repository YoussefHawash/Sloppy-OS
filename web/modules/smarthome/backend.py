"""Smart Home: passes a few fixed actions on to `assistant home-bridge`.

That helper (src/modules/smarthome/bridge.rs, sloppy-home.service) holds the switch keys
and SSH access. This server only reaches its socket, so it never sees either.
"""
import json
import os
import socket

from core import HttpError

SOCKET = os.environ.get("SLOPPY_WEB_HOME", "/run/sloppy-home/bridge.sock")


def ask(**request):
    try:
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
            s.settimeout(25)  # the longest action, SSH to a sleepy computer, gives up after 17 s
            s.connect(SOCKET)
            s.sendall(json.dumps(request).encode() + b"\n")
            with s.makefile("rb") as f:
                answer = json.loads(f.readline(1 << 20))
    except TimeoutError:
        raise HttpError(504, "The Smart Home helper on the tablet took too long to answer.")
    except (OSError, ValueError):
        raise HttpError(503, "The Smart Home helper on the tablet isn't running.")
    if "error" in answer:
        raise HttpError(502, answer["error"])
    return answer


def setup(app):
    @app.route("GET", "state")
    def state(req):
        return ask(op="state")

    @app.route("POST", "switch")
    def switch(req):
        b = req.json()
        if set(b) != {"device", "dp", "on"} or not isinstance(b["on"], bool) or not all(isinstance(b[k], str) and len(b[k]) <= 100 for k in ("device", "dp")):
            raise HttpError(400, "That isn't a valid switch command.")
        return ask(op="switch", **b)

    @app.route("POST", "(spotify|sleep|wake)")
    def act(req, op):
        device = req.json().get("device")
        if not isinstance(device, str) or not 0 < len(device) <= 100:
            raise HttpError(400, "Which device?")
        return ask(op=op, device=device)
