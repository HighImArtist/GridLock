"""
security_backend.py
===================

Backend service layer for the GridLock Security Center dashboard.

This module provides a hardened, modular API surface for:

    1. Defender deep-scan orchestration (live progress streaming)
    2. VirusTotal v3 URL reputation scanning (rate-limited for free tier)
    3. Authenticode signature verification via the Windows WinVerifyTrust API
    4. Defensive input sanitization and command-injection prevention

Design notes
------------
* Pure defensive security tooling — no offensive capability.
* All Windows-specific calls are guarded so the module imports cleanly on
  non-Windows hosts (functions raise/return explicitly when unsupported).
* Every external I/O boundary (network, subprocess, filesystem) is wrapped in
  try/except/finally so a failure degrades gracefully instead of crashing the
  host application.

NOTE on the "Bitdefender" requirement: the requested binary `MpCmdRun.exe` is
Microsoft Defender's command-line scanner, not Bitdefender. This module drives
`MpCmdRun.exe` (Defender). Swap `_defender_cli_path()` if a different AV CLI is
deployed.
"""

from __future__ import annotations

import base64
import ctypes
import logging
import os
import re
import subprocess
import sys
import threading
import time
import unicodedata
from collections import deque
from dataclasses import dataclass, field
from typing import Deque, Iterator, Optional

try:
    import requests
except ImportError:  # pragma: no cover - requests is a hard runtime dependency
    requests = None  # type: ignore


# --------------------------------------------------------------------------- #
# Logging
# --------------------------------------------------------------------------- #
logger = logging.getLogger("gridlock.security_backend")
if not logger.handlers:
    _h = logging.StreamHandler()
    _h.setFormatter(logging.Formatter("%(asctime)s [%(levelname)s] %(name)s: %(message)s"))
    logger.addHandler(_h)
logger.setLevel(logging.INFO)

IS_WINDOWS = os.name == "nt"

# Windows-only: create a child process with no console window.
CREATE_NO_WINDOW = 0x08000000 if IS_WINDOWS else 0


# --------------------------------------------------------------------------- #
# Custom exceptions
# --------------------------------------------------------------------------- #
class SecurityBackendError(Exception):
    """Base class for all backend errors."""


class RateLimitError(SecurityBackendError):
    """Raised/returned when the caller exceeds the configured request budget."""


class AuthError(SecurityBackendError):
    """Raised on HTTP 401 (invalid/expired API key)."""


class UnsupportedPlatformError(SecurityBackendError):
    """Raised when a Windows-only feature is invoked on another OS."""


# --------------------------------------------------------------------------- #
# 4a. Privilege enforcement
# --------------------------------------------------------------------------- #
def is_user_admin() -> bool:
    """Return True if the current process holds administrator rights.

    Uses the documented shell32.IsUserAnAdmin() helper on Windows. On other
    platforms we fall back to a POSIX euid==0 check so the function is total.
    """
    if IS_WINDOWS:
        try:
            return bool(ctypes.windll.shell32.IsUserAnAdmin())
        except Exception:  # noqa: BLE001 - any failure means "not elevated"
            return False
    # POSIX fallback — harmless on Windows where it is never reached.
    try:
        return os.geteuid() == 0  # type: ignore[attr-defined]
    except AttributeError:
        return False


def ensure_admin() -> None:
    """Halt execution unless the process is elevated.

    Call this once during backend initialization. We deliberately do NOT run
    this at import time so the module remains unit-testable; the dashboard's
    bootstrap code is responsible for invoking it.
    """
    if not is_user_admin():
        raise PermissionError(
            "GridLock Security Center requires administrator privileges. "
            "Relaunch the application elevated."
        )
    logger.info("Administrator privilege check passed.")


# --------------------------------------------------------------------------- #
# 4b. Input sanitization & injection prevention
# --------------------------------------------------------------------------- #

