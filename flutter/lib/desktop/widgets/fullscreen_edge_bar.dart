// VMware-style fullscreen bar for sessions whose toolbar is hidden (`hide-toolbar`).
//
// VMware Workstation keeps its fullscreen toolbar out of sight and slides it down when the
// pointer rests at the top edge of the screen, whether or not the guest has the keyboard; it
// goes away again when the pointer leaves it. With the RustDesk toolbar hidden, a fullscreen
// session otherwise has no visible way to minimize, leave fullscreen or close.
//
// The remote page reports every hover and the pointer leaving the window to
// [FullscreenEdgeBarController]; it never consumes those events, so the remote still gets the
// pointer at the top edge. The bar itself sits above the remote image, so hovering or clicking
// it sends nothing to the remote, and it takes no keyboard focus, so it never changes who owns
// the keyboard.

import 'dart:async';

import 'package:desktop_multi_window/desktop_multi_window.dart';
import 'package:flutter/material.dart';
import 'package:get/get.dart';

import '../../common.dart';
import '../../models/state_model.dart';

class FullscreenEdgeBarController {
  FullscreenEdgeBarController(this._toolbarHidden);

  final bool Function() _toolbarHidden;

  /// Whether the bar is slid down.
  final RxBool visible = false.obs;

  /// The pointer must be this close to the top of the session window (logical pixels). In
  /// fullscreen the window covers its monitor, so this is that monitor's top edge.
  static const double kTopEdge = 2;

  /// How long the pointer rests at the top edge before the bar comes down.
  static const Duration kDwell = Duration(milliseconds: 200);

  /// The bar stays while the pointer is above this line, so the pointer can travel from the
  /// edge onto the bar.
  static const double kKeepBand = 56;

  /// The pointer left the window through the top within this band, moving up: a monitor
  /// above this one took it. The bar comes down for [kGrace] so it is there on the way back.
  static const double kExitBand = 32;
  static const Duration kGrace = Duration(milliseconds: 1500);

  static const Duration kHideDelay = Duration(milliseconds: 300);

  DateTime? _usedAt;

  /// A bar button (or Ctrl+Alt+Enter) was just used. Minimize, Exit Fullscreen and Close move
  /// the window, or the bar, out from under a still pointer, which then lands on the remote
  /// image; the remote page does not count that as the pointer entering the remote, so the bar
  /// never takes the keyboard back after a lone Ctrl+Alt released it.
  bool get justUsed =>
      _usedAt != null &&
      DateTime.now().difference(_usedAt!) < const Duration(milliseconds: 1500);

  void markUsed() => _usedAt = DateTime.now();

  Timer? _showTimer;
  Timer? _hideTimer;
  bool _overBar = false;
  double? _lastY;
  double? _prevY;
  DateTime? _suppressUntil;

  /// Only in fullscreen with the RustDesk toolbar hidden; macOS has its own fullscreen menu bar.
  bool get active =>
      (isWindows || isLinux) &&
      stateGlobal.fullscreen.isTrue &&
      _toolbarHidden();

  bool get _suppressed =>
      _suppressUntil != null && DateTime.now().isBefore(_suppressUntil!);

  void onPointerHover(Offset position) {
    if (!active) {
      hide();
      return;
    }
    _prevY = _lastY;
    _lastY = position.dy;
    if (position.dy <= kTopEdge) {
      _cancelHide();
      if (!visible.value && _showTimer == null && !_suppressed) {
        _showTimer = Timer(kDwell, () {
          _showTimer = null;
          if (active && !_suppressed) visible.value = true;
        });
      }
    } else {
      _cancelShow();
      if (visible.value && !_overBar && position.dy > kKeepBand) {
        _scheduleHide(kHideDelay);
      }
    }
  }

  /// The pointer left the session window.
  void onPointerExit(Offset position) {
    _cancelShow();
    final lastY = _lastY ?? position.dy;
    final prevY = _prevY;
    _lastY = null;
    _prevY = null;
    if (!active || _suppressed) {
      hide();
      return;
    }
    final leftThroughTop = lastY <= kTopEdge ||
        (lastY <= kExitBand && prevY != null && lastY < prevY);
    if (leftThroughTop) {
      visible.value = true;
      _scheduleHide(kGrace);
    } else if (visible.value && !_overBar) {
      _scheduleHide(kHideDelay);
    }
  }

  void onBarEnter() {
    _overBar = true;
    _cancelHide();
  }

  void onBarExit() {
    _overBar = false;
    _scheduleHide(kHideDelay);
  }

  /// Slide the bar away now. [suppress] keeps it away for that long, for a window that is
  /// being minimized or is leaving fullscreen under the pointer.
  void hide({Duration? suppress}) {
    _cancelShow();
    _cancelHide();
    _overBar = false;
    if (suppress != null) _suppressUntil = DateTime.now().add(suppress);
    if (visible.value) visible.value = false;
  }

  void _scheduleHide(Duration delay) {
    _hideTimer?.cancel();
    _hideTimer = Timer(delay, () {
      _hideTimer = null;
      if (!_overBar) visible.value = false;
    });
  }

  void _cancelShow() {
    _showTimer?.cancel();
    _showTimer = null;
  }

  void _cancelHide() {
    _hideTimer?.cancel();
    _hideTimer = null;
  }

