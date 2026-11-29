"""Drive the desktop app on a private Xvfb display through its AT-SPI accessibility tree.

Usage: python3 scripts/ui-driver.py start|tree|click|type|key|shot|sheet|status|stop [options]

`start` launches Xvfb on a free display and the app with isolated XDG directories,
then records the PIDs in a state file so later commands find the same session.
Every command acts only on that private display and that app process: the user's
DISPLAY, mouse, CA and settings are never used.
"""
import argparse
import difflib
import json
import os
from pathlib import Path
import select
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time
import warnings

DEFAULT_BINARY = "target/debug/http-proxy"
DEFAULT_STATE = Path(tempfile.gettempdir()) / f"http-inspector-ui-driver-{os.getuid()}"
APP_TIMEOUT = 60.0
POLL = 0.25


class DriverError(Exception):
    """A failure the caller can act on; printed without a traceback."""


# ---------------------------------------------------------------- session state


def state_file(state_dir):
    return state_dir / "session.json"


def load_session(state_dir):
    path = state_file(state_dir)
    if not path.exists():
        raise DriverError(f"no session in {state_dir}; run `python3 scripts/ui-driver.py start` first")
    session = json.loads(path.read_text())
    if not pid_alive(session["app_pid"]):
        raise DriverError(f"app (pid {session['app_pid']}) is not running; see {session['log']}, "
                          "then `stop` and `start` again")
    return session


def pid_alive(pid):
    # A child of this process that exited stays a zombie until reaped.
    try:
        if os.waitpid(pid, os.WNOHANG)[0] == pid:
            return False
    except ChildProcessError:
        pass
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
    return True


def launch_xvfb(width, height, log, state_dir):
    """Starts Xvfb on a display number it picks itself (`-displayfd`), so two
    concurrent starts cannot race for the same number. Returns (pid, ":N")."""
    read_end, write_end = os.pipe()
    try:
        xvfb = subprocess.Popen(["Xvfb", "-displayfd", str(write_end), "-screen", "0", f"{width}x{height}x24",
                                 "-nolisten", "tcp"],
                                stdout=log, stderr=log, pass_fds=(write_end,), start_new_session=True)
    finally:
        os.close(write_end)
    with os.fdopen(read_end) as reader:
        ready, _, _ = select.select([reader], [], [], 10)
        number = reader.readline().strip() if ready else ""
    if not number.isdigit():
        terminate(xvfb.pid)
        raise DriverError(f"Xvfb did not report a display within 10s; see {state_dir / 'xvfb.log'}")
    return xvfb.pid, f":{number}"


def free_port():
    with socket.socket() as reservation:
        reservation.bind(("127.0.0.1", 0))
        return reservation.getsockname()[1]


def private_env(session):
    """Environment for helper tools: only the private display, never the user's."""
    return dict(os.environ, DISPLAY=session["display"])


# ---------------------------------------------------------------- AT-SPI access


def atspi():
    try:
        import gi
        gi.require_version("Atspi", "2.0")
        with warnings.catch_warnings():
            warnings.simplefilter("ignore")
            from gi.repository import Atspi
    except (ImportError, ValueError) as error:
        raise DriverError(f"AT-SPI bindings missing ({error}); install python3-gi and gir1.2-atspi-2.0") from error
    return Atspi


def find_app(Atspi, pid):
    desktop = Atspi.get_desktop(0)
    for index in range(desktop.get_child_count()):
        child = desktop.get_child_at_index(index)
        try:
            if child is not None and child.get_process_id() == pid:
                return child
        except Exception:  # noqa: BLE001 - a dead peer raises GLib errors
            continue
    return None


def wait_for_app(Atspi, pid, timeout):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        app = find_app(Atspi, pid)
        if app is not None and app.get_child_count() > 0:
            return app
        if not pid_alive(pid):
            raise DriverError(f"app (pid {pid}) exited before it appeared in the accessibility tree")
        time.sleep(POLL)
    raise DriverError(f"app (pid {pid}) did not appear in the AT-SPI desktop within {timeout:.0f}s; "
                      "is the accessibility bus running (org.a11y.Bus)?")