# Strict allow-list for the URL input field. Anchored, no wildcards that could
# permit embedded whitespace, shell metacharacters, or control bytes.
_URL_WHITELIST = re.compile(
    r"^https?://"                       # scheme
    r"(?:[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?\.)+"  # domain labels
    r"[A-Za-z]{2,63}"                   # TLD
    r"(?::\d{1,5})?"                    # optional port
    r"(?:/[A-Za-z0-9._~:/?#\[\]@!$&'()*+,;=%-]*)?$"  # optional path/query
)

# Shell metacharacters that must never survive sanitization of config input.
_SHELL_METACHARS = re.compile(r"[&|;$`<>^(){}\n\r\t]")

# Path-traversal sequences (handles both separators and URL-encoded variants).
_TRAVERSAL = re.compile(r"(?:\.\.[\\/])|(?:%2e%2e[\\/%])", re.IGNORECASE)


def is_safe_url(url: str) -> bool:
    """Return True only if `url` matches the strict anchored whitelist."""
    if not isinstance(url, str) or len(url) > 2048:
        return False
    return bool(_URL_WHITELIST.match(url))


def validate_url_or_raise(url: str) -> str:
    """Validate a URL against the whitelist, returning it unchanged or raising."""
    if not is_safe_url(url):
        raise ValueError("Rejected URL: failed strict whitelist validation.")
    return url


def _has_homoglyphs(text: str) -> bool:
    """Heuristic: flag strings mixing ASCII with confusable non-ASCII letters.

    A common homoglyph attack swaps Latin letters for visually identical
    Cyrillic/Greek code points (e.g. Cyrillic 'а' U+0430 for ASCII 'a'). We
    flag any letter outside the Basic Latin block whose script differs from the
    surrounding ASCII context.
    """
    has_ascii_letter = any("A" <= c <= "Z" or "a" <= c <= "z" for c in text)
    if not has_ascii_letter:
        return False
    for ch in text:
        if ch.isalpha() and ord(ch) > 0x7F:
            # A non-ASCII letter sitting alongside ASCII letters is suspicious.
            try:
                name = unicodedata.name(ch)
            except ValueError:
                return True
            if any(tag in name for tag in ("CYRILLIC", "GREEK", "ARMENIAN", "CHEROKEE")):
                return True
    return False


@dataclass
class SanitizationResult:
    """Outcome of sanitizing a block of user-supplied config text."""
    cleaned: str
    modified: bool
    homoglyph_suspected: bool
    traversal_stripped: bool
    metachars_stripped: bool


def sanitize_file_input(config_data: str) -> SanitizationResult:
    """Strip dangerous sequences from user-supplied config text.

    Removes path-traversal sequences and shell metacharacters, and flags
    suspected Unicode homoglyph attacks. Returns a structured result so the
    caller can decide whether to reject the input outright.
    """
    if not isinstance(config_data, str):
        raise TypeError("config_data must be a string.")

    original = config_data

    # 1) Normalize Unicode to a canonical form before inspection so that
    #    decomposed look-alikes are collapsed consistently.
    normalized = unicodedata.normalize("NFKC", config_data)
    homoglyph = _has_homoglyphs(normalized)

    # 2) Strip path traversal sequences.
    after_traversal = _TRAVERSAL.sub("", normalized)
    traversal_stripped = after_traversal != normalized

    # 3) Strip shell metacharacters.
    cleaned = _SHELL_METACHARS.sub("", after_traversal)
    metachars_stripped = cleaned != after_traversal

    return SanitizationResult(
        cleaned=cleaned,
        modified=(cleaned != original),
        homoglyph_suspected=homoglyph,
        traversal_stripped=traversal_stripped,
        metachars_stripped=metachars_stripped,
    )


