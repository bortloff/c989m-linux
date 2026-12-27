# Cloud Nine C989M (ErgoFS) — Linux Control & Protocol Reference

## Hardware & MCU Architecture
- **Device:** Cloud Nine C989M / ErgoFS (USB runtime `0c45:8006`, sibling updater PID `0c45:8009`; cold-boot SONiX Mask-ROM ISP recovery `0c45:7040`; firmware `1.82` / `bcdDevice = 0x0182` / `1.82.0.0`)
- **Controller MCU:** **SONiX `SN32F248B`** (`SN32F240B` family 32-bit ARM Cortex-M0; vendor `UISettings.ini` `ChipName=SN32F24xB`, chip index `0x0E`)
  - **Internal NOR Flash:** `64 KiB` (`65,536` bytes = `1,024 × 64-byte` hardware pages mapped at `0x0000..0xFFFF`), programmed via on-chip `SN_FLASH` (`0x40062000`, 64-byte page program routine at Cortex-M0 `0x4734`). **Erased flash cell value is `0x00`** (not `0xFF`).
  - **SRAM:** `8 KiB` (`0x20000000..0x20001FFF`).
  - **On-Chip Peripherals (verified in M0 literal pools):** `SN_WDT = 0x40010000` (unlock key `0x5AFA0000`), `SN_SSP0 = 0x4001C000`, `SN_GPIO0..3 = 0x40044000..0x4004A000`, `SN_USB = 0x4005C000`, `SN_SYS0 = 0x4005E000`, `SN_SYS1 = 0x40060000`, `SN_FLASH = 0x40062000`.
  - **No External Config SPI Flash:** All runtime configuration tables (`0x05`, `0x10`–`0x17`, `0x24`–`0x27`) reside **inside internal MCU NOR flash (`0x9000..0xA6BF`, `5,824 B` = `91 × 64-byte` pages)** sandwiched directly between lower Cortex-M0 code (`0x0000..0x8FFF`) and upper Cortex-M0 code (`0xA6C0..0xE65F`). Full-chip ISP firmware updates overwrite this region with factory defaults from `SN32F240B_32.hex`.
- **Host:** Linux (Wayland / X11; tested on Arch/CachyOS + Hyprland)
- **USB Interfaces:**
  - `if00` (runtime `0c45:8006`): 79-byte Boot/6KRO keyboard + 64-byte vendor Feature Report (Report ID `0x00`, `FeatureReportByteLength = 65`). All runtime configuration **and** hot-entry Mask-ROM ISP I/O uses `if00`.
  - `if01` (runtime `0c45:8006`): 268-byte NKRO + Consumer Control + System Control + Mouse + Smart Wheel dial (`FeatureReportByteLength = 0`).
  - `if00` (cold-boot Mask-ROM ISP `0c45:7040`): Single vendor HID interface (`UsagePage = 0xFF00`) exposing the 64-byte ISP Feature Report (Report ID `0x00`, `FeatureReportByteLength = 65`).

> **Single-Unit Hardware Notice (*Works On My Machine / YMMV*):**
> All runtime protocol opcodes (`04 18`, `04 05`, `04 10`–`04 27`, `04 02`, `04 f0`), internal NOR flash offsets (`0x9000..0xA6BF`), 114-key 18-column matrix coordinates, HID-BPF report descriptor fixup (`79 B` `if00`, byte `60: 0x65 -> 0xff`), and `SN32F248B` Mask-ROM ISP sequences (`AA 42 89 5A FF 71 62 CC` → `bx 0x1FFF0301`, `0x00` gap fill, `0x7855` halfword checksum) were reverse-engineered and hardware-proven on a **single retail Cloud Nine C989M unit** (`USB 0c45:8006`, firmware `1.82` / `1.82.0.0`). Other production batches, PCB revisions, firmware versions, or sibling PIDs (`0c45:8009`) have not been hardware-tested by the author. Strict pre-flight structural and checksum gates (`SR-1`–`SR-11`) refuse unexpected chip IDs, descriptors, or table layouts before touching flash, and the built-in **6-Color LED Hardware Tester** (`c989mctl probe` / `c989m-gui` **LED Tester**) lets any owner non-destructively sanity-check their unit.

### Internal `SN32F248B` NOR Flash Memory Map (`0x0000..0xFFFF`)

