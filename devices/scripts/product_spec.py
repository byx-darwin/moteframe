"""S2: capture XLSX requirements and verify a private, source-linked review."""
import argparse
import hashlib
import json
from pathlib import Path, PurePosixPath
import posixpath
import re
import sys
from xml.etree import ElementTree as ET
import zipfile
import zlib

ROOT = Path(__file__).resolve().parents[2]
FILES = ("spec.json", "spec_trace.json", "uncovered.json")
TABLES = {
    "requirements": ({"name", "value"}, {"规格": "name", "指标": "value", "备注": "note"}),
    "test_plan": ({"name", "condition", "criterion"},
                  {"序号": "number", "测试类别": "category", "测试项目": "name", "测试目的": "purpose",
                   "参照标准": "standard", "测试条件": "condition", "判定标准": "criterion"}),
}


def require(condition):
    if not condition:
        raise ValueError("unsupported or inconsistent input")


def unique(items):
    result = {}
    for key, value in items:
        require(key not in result)
        result[key] = value
    return result


def column(index):
    require(0 <= index < 16384)
    name = ""
    while index >= 0:
        index, digit = divmod(index, 26)
        name = chr(65 + digit) + name
        index -= 1
    return name


def attr(node, name):
    return next((v for k, v in node.attrib.items() if k.split("}")[-1] == name), None)


class Workbook:
    """Read only bounded local parts. Never resolve links or activate embedded files."""

    def __init__(self, archive):
        self.zip = archive
        files = archive.infolist()
        require(len(files) <= 4096 and len(set(archive.namelist())) == len(files))
        self.remaining = 64 * 1024 * 1024
        self.strings = []
        if "xl/sharedStrings.xml" in archive.namelist():
            self.strings = [self.text(node) for node in self.xml("xl/sharedStrings.xml").findall("{*}si")]

    def xml(self, path):
        size = self.zip.getinfo(path).file_size
        require(size <= min(self.remaining, 12 * 1024 * 1024))
        self.remaining -= size
        raw = self.zip.read(path)
        require(b"\x00" not in raw and b"<!DOCTYPE" not in raw.upper())
        return ET.fromstring(raw)

    def relations(self, part):
        p = PurePosixPath(part)
        path = str(p.parent / "_rels" / (p.name + ".rels"))
        if path not in self.zip.namelist():
            return {}
        links = {}
        for rel in self.xml(path):
            key, target = rel.attrib["Id"], rel.attrib["Target"]
            require(key not in links)
            if rel.get("TargetMode") == "External":
                links[key] = None
                continue
            resolved = posixpath.normpath(posixpath.join(str(p.parent), target)).lstrip("/")
            require(resolved.startswith("xl/"))
            links[key] = resolved
        return links

    @staticmethod
    def text(node):
        return "".join(t.text or "" for t in node.findall("{*}t") + node.findall("{*}r/{*}t")).strip()

    def value(self, cell):
        kind = cell.get("t", "n")
        if cell.find("{*}f") is not None or kind == "e":
            return "", "formula" if kind != "e" else "cell-error"
        if kind == "inlineStr":
            return self.text(cell.find("{*}is")), None
        val = (cell.findtext("{*}v") or "").strip()
        if kind == "s":
            require(val.isdecimal() and int(val) < len(self.strings))
            return self.strings[int(val)], None
        require(kind in ("str", "n", "b", "d"))
        return val, None

    def objects(self, sheet, links):
        # Choice and Fallback often refer to the same OLE object.
        seen = set()
        for obj in sheet.findall(".//{*}oleObject"):
            key = attr(obj, "id")
            if key in seen:
                continue
            seen.add(key)
            target = links[key]
            if target is not None:
                self.zip.getinfo(target)
            yield "ole", obj.find(".//{*}from"), target is None
        for drawing in sheet.findall("{*}drawing"):
            part = links[attr(drawing, "id")]
            require(part is not None)
            for anchor in self.xml(part):
                if anchor.find("{*}pic") is not None:
                    blip = anchor.find(".//{*}blip")
                    image = attr(blip, "embed") if blip is not None else None
                    yield "picture", anchor.find("{*}from"), not image