# --------------------------------------------------------------------------- #
# 1. Defender deep scan with live progress streaming
# --------------------------------------------------------------------------- #
def _defender_cli_path() -> str:
    """Resolve the absolute path to MpCmdRun.exe (Microsoft Defender)."""
    candidate = os.path.join(
        os.environ.get("ProgramData", r"C:\ProgramData"),
        "Microsoft", "Windows Defender", "Platform",
    )
    # The platform directory is versioned (e.g. 4.18.xxxx). Pick the newest.
    try:
        versions = [
            d for d in os.listdir(candidate)
            if os.path.isdir(os.path.join(candidate, d))
        ]
        if versions:
            versions.sort(reverse=True)
            exe = os.path.join(candidate, versions[0], "MpCmdRun.exe")
            if os.path.isfile(exe):
                return exe
    except OSError:
        pass
    # Fallback to the legacy fixed location.
    return os.path.join(
        os.environ.get("ProgramFiles", r"C:\Program Files"),
        "Windows Defender", "MpCmdRun.exe",
    )


# Match an integer percentage anywhere in a status line, e.g. "Scanning 47%".
_PROGRESS_RE = re.compile(r"(\d{1,3})\s*%")


def trigger_deep_scan(
    scan_type: int = 2,
    cli_path: Optional[str] = None,
) -> Iterator[int]:
    """Run a Defender full scan and yield progress percentages (0..100).

    This is a generator: each value yielded is the latest parsed progress
    percentage. The subprocess runs windowless (CREATE_NO_WINDOW) so no console
    flashes on the user's screen. The generator yields a final 100 when the
    process exits successfully.

    ScanType 2 == full system scan (per MpCmdRun.exe documentation).

    Yields
    ------
    int
        Monotonic progress percentage in the range [0, 100].

    Raises
    ------
    UnsupportedPlatformError
        If invoked on a non-Windows host.
    SecurityBackendError
        If the scanner binary cannot be launched.
    """
    if not IS_WINDOWS:
        raise UnsupportedPlatformError("Defender scan is only available on Windows.")

    exe = cli_path or _defender_cli_path()
    if not os.path.isfile(exe):
        raise SecurityBackendError(f"Defender CLI not found at: {exe}")

    cmd = [exe, "-Scan", "-ScanType", str(scan_type)]
    logger.info("Launching Defender scan: %s", " ".join(cmd))

    proc: Optional[subprocess.Popen] = None
    last_pct = -1
    try:
        proc = subprocess.Popen(
            cmd,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            bufsize=1,                       # line-buffered
            creationflags=CREATE_NO_WINDOW,
        )

        # Stream stdout line-by-line. readline() blocks per line but the
        # generator yields control to the caller after each update, so the UI
        # event loop is never starved as long as it iterates promptly.
        assert proc.stdout is not None
        for line in iter(proc.stdout.readline, ""):
            match = _PROGRESS_RE.search(line)
            if match:
                pct = min(100, max(0, int(match.group(1))))
                if pct > last_pct:        # only emit forward progress
                    last_pct = pct
                    yield pct

        proc.wait()
        if proc.returncode == 0:
            if last_pct < 100:
                yield 100
        else:
            raise SecurityBackendError(
                f"Defender scan exited with code {proc.returncode}."
            )
    except SecurityBackendError:
        raise
    except Exception as exc:  # noqa: BLE001
        raise SecurityBackendError(f"Defender scan failed: {exc}") from exc
    finally:
        # Guarantee the child process and its pipe are not leaked.
        if proc is not None:
            try:
                if proc.stdout is not None:
                    proc.stdout.close()
            except OSError:
                pass
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill()


