"""Exercise the shared browser print call in Safari on a disposable macOS runner."""

import functools
import http.server
import os
from pathlib import Path
import subprocess
import threading
import time

from PIL import Image
from selenium import webdriver
from selenium.webdriver.common.by import By
from selenium.webdriver.safari.service import Service
from selenium.webdriver.support import expected_conditions as EC
from selenium.webdriver.support.ui import WebDriverWait

from capture import COLORS, RESULTS, SITE, fixture, inspect_pdf


NATIVE_SHEET = """
on run argv
    set actionName to item 1 of argv
    set queueName to item 2 of argv
    tell application "System Events"
        tell process "Safari"
            if not (exists window 1) then return "no-window"
            if actionName is "print-current" then
                if not frontmost then error "Safari is not the frontmost application"
                keystroke "p" using command down
                return "requested-print-current"
            end if
            if actionName is "close-pdf-tab" then
                if not frontmost or name of window 1 is "Parent page control" then error "The PDF tab is not frontmost"
                keystroke "w" using command down
                return "closed-pdf-tab"
            end if
            if actionName begins with "probe-text:" then
                set wantedText to text 12 thru -1 of actionName
                repeat with windowIndex from 1 to count of windows
                    set browserWindow to window windowIndex
                    if name of browserWindow is "Parent page control" then
                        set pageControls to entire contents of browserWindow
                        repeat with controlItem in pageControls
                            try
                                set targetControl to contents of controlItem
                                if role of targetControl is "AXStaticText" or role of targetControl is "AXTextField" then
                                    if (value of targetControl as text) begins with wantedText then return "probe-text-present"
                                end if
                            end try
                        end repeat
                    end if
                end repeat
                return "probe-text-unavailable"
            end if
            if actionName begins with "page:" then
                set buttonName to text 6 thru -1 of actionName
                repeat with windowIndex from 1 to count of windows
                    set browserWindow to window windowIndex
                    if name of browserWindow is "Parent page control" then
                        set pageControls to entire contents of browserWindow
                        repeat with controlItem in pageControls
                            set targetControl to contents of controlItem
                            if role of targetControl is "AXButton" then
                                if name of targetControl is buttonName and enabled of targetControl then
                                    click targetControl
                                    return "clicked " & buttonName
                                end if
                            end if
                        end repeat
                    end if
                end repeat
                return "page-control-unavailable"
            end if
            if actionName is "confirm-webpage" then
                repeat with windowIndex from 1 to count of windows
                    set browserWindow to window windowIndex
                    if name of browserWindow is "Parent page control" then
                        set pageControls to entire contents of browserWindow
                        set confirmedPrompt to false
                        repeat with controlItem in pageControls
                            try
                                set targetControl to contents of controlItem
                                if role of targetControl is "AXStaticText" then
                                    try
                                        if (value of targetControl as text) begins with "This webpage is trying to print." then set confirmedPrompt to true
                                    end try
                                    try
                                        if (name of targetControl as text) begins with "This webpage is trying to print." then set confirmedPrompt to true
                                    end try
                                end if
                            on error accessMessage number accessNumber
                                if accessNumber is not -1719 and accessNumber is not -1728 then error accessMessage number accessNumber
                            end try
                        end repeat
                        if confirmedPrompt then
                            repeat with controlItem in pageControls
                                try
                                    set targetControl to contents of controlItem
                                    if role of targetControl is "AXButton" then
                                        if name of targetControl is "Print" and enabled of targetControl then
                                            click targetControl
                                            return "confirmed-webpage"
                                        end if
                                    end if
                                on error accessMessage number accessNumber
                                    if accessNumber is not -1719 and accessNumber is not -1728 then error accessMessage number accessNumber
                                end try
                            end repeat
                        end if
                    end if
                end repeat
                return "no-webpage-confirmation"
            end if
            set panel to missing value
            repeat with windowIndex from 1 to count of windows
                set browserWindow to window windowIndex
                if exists sheet 1 of browserWindow then
                    set panel to sheet 1 of browserWindow
                    exit repeat
                else if name of browserWindow is "Print" then
                    set panel to browserWindow
                    exit repeat
                end if
            end repeat
            if panel is missing value then return "no-sheet"
            if actionName is "inspect" then return "print-sheet"
            set controls to entire contents of panel
            if actionName is "Print" then
                set selectedPrinter to false
                repeat with controlItem in controls
                    set targetControl to contents of controlItem
                    if role of targetControl is "AXPopUpButton" then
                        if value of targetControl is queueName then set selectedPrinter to true
                    end if
                end repeat
                if not selectedPrinter then error "The Safari sheet did not select the isolated IPP printer"
            end if
            repeat with controlItem in controls
                set targetControl to contents of controlItem
                if role of targetControl is "AXButton" then
                    if name of targetControl is actionName then
                        click targetControl
                        return "clicked " & actionName
                    end if
                end if
            end repeat
            error "The Safari sheet has no button named " & actionName
        end tell
    end tell
end run
"""


