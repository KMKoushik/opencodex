# OpenCodex Rune (macOS, development)

From the repository root with Rust 1.99, Node 24 and Bun:

```sh
bun install
bun canvas
cargo run --locked --manifest-path apps/rune/Cargo.toml
```

The default starts a private loopback Node gateway. `OPENCODE_URL` and
`OPENCODE_PASSWORD` select its upstream service as in web development. If a gateway
is already running, reuse it to avoid duplicate canvas triggers:

```sh
OPENCODEX_GATEWAY=http://127.0.0.1:4310 cargo run --locked --manifest-path apps/rune/Cargo.toml
```

Append `-- --snap /tmp/rune.png --scale 1` for an offscreen frame. Add `--chrome`
to include Rune's macOS traffic-light overlay and reserved header space. Snapshot mode
waits for initial reads; interactive launch does them on a worker. The binary expects
the source tree and installed dependencies unless packaged. See [PLAN.md](PLAN.md) for parity work.

## Build the standalone app

Run `node apps/rune/package.mjs` from the repository root on macOS with an official
Node 24 installation (including its LICENSE). This stages a private Node executable,
the bundled gateway, the web client for paired devices and the release binary
in `apps/rune/target/OpenCodex Rune.app`.
It signs ad hoc by default, or with `RUNE_SIGN_IDENTITY`, then verifies the signature.
The development app uses `dev.opencodex.rune` and accepts `opencodex://session/…`
links. It has no update feed. For an offscreen bundle check use
`"apps/rune/target/OpenCodex Rune.app/Contents/MacOS/OpenCodexRune" --snap /tmp/rune.png`.

Open a folder with ⌘O or search threads with ⌘K. Type an absolute path or `~/`,
use Tab to enter a suggested folder and Return to open it. The folder button
opens the native macOS chooser. Click a thread or use **+**
beside a project. A new conversation is created on
first send. Return or ⌘Return sends, Shift+Return inserts a line. Click the model or thinking
level to change the next prompt. `OPENCODEX_SESSION=ses_…` opens a specific
thread at startup, also useful with `--snap`.

## Development scope

- The virtual transcript groups turns and nested tool and reasoning disclosures.
  Expand a tool to see its arguments, result, errors and historical file
  patches when supplied by OpenCode. Subagent calls open a second virtual
  timeline in the panel, with independent history, streaming and permission
  decisions. Use the panel's back arrow to filter the list by running status.
  Live failures show the provider's message. Starting another run clears the
  live alert while keeping errors in earlier turns. Usage, read receipts and
  sidebar markers update from native events without reloading the transcript.
  ⌘F finds text in loaded prompts and Markdown answers, including folded turns.
  Code blocks and wide tables scroll horizontally in replies and Markdown previews.
  Markdown images load as they enter view, including images inside links,
  styled text, headings and tables in completed replies and file previews.
  Nested images use up to 256 slots in Markdown up to 1 MiB. Click a project image
  or file link to pin the file, or click a remote or embedded picture to
  enlarge it. Failed image loads can be retried in place.
  A standalone canvas link shows the app or canvas title, icon and last
  update. Open the card or an inline link to run the page in the panel.
  Scrolling near the beginning loads earlier messages. If a page fails, retry
  it in place. **Jump to latest** resumes following the reply. Hover over a
  response to copy its original Markdown. Select part of a response to quote it, add a
  comment or ask in a side chat. File selections and image points can also
  be attached to the next message. Review chips above the composer let you
  inspect the original excerpt, edit or remove comments before sending.
  In an open group Return saves an edit, Shift+Return adds a line and
  Escape cancels the edit or closes the group.
  Select a sent comment chip to inspect quotes and notes. Select an image
  in the draft or transcript for a larger preview; Escape dismisses it.
  DOCX attachments open a searchable document preview with a Download action.
  Other attachments open the system save dialog.