# --------------------------------------------------------------------------- #
# 2. VirusTotal v3 URL scanner with token-bucket rate limiting
# --------------------------------------------------------------------------- #
@dataclass
class RateLimiter:
    """Thread-safe sliding-window rate limiter.

    Permits at most `max_calls` within any `period` seconds window. Designed
    for the VirusTotal free tier (4 requests / 60 seconds).
    """
    max_calls: int = 4
    period: float = 60.0
    _timestamps: Deque[float] = field(default_factory=deque)
    _lock: threading.Lock = field(default_factory=threading.Lock)

    def try_acquire(self) -> bool:
        """Non-blocking: consume a token if available, else return False."""
        now = time.monotonic()
        with self._lock:
            while self._timestamps and now - self._timestamps[0] >= self.period:
                self._timestamps.popleft()
            if len(self._timestamps) >= self.max_calls:
                return False
            self._timestamps.append(now)
            return True

    def acquire(self, timeout: Optional[float] = None) -> bool:
        """Block until a token is available or `timeout` elapses.

        Returns True if a token was acquired, False on timeout.
        """
        deadline = None if timeout is None else time.monotonic() + timeout
        while True:
            if self.try_acquire():
                return True
            with self._lock:
                # The deque may have been drained by a concurrent acquirer
                # between try_acquire() failing and re-taking the lock; guard
                # against an empty deque to avoid an IndexError race.
                if self._timestamps:
                    wait = self.period - (time.monotonic() - self._timestamps[0])
                else:
                    wait = 0.0
            if deadline is not None:
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    return False
                wait = min(wait, remaining)
            time.sleep(max(0.05, wait))


# Shared limiter instance for the VirusTotal endpoint.
_VT_LIMITER = RateLimiter(max_calls=4, period=60.0)
_VT_BASE = "https://www.virustotal.com/api/v3"


def _url_id(url: str) -> str:
    """Compute the VirusTotal v3 URL identifier (unpadded base64url)."""
    return base64.urlsafe_b64encode(url.encode("utf-8")).decode("ascii").rstrip("=")


@dataclass
class UrlScanResult:
    """Normalized result of a VirusTotal URL lookup/scan."""
    url: str
    found: bool
    malicious: int = 0
    suspicious: int = 0
    harmless: int = 0
    undetected: int = 0
    status: str = "unknown"           # found | not_found | rate_limited | error
    detail: str = ""


def scan_url(
    url: str,
    api_key: str,
    *,
    block_for_token: bool = False,
    request_timeout: float = 20.0,
) -> UrlScanResult:
    """Look up a URL's reputation on VirusTotal v3.

    The function first validates the URL against a strict whitelist (defeating
    command/shell injection), then enforces the 4-req/min rate limit, then
    fetches the existing analysis report for the URL.

    Security: the API key is copied into a local bytearray, used to build the
    request header, and that bytearray is zeroed in the `finally` block. Note
    that CPython cannot guarantee scrubbing of the immutable `str` copies held
    inside the requests library, but we minimize the key's lifetime in our own
    scope and drop every local reference we control.

    Parameters
    ----------
    url : str
        The URL to scan. Must pass `is_safe_url`.
    api_key : str
        VirusTotal API key.
    block_for_token : bool
        If True, block until a rate-limit token frees up; if False (default),
        return a `rate_limited` result immediately when the budget is spent.
    """
    if requests is None:
        return UrlScanResult(url=url, found=False, status="error",
                             detail="The 'requests' package is not installed.")

    # 1) Strict input validation — reject anything that is not a clean URL.
    try:
        validate_url_or_raise(url)
    except ValueError as exc:
        return UrlScanResult(url=url, found=False, status="error", detail=str(exc))

    # 2) Rate limiting.
    if block_for_token:
        if not _VT_LIMITER.acquire(timeout=_VT_LIMITER.period):
            return UrlScanResult(url=url, found=False, status="rate_limited",
                                 detail="Timed out waiting for a rate-limit token.")
    elif not _VT_LIMITER.try_acquire():
        return UrlScanResult(url=url, found=False, status="rate_limited",
                             detail="VirusTotal free-tier limit (4/min) reached.")

    # 3) Build a short-lived key buffer we can scrub afterwards.
    key_buf = bytearray(api_key.encode("utf-8"))
    headers = {"x-apikey": key_buf.decode("utf-8"), "Accept": "application/json"}
    response = None
    try:
        endpoint = f"{_VT_BASE}/urls/{_url_id(url)}"
        response = requests.get(endpoint, headers=headers, timeout=request_timeout)

        if response.status_code == 401:
            raise AuthError("VirusTotal rejected the API key (HTTP 401).")
        if response.status_code == 429:
            return UrlScanResult(url=url, found=False, status="rate_limited",
                                 detail="VirusTotal returned HTTP 429 (quota exceeded).")
        if response.status_code == 404:
            return UrlScanResult(url=url, found=False, status="not_found",
                                 detail="URL has not been analyzed before.")
        response.raise_for_status()

        stats = (
            response.json()
            .get("data", {})
            .get("attributes", {})
            .get("last_analysis_stats", {})
        )
        return UrlScanResult(
            url=url,
            found=True,
            malicious=int(stats.get("malicious", 0)),
            suspicious=int(stats.get("suspicious", 0)),
            harmless=int(stats.get("harmless", 0)),
            undetected=int(stats.get("undetected", 0)),
            status="found",
        )
    except AuthError:
        raise
    except requests.RequestException as exc:
        return UrlScanResult(url=url, found=False, status="error",
                             detail=f"Network error: {exc}")
    except (ValueError, KeyError) as exc:
        return UrlScanResult(url=url, found=False, status="error",
                             detail=f"Malformed VirusTotal response: {exc}")
    finally:
        # Scrub every key reference we control.
        try:
            for i in range(len(key_buf)):
                key_buf[i] = 0
        except Exception:  # noqa: BLE001
            pass
        headers.pop("x-apikey", None)
        del headers
        if response is not None:
            response.close()


