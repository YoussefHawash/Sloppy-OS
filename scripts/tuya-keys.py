#!/usr/bin/env python3
"""Fetch the local keys of your Tuya / Smart Life devices (run once, on the PC).

The tablet talks to Tuya Wi-Fi switches directly on the LAN (TCP 6668), but every
message is encrypted with a per-device `local_key` that only Tuya's cloud knows.
This script logs in the same way Home Assistant's Tuya integration does (scan a
QR code with the Smart Life / Tuya Smart app, no developer account needed) and
writes the keys to smarthome-config.json.

Setup (once):
    python3 -m venv ~/.local/share/tuya-venv
    ~/.local/share/tuya-venv/bin/pip install tuya-device-sharing-sdk cryptography qrcode

Run:
    ~/.local/share/tuya-venv/bin/python scripts/tuya-keys.py <user-code>

The user code is in the Smart Life app: Me -> settings (gear) -> Account and
Security -> User Code. The switch must be paired in Smart Life or Tuya Smart.

A device's local_key changes whenever it is reset and paired again: run this again then.
"""
import json
import os
import sys
import time

import qrcode
from tuya_sharing import LoginControl, Manager

CLIENT_ID = "HA_3y9q4ak7g4ephrvke"  # Home Assistant's public client id
SCHEMA = "haauthorize"
OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "smarthome-config.json")


def main() -> None:
    user_code = sys.argv[1] if len(sys.argv) > 1 else input("Smart Life user code: ").strip()
    login = LoginControl()

    resp = login.qr_code(CLIENT_ID, SCHEMA, user_code)
    if not resp.get("success"):
        sys.exit(f"QR request failed: {resp}")
    token = resp["result"]["qrcode"]

    qr = qrcode.QRCode(border=2)
    qr.add_data(f"tuyaSmart--qrLogin?token={token}")
    qr.print_ascii(invert=True)
    if len(sys.argv) > 2:  # optional: also save the QR as a PNG (needs pillow)
        qr.make_image().save(sys.argv[2])
        print(f"QR saved to {sys.argv[2]}")
    print("Scan this with the Smart Life app (scan button, top right of the Home tab), then confirm.",
          flush=True)

    for _ in range(300):  # about 10 minutes
        ok, info = login.login_result(token, CLIENT_ID, user_code)
        if ok:
            break
        time.sleep(2)
    else:
        sys.exit("Timed out waiting for the QR scan.")

    manager = Manager(CLIENT_ID, user_code, info["terminal_id"], info["endpoint"], info)
    manager.update_device_cache()

    devices = []
    for d in manager.device_map.values():
        # local_strategy maps the DP number used on the LAN to the cloud code (e.g. 1 -> switch_1).
        dps = {str(dp): s.get("status_code") for dp, s in (d.local_strategy or {}).items()}
        devices.append({
            "id": d.id,
            "name": d.name,
            "local_key": d.local_key,
            "ip": d.ip,  # this is the public IP the cloud saw; the tablet finds the LAN IP itself
            "category": d.category,
            "product_id": d.product_id,
            "product_name": d.product_name,
            "online": d.online,
            "dps": dps,
            "status": d.status,
        })
        print(f"{d.name:30} {d.id}  {d.category:6} {d.product_name}  dps={dps}")

    with open(OUT, "w") as f:
        json.dump({"devices": devices}, f, indent=2)
    os.chmod(OUT, 0o600)
    print(f"\nWrote {len(devices)} device(s) to {os.path.normpath(OUT)}")

    # Log this terminal out again so the token does not linger in the account.
    try:
        manager.unload()
    except Exception:
        pass


if __name__ == "__main__":
    main()