- Type to compose, `/` for local and server commands and skills, or `@` for
  file, skill, thread and canvas references. Use the plus button, drop files
  on either composer or paste an image with its caption. Scroll the attachment
  row horizontally to preview or remove files. Each message accepts up to
  100 files, 10 MiB per image, 80 MiB across images and 20 MiB per other file.
  Pasted and restored slash commands are checked against the project's current
  commands and skills before starting a session or moving it to a worktree.
  Use ↑/↓ and Tab or Return to choose a suggestion, Escape to dismiss it,
  or ⌘Return to send directly. Picked mentions stay highlighted while their
  complete tokens remain in the draft.
  Choose a primary agent with the bot menu or `/agent plan`. Selection is saved
  with the draft and applied on send through OpenCode's native agent switch.
  The model menu groups models by provider and shows up to five most-used
  choices. Search by provider, name or ID, use ↑/↓ to navigate, ←/→ to
  collapse or expand groups and Return to choose. Thinking effort is remembered
  per model. Hover over or focus the ring next to the model to see the latest
  response’s context usage. The ring turns amber at 75% and red at 90%.
  **Permissions** changes access for this
  thread, with explicit confirmation before enabling full access.
- Permission cards appear in the transcript of the requesting thread, side
  chat or subagent. Each request can be answered independently. **Always allow**
  appears only for savable rules. **Enable full access** asks for confirmation
  for that specific session. Failed decisions can be retried in place.
  The question dock handles conditional forms. Use
  the number keys to choose an option and ⌘Return to advance. Enter custom
  multiselect answers one per line. Text, number, integer, boolean and
  external steps share a review screen; edit an answer there or press
  Return to send. For dates, enter `YYYY-MM-DD` or open the calendar and
  use arrows and Return. Local date-time answers include `THH:MM`.
  Collapsing a question or retrying a failed submission keeps your answers.
  Questions from running subagents appear after the main chat’s questions.
  You can answer in the main dock or directly in the subagent reader.
  Pending prompts appear from the native inbox. Sending while blocked on
  a shell or subagent asks the gateway to background that work.
- The activity tray above the composer follows running subagents and shell
  commands even after the reply finishes. Expand it to open a child chat,
  inspect requests, or read a command's recent output. Only an open output
  reader polls, using byte cursors and keeping the last 64 KiB. **Stop command**
  asks for confirmation and stops only that OpenCode shell. The disclosure
  preference is shared across chats.
- The sidebar remembers open folders in order and the current selection.
  Closing the last one returns to the folder form. The project name on a
  new thread opens a searchable list of recent OpenCode projects, including
  closed ones. Opening a folder validates it on the gateway host. Folders
  can be reopened before OpenCode assigns an ID. Settings registers a
  project on Add or when editing its metadata or instructions. Historical
  identities for one directory share a sidebar row. Preview a website favicon,
  load an image URL or drop an image to crop a 128px icon before saving.
  Project images load as they enter view; failed URL icons
  fall back to the project's initial.
- New threads have starter prompts. For Git projects, choose **Local** or
  **New worktree** below the composer and search for a starting branch.
  The gateway moves the empty session before the first prompt is sent.
  Removed checkouts leave a read-only conversation. ⌘[ and ⌘] navigate thread history.
  Right-click a thread to pin, mark done or unread, mute, regenerate its
  title, copy a link or export Markdown/JSON without switching chats.
  In Focus, filter projects and worktrees independently and ⌘-click or Shift-click to select multiple
  threads. Mark finished threads done together or undo the change. Drag
  pinned threads to reorder. Hold ⌘ to see numbers for the first nine
  pinned and active Focus threads. ⌘1–9 opens one and focuses its composer.
  ⇧⌘K moves focus to the current sidebar row. Use arrows or Home/End to
  navigate, Return to focus the message input, or ⌘Return to mark a thread
  done and advance. The sidebar remembers up to 50 pinned IDs,
  fetching older pins outside the recent pages on reconnect. Click the title
  to rename a conversation. The title-bar menu offers the same actions as
  right-clicking a thread without closing your workspace. Use `/compact` to
  summarize history. `/undo` stages the last turn and restores its text, mentions
  and attachments in the composer. `/redo` restores the conversation; sending
  a replacement prompt instead applies the staged undo. `/fork` opens a
  keyboard-navigable list of earlier prompts. Choose the latest state or the
  point immediately before a prompt. Load more history from the list itself.
- **Side chat** opens a second live transcript beside the main thread. Use
  `/side [question]` to fork a tab or **Ask in side chat** to append a quote
  to an idle one. Each tab has its own draft, model, question and approval
  state. ⌘F searches the focused chat. Side history and `/undo` stop at the
  fork. If the first `/side` question fails, the client requests deletion of
  the new fork and keeps the original draft and mentions. Closing the panel
  keeps the chats; deleting a tab requires confirmation and clears its draft.
