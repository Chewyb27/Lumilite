"""Start Lumi-Nite: the local API on a random loopback port, then the native window (pywebview -> WebView2).

    python -m luminite.main            the app
    python -m luminite.main --serve    API + UI only, URL printed (development in a normal browser)
"""

from __future__ import annotations

import argparse
import logging
import socket
import sys
import threading
import time

import uvicorn

from luminite import APP_NAME, components, discord_bot, events, server, server_port, settings, voice_setup


def _free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Api:
    """What the page may call on the Python side directly (native dialogs only)."""

    def __init__(self):
        self._window = None   # private: pywebview exposes public attributes to JS, and would walk the native window

    def pick_folder(self):
        import webview
        folder = getattr(getattr(webview, "FileDialog", None), "FOLDER", None) or webview.FOLDER_DIALOG
        picked = self._window.create_file_dialog(folder) if self._window else None
        return picked[0] if picked else ""


def _no_console_fallback() -> None:
    """A windowed (PyInstaller --windowed) app has no console: sys.stdout/stderr are None and anything that writes or
    asks isatty() crashes. Send them to <data>/luminite.log instead, so errors are still findable."""
    if sys.stdout is not None and sys.stderr is not None:
        return
    from luminite import paths
    log = open(paths.data_dir() / "luminite.log", "a", encoding="utf-8", buffering=1)
    sys.stdout = sys.stdout or log
    sys.stderr = sys.stderr or log


def run_server(port: int) -> uvicorn.Server:
    # log_config=None: uvicorn's own config builds console formatters that call stdout.isatty(), which crashes a
    # windowed build (no console, stdout is None). Its loggers go through our logging setup instead.
    config = uvicorn.Config(server.app, host="127.0.0.1", port=port, log_level="warning", access_log=False,
                            log_config=None)
    srv = uvicorn.Server(config)
    threading.Thread(target=srv.run, daemon=True, name="api").start()
    for _ in range(200):
        if srv.started:
            break
        time.sleep(0.05)
    return srv


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(prog="luminite")
    ap.add_argument("--serve", action="store_true", help="serve the UI for a normal browser instead of a window")
    ap.add_argument("--debug", action="store_true", help="allow the webview's developer tools")
    args = ap.parse_args(argv)
    _no_console_fallback()
    logging.basicConfig(level=logging.WARNING, format="%(asctime)s %(levelname)s %(name)s: %(message)s")

    events.install()
    components.add_site_to_path()
    port = _free_port()
    server_port.set(port)
    server.allow_port(port)
    srv = run_server(port)
    url = f"http://127.0.0.1:{port}/#t={server.TOKEN}"

    if settings.load()["discord"].get("autostart"):
        try:
            discord_bot.start()
        except RuntimeError:
            pass

    if settings.load()["voice"]["engine"] == "chatterbox":
        voice_setup.warm_up()          # the speech engine loads in the background, so the first reply isn't kept waiting

    if args.serve:
        print(f"{APP_NAME} is at {url}  (this link carries the window's token -- keep it to yourself)", flush=True)
        try:
            while True:
                time.sleep(3600)
        except KeyboardInterrupt:
            voice_setup.shutdown()
            return 0

    try:
        import webview
        api = Api()
        window = webview.create_window(APP_NAME, url, js_api=api, width=1440, height=900, min_size=(900, 600),
                                       background_color="#080b10", text_select=True)
        api._window = window
        webview.start(debug=args.debug)
    except Exception as e:   # noqa: BLE001 -- almost always: the WebView2 runtime is missing or broken
        logging.exception("the window could not open")
        _fatal("Lumi-Nite could not open its window.\n\nThis usually means Microsoft Edge WebView2 is missing. "
               "Install it from\nhttps://go.microsoft.com/fwlink/p/?LinkId=2124703\nand start Lumi-Nite again.\n\n"
               f"({type(e).__name__}: {str(e)[:200]})")
        return 1
    finally:
        srv.should_exit = True
        discord_bot.stop()
        voice_setup.shutdown()
    return 0


def _fatal(text: str) -> None:
    """A windowed app has nowhere to print: say it in a message box."""
    if sys.platform == "win32":
        import ctypes
        ctypes.windll.user32.MessageBoxW(None, text, APP_NAME, 0x10)
    else:
        print(text, file=sys.stderr)


if __name__ == "__main__":
    sys.exit(main())
