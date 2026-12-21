# BotBun phone link protocol, version 2

The wire format between the BotBun desktop app and the BotBun Android app.
Keep this file identical in both projects.
Any change bumps the version. Version 2 (2026-11-28): one-time pairing code shown on the PC after
Allow; risky actions approved with the phone's own lock (Android Keystore signature) instead of a
PIN set on the PC.

## Pairing QR code

JSON text:

```json
{ "ha": 2, "n": "RIG-PC", "a": ["192.168.1.20", "100.88.4.12"], "p": 47821, "f": "<sha256 hex>", "c": "<code>" }
```

| Key | Meaning |
|---|---|
| `ha` | Protocol version (2). A phone with another version says which side to update. |
| `n` | PC name, shown on the phone |
| `a` | Addresses to try in order: home network, then Tailscale (100.64.0.0/10) |
| `p` | Port |
| `f` | SHA-256 of the PC's TLS certificate (DER), lowercase hex. The phone accepts no other certificate. |
| `c` | One-time QR code, valid 5 minutes, one use |

## Transport

HTTPS (TLS 1.2 or 1.3) to `a[i]:p`. The phone checks only the certificate fingerprint, never the
server name (new PC certificates name `botbun.local`). HTTP/1.1; JSON bodies; at most 256 KB. The PC accepts only
home-network (10/8, 172.16/12, 192.168/16) and Tailscale addresses, 4 requests per second per
address (burst 12). A 429 means slow down.

## Endpoints

`GET /hello` → `{ "ha": 2, "v": 2 }`, no token.

### Pairing, step 1: `POST /pair`

`{ "v": 2, "code": "<c>", "device": "Pixel 8", "key": "<base64 DER SubjectPublicKeyInfo>" }`

`key` is the phone's approval key: ECDSA P-256 made in the Android Keystore, usable only within
10 s of the phone's own unlock (fingerprint, face, PIN, pattern). The phone must have a screen lock.
The PC shows "Allow?" and the request waits up to 120 s.

- 200 `{ "need_otp": true, "pairing": "<id>", "expires": <ms>, "pc": "RIG-PC" }`: the PC now
  shows a 6-digit one-time code (5 minutes, 3 tries). It only confirms this pairing; it is never a
  password.
- 400 `{ "update": true }` wrong version; 400 bad key; 403 code wrong/used/expired or the PC said no.

### Pairing, step 2: `POST /pair/confirm`

`{ "pairing": "<id>", "otp": "482913" }`

- 200 `{ "token": "<64 hex>", "device_id": 3, "pc": "RIG-PC" }`. Store the token in the app's
  private storage.
- 403 `{ "wrong_otp": true, "tries_left": 2 }`, or `{ "restart": true }` after 3 wrong codes or
  expiry (scan again).

### Calls: `POST /call`

Header `Authorization: Bearer <token>`. Body `{ "cmd": "hl_list_agents", "args": { ... } }`.
`args` are what the desktop screens pass to Tauri `invoke` (camelCase keys).

Approve-level commands also carry `"approval": { "payload": "<text>", "sig": "<base64 DER ECDSA>" }`,
where `payload` is the JSON text
`{ "v": 2, "d": <device_id>, "ts": <ms>, "n": "<random hex, 32 chars>", "cmd": "...", "args": {...} }`
signed (SHA-256) by the phone's key right after the phone's unlock prompt. The PC checks the
signature with the key from pairing, that `d` is this phone, that `ts` is within 2 minutes, and that
`n` was not used before; it then runs the `cmd` and `args` from the signed payload.

- 200 `{ "ok": <the command's result> }`
- 401 `{ "unpaired": true }`: revoked, unknown, or unused for 30 days. Go back to Scan.
- 403 `{ "pc_only": true }`: not allowed from a phone.
- 403 `{ "need_approval": true }`: send again with an approval.
- 403 `{ "need_repair": true }`: paired with version 1 (no key); pair again to approve.
- 422 `{ "error": "..." }`: the command itself refused (for example a limit). Show the text.

Which commands are read, control, approve or PC only: src-tauri/src/hl/phone/allow.rs (desktop).