- The sidebar opens Tasks, Apps, settings and usage. The board uses the gateway
  tasks plugin; external connections report it as unavailable. Filter by
  project or assignee, press Return to keep adding tasks, drag cards between
  lists or select a title to edit. Click the board background to save, or press
  Escape to cancel. Changes from agents refresh the open board automatically.
  Starting an agent from a card or canvas uses the last model and thinking
  level chosen for the task's project. Return to the linked chat from its card. Apps opens
  interactive views, run history, linked chats, code and settings. Run a
  scheduled function manually or check its next run in Settings. Expand a
  run to see logs, model choices, timing, errors and linked sessions.
  The Code tab uses the read-only file editor; ⌘F searches the selected
  source file and ⌘G or ⇧⌘G steps through matches. Choose
  an icon or override the model inherited from the creating chat.
  Session details are in the title bar, with subagents,
  files, changes, terminals, browser, side chats and canvases in the right rail.
  The session popover shows context, Git totals, subagent costs, skills and MCP.
  MCP sign-in opens the system browser. Paste a code when prompted, or use
  **Browser can’t reach this computer?** to paste the redirect address when
  the server supports it. Each server tracks its own progress and retries.
  Escape restores an expanded panel, then closes it. ⌘W closes the active document.
  ⌘B toggles the sidebar, ⌘N starts a draft and ⌘, opens settings.
  The wordmark menu links to settings sections. Control+⌘F toggles macOS
  fullscreen. Video fullscreen stays inside the window; Escape exits it,
  Space toggles playback, arrows seek or change volume and M toggles mute.
  Switching threads restores the panel, width, tree and diff preferences, up to
  64 document tabs and 12 canvas tabs per thread. Reopening a panel reloads its
  contents from the gateway.
- Files and Changes have a resizable, filterable folder tree. Use ↑/↓ or
  Home/End to move, ←/→ to collapse or expand folders and Return to open
  the focused item. Search shows matching files under their parent folders.
  Single-click to preview, double-click to keep a tab. Follow a folder link to browse its
  entries. For media and files opened from a listing, use ←/→ or the toolbar
  to step through siblings. Stepping keeps unsaved edits in their own tab.
  Links to files outside the project open in their own tabs, with the project
  tree still rooted at the chat directory. With a tab focused, use ←/→ to
  cycle through open files or Home/End to jump to the first or last.
  Review working or base-branch changes
  in unified or split view. Expand gaps separately, up to 20 lines at a time.
  Select lines in either gutter and use the comment button to attach a review
  to the draft. Click a note in the diff to edit it, or × to remove it.
  Search rendered Markdown with ⌘F, follow heading links, or select an excerpt
  to quote or comment. Switching to source shows the note beside its original
  lines, even if the selection crossed bold or italic text.
  **Open in…** on the right rail copies the project path or opens the current
  checkout in an installed app. **File actions** copies the full path or asks
  Finder to reveal the file. Offscreen runs never launch other applications.
  Focus an image and use +/− to zoom, 0 to fit, or 1 for actual size.
  Double-click or pinch to zoom around the pointer. Drag to pan, annotate a
  point at any zoom level or download the original. Video plays in-window.
  PDF pages scroll continuously. Enter a
  page number, use the arrows, zoom, rotate or download the original. Rasterization
  runs one page at a time, with a 48 MiB cache target and a 64 MiB input limit.
  Zooming in refines low-resolution pages. Documents up to 16 MiB and 1,024
  pages keep relative paper sizes and orientations across cache evictions.
  The virtual DOCX preview
  supports headings, styled runs, lists, nested tables, embedded raster images
  and ⌘F. It reflows content rather than reproducing Word's print layout.
  Video, PDF and large image streaming require the gateway's local-file support.
  Text files open directly in Rune Kit’s code editor up to the gateway’s 2 MiB
  limit. Use ⌘F to search the file, Return to advance, and Escape to return to
  the selection. Drag the gutter or press ⇧⌘M to comment on a line range.
  Comments appear below the matching lines while the file version and quote
  match. Press ⌘Return to save a comment, click a note to revise it, or select
  **Edit** to resume editing the source with its original undo history.
  ⌘S saves against the original gateway version. Workspace events refresh the
  active tree and changed document. A dot marks unsaved tabs; if the disk
  version changes, the editor preserves your work. Up to eight unsaved file
  edits live in memory. Draft text, attachments, mentions, model preferences and local
  appearance are saved in `~/Library/Application Support/dev.opencodex.rune/workspace.json`
  (private mode, 128 MiB limit). `OPENCODEX_RUNE_HOME` redirects that directory;
  offscreen runs disable persistence unless it is explicitly set.