| Flash Address | Size (`64 B` Pages) | Runtime Op (R / W) | Verified Region & `v1.82` Contents |
| :--- | :--- | :---: | :--- |
| `0x0000..0x8FFF` | `36,864 B` (`576`) | — | Lower Cortex-M0 code & descriptors: ARMv6-M vector table (`0x0000..0x00BF`: `Initial_SP = 0x20001658`, `Reset_Handler = 0x00005B41`), Enter-ISP magic `aa 42 89 5a ff 71 62 cc` (`0x149C..0x14A3`), `04 <op>` table dispatcher (`0x3A88..0x3C9F`), `SN_FLASH` 64B page writer (`0x4734`), USB Device Descriptor (`0x5EF2..0x5F03`, `0c45:8006`, `bcdDevice = 0x0182`), `if00` 79B rdesc (`0x5F04..0x5F52`), `if01` 268B rdesc (`0x5F53..0x605E`), Config (`0x60FD..0x6137`) & String descriptors (`0x6138..0x6161`: `"SONiX"`, `"USB-Keyboard"`). |
| `0x9000..0x907F` | `128 B` (`2`) | `0x05` / — | Read-only Device Info block: `40 30 00 00` + VID `0c45` (`45 0c`) + PID `8006` (`06 80`) + BCD version `0x0182` (`82 01`) + `ff ff`, zero-padded. |
| `0x9080..0x90BF` | `64 B` (`1`) | `0x16` / `0x17` | System Settings (`settings_0x16.bin`; `aa 55` tail @ `0x90BE..0x90BF`). |
| `0x90C0..0x933F` | `640 B` (`10`) | `0x10` / `0x11` | Top Layer Keymap (`top_0x10.bin`; factory all-`00` default slots + `aa 55` tail @ `0x933E..0x933F`). |
| `0x9340..0x97BF` | `1,152 B` (`18`) | `0x12` / `0x13` | Lighting + Per-Key LEDs (`lighting_0x12.bin`: 20 × 16B presets @ `0x9340..0x947F`, zero padding @ `0x9480..0x953F`, 144 × 4B per-key LEDs @ `0x9540..0x977F`, active mode record @ `0x9780..0x97BF` with `aa 55` @ `0x978E..0x978F`). |
| `0x97C0..0xA3FF` | `3,136 B` (`49`) | `0x14` / `0x15` | Onboard Hardware Macro area (factory all-`00` + `aa 55` tail @ `0xA3FE..0xA3FF`). |
| `0xA400..0xA43F` | `64 B` (`1`) | `0x24` / `0x25` | Smart Wheel (`wheel_0x24.bin`; 4 × 4B dial entries + `aa 55` tail @ `0xA43E..0xA43F`). |
| `0xA440..0xA6BF` | `640 B` (`10`) | `0x26` / `0x27` | Fn Layer Keymap (`fn_0x26.bin`; factory all-`00` default slots + `aa 55` tail @ `0xA6BE..0xA6BF`). **Warning:** `0x27` lacks an upper chunk-count check at M0 `0x3AD0` and immediately precedes M0 code at `0xA6C0`. |
| `0xA6C0..0xE65F` | `16,288 B` (`~254.5`) | — | Upper Cortex-M0 firmware code & literals (`58,976 B` total populated span `0x0000..0xE65F`). |
| `0xE660..0xFFFB` | `6,556 B` (`~102.4`) | — | Unpopulated internal NOR flash (`0x00`-filled; erased `SN32F248B` cells read `0x00`). |
| `0xFFFC..0xFFFF` | `4 B` (end of page `1023`) | — | SONiX Code Security option word: `55 55 AA AA` (`0xAAAA5555` LE = `CS1`). |

## Installed OS Integration
- **HID-BPF Descriptor Patch (`bpf/0010-CloudNine__C989M.bpf.c`):**
  - Stock `if00` descriptor sets `Logical Maximum = 0x00ff` (`26 ff 00` at offset `0x34`) but caps `Usage Maximum = 0x0065` (`2a 65 00` at offset `0x3b`), causing Linux `hid-input` to drop `F13`–`F24` (`0x68`–`0x73`).
  - BPF `hid_rdesc_fixup` patches byte `60` (`0x3c`) from `0x65` to `0xff`, gated by `probe()` checking `rdesc_size == 79 && rdesc[59..61] == 2a 65 00` so `if01` is untouched.
  - Managed via `udev-hid-bpf` (`/etc/udev-hid-bpf/`).
- **Non-Root Access (`udev/70-c989m.rules`):**
  - Numbered `< 73` so `73-seat-late.rules` applies the `uaccess` ACL.
  - Uses two rules (`ATTRS{idVendor/idProduct}` -> `ENV{C989M_HIDRAW}="1"`, then `ATTRS{bInterfaceNumber}=="00"` -> `TAG+="uaccess"`) because `idVendor` and `bInterfaceNumber` live on different sysfs parent devices. Covers both runtime `0c45:8006` (`if00`) and cold-boot SONiX Mask-ROM ISP recovery `0c45:7040` (`if00`).

