"""Portable S2 fixtures. No customer workbook or spreadsheet engine required."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "devices/scripts"))
import product_spec as s2

BOOK = '<workbook xmlns:r="urn:test"><sheets><sheet name="Spec" r:id="s"/></sheets></workbook>'
RELS = '<Relationships><Relationship Id="s" Type="x/worksheet" Target="worksheets/a.xml"/></Relationships>'
SHEET = """<worksheet xmlns:r="urn:test"><sheetData>
<row r="2"><c r="C2" t="s"><v>0</v></c><c r="B2" t="inlineStr"><is><t>规格</t></is></c>
<c r="D2" t="inlineStr"><is><t>备注</t></is></c></row>
<row r="3"><c r="B3" t="inlineStr"><is><t>音量</t></is></c><c r="C3"><v>0</v></c>
<c r="D3" t="inlineStr"><is><t>仅静音时</t></is></c></row>
</sheetData></worksheet>"""
STRINGS = '<sst><si><r><t>指</t></r><r><t>标</t></r></si></sst>'


class ProductSpec(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.source = self.root / "private.xlsx"
        self.out = self.root / "review"

    def workbook(self, sheet=SHEET, rels=RELS, extra=None):
        with zipfile.ZipFile(self.source, "w") as z:
            for name, data in {"workbook.xml": BOOK, "_rels/workbook.xml.rels": rels,
                               "sharedStrings.xml": STRINGS, "worksheets/a.xml": sheet,
                               **(extra or {})}.items():
                z.writestr("xl/" + name, data)
        return self.source

    def run_cli(self, operation, expected):
        p = subprocess.run([sys.executable, "-B", s2.__file__, operation, self.source, self.out],
                           capture_output=True, text=True)
        self.assertEqual(p.returncode, expected, p.stderr)
        self.assertNotIn("音量", p.stdout + p.stderr)
        self.assertNotIn("private.xlsx", p.stdout + p.stderr)

    def test_trace_preserves_zero_notes_and_column_order(self):
        spec, trace, gaps = s2.extract(self.workbook())
        r, = spec["requirements"]
        self.assertEqual((r["value"], r["note"]), ("0", "仅静音时"))
        self.assertEqual(trace[r["id"]]["cells"]["value"], "C3")
        self.assertEqual(gaps, [])

    def test_attachment_placeholder_is_not_a_missing_requirement(self):
        obj = '<oleObject r:id="p"><anchor><from><col>2</col><row>2</row></from></anchor></oleObject>'
        sheet = SHEET.replace('<c r="C3"><v>0</v></c>', '').replace(
            '</worksheet>', obj + '<oleObject r:id="p"/></worksheet>')
        rel = '<Relationships><Relationship Id="p" Type="x/oleObject" Target="../embeddings/a.bin"/></Relationships>'
        spec, trace, gaps = s2.extract(self.workbook(sheet, extra={
            "worksheets/_rels/a.xml.rels": rel, "embeddings/a.bin": b"opaque"}))
        self.assertEqual(len(spec["objects"]), 1)
        self.assertEqual(spec["requirements"][0]["objects"], ["OBJ-001"])
        self.assertEqual(trace["OBJ-001"]["anchor"], "C3")
        self.assertEqual([g["reason"] for g in gaps], ["review-object"])

    def test_formula_is_not_a_verified_value(self):
        sheet = SHEET.replace('<v>0</v></c>\n', '<f>1+2</f><v>0</v></c>\n')
        spec, _, gaps = s2.extract(self.workbook(sheet))
        self.assertEqual(spec["requirements"][0]["value"], "")
        self.assertIn("formula", {g["reason"] for g in gaps})

    def test_test_plan_is_not_a_pass(self):
        sheet = """<worksheet><sheetData><row r="1"><c r="A1" t="str"><v>测试项目</v></c>
        <c r="B1" t="str"><v>测试条件</v></c><c r="C1" t="str"><v>判定标准</v></c></row>
        <row r="2"><c r="A2" t="str"><v>耐久</v></c><c r="B2" t="str"><v>100次</v></c></row>
        </sheetData></worksheet>"""
        spec, _, gaps = s2.extract(self.workbook(sheet))
        self.assertFalse(spec["requirements"])
        self.assertEqual(spec["test_plan"][0]["condition"], "100次")
        self.assertEqual(gaps[0]["reason"], "missing-criterion")

    def test_missing_value_does_not_inherit_previous_row(self):
        extra = '<row r="4"><c r="B4" t="str"><v>音量</v></c></row>'
        spec, _, flags = s2.extract(self.workbook(SHEET.replace("</sheetData>", extra + "</sheetData>")))
        self.assertEqual(spec["requirements"][1]["value"], "")
        self.assertEqual({g["reason"] for g in flags}, {"missing-value", "repeated-label"})

    def test_test_plan_alone_is_not_evidence_for_a_requirement(self):
        spec = {"requirements": [], "sha256": "digest"}
        review = {"features": {}, "sha256": "digest", "findings": [
            {"kind": "requirement", "text": "unfounded", "refs": ["TEST-001"]}]}
        with self.assertRaises(ValueError):
            s2.check_review(review, spec, {"TEST-001": {}})

    def test_object_citation_needs_location_and_matching_source(self):
        spec = {"requirements": [], "sha256": "digest"}
        finding = {"kind": "question", "text": "版本待核", "refs": ["OBJ-001"]}
        review = {"features": {}, "sha256": "digest", "findings": [finding]}
        with self.assertRaises((ValueError, KeyError)):
            s2.check_review(review, spec, {"OBJ-001": {}})
        finding["location"] = "p1"
        self.assertEqual(s2.check_review(review, spec, {"OBJ-001": {}}), 1)
        review["sha256"] = "other"
        with self.assertRaises(ValueError):
            s2.check_review(review, spec, {"OBJ-001": {}})

    def test_repository_output_is_rejected_before_reading_input(self):
        with self.assertRaises(ValueError):
            s2.run("prepare", self.source, s2.ROOT / "private")

    def test_external_worksheet_fails_closed(self):
        with self.assertRaises(ValueError):
            s2.extract(self.workbook(rels=RELS.replace('Id="s"', 'Id="s" TargetMode="External"')))

    def test_invalid_shared_string_does_not_wrap(self):
        with self.assertRaises(ValueError):
            s2.extract(self.workbook(SHEET.replace("<v>0", "<v>-1")))

    def test_unrecognized_input_does_not_pass(self):
        self.workbook(SHEET.replace("规格", "other"))
        self.run_cli("prepare", 2)
        self.assertFalse(self.out.exists())

    def test_new_directory_only_and_stale_or_tampered_trace(self):
        self.workbook()
        self.run_cli("prepare", 0)
        self.run_cli("prepare", 2)
        self.run_cli("check", 3)
        trace = self.out / "spec_trace.json"
        original = trace.read_bytes()
        trace.write_text("{}")
        self.run_cli("check", 2)
        trace.write_bytes(original)
        self.workbook(SHEET.replace("音量", "音调"))
        self.run_cli("check", 2)

    def test_review_covers_source_and_rejects_orphans(self):
        self.workbook()
        self.run_cli("prepare", 0)
        spec = json.loads((self.out / "spec.json").read_text())
        path = self.out / "review.json"
        review = {"sha256": spec["sha256"], "features": {"F-001": {
            "name": "声音", "requirements": ["REQ-001"]}}, "findings": []}
        path.write_text(json.dumps(review))
        self.run_cli("check", 0)
        review["findings"].append({"kind": "question", "text": "待定", "refs": ["REQ-001"]})
        path.write_text(json.dumps(review))
        self.run_cli("check", 3)
        review["findings"][0]["refs"] = ["REQ-002"]
        path.write_text(json.dumps(review))
        self.run_cli("check", 2)
        review.update(features={}, findings=[])
        path.write_text(json.dumps(review))
        self.run_cli("check", 2)
