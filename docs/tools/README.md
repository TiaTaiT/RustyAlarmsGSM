# `chunk_markdown.py`

A dependency-free, heading-aware Markdown chunker for RAG ingestion. It emits
one JSON object per line (JSONL, UTF-8, LF) and carries the heading path and
document metadata on every chunk.

## Usage

```bash
# Default: 1200-token target, output next to the input
python chunk_markdown.py "SIM800 Series_AT Command Manual_V1.12.rag.md"

# Explicit output file and size
python chunk_markdown.py INPUT.md -o chunks.jsonl --max-tokens 1000

# One chunk per section (no size-based splitting)
python chunk_markdown.py INPUT.md --max-tokens 0

# Drop the title/preamble and version-history chunks
python chunk_markdown.py INPUT.md --skip-front-matter
```

| Option | Default | Meaning |
| --- | --- | --- |
| `input` | — | Markdown file to read (UTF-8). |
| `-o`, `--output` | `<input>.chunks.jsonl` | Output JSONL path. |
| `--max-tokens` | `1200` | Approximate target size (`chars / 4`). `0` = one chunk per non-empty section. |
| `--skip-front-matter` | off | Omit the level-1 title and `Version History` sections. |

Progress and size statistics are printed to `stderr`; `stdout` stays clean.

## Behaviour

- Splits on ATX headings (`#`–`######`) that occur outside fenced code blocks.
- Uses the heading stack for `path` / `path_text` (`chapter > section > command`).
- Skips headings with no body, but still uses them to build the path.
- Packs paragraphs greedily up to `--max-tokens`.
- **Never splits Markdown tables or fenced code blocks.** A block larger than
  the limit is emitted as its own chunk.
- Merges a leading or trailing part smaller than 100 tokens into its neighbour
  to avoid orphan fragments.
- Reads YAML front matter with PyYAML when installed, otherwise with a small
  flat `key: value` fallback parser. No hard third-party dependency.

## JSONL schema

Every line is one JSON object. Field order is stable but should not be relied on.

| Field | Type | Description |
| --- | --- | --- |
| `id` | string | Unique chunk ID, `<doc_slug>:<index:05d>`. |
| `section` | string \| null | Leading section number, e.g. `4.2.3`, or `null`. |
| `heading` | string | Full heading text without the `#` markers. |
| `title` | string | Heading with any leading section number removed. |
| `level` | integer | Heading level: `0` preamble, `1` title, `2` chapter, … |
| `type` | string | `preamble`, `front_matter`, `version_history`, `command`, `chapter`, or `section`. |
| `command` | string \| null | Detected AT command, e.g. `AT+CMGL`, `+++`, `A/`. |
| `path` | string[] | Heading stack from top level to this section. |
| `path_text` | string | `path` joined with ` > `. |
| `chapter` | string \| null | First entry of `path`. |
| `doc_id` | string \| null | `document_id` from front matter, else `title`. |
| `doc_title` | string \| null | `title` from front matter. |
| `version` | string \| null | `version` from front matter. |
| `date` | string \| null | `date` from front matter. |
| `source` | string \| null | `source` from front matter. |
| `part` | integer | 1-based part number within the section. |
| `parts` | integer | Total parts for the section. |
| `tokens` | integer | Approximate token count (`chars / 4`, rounded up). |
| `chars` | integer | Character count of `text`. |
| `has_table` | boolean | `text` contains a Markdown table row. |
| `has_code` | boolean | `text` contains a fenced code block. |
| `text` | string | The chunk content: heading line, blank line, then section body. |

### Example

```json
{"id":"SIM800_Series_AT_Command_Manual_V1_12:00120","section":"4.2.3","heading":"4.2.3. AT+CMGL List SMS Messages from Preferred Store","title":"AT+CMGL List SMS Messages from Preferred Store","level":4,"type":"command","command":"AT+CMGL","path":["SIM800 Series_AT Command Manual_V1.12","4. AT Commands According to 3GPP TS 27.005","4.2. Detailed Descriptions of AT Commands According to 3GPP TS 27.005","4.2.3. AT+CMGL List SMS Messages from Preferred Store"],"path_text":"SIM800 Series_AT Command Manual_V1.12 > 4. AT Commands According to 3GPP TS 27.005 > 4.2. Detailed Descriptions of AT Commands According to 3GPP TS 27.005 > 4.2.3. AT+CMGL List SMS Messages from Preferred Store","chapter":"SIM800 Series_AT Command Manual_V1.12","doc_id":"SIM800 Series_AT Command Manual_V1.12","doc_title":"SIM800 Series AT Command Manual","version":"1.12","date":"2020-06-15","source":"SIM800 Series_AT Command Manual_V1.12.pdf","part":1,"parts":2,"tokens":510,"chars":2040,"has_table":false,"has_code":true,"text":"#### 4.2.3. AT+CMGL ..."}
```

## Suggested retrieval use

1. Embed `text`; store the rest as filterable metadata.
2. Filter by `command` for exact AT-command lookup, or by `chapter`/`section`
   for topic-scoped retrieval.
3. Prepend `path_text` to `text` before embedding if the retriever benefits from
   explicit hierarchy (the heading line is already the first line of `text`).
4. Keep `parts > 1` chunks adjacent at rerank time; they share one heading.

## Notes and limitations

- Token counts are estimates; use a real tokenizer if you need exact budgets.
- PDF-derived tables may contain interleaved cells from the original layout
  (notably `19.1`, `19.2`, and a fragment of `19.15`). They are preserved
  verbatim and kept atomic rather than guessed at.
- `18.3` is a single ~1,900-token table; atomicity is preferred over splitting
  a table mid-row.
- Container headings (chapter/section headings with no body) do not produce
  their own chunk; their text lives in the child chunks' `path`.
