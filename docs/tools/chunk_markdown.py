#!/usr/bin/env python3
"""Split a Markdown document into RAG-ready JSONL chunks.

The splitter is heading-aware, keeps Markdown tables and fenced code blocks
atomic, and carries the heading path as metadata on every chunk.

Usage
-----
    python chunk_markdown.py "SIM800 Series_AT Command Manual_V1.12.rag.md"
    python chunk_markdown.py INPUT.md -o chunks.jsonl --max-tokens 1000
    python chunk_markdown.py INPUT.md --max-tokens 0      # one chunk per section

Output: one JSON object per line (UTF-8, LF). See README.md for the schema.

PyYAML is used for front matter when available; otherwise a small key: value
fallback parser is used, so the script has no hard third-party dependency.
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

HEADING_RE = re.compile(r"^(#{1,6})\s+(.+?)\s*$")
SECTION_NUM_RE = re.compile(r"^(\d+(?:\.\d+)*)\.?\s+")
COMMAND_RE = re.compile(r"\bAT\+[A-Z0-9]+\b|\bAT[A-Z&][A-Z0-9&]*\b")
TABLE_RE = re.compile(r"(?m)^\s*\|.*\|\s*$")


# --------------------------------------------------------------------- front matter

def _simple_yaml(text: str) -> dict:
    """Fallback parser for flat `key: value` front matter."""
    data = {}
    for line in text.splitlines():
        line = line.strip()
        if not line or line.startswith("#") or ":" not in line:
            continue
        key, value = line.split(":", 1)
        value = value.strip()
        if len(value) >= 2 and value[0] == value[-1] and value[0] in "\"'":
            value = value[1:-1]
        data[key.strip()] = value
    return data


def split_front_matter(text: str) -> tuple[dict, str]:
    """Return (metadata, body). Recognises a leading YAML `---` block."""
    match = re.match(r"^---\r?\n(.*?)\r?\n---\r?\n?", text, re.S)
    if not match:
        return {}, text
    raw = match.group(1)
    try:
        import yaml  # type: ignore

        data = yaml.safe_load(raw) or {}
        if not isinstance(data, dict):
            data = {}
    except Exception:
        data = _simple_yaml(raw)
    return data, text[match.end():]


# --------------------------------------------------------------------- sections

def split_sections(body: str) -> list[dict]:
    """Split body on ATX headings outside fenced code blocks.

    Each section keeps its heading, heading stack (path) and body lines.
    Empty bodies are still returned so container headings update the path;
    the caller decides whether to emit them.
    """
    sections: list[dict] = []
    stack: list[tuple[int, str]] = []
    current: dict | None = None
    fence: str | None = None
    preamble: list[str] = []

    for line in body.splitlines():
        stripped = line.lstrip()

        # Fenced code blocks: headings inside them are not headings.
        if fence is not None:
            if stripped.startswith(fence):
                fence = None
            if current is not None:
                current["body"].append(line)
            else:
                preamble.append(line)
            continue
        if stripped.startswith("```") or stripped.startswith("~~~"):
            fence = stripped[:3]
            if current is not None:
                current["body"].append(line)
            else:
                preamble.append(line)
            continue

        match = HEADING_RE.match(line)
        if match:
            if current is not None:
                sections.append(current)
            level = len(match.group(1))
            title = match.group(2).strip()
            while stack and stack[-1][0] >= level:
                stack.pop()
            stack.append((level, title))
            current = {
                "level": level,
                "heading": title,
                "path": [text for _, text in stack],
                "body": [],
            }
        elif current is not None:
            current["body"].append(line)
        else:
            preamble.append(line)

    if current is not None:
        sections.append(current)

    if any(line.strip() for line in preamble):
        # Keep content before the first heading, but mark it clearly.
        sections.insert(0, {
            "level": 0,
            "heading": "(document preamble)",
            "path": ["(document preamble)"],
            "body": preamble,
        })
    return sections


# --------------------------------------------------------------------- chunking

def approx_tokens(text: str) -> int:
    """Rough token estimate (chars / 4). Dependency-free and stable."""
    return max(1, (len(text) + 3) // 4)


def split_blocks(body: str) -> list[str]:
    """Split into paragraphs/tables, keeping tables and code fences atomic."""
    blocks: list[str] = []
    current: list[str] = []
    fence: str | None = None

    for line in body.splitlines():
        stripped = line.lstrip()
        if fence is not None:
            current.append(line)
            if stripped.startswith(fence):
                fence = None
            continue
        if stripped.startswith("```") or stripped.startswith("~~~"):
            fence = stripped[:3]
            current.append(line)
            continue
        if not line.strip():
            if current:
                block = "\n".join(current).strip()
                if block:
                    blocks.append(block)
                current = []
            continue
        current.append(line)

    if current:
        block = "\n".join(current).strip()
        if block:
            blocks.append(block)
    return blocks


def pack_blocks(heading_line: str, body: str, max_tokens: int) -> list[str]:
    """Greedily pack blocks under max_tokens. Oversized tables stay whole."""
    blocks = split_blocks(body)
    if not blocks:
        return []
    if max_tokens <= 0:
        return [heading_line + "\n\n" + body.strip()]

    heading_tokens = approx_tokens(heading_line)
    parts: list[str] = []
    current: list[str] = []
    current_tokens = heading_tokens + 2

    for block in blocks:
        block_tokens = approx_tokens(block)
        if current and current_tokens + block_tokens > max_tokens:
            parts.append("\n\n".join(current))
            current = [block]
            current_tokens = heading_tokens + block_tokens
        else:
            current.append(block)
            current_tokens += block_tokens

    if current:
        parts.append("\n\n".join(current))

    # Avoid tiny orphan parts (common when an oversized table is preceded by
    # a one-line intro, or followed by a short note). A slight overage is
    # preferable to a 30-token chunk.
    min_part = 100
    if len(parts) >= 2 and approx_tokens(parts[0]) + heading_tokens < min_part:
        parts[1] = parts[0] + "\n\n" + parts[1]
        parts.pop(0)
    if len(parts) >= 2 and approx_tokens(parts[-1]) + heading_tokens < min_part:
        parts[-2] = parts[-2] + "\n\n" + parts[-1]
        parts.pop()

    return [heading_line + "\n\n" + part for part in parts]


def section_metadata(section: dict, meta: dict) -> dict:
    heading = section["heading"]
    level = section["level"]
    path = section["path"]

    num = SECTION_NUM_RE.match(heading)
    section_num = num.group(1) if num else None
    title = heading
    if num:
        title = heading[num.end():].strip() or heading

    command = None
    cmd = COMMAND_RE.search(heading)
    if cmd:
        command = cmd.group(0)
    elif "+++" in heading:
        command = "+++"
    elif "A/" in heading:
        command = "A/"

    if level == 0:
        kind = "preamble"
    elif level == 1:
        kind = "front_matter"
    elif heading == "Version History":
        kind = "version_history"
    elif command:
        kind = "command"
    elif level == 2:
        kind = "chapter"
    else:
        kind = "section"

    return {
        "section": section_num,
        "heading": heading,
        "title": title,
        "level": level,
        "type": kind,
        "command": command,
        "path": path,
        "path_text": " > ".join(path),
        "chapter": path[0] if path else None,
        "doc_id": meta.get("document_id") or meta.get("title"),
        "doc_title": meta.get("title"),
        "version": meta.get("version"),
        "date": meta.get("date"),
        "source": meta.get("source"),
    }


def build_chunks(sections: list[dict], meta: dict, max_tokens: int,
                 include_front_matter: bool) -> list[dict]:
    chunks: list[dict] = []
    for section in sections:
        body = "\n".join(section["body"]).strip()
        if not body:
            continue  # container heading: path updated on descendants
        if not include_front_matter and (
            section["level"] <= 1 or section["heading"] == "Version History"
        ):
            continue

        heading_line = "#" * max(1, section["level"]) + " " + section["heading"]
        if section["level"] == 0:
            heading_line = section["heading"]
        parts = pack_blocks(heading_line, body, max_tokens)
        base = section_metadata(section, meta)
        for part_no, text in enumerate(parts, 1):
            chunk = dict(base)
            chunk["part"] = part_no
            chunk["parts"] = len(parts)
            chunk["tokens"] = approx_tokens(text)
            chunk["chars"] = len(text)
            chunk["has_table"] = bool(TABLE_RE.search(text))
            chunk["has_code"] = "\n```" in text or text.startswith("```")
            chunk["text"] = text
            chunks.append(chunk)
    return chunks


# --------------------------------------------------------------------- CLI

def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Split a Markdown document into RAG-ready JSONL chunks.",
        formatter_class=argparse.RawDescriptionHelpFormatter,
        epilog=(
            "Examples:\n"
            "  python chunk_markdown.py DOC.md\n"
            "  python chunk_markdown.py DOC.md -o chunks.jsonl --max-tokens 1000\n"
            "  python chunk_markdown.py DOC.md --max-tokens 0\n"
            "\n"
            "Tables and fenced code blocks are never split. A block larger than\n"
            "--max-tokens is emitted as its own chunk."
        ),
    )
    parser.add_argument("input", type=Path, help="input Markdown file")
    parser.add_argument("-o", "--output", type=Path,
                        help="output JSONL (default: <input>.chunks.jsonl)")
    parser.add_argument("--max-tokens", type=int, default=1200,
                        help="target chunk size; 0 = one chunk per section (default 1200)")
    parser.add_argument("--skip-front-matter", action="store_true",
                        help="omit the title and version-history chunks")
    args = parser.parse_args(argv)

    if not args.input.is_file():
        parser.error(f"input not found: {args.input}")

    output = args.output
    if output is None:
        output = args.input.with_suffix("")
        output = output.with_name(output.name + ".chunks.jsonl")

    text = args.input.read_text(encoding="utf-8")
    meta, body = split_front_matter(text)
    sections = split_sections(body)
    chunks = build_chunks(sections, meta, args.max_tokens,
                          include_front_matter=not args.skip_front_matter)

    doc_slug = re.sub(r"[^A-Za-z0-9]+", "_", (meta.get("document_id") or args.input.stem)).strip("_")
    with output.open("w", encoding="utf-8", newline="\n") as handle:
        for index, chunk in enumerate(chunks):
            chunk["id"] = f"{doc_slug}:{index:05d}"
            handle.write(json.dumps(chunk, ensure_ascii=False) + "\n")

    empty = sum(1 for s in sections if not "\n".join(s["body"]).strip())
    sizes = [c["tokens"] for c in chunks]
    print(f"input:    {args.input}", file=sys.stderr)
    print(f"sections: {len(sections)} ({empty} container headings skipped)", file=sys.stderr)
    print(f"chunks:   {len(chunks)}", file=sys.stderr)
    if sizes:
        print(f"tokens:   min={min(sizes)} max={max(sizes)} approx_total={sum(sizes)}",
              file=sys.stderr)
    print(f"output:   {output}", file=sys.stderr)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
