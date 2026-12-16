# Native desktop migration

Experimental macOS client, outside the Bun build and Electron release. One Rust workspace,
feature modules first. Reference: [OpenCode desktop at edb8d03](https://github.com/anomalyco/opencode/tree/edb8d036c33e572cae937e0f689b848d2d6673a8/packages/desktop)
(paths below relative to that directory). It pins Rune c0f4d22. The first two working
increments used 0dedb52 because f554b2e failed on macOS (`AdapterInfo.limit_bucket`).
The workbench moves every Rune and renderer pin to upstream's fix, 5ceff9cc.
No OpenCode desktop crate dependencies.

## Sequence and parity map

1. Map ownership, reference code and risks (this document).
2. **Shell.** `shell`, `brand`, `theme`, `shortcuts` → `apps/desktop/src/lib.rs` AppSpec,
   titlebar/traffic lights, semantic colors from web `deriveTokens`, Rune input and
   offscreen `--snap`. `connection` → `opencode-servers` sidecar lifecycle pattern, but
   launch Node `startGateway` on an ephemeral loopback port or attach to a supplied
   gateway. `sidebar`, `projects`, `threads` → `features/projects`, `switcher`,
   `session-menu`: virtual rows, project groups, then search, Focus, pins and read state.
3. **Conversation.** `chat`, `sessions`, `find` → `crates/session-view` timeline,
   follow, disclosure, composer and pickers; `features/find`, `composer-input`,
   `mentions`, `inbox`, `timeline-extras`. Key virtual rows by message/part, use Rune
   Markdown and text editing. Keep revisioned drafts across navigation. Send and stop
   through the gateway. Adapt `opencode-kit`'s HTTP/SSE pattern to `/api/events`:
   bound queues, coalesce invalidations, overlay live text, reload snapshots on reconnect.
   Follow with permissions/forms, history, attachments and review annotations.
4. **Details and workbench.** `session-panel`, `subagents`, `side-chat` → `usage`,
   `features/subagents`, `panels`, `mcp`; reuse the reader for children and the composer
   for gateway-created forks. `workbench`, `workspace`, `worktrees` → `features/files`,
   `review`, `workspace-tools`, `annotations`, `opencode-code-view`: lazy directory reads,
   virtual source/patch rows, versioned saves. `terminal` → `terminal-surface` and
   `crates/terminal`: Ghostty VT renderer, only visible PTY connected via gateway WS.
5. **Remaining surfaces.** `settings`, `usage`, `instructions`, `remote`, `notifications`,
   `tasks` → `features/settings`, `connect`, `notifications` plus existing gateway stats,
   plugin and pairing endpoints. `browser`, `canvas`, `apps` → `browser-pane`,
   `browser-policy`, `apps/browser-engine`: isolated on-demand CEF, separate sandboxed
   canvas frames with a validated host bridge. `updates` → `features/updater` and
   `docs/releasing.md`: separate app identity, signed Node payload and engine, verify
   signed bundles and update feed before considering a release.

The development implementation uses ephemeral WebKit child views for the browser
and read-only canvas previews, rather than bundling CEF. The existing gateway's
opaque-origin frame runs the canvas with a single snapshot, following the iOS
host pattern. See [README.md](README.md) for the current scope.

## Gates

Use `packages/contracts` and `apps/web/src/lib/api.ts` as the wire contract. Never
discover or manage the OpenCode process directly. Avoid competing gateways (triggers,
remote listener); prefer attaching when one runs. Development needs generated gateway
modules. Test writes only with a private HOME/XDG, authenticated isolated service and
fake provider. Inspect offscreen frames, profile long lists and streaming, verify child
cleanup and `bun check` before parity decisions. Native GPU/window behavior, IME,
accessibility, engine licensing, macOS signing and update recovery need separate gates.