def table(values):
    for kind, (needed, labels) in TABLES.items():
        if needed <= {labels.get(v) for v in values.values()}:
            return kind, unique((labels[v], col) for col, v in values.items() if v in labels)
    return None


def capture(book, name, part, spec, trace, gaps):
    sheet = book.xml(part)
    links = book.relations(part)
    objects = {}
    for kind, origin, external in book.objects(sheet, links):
        key = f"OBJ-{len(spec['objects']) + 1:03d}"
        anchor = None
        if origin is not None:
            row = int(origin.findtext("{*}row")) + 1
            require(1 <= row <= 1048576)
            anchor = column(int(origin.findtext("{*}col"))) + str(row)
            objects.setdefault(anchor, []).append(key)
        spec["objects"].append(dict(id=key, kind=kind, external=external))
        trace[key] = dict(sheet=name, anchor=anchor)
        gaps.append(dict(ref=key, reason="review-object"))
    if None in links.values():
        gaps.append(dict(sheet=name, reason="external-link-not-followed"))
    if sheet.find("{*}sheetData") is None:
        raise ValueError("missing worksheet data")
    active = None
    seen = set()
    names = {}
    for row in sheet.findall("{*}sheetData/{*}row"):
        number = row.attrib["r"]
        require(number.isdecimal() and 1 <= int(number) <= 1048576 and number not in seen)
        seen.add(number)
        cells = {}
        for cell in row.findall("{*}c"):
            ref = cell.attrib["r"]
            pos = re.fullmatch(r"([A-Z]{1,3})([1-9]\d*)", ref)
            require(pos and pos[2] == number and pos[1] not in cells)
            val, problem = book.value(cell)
            if problem:
                gaps.append(dict(sheet=name, cell=ref, reason=problem))
            cells[pos[1]] = val
        if not any(cells.values()):
            continue
        header = table(cells)
        if header:
            active = header
            continue
        if not active:
            spec["context"].append(dict(sheet=name, row=number, cells={k: v for k, v in cells.items() if v}))
            continue
        kind, cols = active
        values = {field: cells.get(col, "") for field, col in cols.items()}
        if not values["name"]:
            gaps.append(dict(sheet=name, row=number, reason="no-label"))
            continue
        for col, val in cells.items():
            if val and col not in cols.values():
                gaps.append(dict(sheet=name, cell=col + number, reason="unmapped-column"))
        prefix = "REQ" if kind == "requirements" else "TEST"
        key = f"{prefix}-{len(spec[kind])+1:03d}"
        refs = {field: col + number for field, col in cols.items()}
        trace[key] = dict(sheet=name, cells=refs)
        if kind == "requirements":
            values["objects"] = objects.get(refs["value"], [])
            if not values["value"] and not values["objects"]:
                gaps.append(dict(ref=key, reason="missing-value"))
            if values["name"] in names:
                gaps.append(dict(ref=key, other=names[values["name"]], reason="repeated-label"))
            names[values["name"]] = key
        else:
            for field in ("condition", "criterion"):
                if not values[field]:
                    gaps.append(dict(ref=key, reason="missing-" + field))
        spec[kind].append(dict(id=key, **values))
    if active is None:
        gaps.append(dict(sheet=name, reason="no-supported-table"))


