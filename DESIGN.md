# Native Mesh tray

One identity per machine: the child runs as the user against `~/.mesh-llm`, and
Public/Private are flags on that node. Launcher state is `~/.mesh-app`
(`launcher.json`, `mesh.log`). Changing mode forgets the Mesh being left, so
there is no separate Start Over.

OS-native status menu, constructed once: a status line, Settings…,
Chat, Quit. Every control lives in the panel (`mesh-panel`, a GPUI window in
its own crate so the tray never links GPUI): Public/Private, invites, Share
compute and Share-when rules, model and price, Payments, Chat (prominent),
Console (small link), Reset and Quit. The tray stays the single owner of
settings, sharing rules and the engine; the panel sends actions over
`panel_ipc` and renders the state the tray publishes. Runtime guards handle
unavailable/busy actions; process supervision continues independently. No
roster, no per-person controls, no extra settings website, wizard, Buzz
UI/runtime or webview.

## One code, both directions

Private launches `--owner-required --trust-policy require-owned`, with
`--min-node-version` when this node creates the Mesh and `--join <code>` when it
joins one. Under `require-owned` the engine consults no list: a peer carrying a
valid owner attestation and the same signed Mesh policy is trusted, mutually
(`mesh/ownership.rs:355-416`). So membership *is* the Mesh, and the invite is the
membership.

The version floor is the whole reason a requirement is declared at all: a
requirement-aware Mesh has a policy-derived ID and a signed 24-hour bootstrap
token that only the origin owner's key can sign (`mesh/node_identity.rs:106-185`).
An unrestricted Mesh has neither, and its invite falls back to an unsigned
address token. A joiner must not declare the floor — it inherits the policy from
the token it pastes.

Copy an invite reads `token` from the running child's own status endpoint, after
checking that the child is this app's PID, private, and reporting a verified
owner. An empty token is the engine declining to emit a legacy code
(`node_identity.rs:181-185`); that is the one actionable case and it is reported
as "ask the person who invited you for a new one". Join validates the pasted
token, replaces the selected invite, and restarts.

## Honest intermediate states

Joining restarts the runtime; until it is ready the node is not in the Mesh.
Joining while already private replaces the selected Mesh with the new
code. Joining from Public is a mode change, so it forgets nothing that still
applies. Going Public forgets the code, which is not a revocation: there is no
Mesh-wide eviction, and the clean kick is re-forming the Mesh.

## Native verification still required

No final screenshots or UI click/delivery proof; the menu-bar journey is
unverified for a particular packaged candidate. The trust model itself
is proven on four identities across two Macs with the unmodified 0.76.2 runtime,
on a LAN — NAT traversal between houses is a separate, unsolved problem. Portable
native paths compile but are not Windows/Linux product verification; Windows
runtime isolation remains gated. No accessibility/keyboard/QR success claimed.

The engine runs as a child process of the tray (`mesh-tray --engine`).
Shutdown closes the child's stdin; the child stops its node and exits. If it
has not exited within 60 seconds, the tray kills it through its Child handle.
A stop that arrives while the engine is still starting waits up to 10 seconds
for startup, then stops cleanly; past that, startup is abandoned and config
snapshot cleanup is best-effort. No HTTP shutdown endpoint is assumed.

## Durable private restarts

