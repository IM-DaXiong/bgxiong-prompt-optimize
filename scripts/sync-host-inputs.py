"""Import the optimizer's shared inputs from an immutable host checkout."""
import argparse
from collections import deque
import hashlib
import json
from pathlib import Path, PurePosixPath
import posixpath
import re
import subprocess

ROOT = Path(__file__).resolve().parents[1]
LOCK = ROOT / "deps/host-inputs.lock.json"
CRATES = "src-tauri/crates"
APP = "apps/bgxiong-prompt-optimize"
CORE = f"{CRATES}/bgx-prompt-optimize"
SHARED_CRATES = (
    "bgx-agent-skills-core", "bgx-contract-gen", "bgx-creator-contract",
    "bgx-text-http", "bgx-video-prompt-contract", "bgx-skill-distribution",
)
TEMPLATES = (
    "text-prompt-optimize", "video-source-understanding",
    "video-content-optimize", "video-content-review", "video-expression",
    "video-expression-review", "lyric-source-understanding", "shared",
)
METHODS = (
    "kling-prompt-writing", "happywan-prompt-writing",
    "generic-video-prompt-writing", "h3-image-prompt-writing", "h3-prompt-writing",
    "ltx-2-5-prompt-writing", "qwen-image-2-1-prompt-writing",
    "seedance-prompt-writing", "seedream-5-5-prompt-writing", "wan-prompt-writing",
    "literary-clip-storyboard-planning", "action-clip-storyboard-planning",
)
UI_ROOTS = (
    "ui/src/components/ui-chrome-select/UiChromeSelect.tsx",
    "ui/src/components/common/button/Btn.tsx",
    "ui/src/components/common/WindowControls.tsx",
    "ui/src/components/common/window-title-bar.css",
    "ui/src/theme/themeEarlyHydrate.ts",
    "ui/src/domain/video-prompt-pipeline/projectionContract.generated.ts",
    "ui/src/index.css", "ui/src/styles/ui-edge-resize-shell.css",
)
DEPENDENCY = re.compile(r'''(?:\bfrom\s*|\bimport\s*(?:\(\s*)?|@import\s*|url\(\s*)["'](\.[^"']+)["']''')


def git(source, *args, data=None):
    return subprocess.run(["git", "-C", str(source), *args], input=data, capture_output=True, check=True).stdout


def read_tree(source, revision, paths):
    listing = git(source, "ls-tree", "-rz", revision, "--", *paths)
    names = {}
    for entry in listing.split(b"\0"):
        if not entry:
            continue
        info, name = entry.split(b"\t", 1)
        mode, kind, object_id = info.split()
        if kind == b"blob" and mode in (b"100644", b"100755"):
            names[name.decode()] = object_id
    blobs = git(source, "cat-file", "--batch", data=b"\n".join(names.values()) + b"\n")
    offset = 0
    files = {}
    for name, expected in names.items():
        end = blobs.index(b"\n", offset)
        object_id, kind, size = blobs[offset:end].split()
        if object_id != expected or kind != b"blob":
            raise ValueError(f"Unexpected Git object for {name}")
        offset = end + 1 + int(size)
        files[name] = blobs[end + 1:offset]
        offset += 1
    return files


def ui_closure(files):
    pending = deque(UI_ROOTS)
    selected = {}
    parents = {}
    while pending:
        path = pending.popleft()
        if path in selected:
            continue
        selected[path] = files[path]
        if not path.endswith((".ts", ".tsx", ".css")):
            continue
        code = re.sub(r"/\*[\s\S]*?\*/|^\s*//[^\n]*", "", files[path].decode("utf-8-sig"), flags=re.M)
        for spec in DEPENDENCY.findall(code):
            relative = posixpath.normpath(posixpath.join(posixpath.dirname(path), spec.split("?", 1)[0]))
            resolved = next((relative + suffix for suffix in (
                "", ".ts", ".tsx", ".js", "/index.ts", "/index.tsx",
            ) if relative + suffix in files), None)
            if not resolved:
                trace = [path]
                while trace[-1] in parents and len(trace) < 22:
                    trace.append(parents[trace[-1]])
                raise ValueError(f"{path}: unresolved shared UI input {spec}\n" + " <- ".join(trace))
            if resolved not in UI_ROOTS:
                parents.setdefault(resolved, path)
            pending.append(resolved)
    return selected


def digest(data):
    return hashlib.sha256(data).hexdigest()