## Wire Protocol (64-Byte HID Feature Reports on `if00`)
Linux `hidraw` `HIDIOCSFEATURE`/`HIDIOCGFEATURE` requires a leading `0x00` Report ID byte (65-byte buffer total).

### Session & Transaction State Machine
1. **Open session:** Send `04 18 00...` → read `04 18 00 01...`.
   - If the board replies `04 18 00 ff`, a previous session was left open and is now reset; send `04 18` once more to get `04 18 00 01`.
2. **Select table:** Send `04 <op> 00 00 00 00 00 00 <chunks> 00...`.
   - **Writes (odd opcodes):** Read ACK `04 <op> 00 01...`, then send `<chunks>` × 64-byte `SET_REPORT` packets.
   - **Reads (even opcodes, plus `0x05` Device Info):** Normally no echo header — the first `GET_REPORT` immediately returns chunk `0`, followed by `<chunks> - 1` more `GET_REPORT`s. **Cold-Boot ACK Quirk (`v1.82.0.0`):** On the first read after keyboard power-on (until a `04 02` verify completes cleanly), the MCU emits an explicit 64-byte ACK packet (`04 <op> 00 01 00 00 00 00 <chunks> 00...`) before chunk `0`, requiring `<chunks>` subsequent `GET_REPORT`s instead of `<chunks> - 1`. Clients must check whether the first `GET_REPORT` equals that exact 64-byte ACK packet and, if so, discard it and read `<chunks>` data packets.
3. **Verify / Close (`04 02`):** Send `04 02 00...` → read `04 02 00 01 <sum_lo> <sum_hi>...`.
   - `<sum>` is the 16-bit little-endian byte sum (`sum(payload) & 0xFFFF`) of all `<chunks> * 64` payload bytes.
   - For reads, `04 02` both verifies data integrity and cleanly closes the session.
   - For writes, **abort before commit if the checksum disagrees.**
4. **Commit writes (`04 f0`):** Send `04 f0 00...` → read `04 f0 00 01...`. Programs the staged buffer into internal MCU NOR flash (`0x9080..0xA6BF`) via `SN_FLASH` (`0x40062000`, 64-byte page granularity).

### Safety Guardrails
- **Missing Firmware Bounds Check (`0x3AD0`):** Disassembly of the Cortex-M0 `04 <op>` dispatcher (`0x3A88..0x3C9F`) proves that write opcode **`0x27` (`Fn` keymap at `0xA440..0xA6BF`) has no upper chunk-count check** at `0x3AD0`. Sending `> 10` chunks (`> 640 B`) on `0x27` and committing with `04 f0` would directly overwrite active Cortex-M0 firmware code starting at `0xA6C0`, corrupting the runtime firmware and dropping the board into `0c45:7040` Mask-ROM recovery. Always enforce hard-coded `TableSpec` chunk counts per opcode.
- `04 f0` erases and programs internal MCU NOR flash pages—safe for user-triggered updates and Hyprland mode hooks, **not** for high-FPS animations. (RAM-only live RGB `04 f5` exists on sibling SONiX boards, untested on `1.82.0.0`.)

## Verified Tables & Layouts

| Table | Flash Range | Read Op | Write Op | Chunks | Bytes | Tail |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| Device Info / FW Version | `0x9000..0x907F` | `0x05` | — *(RO)* | `2` | `128` | `00` padded (no `aa 55`) |
| Top Layer Keymap | `0x90C0..0x933F` | `0x10` | `0x11` | `10` | `640` | `aa 55` @ `638..639` |
| Lighting + Per-Key LEDs | `0x9340..0x97BF` | `0x12` | `0x13` | `18` | `1152` | `aa 55` per 16B mode record |
| Onboard Macro Area *(unused)* | `0x97C0..0xA3FF` | `0x14` | `0x15` | `49` | `3136` | `aa 55` @ `3134..3135` |
| System Settings | `0x9080..0x90BF` | `0x16` | `0x17` | `1` | `64` | `aa 55` @ `62..63` |
| Smart Wheel (4 modes) | `0xA400..0xA43F` | `0x24` | `0x25` | `1` | `64` | `aa 55` @ `62..63` |
| Fn Layer Keymap | `0xA440..0xA6BF` | `0x26` | `0x27` | `10` | `640` | `aa 55` @ `638..639` |