With an engine containing [mesh-llm #1896](https://github.com/Mesh-LLM/mesh-llm/pull/1896)
(merged as `37fe1fa2404145ce9242892c12f61b283a83a931`), invite expiry alone does
not prevent an admitted member from restarting. The tray retains the selected
invite in `launcher.json`; the engine restores matching verified membership from
`mesh-adopted-membership.json`, including saved peer addresses. The owner restores
`mesh-genesis-policy.json`. These engine files are not the removed tray seeds list.
Missing/corrupt membership, failed persistence, deliberately leaving the Mesh, or
unreachable peers can still prevent rejoining. Fresh nodes cannot use an expired
invite through this normal join path.

The earlier engine live matrix covered expired-invite restart, owner restart,
owner-offline re-formation and fresh-node rejection. Candidate-specific UI checks
remain distinct from that engine evidence. See the merged PR for implementation.

Packaging selects one engine product: a pinned source commit or a numbered
release containing the required fixes, with its matching native runtime. The
preview packager's historical official-release pins are still 0.76.2, which
predates #1896; its explicit source option supports newer source candidates.
There is no runtime choice between two engines and no version setting for users.

## Payments

A thin controller over Mesh's wallet (mesh-llm #1926). Mesh owns the wallet,
ledger, prices, budget and settlement; the tray sends local operator API
requests (`POST /api/wallet`, pinned to the retained runtime's PID) from a
worker thread. The SDK has no typed wallet operations yet; when it does, the
calls move there and the panel does not change.

Three fixed actions in the panel. The balance is shown only after a successful
read with a wallet present. Reads happen when ready, then every 10s. The last good value is retained
internally, never presented as a fresh balance after a failed read. Each action
reads Mesh fresh when clicked.

```text
Pay…                      [x] Pay for models + daily limit (UTC day)
Get paid…                 [x] Charge for the served model + one price per M tokens
Add funds…                balance + Lightning invoice
```

The wallet is created lazily by Mesh (first Add funds, or when paying needs
it); there is no enable step, and the tray never creates one by reading.
Add funds takes an optional amount (blank lets the payer choose) and shows the
BOLT11 invoice as a `LIGHTNING:` QR with Copy and Check payment. Check matches
this invoice's payment hash in the wallet's transactions; balance growth is not
treated as receipt. Funding never enables spending. The tray serves one model,
so Get paid prices that model (same price for input and output). No send/withdraw UI.

The native dialogs are AppKit only. Elsewhere the panel draws the form and the QR code
itself, in the Payments section, and Mesh looks for the payment every ten
seconds instead of offering Check payment. The panel only sends the amount and
shows what the tray publishes: it never talks to the wallet.

## Share compute

One persisted launcher preference, defaulting on to preserve existing behaviour,
shown as a switch in the panel. No model picker or payment
policy is added. The switch reflects the saved serving preference, not proof
that a model is healthy.

Changing it cooperatively stops the engine child process, waits for exit,
saves the preference, and restarts via the SDK serve/client entry point. Off
skips automatic model selection and uses client mode, not an empty serve-model
list (which could still load configured models). Connection, invites, identity,
ports and payment policy are unchanged. Active requests can be interrupted by
the restart. No live engine or Keychain-touching validation is automated here;
panel interaction, accessibility and actual unload/rejoin need a human trial.

## Explicit Reset settings

Reset settings replaces Retry startup. This supersedes the earlier “no separate
Start Over” design: Mic requested a genuinely fresh private membership boundary.
It first disables paying, removes model prices and verifies both via the owned
runtime's API. Without the payments plugin, which is only installed with a
wallet, there is nothing to disable. Then it requests shutdown and waits for
successful completion, including past the warning deadline. An error is not
evidence of shutdown.

Only after a successful stop, Reset removes `mesh-id`,
`mesh-genesis-policy.json`, `mesh-adopted-membership.json` and `last-mesh`.
The owner keystore, ownership attestation, wallet/balance/history, node key,
engine config and models are not deleted by this operation. The engine itself
may rotate its transport identity on public/private transitions. Launcher
settings become Public, compute on, ports 3232/9447, with no saved invite.
The next originated private mesh gets a new genesis policy; accepting a new
invite adopts that invitation's mesh instead. This does not evict members from
the old mesh or exclude anyone from public service.

A `private-reset-pending` marker is written before removal and retained until
launcher defaults are saved. Startup refuses to run with that marker; Reset
can resume retirement without a running engine. File-type errors fail closed.
Custom node-key namespaces are not supported by
Reset: the pinned SDK does not export its state-directory resolver. Reset also
refuses a detected live runtime lock. On Windows the engine takes no lock, so
Reset checks instead whether its lock file is still open. An engine that only
uses the mesh has no such file and is not detected: users must keep other
CLI/Buzz engines stopped during this shared-profile operation. There is no cross-application
profile transaction lock in the pinned SDK, so concurrent external startup is
not supported.

Quit during a pending stop cancels the queued restart and waits for shutdown;
it does not force-kill other processes. Payment errors may leave some preferences
disabled, but never claim to have completed the reset.

## Unexpected engine exit

The tray schedules at most one automatic restart per app launch, after three
seconds. Quit cancels it; intentional settings stops do not schedule it. Restart
waits for the previous engine child to exit, so two engines never share the
profile. Because the engine is a separate process, an engine
abort does not take the tray down with it.

## Another engine on this computer

A node started from the command line, or as a service, uses the same profile and
other ports. An engine that shares loads the profile's node key, so two would be
one node to the Mesh. Before sharing, the tray asks each live engine for its
node id. Next to one that has ours it starts a client, which has a throwaway key
and runs beside any other, so Chat keeps working. It looks again every minute
while it shares or would like to: ours stops sharing when another starts, and
shares again once that one has stopped.

## Installed wallet providers

The pinned engine includes payment policy/ledger support, but no built-in Lexe
SDK or `wallet-lexe` re-exec. The app only dispatches the built-in blobstore;
installed `wallet.v1` providers run as their own executables, managed by Mesh.
Provider discovery uses the shared user plugin store, not app bundle resources.
See README for installation and the fresh-profile restriction of Lexe v0.1.0.
No wallet migration or silent provider fallback is performed by the app.


## GUI refinement candidate

The tray owns model/pricing preferences as well as launcher settings. The panel
reads one published `panel_ipc::State` snapshot; model and price edits use typed
queued actions. Hardware eligibility and the automatic
recommendation refresh at engine start, not on the panel timer. Engine startup
still makes its own current-memory check. External edits to `mesh-app.toml` take
effect after relaunch, not by live polling.

The panel follows system light/dark appearance. Secondary buttons are transparent
(ghost style); the window background stays opaque for reliable text contrast.
Toolkit buttons/switches replace click-only div controls; OS VoiceOver
verification remains separate from compilation.

Advanced holds a memory limit (it caps the tray's own model pick as well as the
engine's planning), the folder of the models (not on macOS), whether other
members see this computer's name and GPU, the two ports, and shortcuts to the
engine config, the log and a restart. The models folder is given to the engine as
`HF_HUB_CACHE`. It must be on a drive of this computer that takes files over
4 GB. While that drive is unplugged Mesh runs without sharing, looks for it
again, and downloads nothing elsewhere. Models already downloaded are not moved,
and Reset keeps the choice. Each change
is checked by the tray before the engine is stopped, so a port already in use
leaves the running engine alone. Finer engine settings stay in `config.toml`,
which the app opens and never rewrites.

`mesh-panel --preview` is read-only sample data, with no profile reads, command
writes, engine launch, or wallet activity. Set `MESH_PANEL_PREVIEW_THEME=light`
or `dark` only for a fixed preview appearance. Normal operation ignores that
variable. The optional `visual-test` feature enables macOS Metal headless image
capture via `--capture=/absolute/path.png`. This feature uses the pinned GPUI
backend test support directly; the umbrella Kit test feature currently resolves
conflicting optional fast-backend dependencies in this workspace.

The window opens at 420×640. The Mesh mark is the state: lit while sharing, dim
when not, when no model is loaded or when no engine runs, whatever the switch
says, and a slow pulse only while requests are running or Mesh is starting or
restarting. Under it, one word, one line and two buttons, the filled one being
the likely next step. What went wrong goes there too, since the end of the list
is out of sight. Then a flat list: Model, Network, and four folded sections, one
open at a time (When to share, Use with your agent, Payments, Advanced). Each
header shows its current setting. A line above them all says when a newer version
can be downloaded, in a published Windows build. Colours are the brand's black and white only,
with no accent. When the panel opens, or sharing starts, the five arms of the
mark come in one after the other and join up, in under two seconds. Everything
else that changes (a section unfolding, the mark lighting up or making room)
takes a quarter of a second, can be reversed midway, and is skipped when the
system asks for reduced motion. The controls never wait for an animation.

When to share holds the conditions that pause sharing, each shown only where the
app can read it: the hours window everywhere, the busy-machine pause on macOS,
and on Windows little memory left, a running game, battery power, and sharing
only when nobody is at the computer, whichever account they use. The game and battery pauses start
switched on, because the first thing sharing would otherwise do on a Windows PC
is slow a game down or empty a laptop. A game is a program with a window from a
store's folder, one in exclusive full screen, or any other that keeps the
graphics card busy; browsers, the desktop and Mesh itself never count. When only one card of the PC can hold a model, only what
runs on that card counts. Two looks five seconds apart must agree, a model still
loading is stopped too, and a game is over once it has been gone for two
minutes. `mesh.log` names each program that looked like one; one that is no game
goes in `not_games = ["program.exe"]` in `mesh-app.toml`, which Mesh reads again
while a game pauses it. Everything is read on this computer and nothing about it is sent anywhere. The
section also holds, on Windows, starting Mesh at sign-in: a value under the
user's `Run` key, off until asked for, that opens no window and respects the
startup list in Windows' settings. The sunshine condition was removed, with its
weather and IP location requests. Older settings with `spare_power` turn the
hours window on, 10:00 to 15:00 unless other hours were chosen, so a machine that
shared only when sunny never starts to share at night. `location` is ignored.

The same section keeps a Windows PC on while it shares, switched on from the
start: Windows counts the keyboard and the mouse, not the work done for others,
and a PC that sleeps shares nothing. The screen still turns off, and on battery
the PC can sleep. Nothing holds it while sharing is off or paused, except when it
only waits for the user to leave.

`MESH_PANEL_PREVIEW_OPEN=rules|agent|payments|advanced` unfolds a section in the
preview, `MESH_PANEL_PREVIEW_OFF=1` shows sharing switched off,
`MESH_PANEL_PREVIEW_STOPPED=1` an engine that could not start,
`MESH_PANEL_PREVIEW_WORKING=1` shows requests running,
`MESH_PANEL_PREVIEW_INVOICE=1` an invoice to pay in the Payments section, and
`MESH_PANEL_PREVIEW_UPDATE=1` a newer version.
