#!/usr/bin/env python3
import contextlib
import io
import os
import subprocess
import tempfile
import unittest

import no_comments as nc

WHY = "// why"
YES = "// yes"
DOC = "/// Doc."
NOTE = "# note"
HASH_WHY = "# why"
INNER = "//! why"
CPP = "a.cpp"
QML = "A.qml"


def found(path, text):
    return [text[s:e] for s, e in nc.offences(path, text)]


class Rust(unittest.TestCase):
    def test_line_doc_and_block_comments_found(self):
        text = "//! crate\n/// item\nfn f() {} // tail\n/* a /* nested */ b */\nfn g() {}\n"
        self.assertEqual(found("a.rs", text), ["/// item", "// tail", "/* a /* nested */ b */"])

    def test_strings_chars_and_lifetimes_hide_nothing(self):
        text = 'fn f<\'a>(x: &\'a str) -> char { let _ = "//"; let _ = r#"/* " */"#; let _ = b"//"; \'"\' }\n'
        self.assertEqual(found("a.rs", text), [])

    def test_comment_after_char_literal_found(self):
        self.assertEqual(found("a.rs", "let c = '\"'; // x\n"), ["// x"])

    def test_slash_after_block_is_division_in_rust(self):
        self.assertEqual(found("a.rs", "let n = { 4 } / 2; // half\n"), ["// half"])

    def test_spdx_only_on_first_line(self):
        text = "// SPDX-License-Identifier: GPL-3.0-or-later\n// SPDX-License-Identifier: MIT\n"
        self.assertEqual(found("a.rs", text), ["// SPDX-License-Identifier: MIT"])

    def test_bare_nosonar_kept_explained_one_found(self):
        text = "a(); // NOSONAR\nb(); // NOSONAR: why\n"
        self.assertEqual(found("a.rs", text), ["// NOSONAR: why"])

    def test_api_docs_kept_private_docs_found(self):
        text = (
            "/// A.\npub struct A {\n    /// Field.\n    pub x: u8,\n    /// Private.\n    y: u8,\n}\n"
            "/// Private fn.\nfn f() {}\n/// Crate.\npub(crate) fn g() {}\n"
            "/// Kind.\npub enum K {\n    /// One.\n    One,\n    /// Two.\n    Two {\n        /// Size.\n        size: u8,\n    },\n}\n"
            "/// Trait.\npub trait T {\n    /// Method.\n    fn m(&self);\n}\n"
            "/// Attr.\n#[derive(Debug)]\npub struct B;\n//! Inner.\n"
        )
        self.assertEqual(found("a.rs", text), ["/// Private.", "/// Private fn.", "/// Crate."])

    def test_inner_doc_in_test_and_fuzz_crates_found(self):
        text = INNER + "\nfn f() {}\n"
        self.assertEqual(found("crates/c/tests/t.rs", text), [INNER])
        self.assertEqual(found("crates/c/tests/common/mod.rs", text), [INNER])
        self.assertEqual(found("crates/c/fuzz/fuzz_targets/t.rs", text), [INNER])
        self.assertEqual(found("crates/c/src/tests.rs", text), [])
        self.assertEqual(found("crates/c/examples/e.rs", text), [])

    def test_api_doc_kept_above_plain_comment_and_attribute(self):
        text = "/// Doc.\n// why\n#[derive(Debug)]\npub struct A;\n"
        self.assertEqual(found("a.rs", text), [WHY])

    def test_plain_comment_above_pub_item_found(self):
        self.assertEqual(found("a.rs", "// why\npub fn f() {}\n"), [WHY])

    def test_closed_enum_or_string_brace_does_not_scope_fields(self):
        field = "struct S {\n    /// Doc.\n    x: u8,\n}\n"
        self.assertEqual(found("a.rs", "enum E {\n    V,\n}\n" + field), [DOC])
        self.assertEqual(found("a.rs", 'const A: &str = "enum {";\n' + field), [DOC])

    def test_variant_doc_kept_below_where_clause(self):
        self.assertEqual(found("a.rs", "pub enum E<T>\nwhere\n    T: Copy,\n{\n    /// One.\n    One(T),\n}\n"), [])

    def test_doc_after_safety_comment_is_no_safety(self):
        self.assertEqual(found("a.rs", "// SAFETY: x\n/// Doc.\nfn f() {}\n"), [DOC])

    def test_safety_comment_kept_plain_comment_found(self):
        text = "// SAFETY: fd is ours,\n// open until here.\nunsafe { close(fd) };\n// why\nlet x = 1;\n"
        self.assertEqual(found("a.rs", text), [WHY])
        self.assertEqual(found("a.rs", "// Note: SAFETY: x\nunsafe { f() };\n"), ["// Note: SAFETY: x"])

    def test_safety_section_kept_only_above_pub_unsafe_fn(self):
        kept = "/// # Safety\n/// `p` is live.\npub unsafe fn f(p: *mut u8) {}\n"
        self.assertEqual(found("a.rs", kept), [])
        self.assertEqual(found("a.rs", "/// # Safety\n/// `p` is live.\nunsafe fn f() {}\n"), ["/// # Safety", "/// `p` is live."])
        exported = '/// # Safety\n/// C runtime calls it.\n#[no_mangle]\npub unsafe extern "C" fn main() {}\n'
        self.assertEqual(found("a.rs", exported), [])