### Device Info & Firmware Version (`0x05` & USB `bcdDevice`)
The live firmware version (`1.82` -> BCD `0x0182`, little-endian `82 01`) is exposed in two places:
1. **USB Device Descriptor `bcdDevice`** (flash `0x5EFE..0x5EFF`; Linux sysfs `bcdDevice` / `hidapi` `release_number()`): 16-bit BCD (`0x0182` -> `1.82` / `1.82.0.0`). Used by the official Windows updater (`HidD_GetAttributes` -> `Attributes.VersionNumber`).
2. **Runtime Read Opcode `0x05`** (`2` chunks = `128 B` from `0x9000..0x907F`, dispatched at M0 `0x3AE4` inside a standard `04 18` -> `04 05 ... 02` -> `2 × GET_REPORT` -> `04 02` session):
   - Chunk `0` bytes `0..11`: `40 30 00 00  45 0c  06 80  82 01  ff ff` (remaining bytes `12..127` are `0x00`):
     - `bytes[0..3] = 40 30 00 00` — SONiX device info header
     - `bytes[4..5] = 45 0c` — USB `VID = 0x0C45` (16-bit LE)
     - `bytes[6..7] = 06 80` — USB `PID = 0x8006` (16-bit LE)
     - `bytes[8..9] = 82 01` — BCD firmware version `0x0182` (16-bit LE: major `bytes[9] = 0x01`, minor `bytes[8] = 0x82` -> `1.82`)
     - `bytes[10..11] = ff ff` — Reserved sentinel

### Keymaps (`0x10`/`0x11`, `0x26`/`0x27`)
- 159 × 4-byte slots (`payload[slot*4 : slot*4+4]`), 18-column row stride.
- **Confirmed Left-Column Slots (default example mapping: `F13`–`F20`):**
  - `M1=17` (`F13`), `M2=35` (`F14`), `M3=53` (`F15`), `M4=71` (`F16`)
  - `SELECT_ALL=90` (`F17`), `COPY=18` (`F18`), `PASTE=36` (`F19`), `CUT=54` (`F20`)
- **4-Byte Slot Encodings:**
  - `00 00 00 00` — Firmware default
  - `01 01 <mask> 00` — Mouse button (`01` L, `02` R, `04` Mid, `08` Back, `10` Fwd)
  - `02 <mod> <usage> 00` — Keyboard key (`mod`: standard HID modifier bitmask; `usage`: HID Page `0x07`, `F13`–`F24` = `0x68`–`0x73` confirmed working)
  - `03 <lo> <hi> 00` — Consumer Control (HID Page `0x0C`, 16-bit LE)
  - `05 02 <id> 00` — Windows host-app trigger (ErgoFS-only; Launch App & Text macros are not stored onboard)
  - `05 03 00 00` — Disabled / Blank

### Lighting (`0x12`/`0x13`)
- **Chunks 0–4 (bytes `0..319`):** 20 × 16-byte mode presets (`0x01`–`0x13` built-in effects, `0x80` User Define at index 19 / offset `304`).
  - Record layout: `[mode_id, R, G, B, 0, 0, 0, 0, rainbow(0/1), brightness(0..6), speed(0..9), 0, 0, 0, 0xaa, 0x55]`
- **Chunks 5–7 (bytes `320..511`):** Zero padding.
- **Chunks 8–16 (bytes `512..1087`):** 144 × 4-byte per-key LED slots (`80 R G B`). Same 18-column stride covering all 114 physical keys (including non-obvious coordinates `KP_7=50`, `KP_8=51`, `KP_9=52`, `BACKSLASH=67`, `ENTER=85`, `LEFT=99`, `DOWN=100`, `UP=101`, `RIGHT=102`).
- **Chunk 17 (bytes `1088..1151`):** Bytes `0..15` repeat the active mode's 16-byte record; rest zero.

### Smart Wheel (`0x24`/`0x25`)
- Bytes `0..15`: Four 4-byte entries `[func, R, G, B]` for dial slots 1–4.
- Verified clean checksum + `04 f0` commit from Linux (no extra `GET_REPORT` after chunk write).

| `func` | CLI / Profile Name | GUI Label | Hardware Behavior |
| :---: | :--- | :--- | :--- |
| `0` | `volume` | Volume | System volume up/down |
| `1` | `task` | Task Switcher | Alt+Tab task switcher |
| `2` | `scroll` | Vertical Scroll | Vertical mouse wheel scroll |
| `3` | `brightness` | Display Brightness | Display brightness up/down |
| `4` | `hscroll` | Horizontal Scroll | Horizontal scroll (`hscroll`) |
| `5` | `backlight` | Keyboard Backlight | Onboard keyboard LED brightness (`backlight`) |

## Firmware Container & SONiX Mask-ROM ISP Protocol (`0c45:8006` → `bx 0x1FFF0301` / Cold-Boot `0c45:7040`)

