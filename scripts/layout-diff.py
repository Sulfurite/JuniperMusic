"""Compare the WebView and Blitz layouts of the same screen.

Run both builds with JUNIPER_LAYOUT_DUMP set to one folder, open the same screen at the
same window size, press F9 in each, then:

    python scripts/layout-diff.py <folder> [--tolerance 1.5] [--limit 80]

Each element is compared by its size and its offset inside its parent, so one moved
container is reported once instead of once per descendant.
"""

import argparse
import pathlib


def load(path):
    boxes = {}
    for line in path.read_text(encoding="utf-8").splitlines():
        parts = line.split("\t")
        if len(parts) == 5:
            boxes[parts[0]] = tuple(float(value) for value in parts[1:])
    return boxes


def parent_box(boxes, path):
    while "/" in path:
        path = path.rsplit("/", 1)[0]
        if path in boxes:
            return boxes[path]
    return (0.0, 0.0, 0.0, 0.0)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("folder", type=pathlib.Path)
    parser.add_argument("--tolerance", type=float, default=1.5)
    parser.add_argument("--limit", type=int, default=80)
    args = parser.parse_args()
    web = load(args.folder / "webview.tsv")
    native = load(args.folder / "native.tsv")

    rows = []
    for path, (x, y, w, h) in web.items():
        if path not in native:
            continue
        nx, ny, nw, nh = native[path]
        px, py, _, _ = parent_box(web, path)
        qx, qy, _, _ = parent_box(native, path)
        offset = ((nx - qx) - (x - px), (ny - qy) - (y - py))
        size = (nw - w, nh - h)
        if max(map(abs, offset + size)) > args.tolerance:
            rows.append((path, (x, y, w, h), (nx, ny, nw, nh), offset, size))

    missing = [path for path in web if path not in native and path.rsplit("/", 1)[0] in native]
    extra = [path for path in native if path not in web and path.rsplit("/", 1)[0] in web]

    print(f"{len(web)} WebView boxes, {len(native)} native boxes, {len(rows)} differ")
    for path, wbox, nbox, offset, size in rows[: args.limit]:
        short = "/".join(part.split("#")[0] for part in path.split("/")[-3:])
        print(
            f"{short}\n    web {wbox[0]:.0f},{wbox[1]:.0f} {wbox[2]:.0f}x{wbox[3]:.0f}"
            f"  native {nbox[0]:.0f},{nbox[1]:.0f} {nbox[2]:.0f}x{nbox[3]:.0f}"
            f"  Δoffset {offset[0]:+.0f},{offset[1]:+.0f} Δsize {size[0]:+.0f},{size[1]:+.0f}"
        )
    for title, paths in (("Only in WebView", missing), ("Only in native", extra)):
        if paths:
            print(f"\n{title} ({len(paths)}):")
            for path in paths[:25]:
                print("   ", "/".join(part.split("#")[0] for part in path.split("/")[-3:]))


if __name__ == "__main__":
    main()
