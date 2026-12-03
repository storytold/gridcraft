"""QA only: report the identity of the checked ticket sent to the Windows spooler."""
import json
import pathlib
import sys

graph = json.loads(pathlib.Path(sys.argv[1]).read_text(encoding="utf-8-sig"))
package, = (package for package in graph["packages"] if package["name"] == "craft-print")
source = pathlib.Path(package["manifest_path"]).parent / "src/windows.rs"
start = "        ticket::verify_paper_form(xml, &form.namespace, &form.name)?;"
trace = """        if std::env::var_os("GRIDCRAFT_WINDOWS_NAMED_FORM_CAPTURE").is_some() {
            println!("CRAFT_QA_VALIDATED_FORM {}", form.id());
        }"""
contents = source.read_text(encoding="utf-8")
assert contents.count(start) == 1
source.write_text(contents.replace(start, f"{start}\n{trace}"), encoding="utf-8")
