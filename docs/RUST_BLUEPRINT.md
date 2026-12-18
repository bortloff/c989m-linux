# Rust Application Blueprint Architecture

> **Purpose:** Reusable engineering guardrails, anti-footgun standards, and multi-agent execution rules for Rust desktop & hardware applications (`c989m-linux` and future projects). Every crate, agent, and code-review observer enforces these constraints.

---

## 1. Compiler & Lint Baseline (Non-Negotiable)

Every crate root (`lib.rs` / `main.rs`) must declare:

```rust
#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![warn(clippy::pedantic, clippy::nursery)]
```

- **Zero `unsafe` in application & core crates:** Hardware FFI (`hidapi`) and GPU/windowing FFI (`eframe`/`glow`) stay encapsulated inside audited upstream crates.
- **No `.unwrap()`, `.expect()`, or `panic!()` in production paths:** Only permitted inside `#[cfg(test)]` modules (via `#[cfg_attr(not(test), deny(...))]`). Use `?`, `Option::ok_or(...)`, or explicit fallback handling everywhere else.
- **Zero-Warning CI Gate:** No task is considered complete until all three pass cleanly:
  1. `cargo fmt --all -- --check`
  2. `cargo clippy --workspace --all-targets -- -D warnings`
  3. `cargo test --workspace`

---

## 2. Type-Driven Safety (Make Illegal States Unrepresentable)

Classic Rust & AI-code footguns happen when raw primitives (`u8`, `usize`, `Vec<u8>`, `String`) flow unchecked across module boundaries.

| Footgun | Blueprint Rule |
| :--- | :--- |
| Swapping `brightness: u8` and `speed: u8` or passing out-of-range values | Wrap bounded domain values in validated types or constructors (`Brightness`, `Speed`, `Rgb`, `WheelSlotIndex`, `KeySlot(u8)`, `LedSlot(u8)`). |
| Passing wrong-length `Vec<u8>` to flash writes | Represent fixed-size packets as `[u8; 64]` on the stack and table buffers via `TablePayload` / `DeviceTables` whose constructors validate exact length against `TableSpec::size()`. |
| Stringly-typed `Result<T, String>` errors | Define structured `thiserror` error enums per boundary (`ProtocolError`, `ValidationError`, `ProfileError`, `CoreError`). Convert to user-friendly display messages only at the UI boundary. |
| Silent `match` drift when adding a variant | Never write catch-all `_ => {}` on internal enums (`TableId`, `KeyBinding`, `NavTab`, `WorkerCmd`, `WorkerEvent`). Let the compiler force exhaustive handling. |
| Boolean soup (`apply(true, false, true)`) | Use named option structs (`ApplyOptions { dry_run, verify_readback, force_all }`) or explicit 2-variant enums (`KeyLayer::Top | KeyLayer::Fn`). |

---

## 3. Ownership, Lifetimes, & `egui` Architecture Rules

The #1 source of messy clones, `Rc<RefCell<...>>` sprawl, and borrow-checker fights in Rust GUIs is mutating giant global state structs inside nested `egui` UI closures.

1. **Action-Returning Views (TEA / Unidirectional Data Flow):**
   - Complex views (`views/*.rs`) and custom widgets (`widgets/*.rs`) should take `&AppState` (or narrow read-only view models) plus minimal local widget state, and **return `Vec<UiAction>`** (or `Option<UiAction>`).
   - `App::apply_action(&mut self, action: UiAction)` processes all state mutations, undo-stack pushes, diff recomputations, and `WorkerCmd` dispatches in **one central place**.
   - Result: zero borrow fights, trivial headless unit tests for every UI interaction, and automatic `Ctrl+Z` undo coverage!
2. **Never Block the UI Frame Loop:**
   - **Forbidden on the `egui` thread:** USB HID calls, `std::thread::sleep`, blocking `flock` waits, recursive filesystem walks, or synchronous native file dialogs (`rfd` must spawn on a helper thread and send the picked path back via `mpsc` + `ctx.request_repaint()`).
   - **Zero Per-Frame Allocations / Texture Rebuilds:** Cache `egui::TextureHandle` (e.g., HSV color wheel), embedded `FontDefinitions`, and `DeviceDiff` (recompute `DeviceDiff` only when `working` or `snapshot` mutates, never every 60fps frame).
3. **RAII Resource Guards (`Drop`):**
   - Advisory file locks (`flock` on `c989mctl.lock`) and device handles must be wrapped in RAII guard structs so early `?` returns or errors always release the lock immediately.
4. **No `Arc<Mutex<AppState>>` Anti-Pattern:**
   - `AppState` lives exclusively on the UI thread; `ActiveBackend` lives exclusively on the HID worker thread. They communicate **only** via immutable snapshots/messages over `std::sync::mpsc` channels (`WorkerCmd` / `WorkerEvent`).

---

## 4. Hardware & I/O Safety Rules

