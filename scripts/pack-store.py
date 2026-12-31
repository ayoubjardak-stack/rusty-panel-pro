#!/usr/bin/env python3
"""Pack games/ and examples/extensions/ into store/, where every panel downloads them from.

Run it after changing a game or an extension, then commit store/ too:  python3 scripts/pack-store.py
"""
import hashlib, json, pathlib, zipfile

root = pathlib.Path(__file__).resolve().parent.parent
store = root / "store"
store.mkdir(exist_ok=True)
items = []


def pack(folder, kind, about):
    name = f"{about['id']}-{about['version']}.zip"
    with zipfile.ZipFile(store / name, "w", zipfile.ZIP_DEFLATED) as z:
        for p in sorted(p for p in folder.iterdir() if p.is_file()):
            data = p.read_bytes()
            if p.suffix != ".png":
                data = data.replace(b"\r\n", b"\n")
            info = zipfile.ZipInfo(p.name, (2026, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            info.external_attr = 0o644 << 16
            z.writestr(info, data)
    data = (store / name).read_bytes()
    item = {"kind": kind, "id": about["id"], "name": about["name"], "version": about["version"]}
    for k in ("author", "description", "note"):
        item[k] = about.get(k, "")
    item.update(arch=about.get("arch", []), file=name, sha256=hashlib.sha256(data).hexdigest(), size=len(data))
    items.append(item)


for folder, kind, about in (("games", "game", "game.json"), ("examples/extensions", "panel", "extension.json")):
    if not (root / folder).is_dir():
        continue
    for f in sorted((root / folder).iterdir()):
        if (f / about).exists():
            pack(f, kind, json.loads((f / about).read_text("utf-8")))

keep = {i["file"] for i in items} | {"index.json"}
for p in store.iterdir():
    if p.name not in keep:
        p.unlink()
(store / "index.json").write_text(json.dumps({"extensions": items}, indent=2, ensure_ascii=False) + "\n", "utf-8")
print("\n".join(f"{i['file']}  {i['size']} bytes" for i in items))