def safe(call, default=None):
    try:
        return call()
    except Exception:  # noqa: BLE001 - AT-SPI raises GLib.Error for vanished nodes
        return default


STATE_NAMES = ("selected", "checked", "pressed", "expanded", "focused", "editable", "read-only", "disabled")


def describe(Atspi, node):
    """One node as a plain dictionary: role, name, value or text, states, actions."""
    info = {"role": safe(node.get_role_name, "?"), "name": safe(node.get_name, "") or ""}
    if safe(lambda: node.get_value_iface()) is not None:
        current = safe(lambda: Atspi.Value.get_current_value(node))
        if current is not None:
            info["value"] = current
    if safe(lambda: node.get_text_iface()) is not None:
        count = safe(lambda: Atspi.Text.get_character_count(node), 0)
        if count:
            content = safe(lambda: Atspi.Text.get_text(node, 0, count), "")
            if content and content != info["name"]:
                info["text"] = content
    states = safe(node.get_state_set)
    if states is not None:
        flags = []
        mapping = {
            "selected": Atspi.StateType.SELECTED,
            "checked": Atspi.StateType.CHECKED,
            "pressed": Atspi.StateType.PRESSED,
            "expanded": Atspi.StateType.EXPANDED,
            "focused": Atspi.StateType.FOCUSED,
            "editable": Atspi.StateType.EDITABLE,
            "read-only": Atspi.StateType.READ_ONLY,
        }
        for label in STATE_NAMES:
            state = mapping.get(label)
            if state is not None and states.contains(state):
                flags.append(label)
        # AccessKit reports read-only text as READ_ONLY instead of ENABLED.
        if info["role"] not in ("application", "frame") and not states.contains(Atspi.StateType.ENABLED) \
                and not states.contains(Atspi.StateType.READ_ONLY):
            flags.append("disabled")
        if flags:
            info["states"] = flags
    if safe(lambda: node.get_action_iface()) is not None:
        count = safe(lambda: Atspi.Action.get_n_actions(node), 0)
        names = [safe(lambda i=i: Atspi.Action.get_action_name(node, i), "") for i in range(count)]
        if names:
            info["actions"] = names
    return info


def walk(Atspi, node, depth=0, limit=60):
    """Yields (depth, node, description) for the subtree, skipping vanished nodes."""
    if node is None or depth > limit:
        return
    yield depth, node, describe(Atspi, node)
    for index in range(safe(node.get_child_count, 0)):
        yield from walk(Atspi, safe(lambda i=index: node.get_child_at_index(i)), depth + 1, limit)


def as_tree(Atspi, node, depth=0, limit=60):
    if node is None or depth > limit:
        return None
    info = describe(Atspi, node)
    children = [as_tree(Atspi, safe(lambda i=i: node.get_child_at_index(i)), depth + 1, limit)
                for i in range(safe(node.get_child_count, 0))]
    children = [child for child in children if child is not None]
    if children:
        info["children"] = children
    return info


def matches(info, name, role, exact):
    if role and info["role"] != role:
        return False
    label = info["name"]
    return label == name if exact else name.casefold() in label.casefold()


def find_widget(Atspi, app, name, role, exact, nth):
    found = [(node, info) for _, node, info in walk(Atspi, app) if matches(info, name, role, exact)]
    if not found:
        names = sorted({info["name"] for _, _, info in walk(Atspi, app) if info["name"]})
        close = difflib.get_close_matches(name, names, n=8, cutoff=0.4)
        hint = "; close matches: " + ", ".join(repr(c) for c in close) if close else ""
        role_hint = f" with role {role!r}" if role else ""
        raise DriverError(f"no widget named {name!r}{role_hint}{hint}. Use `tree` to list names.")
    if nth is None:
        if len(found) > 1:
            listing = "\n".join(f"  [{i}] {info['role']}: {info['name']}" for i, (_, info) in enumerate(found))
            raise DriverError(f"{len(found)} widgets match {name!r}; add --exact, --role or --nth:\n{listing}")
        return found[0]
    if nth >= len(found):
        raise DriverError(f"--nth {nth} out of range; {len(found)} widgets match {name!r}")
    return found[nth]


# ---------------------------------------------------------------- commands