1. **Trait-Abstracted Transport:** Hardware I/O always sits behind a narrow `DeviceTransport` trait (`send_feature(&mut self, &[u8; 64])`, `get_feature(&mut self) -> [u8; 64]`). Protocol state machines are tested wire-byte-for-wire-byte against a deterministic `MockHidTransport` before ever touching real USB hardware.
2. **Explicit Write Gates:** Destructive or wear-bearing hardware writes (SPI flash commits) must pass explicit, centrally enforced validation, diff-only filtering, fixed-size checks, and device checksum verification before commit—never scattered ad-hoc in UI callbacks.
3. **Atomic File Writes:** All user-facing file writes (profiles, recovery backups) write to a sibling temporary file in the same directory and atomically rename into place so a crash or power loss never leaves a truncated/corrupt config or backup.
4. **Isolated Platform Code:** OS-specific paths (`/sys`, `/dev/hidraw*`, `flock`, `xdg-portal`) live inside dedicated `#[cfg(target_os = "linux")]` modules with explicit non-Linux stubs—never sprinkled inline inside core protocol or UI views.
5. **Zero Silent Privilege Escalation:** Never shell out to `sudo`, `pkexec`, or write outside XDG user dirs (`~/.config`, `~/.cache`, or user-selected export paths).

---

## 5. Aesthetic Craftsmanship Guardrails (Preventing "Crayon & Slop" `egui`)

1. **No Raw Default `egui` Visuals:** Always install a custom `theme::apply_theme(ctx)` on frame 0 with explicit surface tiers (`bg_canvas` < `bg_panel` < `bg_elevated`), deliberate rounding, generous `item_spacing` / `button_padding`, and embedded fonts (`Fira Sans` + `DejaVu Sans Mono`).
2. **Shared UI Primitive Kit (`widgets/chrome.rs`) Before Parallel Views:** Never let separate view workers invent their own cards, pills, or sliders. All views compose from shared primitives (`section_card`, `pill_button`, `segmented_toggle`, `status_badge`, `step_bar`) built in Wave 0 so every screen feels authored by one designer.
3. **Single-Owner Hardware Canvases:** One dedicated visual specialist owns all custom `egui::Painter` hardware surfaces (`keyboard_canvas`, `smart_wheel`, `color_picker`)—drawn with exact logical `1u` coordinates, layered shadows/bevels, smooth LED glow halos, and automatic foreground contrast calculation (dark text on bright LEDs, light text on dark LEDs).
4. **Consistent Visual Hierarchy:** Reserve Electric Cyan (`#22D3EE`) for active focus/selection and Cloud Nine Magenta (`#E040FB`) for pending mutations / primary Apply CTA / Fn layer—never rainbow-clutter unrelated controls.
5. **Zero Raw Unicode Emoji UI Chrome:** Draw navigation rail icons and status badges with crisp geometric `Painter` strokes/shapes so they render identically regardless of system emoji fonts.
6. **Visual Screenshot Inspection Mandate:** Code review and `clippy` cannot catch clipped legends, cramped padding, or broken visual alignment. GUI builds must support deterministic headless/demo screenshot capture (`--demo --screenshot-dir <dir>`) so the Observer visually inspects rendered PNG frames of every tab and modal before sign-off.

---

## 6. Hybrid Multi-Agent + Observer Execution Protocol

When orchestrating parallel agents in Antigravity (`invoke_subagent` waves or `/swarm` with a dedicated Observer):

1. **Wave 0 — Contract-First & Pre-Warmed Scaffold (Coordinator Only):**
   - Create `LICENSE` (MIT), `rust/Cargo.toml`, crate `Cargo.toml`s, embedded fonts, **frozen public trait/type contracts**, and the shared UI primitive kit (`theme.rs` + `widgets/chrome.rs`).
   - Run `cargo check --workspace` once in Wave 0 to pre-compile all upstream dependencies (`eframe`, `hidapi`, `toml`, `serde`, `rfd`) so parallel workers only compile tiny local crates without hitting Cargo build-lock stalls.
2. **Cap Parallelism at 3–4 Cohesive Specialists per Wave:**
   - Every parallel worker receives a strict, disjoint file ownership list.
   - Workers NEVER edit `Cargo.toml`, shared root files, or another worker's files—eliminating merge conflicts by construction.
3. **Test-With-Code Mandate:**
   - Every worker writes unit tests in the same turn and passes `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test -p <crate>` before reporting done.
   - Zero `/dev/hidraw*` access in automated tests—use `MockHidTransport` / `MemoryDevice` and read-only fixture files (`../../backups/*.bin`, `../../examples/profile.toml`).
4. **Dedicated Read-Only Observer Audit Gates (Code + Visual):**
   - **Gate 1 (After Core Wave):** Fresh read-only Observer audits `c989m-core` against `REQUIREMENTS.md`, `DESIGN.md`, `IMPLEMENTATION.md`, and `RUST_BLUEPRINT.md` (zero `unsafe`, zero prod `.unwrap()`, 5-gate write safety, Python `c989mctl` parity).
   - **Gate 2 (After GUI Wave):** Fresh read-only Observer audits `c989m-gui` architecture (action-returning views, non-blocking worker/dialogs, RAII locks) **AND visually inspects rendered PNG screenshots** of every tab and modal captured from `c989m-gui --demo --screenshot-dir`.
   - All Observer findings are resolved in a targeted polish pass before final sign-off.
5. **Live Read-Only Hardware Smoke Gate:**
   - Final verification builds `cargo build --release`, runs live read-only diagnostics & device read against connected hardware (never flashing user SPI flash unprompted!).
