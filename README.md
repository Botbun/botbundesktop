# BotBun desktop

Chart-rule trading agents on Hyperliquid perps, paper first. Tauri 2 (Rust) +
React.

```bash
npm install
npm run tauri dev                  # Ollama optional - a cloud API key works too

npx tsc --noEmit && npm run build
python tools/check_invoke_args.py
cd src-tauri && cargo test --lib
```

## Where the code is

- `src-tauri/src/hl/` and `src/hl/`: the BotBun engine and its screens.
- The rest of `src-tauri/src/` is the app frame around it:

| file | role |
|---|---|
| `lib.rs` | windows, tray, onboarding record, settings commands, command registration |
| `ollama.rs`, `cloud.rs`, `aiauth.rs`, `resources.rs`, `setup.rs` | the AI the agents ask: a local model or a cloud key |
| `vault.rs`, `vaultkey.rs` | the app password (Argon2id/AES-256-GCM) |
| `halt.rs` | kill switch as a file, so it works when the app does not |
| `ledger.rs` | hash-chained log - selective edits are detectable |
| `legal.rs` | the Terms and Privacy Policy, their hashes, the acceptance record |
| `migrate.rs` | one-time copy of data from the identifier earlier builds used |
| `crypto.rs`, `guard.rs`, `db.rs` | DPAPI, the secret filter and outbound audit, `botbun.db` |

Front end: `src/Board.tsx` is the main window (first run, lock, menu, Settings),
`src/Sidebar.tsx` the `#dock` rail plus the shared Settings, legal and unlock
screens.

**`tools/check_invoke_args.py`** compares every `invoke()` call against the
Rust command it names. Tauri rejects a call whose argument names do not match
*before* the command body runs, so the failure surfaces as "invalid args" and
says nothing about what was wrong.

## Releases

Pushing a tag such as `v1.0.0` builds, signs and uploads the Windows installer
as a draft release (`.github/workflows/release.yml`).

## Conventions

- Comments say **why**, and especially why something that looks wrong is not.
- Tests are named as sentences describing the behaviour being protected.
- Money paths get a test before a fix is called done.

## Licence

MIT. See [LICENSE](LICENSE).