- ⌘J opens a resizable terminal drawer (bottom or right under Appearance).
  Ghostty VT decodes styles, graphemes, cursor position and scrollback and
  encodes special keys and paste. Hiding the drawer or switching tabs detaches
  without ending the shell. Click a tab, use ←/→ or Home/End to switch,
  then Return to focus terminal input. Exited tabs show their exit code
  and any replay still available. The visible drawer follows PTY changes
  from other clients and retries list reads on request. Closing a terminal
  tab ends that PTY. The first
  build downloads a checksum-verified libghostty-vt release via `ghostty-vt-sys`.
  If the socket drops, the terminal resumes from its output cursor after
  1, 2 and 4 seconds. **Reconnect** retries manually after that. Pasting up to
  1 MiB sends UTF-8 chunks without splitting characters. Ghostty encodes
  control chords, F1–F24, Kitty keyboard input and bracketed paste using
  the active terminal modes. Windows line endings paste as a single break.
  Ghostty encodes mouse buttons, motion and wheel reports when an application
  requests them. Shift+drag selects local text even in mouse-aware programs;
  Option+drag selects a rectangle. Double-click a word or triple-click a line,
  then use ⌘C to copy. Ghostty joins soft wraps and preserves explicit newlines.
  Shift+wheel stays local. The terminal renders inline Kitty
  images, including virtual placements drawn with Unicode placeholders. It
  follows Ghostty’s background, text and foreground layers and limits images
  to 10 MiB of storage and 128 visible placements. File and shared-memory
  image transfers are disabled.
- Browser tabs accept HTTP(S) addresses, development servers, searches and
  local HTML links. Local pages require gateway local-file support. Resources
  are scoped to the page’s folder and limited to 32 MiB each. ⌘L selects the
  address, ⌘T opens a tab and ⌘W closes it. Stop pending connections from
  the toolbar, or use **Try again** after a load failure or renderer crash.
  Back and Forward follow page loads and same-document history, including
  query and fragment changes. Each thread keeps up to 12 tabs. Up to four
  live pages retain navigation history;
  the workspace file stores URLs and the selected tab, not cookies. Comment
  on a page or canvas to select elements, mark regions or draw. Attach the
  marks with or without a note. The draft includes the selection and a
  cropped WebKit image; Escape cancels. If capture fails, the selection
  stays in the draft with a warning.
  Open a canvas tab to interact with its saved data, run app functions, use
  the task board where enabled, comment, or inspect its source. Canvas writes
  include the last known revision and conflicts adopt the gateway value.
  The visible frame, code, canvas list and run log refresh on gateway
  events. A burst of file or task changes shares one refresh per view.
  For scripted `--snap` runs, opt in with
  `OPENCODEX_RUNE_WEBKIT_SNAP=1` to include WebKit page content. This runs the
  page in a never-shown host and reads only its view through WebKit.
- Settings opens a full-page navigation view. ⌘/ shows the shortcuts generated
  from the web command catalog. Appearance follows macOS by default. Change
  light and dark presets, palette seeds, contrast and chat text size individually.
  Projects supports name, color, icon, instructions and worktree management.
- Usage opens on Limits with remaining allowances, usage pace and reset times.
  Overview uses the local time zone, with period, project and spend/token controls.
  Hover or focus a stacked bar to inspect providers. The model table follows
  the selected metric. Both views refresh every five minutes while open.
  External OpenCode connections cannot read plan
  limits, edit global instructions or manage local plugins.
- Remote access uses the gateway's listener, tunnel settings and revocation
  routes. Use the packaged app for **Add device**. Scan the QR or enter the
  one-time code before the countdown ends. The source gateway serves only
  the API. Turn on notifications per event in General in the
  bundled macOS app. Returning to the app clears delivered chat alerts.
  General shows the disabled development update control and links to the
  project’s release notes. The offscreen renderer never requests notification access.
  Live OS delivery and pairing with an external device need separate verification.

For an isolated offscreen event test, `OPENCODEX_RUNE_LIVE_SNAP=1` enables the
gateway SSE subscription during `--snap`. Normal snapshots use initial reads only.
