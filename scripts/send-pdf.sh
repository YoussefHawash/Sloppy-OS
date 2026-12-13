#!/bin/sh
# Transfer PDFs over the configured tablet SSH connection without overwriting.
set -eu
[ "$#" -gt 0 ] || { echo "Usage: $0 file.pdf [...]" >&2; exit 2; }
for path do
    test -f "$path"
    # Pass the basename as data, never interpolate it into a remote shell.
    name=$(basename -- "$path" | base64 -w0)
    ssh "${DECK_HOST:-tablet}" "python3 -c '
import base64, os, pathlib, shutil, sys, tempfile
name = os.fsdecode(base64.b64decode(sys.argv[1])).removesuffix(chr(10))
root = pathlib.Path.home() / \"Documents\"
root.mkdir(exist_ok=True)
if pathlib.Path(name).suffix.lower() != \".pdf\":
    sys.exit(\"Expected a PDF filename\")
with tempfile.NamedTemporaryFile(dir=root) as f:
    shutil.copyfileobj(sys.stdin.buffer, f)
    f.seek(0)
    if b\"%PDF-\" not in f.read(1024):
        sys.exit(\"Missing PDF header\")
    try:
        os.link(f.name, root / name)
    except FileExistsError:
        sys.exit(\"Already in Documents: \" + name)
print(name)
' '$name'" < "$path"
done