### 1. Official Vendor PE32 Container, `0x00` Gap-Fill Rule & Halfword Checksum
- **PE32 Resource Container (`C989_FW_Upgrade_V1.82.exe`):**
  - `32-bit i386` PE executable (`1,832,960 B`, SHA-256 `c568ac5052b48617b561f3493dc51fccbc3aa5e1ce623cc7c45fe442112b55e0`; SONiX USB MCU ISP Tool v1.2.0.2 stub, no EOF overlay).
  - `.rsrc` `RT_RCDATA / 4012` (`1 B`): `0x00` (`m_bEnableEncryption = 0` — neither the archive nor the Intel HEX payload is encrypted or scrambled).
  - `.rsrc` `RT_RCDATA / 4011` (`77,579 B` at file offset `0x001AC308..0x001BF212`, SHA-256 `341ab50d46aab847c66a64ca1ed6862788b5e4fe3571e79fcdbb0a78d37744f0`): **Standard unencrypted PKZIP archive** (`50 4B 03 04`, DEFLATE) containing:
    - `Settings\UISettings.ini` (UTF-16LE): sets `CheckDeviceCmd = AA42895AFF7162CC`, `CheckBootLoaderID = 1`, `DeviceChangeCheck = 0` (`CurVersion=0x0109` is an inactive template value ignored when `DeviceChangeCheck=0`), and `[SpecialPID]` `Count = 2` (`SpecialPID0 = 0c45:8006`, `SpecialPID1 = 0c45:8009`, both mapped to `ChipName = SN32F24xB` -> chip index `0x0E` = `SN32F248B`, BootROM `0c45:7040`, `FWName = SN32F240B_32.hex`, `FWType = HEX`, `CodeSecurity = 1`).
    - `Settings\FWFiles\SN32F240B_32.hex` (`165,959 B` plain ASCII I32HEX, SHA-256 `8d11dd721907285044f43c21214a8b023feeba30c1b6035a45b4b0d0f855d08a`): `3,687` Type `00` data records populating `0x0000..0xE65F` (`58,976 B`) plus final record `:04FFFC005555AAAA03` writing `55 55 AA AA` (`CS1`) at `0xFFFC..0xFFFF`.
- **Critical `0x00` Gap-Fill Rule (`SN32F24xB` / `chip_id == 0x0E`):**
  - Because erased `SN32F240B`/`SN32F248B` NOR flash cells physically read as **`0x00`**, the 64 KiB (`65,536 B`) image buffer **must be pre-filled with `0x00`** (`memset(fw_buf, 0x00, 0x10000)`) before applying Intel HEX records — leaving unpopulated range `0xE660..0xFFFB` (`6,556 B`) as `0x00`.
  - Decoded `v1.82` `0x00`-filled 64 KiB image SHA-256: `f1ab212de3f3bce2be603497ca47c53b86570f7f9e8122940cd10ee11f320c1d` (CRC32 `0x601D603D`).
- **16-Bit LE Halfword Checksum (`sum(uint16_le) & 0xFFFF`):**
  - Unlike runtime `04 02` (which computes an 8-bit byte sum), the SONiX Mask-ROM ISP verifier computes the unsigned **16-bit little-endian halfword sum modulo `65,536`** over all `32,768` halfwords (`65,536` bytes) of the `0x00`-filled flash image:
    `csum = sum(uint16_le(fw[2*k : 2*k+2]) for k in range(32768)) & 0xFFFF`
  - **Verified `v1.82` Checksum:** **`0x7855`** (`55 78` LE; full 32-bit sum `0x28887855`: `0x0000..0xE65F` = `0x7856`, `0xE660..0xFFFB` = `0x0000`, `0xFFFC..0xFFFF` = `0x5555 + 0xAAAA = 0xFFFF` -> `(0x7856 + 0xFFFF) & 0xFFFF = 0x7855`).
  - *Trap Warning:* Erroneously gap-filling `0xE660..0xFFFB` with `0xFF` produces **`0x6B87`**, which **fails** Mask-ROM post-program verification!

### 2. Transport, OEM Enter-ISP Trigger & Hot Mask-ROM Entry vs. Cold-Boot Recovery
- **Transport:** 100% of runtime and Mask-ROM ISP traffic uses **65-byte HID Feature Reports** (`1 B` Report ID `0x00` + `64 B` payload `P[0..63]`, Linux `hidraw` `HIDIOCSFEATURE(65)` / `HIDIOCGFEATURE(65)`) on the interface with `FeatureReportByteLength == 65` (`if00` on both `0c45:8006` and `0c45:7040`).
- **OEM Enter-ISP Trigger (on runtime `0c45:8006` `if00`):**
  - Send `SET_REPORT` (`65 B`): Report ID `0x00`, `P[0..7] = AA 42 89 5A FF 71 62 CC`, `P[8..63] = 00 * 56`.
  - Replaces SONiX's stock `AA 55 A5 5A FF 00 33 CC` trigger. Only firmware containing `aa 42 89 5a ff 71 62 cc` at `0x149C` (Cloud Nine C989M / ErgoFS) enters ISP mode; any other `0c45:8006` SONiX board ignores it and fails Step 1 (`0x01`) before any erase/write.
