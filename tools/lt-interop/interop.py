# SPDX-License-Identifier: GPL-3.0-or-later
# Part of qbt-rs (https://github.com/linyisin/qbt-rs).
"""Interop tests between libtorrent (python bindings) and the rqbit fork, BitTorrent v2.

    python -I interop.py <rqbit binary> <work dir> [scenario...]

See README.md for the setup. Everything stays on 127.0.0.1; DHT, LSD, UPnP, NAT-PMP and
trackers are off. Set LT_ALL=1 to write every libtorrent alert to <work dir>/lt-alerts.log.
The work dir is deleted and recreated.
"""

import hashlib
import os
import shutil
import socket
import subprocess
import sys
import time

import libtorrent as lt

RQBIT = sys.argv[1]
WORK = sys.argv[2]
ONLY = sys.argv[3:]
PIECE = 32 * 1024


def free_port():
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    p = s.getsockname()[1]
    s.close()
    return p


def make_data(root, name):
    """A multi-file payload: files that are not piece aligned, a nested dir, an empty file."""
    base = os.path.join(root, name)
    os.makedirs(os.path.join(base, "dir"), exist_ok=True)
    seed = hashlib.sha256(name.encode()).digest()

    def blob(n, tag):
        out = bytearray()
        i = 0
        while len(out) < n:
            out += hashlib.sha256(seed + tag + i.to_bytes(4, "big")).digest()
            i += 1
        return bytes(out[:n])

    files = {
        "a.bin": blob(2 * PIECE + 1000, b"a"),
        "dir/b.bin": blob(5000, b"b"),
        "dir/c.bin": blob(7 * PIECE, b"c"),
        "empty.txt": b"",
        "z.bin": blob(3 * PIECE + 17, b"z"),
    }
    for rel, data in files.items():
        with open(os.path.join(base, rel), "wb") as f:
            f.write(data)
    return base, files


def make_torrent(root, name, flags):
    fs = lt.file_storage()
    lt.add_files(fs, os.path.join(root, name))
    # The file_storage constructor is deprecated in 2.1 but still the simplest way here.
    ct = lt.create_torrent(fs, PIECE, flags=flags)
    lt.set_piece_hashes(ct, root)
    path = os.path.join(WORK, name + ".torrent")
    with open(path, "wb") as f:
        f.write(lt.bencode(ct.generate()))
    return path


def lt_session():
    port = free_port()
    s = lt.session(
        {
            "listen_interfaces": f"127.0.0.1:{port}",
            "enable_dht": False,
            "enable_lsd": False,
            "enable_upnp": False,
            "enable_natpmp": False,
            "allow_multiple_connections_per_ip": True,
            "alert_mask": lt.alert.category_t.all_categories
            if os.environ.get("LT_ALL")
            else lt.alert.category_t.error_notification
            | lt.alert.category_t.status_notification
            | lt.alert.category_t.peer_notification,
            "user_agent": "interop-test",
        }
    )
    return s, port


def drain(ses, log):
    for a in ses.pop_alerts():
        msg = f"lt: {type(a).__name__}: {a.message()}"
        log.append(msg)
        if os.environ.get("LT_ALL"):
            with open(os.path.join(WORK, "lt-alerts.log"), "a") as f:
                f.write(msg + "\n")


def start_rqbit(args, log_name):
    log = open(os.path.join(WORK, log_name), "w")
    cmd = [
        RQBIT,
        "--disable-dht",
        "--disable-dht-persistence",
        "--disable-upnp-port-forward",
        "--disable-lsd",
        "--disable-trackers",
        "--http-api-listen-addr",
        f"127.0.0.1:{free_port()}",
    ] + args
    env = dict(os.environ, RUST_LOG=os.environ.get("RUST_LOG", "info"))
    return subprocess.Popen(cmd, stdout=log, stderr=subprocess.STDOUT, env=env)