def native_sheet(action):
    result = subprocess.run(
        ["/usr/bin/osascript", "-", action, os.environ["SAFARI_IPP_QUEUE"]], input=NATIVE_SHEET, text=True,
        capture_output=True, timeout=15,
    )
    if result.returncode:
        # A newly opened Safari window can change title as System Events resolves it.
        if (action.startswith(("page:", "probe-text:")) or action in {"inspect", "confirm-webpage"}) and any(
            code in result.stderr for code in ("(-1728)", "(-1719)")
        ):
            return "window-changing"
        raise RuntimeError(f"macOS denied or failed Safari native UI access ({action}): {result.stderr.strip()}")
    return result.stdout.strip()


def wait_sheet(name, visible):
    deadline = time.monotonic() + 35
    confirmed = False
    last_confirmation = None
    while time.monotonic() < deadline:
        state = native_sheet("inspect")
        if (state == "print-sheet") == visible:
            print(f"{name}: {state}", flush=True)
            return
        if visible and not confirmed and name in COLORS:
            confirmation = native_sheet("confirm-webpage")
            if confirmation != "confirmed-webpage" and os.environ.get("SAFARI_CONFIRM"):
                path = RESULTS / f"{name}-webpage-confirmation.png"
                if snapshot(path):
                    result = subprocess.run([os.environ["SAFARI_CONFIRM"], path], capture_output=True, text=True, timeout=10, check=True)
                    confirmation = result.stdout.strip()
                    if confirmation != last_confirmation:
                        print(f"{name}: {confirmation}", flush=True)
                        last_confirmation = confirmation
            confirmed = confirmation == "confirmed-webpage"
            if confirmed:
                print(f"{name}: accepted Safari's per-print webpage confirmation", flush=True)
        time.sleep(0.35)
    snapshot(RESULTS / f"{name}-timeout.png")
    raise TimeoutError(f"{name}: expected Safari sheet visible={visible}; observed {state}")


def snapshot(path):
    result = subprocess.run(["/usr/sbin/screencapture", "-x", path], capture_output=True, text=True, timeout=10)
    if result.returncode:
        print(f"{path.name}: screen capture unavailable: {result.stderr.strip()}", flush=True)
    return result.returncode == 0


def preview(name, color):
    path = RESULTS / f"{name}.png"
    deadline = time.monotonic() + 25
    while time.monotonic() < deadline:
        if not snapshot(path):
            return False
        with Image.open(path) as image:
            pixels = image.convert("RGB").resize((320, 240)).getdata()
            count = sum(max(abs(a - b) for a, b in zip(pixel, color)) < 22 for pixel in pixels)
        if count > 130:
            print(f"{name}: {count} matching pixels in native Safari preview", flush=True)
            return True
        time.sleep(0.3)
    print(f"{name}: preview mismatch ({count} matching pixels)", flush=True)
    return False


def click_document(driver, name):
    WebDriverWait(driver, 30).until(EC.element_to_be_clickable((By.ID, name))).click()
    print(f"Safari WebDriver clicked {name}", flush=True)
    wait_sheet(name, True)


def click_page_control(name):
    label = {"control": "Print parent", "first": "Print first PDF", "second": "Print second PDF", "open": "Open PDF"}[name]
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        state = native_sheet(f"page:{label}")
        if state == f"clicked {label}":
            print(f"Safari accessibility clicked {name}", flush=True)
            return
        time.sleep(0.35)
    snapshot(RESULTS / f"{name}-control-timeout.png")
    raise TimeoutError(f"regular Safari did not expose a clickable {label} control; observed {state}")


