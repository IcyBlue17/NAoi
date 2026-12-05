import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

MIDDLE_DOTS = (chr(0x00B7), chr(0x30FB))
BANG = chr(33)
FULLWIDTH_BANG = chr(0xFF01)

BUZZWORDS = (
    "\u8d4b\u80fd",
    "\u65e0\u7f1d",
    "\u6781\u81f4",
    "\u4e1d\u6ed1",
    "\u4f18\u96c5\u5730",
    "\u4e00\u7ad9\u5f0f",
    "\u5168\u65b9\u4f4d",
    "\u6253\u9020",
    "\u52a9\u529b",
    "\u6c89\u6d78\u5f0f",
)

ALLOWED_LICENSES = {
    "0BSD",
    "Apache-2.0",
    "Apache-2.0 WITH LLVM-exception",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "BSL-1.0",
    "CC0-1.0",
    "CDLA-Permissive-2.0",
    "ISC",
    "MIT",
    "MIT-0",
    "MPL-2.0",
    "NCSA",
    "OFL-1.1",
    "Unicode-3.0",
    "Unicode-DFS-2016",
    "Unlicense",
    "Zlib",
}

SCAN_DIRS = ("crates", ".github", "macos", "scripts")
SCAN_EXTS = {".rs", ".json", ".md", ".yml", ".yaml", ".sh", ".py", ".plist"}

# Lines in docs/DEVELOPMENT.md Section 0.2 that quote forbidden examples
DEV_DOC_ALLOW_LINES = {25, 26, 28, 236}


def strip_allowed_bangs(line: str, suffix: str, line_no: int) -> str:
    s = line
    if suffix == ".sh" and line_no == 1 and s.startswith("#" + BANG):
        return ""
    if suffix in {".xml", ".plist", ".md", ".rs"}:
        s = re.sub(r"<" + BANG + r"DOCTYPE\b", "<DOCTYPE", s)
        s = re.sub(r"<" + BANG + r"--", "<--", s)
    if suffix in {".md", ".rs"}:
        s = re.sub(r"\[" + BANG + r"(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\]", "[ALERT]", s)
        s = re.sub(BANG + r"\[[^\]]*\]", "[IMG]", s)
        s = s.replace('"' + BANG + '[', '"[')
    if suffix == ".rs":
        # Rust macro calls (also with a space before the brace, as rustfmt writes them), inequality checks, boolean negations, and YAML tag byte literal
        s = re.sub(r"\b[A-Za-z_][A-Za-z0-9_]*" + BANG + r"\s*[\(\[\{]", "MACRO(", s)
        s = s.replace(BANG + "=", " NEQ ")
        s = s.replace("b'" + BANG + "'", "b'TAG'")
        s = re.sub(r"(^|[\s(\[,;&|:{=])" + BANG + r"(?=[A-Za-z_(\[*])", r"\1NOT_", s)
        s = s.replace(BANG + "draft", "NOT_draft")
    return s


def check_anti_slop() -> list[str]:
    errors: list[str] = []
    targets: list[Path] = []
    for d in SCAN_DIRS:
        p = ROOT / d
        if p.exists():
            for child in sorted(p.rglob("*")):
                if child.is_file() and child.suffix in SCAN_EXTS:
                    targets.append(child)
    dev_doc = ROOT / "docs" / "DEVELOPMENT.md"
    if dev_doc.exists():
        targets.append(dev_doc)

    for path in targets:
        rel = path.relative_to(ROOT).as_posix()
        is_dev_doc = rel == "docs/DEVELOPMENT.md"
        text = path.read_text(encoding="utf-8")
        for idx, line in enumerate(text.splitlines(), start=1):
            if is_dev_doc and idx in DEV_DOC_ALLOW_LINES:
                continue
            for dot in MIDDLE_DOTS:
                if dot in line:
                    errors.append(f"{rel}:{idx}: forbidden middle dot character")
            if not is_dev_doc:
                for bw in BUZZWORDS:
                    if bw in line:
                        errors.append(f"{rel}:{idx}: forbidden buzzword '{bw}'")
            else:
                if idx > 33:
                    for bw in BUZZWORDS:
                        if bw in line:
                            errors.append(f"{rel}:{idx}: forbidden buzzword '{bw}'")

            cleaned = strip_allowed_bangs(line, path.suffix, idx)
            if BANG in cleaned or FULLWIDTH_BANG in cleaned:
                errors.append(f"{rel}:{idx}: forbidden exclamation mark in '{line.strip()}'")
    return errors


def tokenize_spdx(expr: str) -> list[str]:
    tokens: list[str] = []
    i = 0
    n = len(expr)
    while i < n:
        ch = expr[i]
        if ch.isspace():
            i += 1
        elif ch in ("(", ")", "/"):
            tokens.append(ch)
            i += 1
        else:
            j = i
            while j < n and not expr[j].isspace() and expr[j] not in ("(", ")", "/"):
                j += 1
            word = expr[i:j]
            if word == "WITH" and tokens:
                # Merge "<LIC> WITH <EXC>"
                j_ws = j
                while j_ws < n and expr[j_ws].isspace():
                    j_ws += 1
                k = j_ws
                while k < n and not expr[k].isspace() and expr[k] not in ("(", ")", "/"):
                    k += 1
                exc = expr[j_ws:k]
                tokens[-1] = f"{tokens[-1]} WITH {exc}"
                i = k
            else:
                tokens.append(word)
                i = j
    return tokens


def eval_spdx(expr: str) -> bool:
    tokens = tokenize_spdx(expr)
    pos = 0

    def parse_or() -> bool:
        nonlocal pos
        val = parse_and()
        while pos < len(tokens) and tokens[pos] in ("OR", "/"):
            pos += 1
            rhs = parse_and()
            val = val or rhs
        return val

    def parse_and() -> bool:
        nonlocal pos
        val = parse_atom()
        while pos < len(tokens) and tokens[pos] == "AND":
            pos += 1
            rhs = parse_atom()
            val = val and rhs
        return val

    def parse_atom() -> bool:
        nonlocal pos
        if pos >= len(tokens):
            return False
        tok = tokens[pos]
        if tok == "(":
            pos += 1
            val = parse_or()
            if pos < len(tokens) and tokens[pos] == ")":
                pos += 1
            return val
        pos += 1
        return tok in ALLOWED_LICENSES

    ok = parse_or()
    return ok and pos == len(tokens)


def check_licenses() -> list[str]:
    errors: list[str] = []
    raw = subprocess.check_output(
        ["cargo", "metadata", "--format-version", "1"],
        cwd=ROOT,
        text=True,
    )
    meta = json.loads(raw)
    packages = meta.get("packages", [])
    for pkg in packages:
        name = pkg.get("name", "<unknown>")
        version = pkg.get("version", "")
        lic = pkg.get("license")
        if not lic:
            errors.append(f"license missing for {name} {version}")
            continue
        if not eval_spdx(lic):
            errors.append(f"disallowed license '{lic}' on {name} {version}")
    return errors


def main() -> int:
    slop_errors = check_anti_slop()
    lic_errors = check_licenses()
    all_errors = slop_errors + lic_errors
    if all_errors:
        for err in all_errors:
            print(err, file=sys.stderr)
        return 1
    print("ci-checks passed: zero AI-slop violations and all dependency licenses permissive")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