def command_start(args):
    state_dir = args.state_dir
    if state_file(state_dir).exists():
        session = json.loads(state_file(state_dir).read_text())
        if pid_alive(session["app_pid"]):
            raise DriverError(f"a session is already running on {session['display']}; run `stop` first")
        stop_session(session)
    binary = Path(args.binary).resolve()
    if not os.access(binary, os.X_OK):
        raise DriverError(f"{binary} is not executable; build it with `cargo build` or pass --binary")
    for tool in ("Xvfb",):
        if shutil.which(tool) is None:
            raise DriverError(f"{tool} not found; install xvfb")
    state_dir.mkdir(parents=True, exist_ok=True)
    width, height = args.size
    home = Path(tempfile.mkdtemp(prefix="home-", dir=state_dir))
    session = {"display": None, "xvfb_pid": None, "app_pid": None, "port": args.port or free_port(),
               "home": str(home), "log": str(state_dir / "app.log"), "size": [width, height]}
    try:
        with (state_dir / "xvfb.log").open("w") as xvfb_log:
            session["xvfb_pid"], session["display"] = launch_xvfb(width, height, xvfb_log, state_dir)
        environment = dict(os.environ, DISPLAY=session["display"],
                           XDG_DATA_HOME=str(home / "data"), XDG_CONFIG_HOME=str(home / "config"),
                           XDG_CACHE_HOME=str(home / "cache"), XDG_STATE_HOME=str(home / "state"))
        environment.pop("WAYLAND_DISPLAY", None)
        with open(session["log"], "w") as app_log:
            app = subprocess.Popen([str(binary), "--port", str(session["port"])], env=environment, cwd=home,
                                   stdout=app_log, stderr=app_log, start_new_session=True)
        session["app_pid"] = app.pid
        state_file(state_dir).write_text(json.dumps(session))
        wait_for_app(atspi(), app.pid, args.timeout)
    except BaseException:
        # Leave nothing behind: no Xvfb, no app, no isolated home, no stale state.
        stop_session(session)
        state_file(state_dir).unlink(missing_ok=True)
        raise
    display, port = session["display"], session["port"]
    print(json.dumps({"display": display, "proxy": f"127.0.0.1:{port}", "app_pid": session["app_pid"],
                      "state": str(state_file(state_dir))}))
    return 0


def command_status(args):
    session = load_session(args.state_dir)
    print(json.dumps({"display": session["display"], "proxy": f"127.0.0.1:{session['port']}",
                      "app_pid": session["app_pid"]}))
    return 0


def print_tree(Atspi, app, show_empty):
    for depth, _, info in walk(Atspi, app):
        if not show_empty and not info["name"] and "text" not in info and "value" not in info \
                and info["role"] in ("panel", "filler", "unknown", "section"):
            continue
        line = f"{'  ' * depth}{info['role']}"
        if info["name"]:
            line += f" {json.dumps(info['name'], ensure_ascii=False)}"
        if "value" in info:
            line += f" value={info['value']}"
        if info.get("states"):
            line += f" [{', '.join(info['states'])}]"
        print(line)
        if "text" in info:
            for text_line in info["text"].splitlines() or [""]:
                print(f"{'  ' * depth}  | {text_line}")


def command_tree(args):
    session = load_session(args.state_dir)
    Atspi = atspi()
    app = wait_for_app(Atspi, session["app_pid"], args.timeout)
    if args.json:
        print(json.dumps(as_tree(Atspi, app), ensure_ascii=False))
    else:
        print_tree(Atspi, app, args.all)
    return 0


def command_click(args):
    session = load_session(args.state_dir)
    Atspi = atspi()
    app = wait_for_app(Atspi, session["app_pid"], args.timeout)
    node, info = find_widget(Atspi, app, args.name, args.role, args.exact, args.nth)
    if safe(lambda: node.get_action_iface()) is None or safe(lambda: Atspi.Action.get_n_actions(node), 0) == 0:
        raise DriverError(f"{info['role']} {info['name']!r} has no action to perform")
    if not Atspi.Action.do_action(node, 0):
        raise DriverError(f"{info['role']} {info['name']!r} rejected the action")
    print(f"clicked {info['role']} {json.dumps(info['name'], ensure_ascii=False)}")
    return 0