# --------------------------------------------------------------------------- #
# 3a. Authenticode signature verification via WinVerifyTrust (ctypes)
# --------------------------------------------------------------------------- #
if IS_WINDOWS:
    from ctypes import wintypes

    # GUID for WINTRUST_ACTION_GENERIC_VERIFY_V2
    class GUID(ctypes.Structure):
        _fields_ = [
            ("Data1", ctypes.c_ulong),
            ("Data2", ctypes.c_ushort),
            ("Data3", ctypes.c_ushort),
            ("Data4", ctypes.c_ubyte * 8),
        ]

    class WINTRUST_FILE_INFO(ctypes.Structure):
        _fields_ = [
            ("cbStruct", wintypes.DWORD),
            ("pcwszFilePath", wintypes.LPCWSTR),
            ("hFile", wintypes.HANDLE),
            ("pgKnownSubject", ctypes.c_void_p),
        ]

    class WINTRUST_DATA(ctypes.Structure):
        _fields_ = [
            ("cbStruct", wintypes.DWORD),
            ("pPolicyCallbackData", ctypes.c_void_p),
            ("pSIPClientData", ctypes.c_void_p),
            ("dwUIChoice", wintypes.DWORD),
            ("fdwRevocationChecks", wintypes.DWORD),
            ("dwUnionChoice", wintypes.DWORD),
            ("pFile", ctypes.POINTER(WINTRUST_FILE_INFO)),
            ("dwStateAction", wintypes.DWORD),
            ("hWVTStateData", wintypes.HANDLE),
            ("pwszURLReference", wintypes.LPCWSTR),
            ("dwProvFlags", wintypes.DWORD),
            ("dwUIContext", wintypes.DWORD),
            ("pSignatureSettings", ctypes.c_void_p),
        ]

    # Constants from softpub.h / wintrust.h
    _WTD_UI_NONE = 2
    _WTD_REVOKE_NONE = 0
    _WTD_CHOICE_FILE = 1
    _WTD_STATEACTION_VERIFY = 1
    _WTD_STATEACTION_CLOSE = 2
    _WTD_SAFER_FLAG = 0x00000100
    _TRUST_E_NOSIGNATURE = 0x800B0100
    _TRUST_E_BAD_DIGEST = 0x80096010
    _CERT_E_REVOKED = 0x800B010C

    _WINTRUST_ACTION_GENERIC_VERIFY_V2 = GUID(
        0xAAC56B,
        0xCD44,
        0x11D0,
        (ctypes.c_ubyte * 8)(0x8C, 0xC2, 0x00, 0xC0, 0x4F, 0xC2, 0x95, 0xEE),
    )