class Qml(unittest.TestCase):
    def test_lupdate_source_text_kept(self):
        text = 'Label {\n    //% "Copy"\n    text: qsTrId("vuo-copy") // id\n}\n'
        self.assertEqual(found(QML, text), ["// id"])

    def test_lupdate_marker_is_js_only(self):
        self.assertEqual(found("a.rs", '//% "x"\n'), ['//% "x"'])
        self.assertEqual(found(QML, '//%"x"\n'), ['//%"x"'])

    def test_lupdate_source_text_survives_fix(self):
        text = 'Label {\n    // why\n    //% "Copy"\n    text: qsTrId("vuo-copy")\n}\n'
        self.assertEqual(nc.strip(QML, text), 'Label {\n    //% "Copy"\n    text: qsTrId("vuo-copy")\n}\n')

    def test_regex_literal_is_no_comment(self):
        text = 'var x = s.replace(/\\/+$/, "")\nvar y = a / b // half\nvar z = /[/]/.test(s)\n'
        self.assertEqual(found("a.js", text), ["// half"])
        self.assertEqual(found("a.js", "var r = s.split(/\\/\\//)\n"), [])

    def test_escaped_quote_stays_in_string(self):
        self.assertEqual(found("a.js", 'var s = "a\\" // no"; // yes\n'), [YES])

    def test_slashes_in_regex_class(self):
        self.assertEqual(found("a.js", "var r = /[///]/\n"), [])

    def test_single_quotes_are_strings_in_js(self):
        self.assertEqual(found("a.js", "var u = 'http://x'\n"), [])

class Cpp(unittest.TestCase):
    def test_comments_found_strings_and_chars_skipped(self):
        text = 'auto s = "// no"; char c = \'"\'; int n = 1\'000; // yes\nauto r = R"x(/* no */)x"; /* yes */\n'
        self.assertEqual(found("src/a.cpp", text), [YES, "/* yes */"])

    def test_division_is_no_regex(self):
        self.assertEqual(found(CPP, "int x = int{4} / 2; // c\n"), ["// c"])

    def test_quote_in_char_and_raw_string(self):
        self.assertEqual(found(CPP, "char q = '\"'; // yes\n"), [YES])
        self.assertEqual(found(CPP, 'auto r = R"x(a" // no )x"; // yes\n'), [YES])