- **Hot Mask-ROM Entry (`bx 0x1FFF0301` — In-Place, NO USB Re-Enumeration):**
  - Upon completing the EP0 IN status stage of `SET_REPORT(AA 42 89 5A FF 71 62 CC)`, the M0 ISR (`0x1322..0x1358` -> `0x014C`) zeroes the 256-byte USB endpoint SRAM, writes `0` to `0x40060024`, and executes **`bx 0x1FFF0301`** (the `SN32F240B` Mask-ROM hot-ISP entry vector).
  - The Mask-ROM takes over EP0 `SET_REPORT`/`GET_REPORT` **in-place without dropping D+ pull-up or re-enumerating USB**. Wait `10..50 ms` (`10 ms` in vendor updater) and issue ISP Step 1 on the **exact same `0c45:8006` `hidraw` file descriptor** (re-scanning for `0c45:7040` only if the descriptor disconnects).
- **Cold-Boot Mask-ROM Recovery (`0c45:7040`):**
  - If user flash is blank or in an invalid boot state (e.g., power loss mid-update), the `SN32F248B` Mask-ROM cold-boots directly as USB **`0c45:7040`** (`if00`, `UsagePage = 0xFF00`, 64-byte Feature Report, Report ID `0x00`).
  - When `0c45:7040` is detected, skip runtime table backup and the `AA 42 89 5A...` trigger and begin directly at **ISP Step 1 (`0x01`)**.
  - **Hardware Recovery Boundary (`0c45:7040` Auto-Entry vs. Physical `BOOT` Pin / SWD):**
    - **Blank / Interrupted Official Update → 100% USB-Recoverable (`0c45:7040`):** If power is lost or USB is unplugged mid-erase or mid-flash (leaving user flash unprogrammed / invalid boot state), the `SN32F248B` Mask-ROM automatically enumerates as `0c45:7040` on next plug-in and can be recovered 100% over USB with zero case disassembly.
    - **Custom Firmware Caution → Potential Case-Open (`BOOT` Pin / SWD):** If someone flashes custom ARM Cortex-M0 code (`--allow-custom-firmware`) with a valid vector table at `0x0000` that crashes, hard-faults, or loops before initializing USB — or omits the `AA 42 89 5A FF 71 62 CC` EP0 `SET_REPORT` handler — the Mask-ROM sees a valid user vector table, jumps into that broken user code on every power-on, and will **not** enumerate `0c45:7040`. Recovering from that state requires opening the keyboard shell to pull the hardware `BOOT`/ISP pin (or attach to the PCB SWD pads), unless the custom firmware implements an early key-held GPIO escape hatch (`bx 0x1FFF0301` right at `Reset_Handler` entry before enabling interrupts or USB).

### 3. 6-Step SONiX `SN32F248B` Mask-ROM ISP State Machine
All ISP packets below are 64-byte Feature Report payloads `P[0..63]` preceded by Report ID `0x00`:

1. **Step 1 — Handshake, Chip/ROM ID & `CodeOption` Read (`0x01`):**
   - **TX (`SET_REPORT`):** `P[0..3] = 01 AA 55 00`, `P[4..63] = 00 * 60`. Delay `>= 10 ms`.
   - **RX (`GET_REPORT`):**
     - `P[0..3] == 01 AA 55 00` (command echo)
     - `P[4..7] == FA FA FA FA` (`0xFAFAFAFA` SONiX BootROM ACK)
     - `P[8..11] == 20 03 00 00` (`0x00000320` LE `SN32F248B`/`SN32F240B` Chip/ROM ID)
     - `P[12..13] = <opt_lo> <opt_hi>` (low 16 bits of current `CodeOption` — **preserve verbatim for Step 2**)
     - `P[14..15] = <sec_lo> <sec_hi>` (current Code Security halfword — **must verify `!= 55 AA` / `0xAA55` LE**, rejecting permanently MP-locked chips)
2. **Step 2 — Set `CodeOption` & `CS1` Security (`0x03`, pre-program):**
   - Pre-delay `20 ms`.
   - **TX (`SET_REPORT`):** `P[0..3] = 03 AA 55 00`, `P[4..5] = <opt_lo> <opt_hi>` (from Step 1 `P[12..13]`), `P[6..7] = 5A 5A` (`0x5A5A` LE = `CodeSecurity 1` / `CS1`), `P[8..63] = 00 * 56`.
   - **RX:** **None** (no `GET_REPORT` is issued for `0x03`).
