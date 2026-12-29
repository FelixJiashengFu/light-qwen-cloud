---
name: light-qwen-cloud
description: >-
  Interact with the native Rust Light QwenCloud MCP App inside Antigravity for
  QwenCloud Individual Token Plan coding workflows: open the side-pane or
  full-page workspace, stage human-reviewed prompt drafts with optional file
  excerpts, inspect model/usage/Git status, read shared transcripts, and stop
  active turns safely.
---

# Light QwenCloud (Antigravity Plugin)

Use this skill when the user wants to open, configure, inspect, or collaborate
with **Light QwenCloud** (QwenCloud Individual Token Plan · Singapore region)
from inside Antigravity.

## Available MCP tools (`light-qwen-cloud_qwen`)

- `qwen_open`: Open the interactive Light QwenCloud workspace in the side pane
  or full page. Optional arguments: `workspace` (absolute path), `model`,
  `draft` (staged only, never sent), `tab` (`chat`, `files`, `git`, `history`,
  `usage`, `settings`). Calling with `{}` works cleanly.
- `qwen_draft`: Stage a task prompt (and optional `files` excerpts `{path,
  startLine, endLine}`) into Light QwenCloud for the user to inspect and click
  Send manually.
- `qwen_status`: Read-only summary of current project, model, reasoning effort,
  permission mode (`Chat`, `Read`, `AutoRead`, `Review`, `Yolo`), busy state,
  token usage (including cached tokens), Git branch/dirty flag, pending
  approval, undo stack depth, and transcript sharing status.
- `qwen_models`: List all 17 supported Individual Token Plan models, favorites,
  saved per-model reasoning efforts, and distinct supported effort levels.
- `qwen_read`: Read the most recent visible user/assistant turns. **Only works
  after the user manually checks `共享正文给 Antigravity` in the panel.**
- `qwen_interrupt`: Safely stop an active turn.

## Safety & Permission Model (Mandatory)

1. **Human-in-the-loop spending**: Host tools can never send a model request,
   enable `YOLO`, approve file edits/commands, or inspect raw API keys
   (`sk-sp-` / `sk-spd-`). Always tell the user to review and click Send in the
   panel after calling `qwen_draft`.
2. **Permission modes**:
   - `Chat`: Conversation only, no project tools.
   - `Read`: Read/search tools exposed; every call requires approval.
   - `AutoRead` (`读自动 · 写确认`): Safe read-only tools (`list_directory`,
     `find_files`, `read_file`, `search_text`, `git_inspect`) run automatically;
     writes, commands, and `ask_user` still pause for confirmation.
   - `Review` (default): Every read, write, and command requires confirmation.
   - `Yolo`: Strictly per-conversation opt-in inside the panel; resets on
     new/resume/fork/import/project switch/restart.
3. **Never ask the user to paste an API key into chat**. Direct them to the
   panel's **设置** tab where keys are validated locally (`sk-sp-` / `sk-spd-`)
   and optionally stored in an isolated Keychain account (`Antigravity Token Plan`)
   or DPAPI slot.