class Hash(unittest.TestCase):
    def test_shell(self):
        text = '#!/bin/sh\n# SPDX-License-Identifier: GPL-3.0-or-later\necho "a # b" $# ${#x} # tail\n# full\n'
        self.assertEqual(found("a.sh", text), ["# tail", "# full"])

    def test_shell_heredoc_body_is_data(self):
        text = "cat <<EOF\na\n# not a comment\nEOF\n# comment\n"
        self.assertEqual(found("a.sh", text), ["# comment"])

    def test_escaped_quote_in_hash_string(self):
        self.assertEqual(found("a.toml", 'a = "x\\" # no" # yes\n'), ["# yes"])

    def test_comment_inside_multiline_shell_string_found(self):
        text = 'bash -c "\n    a\n    # why\n    b # tail\n"\necho "#!/bin/sh\n#!/bin/sh"\n'
        self.assertEqual(found("a.sh", text), [HASH_WHY])

    def test_shell_escaped_quote(self):
        self.assertEqual(found("a.sh", "echo \\' # x\n"), ["# x"])

    def test_shebang_only_on_first_line(self):
        self.assertEqual(found("a.sh", "echo\n#!/bin/sh\n"), ["#!/bin/sh"])

    def test_yaml_and_toml(self):
        text = 'a: "x # y"\nb: c#d\nuses: x@abc # v1\n'
        self.assertEqual(found("w.yml", text), ["# v1"])
        self.assertEqual(found("C.toml", "# top\nk = 'a # b'\n"), ["# top"])

    def test_makefile(self):
        self.assertEqual(found("Makefile", "a:\n\techo $$# x\n# note\n"), [NOTE])

    def test_makefile_help_line_kept(self):
        text = "## check: everything CI runs.\n## more words\n# note\ncheck:\n"
        self.assertEqual(found("Makefile", text), ["## more words", NOTE])
        self.assertEqual(found("a.sh", "## check: x\n"), ["## check: x"])

    def test_zizmor_ignore_kept_in_workflows_only(self):
        text = "  if: x  # zizmor: ignore[cache-poisoning]\n  uses: a@b # v1  # zizmor: ignore[cache-poisoning]\n"
        self.assertEqual(found(".github/workflows/a.yml", text), ["# v1  # zizmor: ignore[cache-poisoning]"])
        self.assertEqual(found("a.yml", "k: x # zizmor: ignore[a]\n"), ["# zizmor: ignore[a]"])

    def test_shellcheck_directive_kept_bare_and_in_shell_only(self):
        self.assertEqual(found("a.sh", "# shellcheck disable=SC2016,SC2329\nf\n"), [])
        told = "# shellcheck disable=SC2016 # why"
        self.assertEqual(found("a.sh", told + "\nf\n"), [told])
        self.assertEqual(found("a.py", "# shellcheck disable=SC2016\n"), ["# shellcheck disable=SC2016"])

    def test_containerfile_and_supp(self):
        self.assertEqual(found("rpm/Containerfile", "# why\nRUN a\n"), [HASH_WHY])
        self.assertEqual(found("scripts/lsan.supp", "# why\nleak:x\n"), [HASH_WHY])

    def test_formats_without_a_common_extension(self):
        self.assertEqual(found("qml-stubs/A/qmldir", "# why\nmodule A\n"), [HASH_WHY])
        self.assertEqual(found("rpm/sdk-images", "# why\n1.0.0.0 sha256:a\n"), [HASH_WHY])
        self.assertEqual(found("crates/c/fuzz/a.dict", '# why\n"a"\n'), [HASH_WHY])
        self.assertEqual(found("crates/c/main.dynlist", "/* why */\n{ main; };\n"), ["/* why */"])

    def test_full_line_formats(self):
        self.assertEqual(found("x.spec", "Name: a\n# note\nURL: b#c\n"), [NOTE])

    def test_python_comments_and_docstrings(self):
        text = '"""Module."""\ndef f():\n    """Doc."""\n    return "# no"  # yes\n'
        self.assertEqual(found("a.py", text), ['"""Module."""', '"""Doc."""', "# yes"])