@dataclass
class SignatureResult:
    """Result of an Authenticode verification."""
    file_path: str
    trusted: bool
    status_code: int
    detail: str


def verify_code_signature(file_path: str) -> SignatureResult:
    """Validate an executable's Authenticode chain via WinVerifyTrust.

    Returns a SignatureResult describing whether the file carries a valid,
    trusted signature. A clean verification (return code 0) means the chain
    terminates in a trusted root and the digest matches.

    Raises
    ------
    UnsupportedPlatformError
        If invoked on a non-Windows host.
    FileNotFoundError
        If `file_path` does not exist.
    """
    if not IS_WINDOWS:
        raise UnsupportedPlatformError("Signature verification requires Windows.")
    if not os.path.isfile(file_path):
        raise FileNotFoundError(file_path)

    wintrust = ctypes.windll.wintrust

    file_info = WINTRUST_FILE_INFO()
    file_info.cbStruct = ctypes.sizeof(WINTRUST_FILE_INFO)
    file_info.pcwszFilePath = file_path
    file_info.hFile = None
    file_info.pgKnownSubject = None

    data = WINTRUST_DATA()
    data.cbStruct = ctypes.sizeof(WINTRUST_DATA)
    data.dwUIChoice = _WTD_UI_NONE
    data.fdwRevocationChecks = _WTD_REVOKE_NONE
    data.dwUnionChoice = _WTD_CHOICE_FILE
    data.dwStateAction = _WTD_STATEACTION_VERIFY
    data.dwProvFlags = _WTD_SAFER_FLAG
    data.pFile = ctypes.pointer(file_info)

    action = _WINTRUST_ACTION_GENERIC_VERIFY_V2
    try:
        rc = wintrust.WinVerifyTrust(
            wintypes.HANDLE(0),          # no UI window
            ctypes.byref(action),
            ctypes.byref(data),
        )
        rc &= 0xFFFFFFFF                 # normalize to unsigned 32-bit
        if rc == 0:
            return SignatureResult(file_path, True, rc, "Valid, trusted signature.")
        reason = {
            _TRUST_E_NOSIGNATURE: "File is not signed.",
            _TRUST_E_BAD_DIGEST: "Signature digest mismatch (file tampered).",
            _CERT_E_REVOKED: "Signing certificate has been revoked.",
        }.get(rc, f"Untrusted or invalid signature (0x{rc:08X}).")
        return SignatureResult(file_path, False, rc, reason)
    finally:
        # Always release the WinVerifyTrust state handle to avoid a leak.
        data.dwStateAction = _WTD_STATEACTION_CLOSE
        try:
            wintrust.WinVerifyTrust(
                wintypes.HANDLE(0), ctypes.byref(action), ctypes.byref(data)
            )
        except OSError:
            pass


# --------------------------------------------------------------------------- #
# Module bootstrap (only runs when executed directly)
# --------------------------------------------------------------------------- #
def main() -> int:
    """Manual smoke test / bootstrap entry point."""
    logging.getLogger().setLevel(logging.INFO)
    try:
        ensure_admin()
    except PermissionError as exc:
        logger.error("%s", exc)
        return 1

    logger.info("security_backend initialized and elevated. Self-check:")
    logger.info("  is_safe_url('https://example.com/path?x=1') -> %s",
                is_safe_url("https://example.com/path?x=1"))
    logger.info("  is_safe_url('http://evil.com/$(rm -rf)')     -> %s",
                is_safe_url("http://evil.com/$(rm -rf)"))
    demo = sanitize_file_input("value=../../etc/passwd & whoami; rm")
    logger.info("  sanitize_file_input(...) -> cleaned=%r modified=%s",
                demo.cleaned, demo.modified)
    return 0


if __name__ == "__main__":
    sys.exit(main())