3. **Step 3 — Unlock, Mass-Erase & Arm Page Programming (`0x05`):**
   - *(`SN32F24xB` skips legacy `0x02` password and `0x04` standalone erase/blank-check commands; `0x05` unlocks, erases all `64 KiB` of user flash, and arms sequential 64-byte page writes.)*
   - **TX (`SET_REPORT`):** `P[0..3] = 05 AA 55 00`, `P[4..7] = 00 00 00 00` (`start_addr = 0x00000000` 32-bit LE), `P[8..9] = 00 04` (`chunk_count = 0x0400 = 1,024` 16-bit LE), `P[10..63] = 00 * 54`.
   - Delay `>= 10 ms` (allow a `1000..5000 ms` USB control transfer timeout in case mass erase stretches EP0 NAKing).
   - **RX (`GET_REPORT`):** `P[0..3] == 05 AA 55 00`, `P[4..7] == FA FA FA FA`.
4. **Step 4 — Write `1,024 × 64-Byte` Raw Firmware Chunks (`0x0000..0xFFFF`):**
   - Stream chunks `i = 0 .. 1023` in strictly linear ascending order (`0x0000..0x003F` vector table through `0xFFC0..0xFFFF` ending with `55 55 AA AA` at `0xFFFC..0xFFFF`; vector page is **not** deferred or host-patched).
   - **TX (`SET_REPORT` per chunk):** `P[0..63] = fw_image[i*64 .. i*64 + 64]` (**raw 64 firmware bytes — no command header inside data chunks**).
   - **Pacing:** Wait **`>= 8 ms` after every `SET_REPORT` chunk write** (including chunk `1023`). Issue **no `GET_REPORT`** between chunks.
5. **Step 5 — Pre-Reboot Mask-ROM Halfword Checksum Verification (`GET_REPORT`):**
   - **No `0x06` request packet is sent on `SN32F2xx`!** Immediately after programming chunk `1023`, the Mask-ROM sums all `32,768` 16-bit LE halfwords across `0x0000..0xFFFF` and loads its completion report.
   - **RX (`GET_REPORT`):** `P[0..3] = 05 AA 55 00`, `P[4..7] = FA FA FA FA`, `P[8..9] = <csum_lo> <csum_hi>` (`55 78` = `0x7855` for `v1.82`).
   - **Mandatory Pre-Reboot Gate:** Verify `uint16_le(P[8..9]) == (sum(uint16_le(fw)) & 0xFFFF)`. **If mismatched, abort WITHOUT sending `0x07`** so the MCU remains live in Mask-ROM ISP mode for immediate retry instead of rebooting into corrupt flash.
6. **Step 6 — Reboot to Runtime Firmware (`0x07`) & User Configuration Preservation:**
   - **TX (`SET_REPORT`):** `P[0..3] = 07 AA 55 00`, `P[4..63] = 00 * 60`. **RX:** None — the MCU immediately exits Mask-ROM into user flash (`Reset_Handler = 0x00005B41`) and re-enumerates on USB as **`0c45:8006`** (`bcdDevice = 0x0182`) within `~500..2000 ms`.
   - **Why Pre-Flash Backup & Post-Reboot Restore Are Mandatory:** Because Step 3 (`0x05`) erases all `64 KiB` of internal NOR flash and Step 4 writes factory defaults across `0x9080..0xA6BF`, any firmware update wipes user keymaps (`0x10`, `0x26`), lighting/per-key RGB (`0x12`), system settings (`0x16`), and Smart Wheel bindings (`0x24`). A Linux updater must read, validate, and `fsync`-persist all 5 tables before sending `AA 42 89 5A...`, flash the unmodified 64 KiB vendor image, poll for `0c45:8006` re-enumeration, verify the live version, and restore all 5 tables afterward (unless factory defaults were explicitly requested).

## Native Desktop GUI (`c989m-gui`)
- Built in Rust (`rust/`) with `c989m-core` + `egui`/`eframe` (native Wayland & X11 OpenGL, zero GTK/Qt/WebKit dependencies, MIT-licensed).
- **Build & launch:**
  - Build release binary: `cd rust && cargo build --release -p c989m-gui` (outputs `rust/target/release/c989m-gui`).
  - Launch live: `./rust/target/release/c989m-gui` (auto-falls back to offline Demo Mode if no device is attached or permissions are missing, with a built-in Linux Setup Checklist modal).
  - Launch offline Demo Mode explicitly: `./rust/target/release/c989m-gui --demo`