class Strip(unittest.TestCase):
    def test_no_blank_line_left_at_block_edges(self):
        self.assertEqual(nc.strip("a.rs", "fn a() {\n    // x\n\n    b();\n}\n"), "fn a() {\n    b();\n}\n")
        self.assertEqual(nc.strip("a.rs", "fn a() {\n    b();\n\n    // x\n}\n"), "fn a() {\n    b();\n}\n")

    def test_blank_lines_away_from_comments_stay(self):
        self.assertEqual(nc.strip("a.rs", "fn a() {\n\n    b(); // x\n}\n"), "fn a() {\n\n    b();\n}\n")

    def test_trailing_blank_lines_collapse(self):
        self.assertEqual(nc.strip("a.rs", "x(); // c\n\n\n"), "x();\n")

    def test_comment_lines_go_without_leaving_gaps(self):
        text = "fn a() {\n    // why\n    b();\n}\n\n// about c\n\nfn c() {} // tail\n"
        self.assertEqual(nc.strip("a.rs", text), "fn a() {\n    b();\n}\n\nfn c() {}\n")

    def test_block_comment_with_code_after_it(self):
        self.assertEqual(nc.strip("a.rs", "x(/* one */);\n/* two\n   lines */ y();\n"), "x();\n y();\n")

    def test_zizmor_ignore_keeps_marker_only(self):
        text = "      - uses: a@b # v1  # zizmor: ignore[cache-poisoning]\n"
        self.assertEqual(nc.strip(".github/workflows/a.yml", text), "      - uses: a@b # zizmor: ignore[cache-poisoning]\n")

    def test_docstring_beside_code_just_goes(self):
        self.assertEqual(nc.strip("a.py", 'def f():\n    """Doc."""\n    return 1\n'), "def f():\n    return 1\n")

    def test_docstring_only_body_becomes_pass(self):
        self.assertEqual(nc.strip("a.py", 'class E(Exception):\n    """Doc."""\n'), "class E(Exception):\n    pass\n")

    def test_nosonar_keeps_marker_only(self):
        self.assertEqual(nc.strip("a.rs", "f(); // NOSONAR: blocking pool\n"), "f(); // NOSONAR\n")

    def test_stripped_text_passes_check(self):
        text = "// SPDX-License-Identifier: MIT\n/// doc\nfn f() {\n    // x\n}\n"
        self.assertEqual(found("a.rs", nc.strip("a.rs", text)), [])


class Scope(unittest.TestCase):
    def test_vendored_code_docs_and_test_data_excluded(self):
        paths = list(nc.tracked())
        self.assertIn("Makefile", paths)
        self.assertIn("crates/vuo-core/src/lib.rs", paths)
        self.assertIn("qml/harbour-vuo.qml", paths)
        self.assertIn(".github/workflows/ci.yml", paths)
        self.assertFalse([p for p in paths if p.startswith("third_party/") or "/fixtures/" in "/" + p])
        self.assertTrue(nc.checked("crates/vuo-core/src/lib.rs"))
        self.assertFalse(nc.checked("crates/vuo-core/tests/fixtures/x.sh"))

    def test_unknown_formats_unchecked(self):
        self.assertIsNone(nc.language("doc/PROJECT.md"))
        self.assertIsNone(nc.language("a.json"))
        self.assertIsNone(nc.language("t/seeds/a.html"))
        self.assertIsNone(nc.language("Cargo.lock"))

    def test_unknown_kind_reported(self):
        self.assertTrue(nc.unknown_kind("tools/x.newkind"))
        self.assertTrue(nc.unknown_kind("tools/noextension"))
        self.assertFalse(nc.unknown_kind("tools/x.sh"))
        self.assertFalse(nc.unknown_kind("a.json"))
        self.assertFalse(nc.unknown_kind("LICENSE"))
        with tempfile.TemporaryDirectory() as tmp:
            path = os.path.join(tmp, "x.newkind")
            with open(path, "w", encoding="utf-8") as f:
                f.write("a\n")
            with contextlib.redirect_stdout(io.StringIO()) as out:
                self.assertEqual(nc.report(path), 1)
        self.assertIn("x.newkind: unknown kind of file", out.getvalue())

    def test_every_tracked_file_has_a_known_kind(self):
        files = subprocess.run(["git", "ls-files", "-z"], capture_output=True, check=True).stdout.decode()
        paths = [p for p in files.split("\0") if p and nc.checked(p)]
        self.assertEqual(set(nc.tracked()), set(paths))
        self.assertEqual([p for p in paths if nc.unknown_kind(p)], [])

    def test_data_files_neither_reported_nor_rewritten(self):
        with tempfile.TemporaryDirectory() as tmp:
            data = os.path.join(tmp, "x.png")
            with open(data, "wb") as f:
                f.write(b"\x89PNG\xff# x\n")
            with contextlib.redirect_stdout(io.StringIO()) as out:
                self.assertEqual(nc.report(data), 0)
            nc.fix(data)
            with open(data, "rb") as f:
                self.assertEqual(f.read(), b"\x89PNG\xff# x\n")
        self.assertEqual(out.getvalue(), "")


if __name__ == "__main__":
    unittest.main()