def tree_digest(files):
    return digest("".join(f"{name}\0{sha}\n" for name, sha in sorted(files.items())).encode())


def verify(lock):
    if lock["treeSha256"] != tree_digest(lock["files"]):
        raise ValueError("Invalid input tree digest")
    for name, sha in lock["files"].items():
        path = ROOT / name
        if not path.is_file() or digest(path.read_bytes()) != sha:
            raise ValueError(f"Missing or changed shared input: {name}")
    print(f'{len(lock["files"])} inputs verified at {lock["sourceCommit"]}')


def safe_path(name):
    path = PurePosixPath(name)
    if path.is_absolute() or ".." in path.parts or ":" in name:
        raise ValueError(f"Invalid input path: {name}")
    return ROOT / name


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--source", type=Path)
    parser.add_argument("--revision", default="HEAD")
    parser.add_argument("--bootstrap", action="store_true")
    selective = parser.add_mutually_exclusive_group()
    selective.add_argument("--contracts-only", nargs="+", metavar="NAME",
                        help="Refresh selected contract JSON files at --revision without changing the pinned core or prompts")
    selective.add_argument("--video-output-only", action="store_true",
                           help="Pin only the bilingual v3 writing and rewrite instructions at --revision")
    parser.add_argument("--video-rules-revision",
                        help="Import the video round resources separately from the standalone host inputs")
    parser.add_argument("--text-rules-revision",
                        help="Import text optimization rules at an independent host revision")
    parser.add_argument("--projection-revision",
                        help="Import video adapter projections at an independent host revision")
    parser.add_argument("--format-rules-revision",
                        help="Pin the expression delivery contract and selectable format methods together")
    parser.add_argument("--image-rules-revision",
                        help="Import the image prompt resources separately from the standalone host inputs")
    parser.add_argument("--method-revision", action="append", default=[], metavar="METHOD=REV",
                        help="Pin an individual writing method after applying the format rules revision")
    args = parser.parse_args()
    previous = json.loads(LOCK.read_text(encoding="utf-8")) if LOCK.exists() else None
    if args.check:
        verify(previous)
        return
    if args.source is None:
        parser.error("--source is required to import inputs")
    commit = git(args.source, "rev-parse", f"{args.revision}^{{commit}}").decode().strip()
    if args.contracts_only or args.video_output_only:
        if args.bootstrap or not previous:
            parser.error("Selective sync requires a verified previous snapshot")
        verify(previous)
        if args.video_output_only:
            # Keep the standalone request layout and its pinned shared includes together.
            source_key = "videoOutputSourceCommits"
            paths = [f"{CRATES}/bgx-internal-prompts/resources/internal-prompt-skills/{task}/{part}.{lang}.md"
                     for task, parts in (("video-optimize-round-v3", ("round", "content", "capacity")),
                                         ("video-rewrite-round", ("round",)))
                     for part in parts for lang in ("zh", "en")]
        else:
            source_key = "contractSourceCommits"
            names = set(args.contracts_only)
            if not all(re.fullmatch(r"[a-z0-9.-]+[.]json", n) for n in names):
                parser.error("Expected contract filenames")
            paths = sorted(f"packages/app-contracts/v1/{name}" for name in names)
        blobs = read_tree(args.source, commit, paths)
        if set(blobs) != set(paths) or not set(paths).issubset(previous["files"]):
            parser.error("Expected existing inputs at both revisions")
        for name, data in blobs.items():
            if args.contracts_only:
                json.loads(data)
            elif not data.decode("utf-8").strip():
                parser.error(f"Empty video instructions: {name}")
        for name, data in blobs.items():
            safe_path(name).write_bytes(data)
            previous["files"][name] = digest(data)
            previous.setdefault(source_key, {})[name] = commit
        previous["treeSha256"] = tree_digest(previous["files"])
        LOCK.write_text(json.dumps(previous, indent=2) + "\n", encoding="utf-8", newline="\n")
        verify(previous)
        return
    inputs = read_tree(args.source, commit, [
        *(f"{CRATES}/{name}" for name in SHARED_CRATES),
        *(f"{CRATES}/bgx-internal-prompts/{path}" for path in ("Cargo.toml", "build.rs", "src", "contracts")),
        *(f"{CRATES}/bgx-internal-prompts/resources/internal-prompt-skills/{name}" for name in TEMPLATES),
        *(f"src-tauri/resources/builtin-agent-skills/{name}" for name in METHODS),
        "src-tauri/resources/video-prompt-adapters", "src-tauri/icons/icon.ico",
        "src-tauri/icons/icon.png", "packages/app-contracts/v1",
    ])
    rule_commits = {}
    for kind, revision, tasks in (
        ("video", args.video_rules_revision, ("video-optimize-round", "video-optimize-round-v2", "video-optimize-round-v3", "video-rewrite-round")),
        ("text", args.text_rules_revision, ("text-prompt-optimize",)),
        ("image", args.image_rules_revision, ("image-prompt-optimize", "image-prompt-optimize-round")),
    ):
        rules_commit = git(args.source, "rev-parse",
                           f"{revision or args.revision}^{{commit}}").decode().strip()
        inputs.update(read_tree(args.source, rules_commit, [
            f"{CRATES}/bgx-internal-prompts/resources/internal-prompt-skills/{task}" for task in tasks
        ]))
        rule_commits[f"{kind}RulesSourceCommit"] = rules_commit
    if args.projection_revision:
        revision = git(args.source, "rev-parse", f"{args.projection_revision}^{{commit}}").decode().strip()
        roots = ["src-tauri/resources/video-prompt-adapters",
                 "packages/app-contracts/v1/prompt-projection-capability.schema.json", f"{CRATES}/bgx-video-prompt-contract",
                 "src-tauri/resources/builtin-agent-skills/kling-prompt-writing",
                 "src-tauri/resources/builtin-agent-skills/happywan-prompt-writing"]
        inputs = {name: data for name, data in inputs.items()
                  if not any(name == root or name.startswith(root + "/") for root in roots)}
        inputs.update(read_tree(args.source, revision, roots))
        rule_commits["projectionSourceCommit"] = revision
    if args.format_rules_revision:
        revision = git(args.source, "rev-parse", f"{args.format_rules_revision}^{{commit}}").decode().strip()
        roots = [f"{CRATES}/bgx-internal-prompts/resources/internal-prompt-skills/video-expression",
                 *(f"src-tauri/resources/builtin-agent-skills/{name}" for name in METHODS)]
        prefixes = tuple(root + "/" for root in roots)
        inputs = {name: data for name, data in inputs.items() if not name.startswith(prefixes)}
        inputs.update(read_tree(args.source, revision, roots))
        rule_commits["formatRulesSourceCommit"] = revision
    for item in args.method_revision:
        name, sep, ref = item.partition("=")
        if not sep or name not in METHODS or not ref:
            parser.error("Expected a registered writing method and a source revision")
        revision = git(args.source, "rev-parse", f"{ref}^{{commit}}").decode().strip()
        root = f"src-tauri/resources/builtin-agent-skills/{name}"
        method = read_tree(args.source, revision, [root])
        if f"{root}/SKILL.md" not in method:
            raise ValueError(f"Missing writing method at {revision}: {name}")
        inputs = {path: data for path, data in inputs.items() if not path.startswith(root + "/")}
        inputs.update(method)
        rule_commits.setdefault("methodSourceCommits", {})[name] = revision
    ui_inputs = read_tree(args.source, commit, [
        "ui/src", "ui/public", "ui/package.json", "contracts", "resources/locales", "runtimes",
    ])
    inputs.update(ui_closure({**inputs, **ui_inputs}))
    if previous:
        verify(previous)
    old_files = previous["files"] if previous else {}
    for name, data in inputs.items():
        path = safe_path(name)
        if path.exists() and name not in old_files and path.read_bytes() != data:
            raise ValueError(f"Import would overwrite unowned input: {name}")
    for name in old_files.keys() - inputs.keys():
        safe_path(name).unlink()
    for name, data in inputs.items():
        path = safe_path(name)
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
    hashes = {name: digest(data) for name, data in sorted(inputs.items())}
    host_version = json.loads(git(args.source, "show", f"{commit}:src-tauri/tauri.conf.json"))["version"]
    lock = {"sourceCommit": commit, "hostVersion": host_version, "treeSha256": tree_digest(hashes), **rule_commits,
            "files": hashes}
    LOCK.parent.mkdir(parents=True, exist_ok=True)
    LOCK.write_text(json.dumps(lock, indent=2) + "\n", encoding="utf-8", newline="\n")
    if args.bootstrap:
        for name, data in read_tree(args.source, commit, [APP, CORE]).items():
            path = safe_path(name)
            if path.exists():
                raise ValueError(f"Bootstrap destination already exists: {name}")
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
    verify(lock)


if __name__ == "__main__":
    main()