def compare(dst_base, files):
    bad = []
    for rel, data in files.items():
        p = os.path.join(dst_base, rel)
        if not os.path.exists(p):
            bad.append(f"missing {rel}")
            continue
        with open(p, "rb") as f:
            got = f.read()
        if got != data:
            bad.append(f"content differs: {rel} ({len(got)} vs {len(data)} bytes)")
    return bad


def wait_lt(ses, h, log, cond, timeout=60):
    end = time.time() + timeout
    while time.time() < end:
        drain(ses, log)
        if cond(h.status()):
            return True
        time.sleep(0.2)
    drain(ses, log)
    return False


def find_rqbit_payload(out, name):
    """`rqbit download -o out` puts multi-file torrents either directly in out or in out/name."""
    cand = os.path.join(out, name)
    return cand if os.path.isdir(cand) else out


def scenario_lt_seeds_rqbit_downloads(name, flags, magnet_kind=None):
    src = os.path.join(WORK, name, "src")
    out = os.path.join(WORK, name, "rqbit-out")
    _, files = make_data(src, name)
    tor = make_torrent(src, name, flags)
    ses, port = lt_session()
    atp = lt.add_torrent_params()
    atp.ti = lt.torrent_info(tor)
    atp.save_path = src
    h = ses.add_torrent(atp)
    log = []
    ok = wait_lt(ses, h, log, lambda s: s.is_seeding, 30)
    if not ok:
        return False, ["libtorrent did not start seeding"] + log[-10:]
    source = tor
    if magnet_kind == "btmh":
        # 純 v2 磁力連結：rqbit 要用 ut_metadata 拿 metadata、用雜湊請求拿 piece layers。
        source = f"magnet:?xt=urn:btmh:1220{atp.ti.info_hashes().v2}&dn={name}"
    p = start_rqbit(
        ["download", "-e", "-o", out, "--initial-peers", f"127.0.0.1:{port}", source],
        name + "-rqbit-download.log",
    )
    try:
        rc = p.wait(timeout=90)
    except subprocess.TimeoutExpired:
        p.kill()
        rc = "timeout"
    drain(ses, log)
    if rc != 0:
        return False, [f"rqbit exit: {rc}"] + log[-10:]
    bad = compare(find_rqbit_payload(out, name), files)
    return not bad, bad


def scenario_rqbit_seeds_lt_downloads(name, flags, magnet_kind=None):
    src = os.path.join(WORK, name, "src")
    out = os.path.join(WORK, name, "lt-out")
    _, files = make_data(src, name)
    tor = make_torrent(src, name, flags)
    rport = free_port()
    p = start_rqbit(
        ["--listen-port", str(rport), "download", "--overwrite", "-o", src, tor],
        name + "-rqbit-seed.log",
    )
    try:
        # Give rqbit time to check the files and start listening.
        time.sleep(4)
        if p.poll() is not None:
            return False, [f"rqbit exited early: {p.returncode}"]
        ses, _ = lt_session()
        ti = lt.torrent_info(tor)
        if magnet_kind is None:
            atp = lt.add_torrent_params()
            atp.ti = ti
        else:
            ih = ti.info_hashes()
            if magnet_kind == "btmh":
                uri = f"magnet:?xt=urn:btmh:1220{ih.v2}&dn={name}"
            else:
                uri = f"magnet:?xt=urn:btih:{ih.v1}&dn={name}"
            atp = lt.parse_magnet_uri(uri)
        atp.save_path = out
        h = ses.add_torrent(atp)
        h.connect_peer(("127.0.0.1", rport))
        log = []
        ok = wait_lt(ses, h, log, lambda s: s.is_seeding, 60)
        st = h.status()
        info = [f"lt state={st.state} progress={st.progress:.3f} peers={st.num_peers}"]
        if not ok:
            return False, info + log[-15:]
        bad = compare(os.path.join(out, name), files)
        fails = [m for m in log if "hash_failed" in m or "HashFailed" in m]
        return not bad and not fails, bad + fails
    finally:
        p.kill()
        p.wait()


