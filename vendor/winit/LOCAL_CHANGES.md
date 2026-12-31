# Local winit changes

These patches support precision touchpads, continuous tab gestures, and native
window lifecycle events.

- Base revision: `48116469f15d3bc52b5e56bb516694be8882870d`
- Upstream: https://github.com/iced-rs/winit
- License: [Apache-2.0](LICENSE)

## Desktop input and DPI backports

Adapted from [rust-windowing/winit](https://github.com/rust-windowing/winit)
for the Iced fork's 0.30 event API.

| Upstream commits | Change |
| --- | --- |
| `4ef144b`, `d559b05` | Convert Windows and macOS IME cursor positions from UTF-16 units to UTF-8 byte offsets. A position inside a surrogate pair moves to the start of the character. |
| `1090888` | Ignore Windows dead-key messages that arrive after the key press was dispatched. |
| `0163406` | Convert horizontal wheel deltas to floating point before reversing direction in both Windows input paths. |
| `4a0fd4d` | Acquire a Windows device context only for the legacy DPI query and release it after use. |
| `291096a` | Cancel X11 preedit on Escape and ignore other unhandled control characters. Keep the empty preedit event before a text commit. |
| `f0a8348` | Keep Wayland text input until its seat is removed so unplugging a device leaves the IME working. |

## Windows precision touchpads

- Use Direct Manipulation for two-axis physical pixel deltas and native inertia.
  Preserve gesture start, movement, completion, and cancellation through the
  existing wheel phases. Legacy mouse wheels retain their line-delta route.
- Keep native updates and COM ownership on the window thread. Stop native motion
  on focus loss, resize, mouse presses, and key presses, and detach before window
  destruction. Failed initialization leaves the Windows wheel fallback available.
- Emit `PinchGesture` magnification changes separately from pan translation.
  Use native Windows rails to choose the scroll direction.

## Linux and macOS scrolling

- Give `MouseWheel` its own `ScrollPhase`, distinguishing finger release,
  momentum, and completed scrolling without changing touch or pinch phases.
- Keep AppKit finger release separate from momentum, preserve cancellation,
  and discard old momentum after key presses, mouse presses, focus loss, or
  the start of a pinch. Ordinary wheels and new contacts remain available.
- Filter each phased AppKit scroll event before queuing it, using a
  2:1 dominant-axis ratio and 0.8 history decay. Unphased input and Linux scroll
  vectors keep both components; the editor adds no second angle filter.
- Emit both X11 scroll valuators from one native motion event together.
  On Wayland, distinguish wheel steps from finger and continuous movement,
  retain fractional surface distances, and end a gesture after all active
  axes stop. Leaving the pointer surface or changing the input source cancels
  the active gesture.

## Tab gestures

- Add a cancellable tab-gesture pointer API. Windows retains native pointer
  capture and samples the physical button without a blocking move loop or
  synthetic mouse release. X11 grabs an unconfined pointer using its existing
  connection. macOS tracks AppKit pointer/button state on the GUI event loop.
- Native hit testing respects window stacking and can exclude a followed
  window to permit attachment beneath it. Desktop conversion handles each
  target's scale factor and Cocoa's screen-coordinate convention.
- Wayland binds the data-device manager and optionally
  `xdg_toplevel_drag_manager_v1` on the existing queue/connection. Source press
  serials and seats originate from winit pointer input. Session-tagged native
  events report surface entry, motion, leave, drop, and cancellation.
- Toplevel attachment can be requested before first presentation. Compositors
  without the extension retain data-device transfer between existing windows;
  the application offers an explicit Move to New Window fallback.
- Delay the compositor data-device request until the existing press moves ten
  logical pixels. A tiny shared-memory tab preview remains visible on fallback
  compositors. Native source terminal events govern release and cancellation.
- Implement Wayland hide/unmap and configure-gated show/remap, suppressing hidden
  redraws so docking releases the protocol attachment before another tear-off.

## Window lifecycle

- Forward macOS Dock reopening through the application handler and Iced event
  subscription, allowing an editor daemon to reopen after the last window closes.
- Forward Finder document-opening requests from `application:openURLs:` through
  the existing URL event, including every selected file.

## Source preservation

No upstream source or license files were omitted; `.git` metadata is excluded.

## Related documentation

- [Documentation index](../../docs/README.md)
- [Local Iced changes](../iced/LOCAL_CHANGES.md)
- [Dependency update process](../README.md#updates)