def command_type(args):
    session = load_session(args.state_dir)
    Atspi = atspi()
    app = wait_for_app(Atspi, session["app_pid"], args.timeout)
    node, info = find_widget(Atspi, app, args.name, args.role, args.exact, args.nth)
    if safe(lambda: node.get_editable_text_iface()) is None:
        raise DriverError(f"{info['role']} {info['name']!r} is not editable text")
    if not Atspi.EditableText.set_text_contents(node, args.text):
        raise DriverError(f"{info['role']} {info['name']!r} rejected the text")
    print(f"typed into {info['role']} {json.dumps(info['name'], ensure_ascii=False)}")
    return 0


def command_key(args):
    session = load_session(args.state_dir)
    if shutil.which("xdotool") is None:
        raise DriverError("xdotool not found; install xdotool")
    environment = private_env(session)
    # Xvfb runs without a window manager, so nothing gives the app keyboard
    # focus; focus its window on the private display before typing.
    found = subprocess.run(["xdotool", "search", "--onlyvisible", "--pid", str(session["app_pid"])],
                           env=environment, capture_output=True, text=True, check=False)
    windows = found.stdout.split()
    if not windows:
        raise DriverError(f"no visible window for app pid {session['app_pid']} on {session['display']}")
    subprocess.run(["xdotool", "windowfocus", "--sync", windows[-1]], env=environment, check=True)
    subprocess.run(["xdotool", "key", "--clearmodifiers", *args.keys], env=environment, check=True)
    print(f"sent {' '.join(args.keys)} to {session['display']}")
    return 0


def command_shot(args):
    session = load_session(args.state_dir)
    if shutil.which("ffmpeg") is None:
        raise DriverError("ffmpeg not found; install ffmpeg")
    width, height = session["size"]
    subprocess.run(["ffmpeg", "-loglevel", "error", "-y", "-f", "x11grab", "-video_size", f"{width}x{height}",
                    "-i", session["display"], "-frames:v", "1", str(args.path)],
                   env=private_env(session), check=True)
    print(f"saved {args.path}")
    return 0


SHEET_CELL_WIDTH = 960
SHEET_LABEL_HEIGHT = 28
SHEET_GAP = 8


def command_sheet(args):
    """Combine screenshots into one labelled grid so a reviewer opens one image."""
    try:
        from PIL import Image, ImageDraw
    except ImportError:
        raise DriverError("sheet needs Pillow; install python3-pil") from None
    cells = []
    for path in args.images:
        image = Image.open(path).convert("RGB")
        if image.width > args.cell_width:
            image = image.resize((args.cell_width, round(image.height * args.cell_width / image.width)),
                                 Image.LANCZOS)
        cells.append((path.stem, image))
    cols = max(1, min(args.cols, len(cells)))
    rows = [cells[index:index + cols] for index in range(0, len(cells), cols)]
    cell_width = max(image.width for _, image in cells)
    heights = [SHEET_LABEL_HEIGHT + max(image.height for _, image in row) for row in rows]
    width = cols * cell_width + (cols + 1) * SHEET_GAP
    height = sum(heights) + (len(rows) + 1) * SHEET_GAP
    canvas = Image.new("RGB", (width, height), (128, 128, 128))
    draw = ImageDraw.Draw(canvas)
    top = SHEET_GAP
    for row, row_height in zip(rows, heights):
        left = SHEET_GAP
        for label, image in row:
            draw.text((left + 4, top + 6), label, fill=(0, 0, 0))
            canvas.paste(image, (left, top + SHEET_LABEL_HEIGHT))
            left += cell_width + SHEET_GAP
        top += row_height + SHEET_GAP
    args.path.parent.mkdir(parents=True, exist_ok=True)
    canvas.save(args.path, optimize=True)
    print(f"saved {args.path} ({len(cells)} images, {width}x{height})")
    return 0


def terminate(pid):
    if not pid_alive(pid):
        return
    try:
        os.killpg(pid, signal.SIGTERM)
    except ProcessLookupError:
        return
    deadline = time.monotonic() + 10
    while pid_alive(pid) and time.monotonic() < deadline:
        try:
            os.waitpid(pid, os.WNOHANG)
        except ChildProcessError:
            pass
        time.sleep(0.1)
    if pid_alive(pid):
        os.killpg(pid, signal.SIGKILL)