def scenario_only_some_files(name, flags):
    """libtorrent seeds, rqbit downloads only dir/b.bin and z.bin (`--filename-re`).

    The selected files must match byte for byte. The others must not exist at all: their
    bytes in the shared boundary pieces go to the libtorrent-style part file
    `.<info hash>.parts` instead."""
    src = os.path.join(WORK, name, "src")
    out = os.path.join(WORK, name, "rqbit-out")
    _, files = make_data(src, name)
    tor = make_torrent(src, name, flags)
    ses, port = lt_session()
    atp = lt.add_torrent_params()
    atp.ti = lt.torrent_info(tor)
    atp.save_path = src
    h = ses.add_torrent(atp)
    log = []
    if not wait_lt(ses, h, log, lambda s: s.is_seeding, 30):
        return False, ["libtorrent did not start seeding"] + log[-10:]
    p = start_rqbit(
        ["download", "-e", "-o", out, "-r", r"(b|z)\.bin$", "--initial-peers", f"127.0.0.1:{port}", tor],
        name + "-rqbit-download.log",
    )
    try:
        rc = p.wait(timeout=90)
    except subprocess.TimeoutExpired:
        p.kill()
        rc = "timeout"
    drain(ses, log)
    if rc != 0:
        return False, [f"rqbit exit: {rc}"] + log[-10:]
    base = find_rqbit_payload(out, name)
    wanted = {rel: data for rel, data in files.items() if rel in ("dir/b.bin", "z.bin")}
    bad = compare(base, wanted)
    for rel in ("a.bin", "dir/c.bin"):
        if os.path.exists(os.path.join(base, rel)):
            bad.append(f"unselected file was created: {rel}")
    parts = [f for f in os.listdir(base) if f.endswith(".parts")]
    if not parts:
        bad.append("no .parts file for the boundary pieces")
    return not bad, bad


SCENARIOS = {
    "only-some-files-lt-to-rqbit": lambda: scenario_only_some_files("ofa", lt.create_torrent.v1_only),
    "v2-lt-to-rqbit": lambda: scenario_lt_seeds_rqbit_downloads(
        "v2a", lt.create_torrent.v2_only
    ),
    "v2-lt-to-rqbit-magnet": lambda: scenario_lt_seeds_rqbit_downloads(
        "v2d", lt.create_torrent.v2_only, magnet_kind="btmh"
    ),
    "v2-rqbit-to-lt": lambda: scenario_rqbit_seeds_lt_downloads(
        "v2b", lt.create_torrent.v2_only
    ),
    "v2-rqbit-to-lt-magnet": lambda: scenario_rqbit_seeds_lt_downloads(
        "v2c", lt.create_torrent.v2_only, magnet_kind="btmh"
    ),
    "hybrid-lt-to-rqbit": lambda: scenario_lt_seeds_rqbit_downloads("hya", 0),
    "hybrid-rqbit-to-lt": lambda: scenario_rqbit_seeds_lt_downloads("hyb", 0),
    "hybrid-rqbit-to-lt-magnet-v1": lambda: scenario_rqbit_seeds_lt_downloads(
        "hyc", 0, magnet_kind="btih"
    ),
}


def main():
    shutil.rmtree(WORK, ignore_errors=True)
    os.makedirs(WORK)
    print("libtorrent", lt.__version__)
    results = {}
    for key, fn in SCENARIOS.items():
        if ONLY and key not in ONLY:
            continue
        t = time.time()
        try:
            ok, details = fn()
        except Exception as e:  # noqa: BLE001
            ok, details = False, [repr(e)]
        results[key] = ok
        print(f"{'PASS' if ok else 'FAIL'} {key} ({time.time() - t:.1f}s)")
        for d in details:
            print("    ", d)
    sys.exit(0 if all(results.values()) else 1)


main()