def wait_page_text(text):
    deadline = time.monotonic() + 20
    while time.monotonic() < deadline:
        if native_sheet(f"probe-text:{text}") == "probe-text-present":
            print(f"Safari editor shows {text!r}", flush=True)
            return
        time.sleep(0.35)
    snapshot(RESULTS / "editor-text-timeout.png")
    raise TimeoutError(f"Safari editor did not expose {text!r}")


def click_in_safari(name):
    click_page_control(name)
    wait_sheet(name, True)


def capture_output(spool, before):
    deadline = time.monotonic() + 60
    while time.monotonic() < deadline:
        files = set(spool.glob("*.pdf")) - before
        if len(files) > 1:
            raise RuntimeError(f"multiple PDFs reached the isolated printer: {files}")
        if len(files) == 1:
            content = next(iter(files)).read_bytes()
            if content.startswith(b"%PDF-") and content.rstrip().endswith(b"%%EOF"):
                path = RESULTS / "safari-captured.pdf"
                path.write_bytes(content)
                inspect_pdf(path, COLORS["second"])
                return
        time.sleep(0.3)
    raise TimeoutError("the isolated IPP printer received no complete Safari PDF")


def exercise(spool, click, return_to_probe=None):
    before = set(spool.iterdir())
    mismatches = []
    for name, color in [("control", (240, 185, 20)), ("first", COLORS["first"][0])]:
        click(name)
        if not preview(name, color):
            mismatches.append(name)
        assert native_sheet("Cancel") == "clicked Cancel"
        wait_sheet(f"{name}-cancelled", False)
        assert set(spool.iterdir()) == before, f"cancelling {name} changed the isolated printer spool"
        if return_to_probe is not None and name in COLORS:
            return_to_probe()
    click("second")
    if not preview("second", COLORS["second"][0]):
        mismatches.append("second")
    assert native_sheet("Print") == "clicked Print"
    capture_output(spool, before)
    assert not mismatches, f"native Safari preview mismatches: {mismatches}"


def main():
    spool = Path(os.environ["SAFARI_IPP_SPOOL"])
    for name, colors in COLORS.items():
        fixture(name, colors)
    handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=SITE)
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        case = os.environ.get("SAFARI_CASE", "baseline")
        assert case in {"baseline", "expanded-frame", "top-level-blob", "production"}
        url = f"http://127.0.0.1:{server.server_port}/?safari-case={case}"
        if os.environ.get("SAFARI_MODE") == "regular":
            def open_probe():
                subprocess.run(["/usr/bin/open", "-a", "Safari", url], check=True, timeout=15)

            def click_top_level(name):
                if name == "control":
                    click_in_safari(name)
                    return
                click_page_control(name)
                if case == "production":
                    wait_page_text("Open the PDF in another tab, then choose File > Print")
                    if name == "first":
                        click_page_control("open")
                        wait_page_text("Safari blocked the PDF tab.")
                    click_page_control("open")
                rendered = preview(f"{name}-blob-view", COLORS[name][0])
                assert rendered, f"{name}: the top-level Safari viewer did not render the requested PDF"
                assert native_sheet("print-current") == "requested-print-current"
                wait_sheet(name, True)

            def return_from_pdf():
                assert native_sheet("close-pdf-tab") == "closed-pdf-tab"
                wait_page_text("Unsaved browser print fixture")

            print(f"Starting regular Safari through Launch Services ({case})", flush=True)
            open_probe()
            if case == "top-level-blob":
                exercise(spool, click_top_level, return_to_probe=open_probe)
            elif case == "production":
                exercise(spool, click_top_level, return_to_probe=return_from_pdf)
            else:
                exercise(spool, click_in_safari)
            return
        with webdriver.Safari(service=Service(executable_path="/usr/bin/safaridriver")) as driver:
            print("Safari", driver.capabilities["browserVersion"], flush=True)
            driver.set_page_load_timeout(30)
            driver.get(url)
            WebDriverWait(driver, 30).until(EC.element_to_be_clickable((By.ID, "first")))
            driver.save_screenshot(str(RESULTS / "safari-wasm-page.png"))
            print("Safari loaded the shared WebAssembly entry point and enabled both PDF controls", flush=True)
            exercise(spool, functools.partial(click_document, driver))


if __name__ == "__main__":
    main()