  void dispose() {
    _cancelShow();
    _cancelHide();
  }
}

/// Wraps the remote page and reports the pointer to [controller] without consuming anything.
class FullscreenEdgeTracker extends StatelessWidget {
  final FullscreenEdgeBarController controller;
  final bool Function() blocked;
  final Widget child;

  const FullscreenEdgeTracker({
    Key? key,
    required this.controller,
    required this.blocked,
    required this.child,
  }) : super(key: key);

  @override
  Widget build(BuildContext context) {
    return MouseRegion(
      opaque: false,
      hitTestBehavior: HitTestBehavior.translucent,
      onHover: (e) {
        if (blocked()) {
          controller.hide();
        } else {
          controller.onPointerHover(e.position);
        }
      },
      onExit: (e) => controller.onPointerExit(e.position),
      child: child,
    );
  }
}

/// The bar: minimize, leave fullscreen and close, centred on the top edge.
class FullscreenEdgeBar extends StatefulWidget {
  final FullscreenEdgeBarController controller;
  final String label;

  const FullscreenEdgeBar({
    Key? key,
    required this.controller,
    required this.label,
  }) : super(key: key);

  @override
  State<FullscreenEdgeBar> createState() => _FullscreenEdgeBarState();
}

class _FullscreenEdgeBarState extends State<FullscreenEdgeBar> {
  Worker? _fullscreenWorker;

  FullscreenEdgeBarController get _c => widget.controller;

  WindowController get _window =>
      WindowController.fromWindowId(stateGlobal.windowId);

  @override
  void initState() {
    super.initState();
    // Entering or leaving fullscreen starts with the bar up.
    _fullscreenWorker = ever(stateGlobal.fullscreen, (_) => _c.hide());
  }

  @override
  void dispose() {
    _fullscreenWorker?.dispose();
    _c.dispose();
    super.dispose();
  }

  void _minimize() {
    _c.markUsed();
    _c.hide(suppress: const Duration(milliseconds: 800));
    _window.minimize();
  }

  void _exitFullscreen() {
    _c.markUsed();
    _c.hide(suppress: const Duration(milliseconds: 800));
    stateGlobal.setFullscreen(false);
  }

  void _close() {
    _c.markUsed();
    _c.hide(suppress: const Duration(milliseconds: 800));
    // The same path as Alt+F4 and the taskbar: the window's close handler closes the
    // session, with the usual confirmations.
    _window.close();
  }

  Widget _button(
      {required String tooltip,
      required IconData icon,
      required VoidCallback onPressed,
      Color? hoverColor}) {
    return Tooltip(
      message: translate(tooltip),
      waitDuration: const Duration(milliseconds: 500),
      child: TextButton(
        onPressed: onPressed,
        style: ButtonStyle(
          minimumSize: WidgetStateProperty.all(const Size(40, 32)),
          padding: WidgetStateProperty.all(EdgeInsets.zero),
          foregroundColor: WidgetStateProperty.all(Colors.white),
          overlayColor: WidgetStateProperty.resolveWith((states) =>
              states.contains(WidgetState.hovered) ||
                      states.contains(WidgetState.pressed)
                  ? (hoverColor ?? Colors.white).withOpacity(0.25)
                  : null),
          shape: WidgetStateProperty.all(
              RoundedRectangleBorder(borderRadius: BorderRadius.circular(4))),
        ),
        child: Icon(icon, size: 20),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    return Obx(() {
      if (!_c.active) return const SizedBox.shrink();
      final shown = _c.visible.value;
      final bar = MouseRegion(
        onEnter: (_) => _c.onBarEnter(),
        onExit: (_) => _c.onBarExit(),
        child: Material(
          color: const Color(0xF0202124),
          elevation: 4,
          borderRadius: const BorderRadius.only(
            bottomLeft: Radius.circular(6),
            bottomRight: Radius.circular(6),
          ),
          child: Padding(
            padding: const EdgeInsets.fromLTRB(12, 2, 4, 4),
            child: Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                ConstrainedBox(
                  constraints: const BoxConstraints(maxWidth: 320),
                  child: Text(
                    widget.label,
                    overflow: TextOverflow.ellipsis,
                    style: const TextStyle(color: Colors.white70, fontSize: 13),
                  ),
                ),
                const SizedBox(width: 12),
                _button(
                    tooltip: 'Minimize',
                    icon: Icons.remove,
                    onPressed: _minimize),
                _button(
                    tooltip: 'Exit Fullscreen',
                    icon: Icons.fullscreen_exit,
                    onPressed: _exitFullscreen),
                _button(
                    tooltip: 'Close',
                    icon: Icons.close,
                    onPressed: _close,
                    hoverColor: Colors.red),
              ],
            ),
          ),
        ),
      );
      return Align(
        alignment: Alignment.topCenter,
        child: IgnorePointer(
          ignoring: !shown,
          // No focus: clicking the bar must not take the keyboard from the remote image or
          // give it back.
          child: ExcludeFocus(
            child: AnimatedSlide(
              offset: shown ? Offset.zero : const Offset(0, -1.1),
              duration: const Duration(milliseconds: 150),
              curve: Curves.easeOut,
              child: bar,
            ),
          ),
        ),
      );
    });
  }
}