def stop_session(session):
    for pid in (session.get("app_pid"), session.get("xvfb_pid")):
        if pid is not None:
            terminate(pid)
    # The isolated home holds the throwaway CA; remove it without reading it.
    shutil.rmtree(session["home"], ignore_errors=True)


def command_stop(args):
    path = state_file(args.state_dir)
    if not path.exists():
        print("no session")
        return 0
    stop_session(json.loads(path.read_text()))
    path.unlink()
    print("stopped")
    return 0


# ---------------------------------------------------------------- arguments


def window_size(text):
    try:
        width, height = (int(part) for part in text.lower().split("x"))
    except ValueError as error:
        raise argparse.ArgumentTypeError("expected WIDTHxHEIGHT, e.g. 1400x900") from error
    return width, height


def parse_args(argv):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--state-dir", type=Path, default=DEFAULT_STATE,
                        help=f"session state directory (default {DEFAULT_STATE})")
    parser.add_argument("--timeout", type=float, default=APP_TIMEOUT,
                        help="seconds to wait for the app's accessibility tree")
    commands = parser.add_subparsers(dest="command", required=True)

    start = commands.add_parser("start", help="launch Xvfb and the app with isolated XDG directories")
    start.add_argument("--binary", default=DEFAULT_BINARY, help=f"app binary (default {DEFAULT_BINARY})")
    start.add_argument("--size", type=window_size, default=(1400, 900), help="screen size WIDTHxHEIGHT")
    start.add_argument("--port", type=int, help="proxy port (default: a free port)")
    start.set_defaults(handler=command_start)

    commands.add_parser("status", help="print the running session").set_defaults(handler=command_status)

    tree = commands.add_parser("tree", help="print the accessibility tree")
    tree.add_argument("--json", action="store_true", help="print nested JSON")
    tree.add_argument("--all", action="store_true", help="include unnamed layout containers")
    tree.set_defaults(handler=command_tree)

    for name, handler, help_text in (("click", command_click, "perform the default action on a widget"),
                                     ("type", command_type, "replace the text of an editable widget")):
        sub = commands.add_parser(name, help=help_text)
        sub.add_argument("name", help="widget name (case-insensitive substring unless --exact)")
        if name == "type":
            sub.add_argument("text")
        sub.add_argument("--role", help="AT-SPI role name, e.g. 'push button', 'page tab', 'entry'")
        sub.add_argument("--exact", action="store_true", help="match the whole name exactly")
        sub.add_argument("--nth", type=int, help="pick the Nth (0-based) of several matches")
        sub.set_defaults(handler=handler)

    key = commands.add_parser("key", help="send xdotool key specs to the private display")
    key.add_argument("keys", nargs="+", help="e.g. ctrl+f Escape Down")
    key.set_defaults(handler=command_key)

    shot = commands.add_parser("shot", help="save the private display as PNG")
    shot.add_argument("path", type=Path)
    shot.set_defaults(handler=command_shot)

    sheet = commands.add_parser("sheet", help="combine PNGs into one labelled grid (no session needed)")
    sheet.add_argument("path", type=Path, help="output PNG")
    sheet.add_argument("images", type=Path, nargs="+", help="PNG files; labels come from file names")
    sheet.add_argument("--cols", type=int, default=2, help="columns (default 2)")
    sheet.add_argument("--cell-width", type=int, default=SHEET_CELL_WIDTH, help="max cell width in pixels")
    sheet.set_defaults(handler=command_sheet)

    commands.add_parser("stop", help="stop the app and Xvfb").set_defaults(handler=command_stop)
    return parser.parse_args(argv)


def main(argv):
    # PyGObject flags the generic `get_text`/`get_action_name` overloads as deprecated.
    warnings.filterwarnings("ignore", category=DeprecationWarning)
    args = parse_args(argv)
    try:
        return args.handler(args)
    except DriverError as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    except subprocess.CalledProcessError as error:
        print(f"error: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
