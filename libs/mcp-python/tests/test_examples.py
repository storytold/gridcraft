"""Consistency checks for examples and documentation."""

from __future__ import annotations

import ast
import py_compile
import re
from pathlib import Path

from gridcraft_mcp import GridCraftClient

ROOT = Path(__file__).resolve().parents[1]
EXAMPLES = ROOT / "examples"


def _client_attributes(code: str):
    """Yield attribute names called on a variable named ``client``."""
    tree = ast.parse(code)
    for node in ast.walk(tree):
        if (
            isinstance(node, ast.Call)
            and isinstance(node.func, ast.Attribute)
            and isinstance(node.func.value, ast.Name)
            and node.func.value.id in {"client", "gridcraft_client"}
        ):
            yield node.func.attr


def test_examples_compile():
    for example in sorted(EXAMPLES.glob("*.py")):
        py_compile.compile(str(example), doraise=True)


def test_examples_only_call_existing_client_methods():
    for example in sorted(EXAMPLES.glob("*.py")):
        code = example.read_text(encoding="utf-8")
        for method in _client_attributes(code):
            assert hasattr(
                GridCraftClient, method
            ), f"{example.name} calls missing method {method}"


def test_documentation_only_calls_existing_client_methods():
    documents = [
        ROOT / "README.md",
        ROOT / "docs" / "usage_examples.md",
        ROOT.parents[1] / "README.md",
    ]
    for document in documents:
        if not document.exists():
            continue
        text = document.read_text(encoding="utf-8")
        for method in re.findall(r"\bclient\.([a-zA-Z_]+)\(", text):
            assert hasattr(
                GridCraftClient, method
            ), f"{document} calls missing method {method}"