def extract(path):
    """Build a reproducible capture without consulting formula caches or outside data."""
    with path.open("rb") as source:
        digest = hashlib.sha256()
        for block in iter(lambda: source.read(65536), b""):
            digest.update(block)
        spec = dict(version=1, sha256=digest.hexdigest(), sheets=[], requirements=[],
                    test_plan=[], objects=[], context=[])
        trace, gaps = {}, []
        with zipfile.ZipFile(source) as archive:
            book = Workbook(archive)
            main = "xl/workbook.xml"
            links = book.relations(main)
            for sheet in book.xml(main).findall("{*}sheets/{*}sheet"):
                name = sheet.attrib["name"]
                require(name and name not in spec["sheets"])
                spec["sheets"].append(name)
                if sheet.get("state", "visible") != "visible":
                    gaps.append(dict(sheet=name, reason="hidden-sheet"))
                    continue
                part = links[attr(sheet, "id")]
                require(part and part.startswith("xl/worksheets/"))
                capture(book, name, part, spec, trace, gaps)
        require(spec["requirements"] or spec["test_plan"])
        return spec, trace, gaps


def read_json(path):
    require(path.is_file() and not path.is_symlink() and path.stat().st_size <= 64 * 1024 * 1024)
    return json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=unique)


def check_review(review, spec, trace):
    """Validate references and coverage. Semantic judgments remain with the reviewer."""
    require(set(review) == {"sha256", "features", "findings"} and review["sha256"] == spec["sha256"])
    requirements = {item["id"] for item in spec["requirements"]}
    covered = set()
    for key, feature in review["features"].items():
        require(re.fullmatch(r"F-[0-9]{3,}", key) and feature["name"].strip())
        ids = feature["requirements"]
        require(isinstance(ids, list) and ids and len(ids) == len(set(ids)))
        covered.update(ids)
    require(covered == requirements and isinstance(review["findings"], list))
    pending = 0
    for item in review["findings"]:
        refs = item["refs"]
        require(isinstance(refs, list) and refs and len(set(refs)) == len(refs) and set(refs) <= trace.keys())
        if item["kind"] == "requirement":
            require(any(ref.startswith(("REQ-", "OBJ-")) for ref in refs))
        require(item["kind"] in {"requirement", "question", "conflict", "test-link"} and item["text"].strip())
        if any(ref.startswith("OBJ-") for ref in refs):
            require(item["location"].strip())
        if item["kind"] == "test-link":
            require(requirements.intersection(refs) and any(ref.startswith("TEST-") for ref in refs))
        pending += item["kind"] in {"question", "conflict"}
    return pending


def run(operation, source, out):
    dest = out.resolve()
    require(dest != ROOT and ROOT not in dest.parents and not out.is_symlink())
    require(operation in ("prepare", "check"))
    spec, trace, gaps = extract(source)
    generated = dict(zip(FILES, (spec, trace, gaps)))
    summary = {key: len(spec[key]) for key in ("sheets", "requirements", "test_plan", "objects")}
    summary["flags"] = len(gaps)
    if operation == "prepare":
        out.mkdir(mode=0o700)
        for name, data in generated.items():
            with (out / name).open("x", encoding="utf-8") as f:
                json.dump(data, f, ensure_ascii=False, indent=2)
                f.write("\n")
        return dict(summary, status="prepared"), 0
    for name, expected in generated.items():
        require(read_json(out / name) == expected)
    path = out / "review.json"
    require(not path.is_symlink())
    if not path.exists():
        return dict(summary, status="needs-review"), 3
    review = read_json(path)
    pending = check_review(review, spec, trace)
    summary.update(features=len(review["features"]), findings=len(review["findings"]), open_questions=pending)
    if pending or gaps or not spec["requirements"]:
        return dict(summary, status="partial"), 3
    return dict(summary, status="consistent"), 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("operation", choices=["prepare", "check"])
    parser.add_argument("source", type=Path, help="local XLSX with Chinese specification or test headers")
    parser.add_argument("directory", type=Path, help="private directory outside checkout, new for prepare")
    args = parser.parse_args()
    try:
        summary, code = run(args.operation, args.source, args.directory)
    except (OSError, ValueError, KeyError, AttributeError, TypeError, RuntimeError, zipfile.BadZipFile,
            ET.ParseError, OverflowError, zlib.error):
        parser.error("check XLSX format, local links, private directory, evidence and review references")
    print(json.dumps(summary, sort_keys=True))
    return code


if __name__ == "__main__":
    sys.exit(main())