- **Review & Apply / Direct Apply:** Edits stay staged in memory until you click **Apply**. By default this opens the **Review & Apply** diff modal; power users can optionally bypass the confirmation modal (*Skip this dialog next time* in the modal, or toggle *Confirm before flashing* in **System** — persisted in `${XDG_CONFIG_HOME:-~/.config}/c989m/gui.toml` as `skip_apply_confirm`). All 5 hardware safety gates remain active either way.
- **User & Arch/CachyOS installation:**
  - Non-root user install (symlinks `c989mctl` + `c989m-gui` into `~/.local/bin/` and writes `~/.local/share/applications/c989m.desktop` with an absolute `Exec=` path): `./packaging/install-user.sh --gui` (remove with `./packaging/install-user.sh --gui --uninstall`).
  - Arch/CachyOS package: `packaging/PKGBUILD-gui` (`cd packaging && makepkg -p PKGBUILD-gui -si`).
- **Architecture & Specification Docs (`docs/`):**
  - [REQUIREMENTS.md](docs/REQUIREMENTS.md) — Functional, safety, and non-functional requirements
  - [DESIGN.md](docs/DESIGN.md) — UI architecture, visual design system, and hardware canvas design
  - [IMPLEMENTATION.md](docs/IMPLEMENTATION.md) — Crate layout, wire protocol transport, worker model, and verification plan
  - [RUST_BLUEPRINT.md](docs/RUST_BLUEPRINT.md) — Rust engineering guardrails, lints, and RAII locking conventions
  - [TASKS.md](docs/TASKS.md) — Wave-based execution checklist and audit gates

## Tooling & Repository Overview
- Modular Python package in `./c989m/` with thin CLI wrapper `./c989mctl` (zero external dependencies; Python 3.11+ stdlib `tomllib`/`json`).
- Native Rust workspace in `./rust/` (`c989m-core` library + `c989m-gui` desktop configurator) with full TOML/JSON profile parity with `c989mctl`.
- Supported subcommands (non-root via `udev/70-c989m.rules`):
  - `status`, `rgb`, `perkey` (now accepts key names as well as slot numbers), `wheel`, `remap` (accepts full keymap names/aliases), `backup`.
  - `restore [DIR_OR_FILE]` (`c989m/restore.py`): strict pre-flight size, `aa 55` tail, lighting mode/padding/per-key prefix, and wheel bounds validation before any device I/O; skips unchanged tables by default, supports `--dry-run`, `--validate-only`, `--table`, `--force-all`, and read-back verification.
  - `keys` (`c989m/keymap.py`): offline physical matrix inspector (`--grid`, `--lookup`, `--kind`) covering the 114 physical keys across the 18-column row stride (rows `0..6`, keymap slots `0..158`, per-key LED slots `0..143`, including non-obvious coordinates `KP_7..KP_9 = 50..52`, `BACKSLASH = 67`, `ENTER = 85`, `LEFT = 99`, `DOWN = 100`, `UP = 101`, `RIGHT = 102`).
  - `profile {validate,diff,apply,export}` (`c989m/profile.py`, example in `examples/profile.toml`): declarative TOML & JSON profiles with diff-only flashing (skips unchanged tables to avoid internal NOR flash wear) and idempotent TOML/JSON export.
  - `probe {report,plan,light,restore}` (`c989m/probe.py`): flash-frugal 6-color batch LED hardware tester across physical key groups (`macros`, `nav`, `numpad`, `bottom`, `row0`..`row6`, `all`) that saves original `0x12` lighting to `~/.cache/c989m/probe-restore-0x12.bin` before lighting a test batch and cleanly restores afterward so any owner can sanity-check their unit.
  - `firmware {version,inspect,update}`: live firmware version query (`04 05` / `bcdDevice`), offline PE32 `.exe` / `.hex` / `.bin` firmware container inspector & validator, and full-safety SONiX `SN32F248B` ISP updater with automatic 5-table backup/restore and `0c45:7040` cold-boot Mask-ROM recovery.
- **Hyprland Lua Integration (`hypr/`):** drop-in `hypr/c989m.lua` + `flock`-serialized `hypr/c989m-hook.sh` tailored for Hyprland 0.57.2+ Lua (`hyprland-de` `custom.d/regular/*.lua` + `HLDE.apps`/`matugen.lua`), with `F13`–`F20` binds and a `c989m` submap.
- **Packaging (`pyproject.toml`, `packaging/PKGBUILD`, `packaging/PKGBUILD-gui`, `packaging/install-user.sh`):** PEP 621 stdlib-only Python package, Arch/CachyOS `PKGBUILD` (CLI) & `PKGBUILD-gui` (native GUI), and non-root `~/.local/bin/` user installer (with optional `--gui` desktop launcher install).
- Full baseline dumps saved in `./backups/*.bin`.
