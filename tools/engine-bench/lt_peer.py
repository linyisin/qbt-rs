# qbt-rs — engine-bench 的 libtorrent 端。和 src/peer.rs（rqbit 端）說同一套協定，改一邊要改另一邊。
# SPDX-License-Identifier: GPL-3.0-or-later
#
# 設定同 qBittorrent 的預設值（src/base/bittorrent/sessionimpl.cpp 的 loadLTSettings、
# configureNetworkInterfaces），只有網路探索關閉、只走本機。

import json
import sys
import time

import libtorrent as lt

MIB = 1 << 20
POLICY = {"disabled": 2, "enabled": 1, "required": 0}  # settings_pack::enc_policy


def session(cfg):
    policy = POLICY[cfg["encryption"]]
    utp = cfg["transport"] == "utp"
    return lt.session({
        "listen_interfaces": "127.0.0.1:0",
        "enable_dht": False, "enable_lsd": False, "enable_upnp": False, "enable_natpmp": False,
        "enable_incoming_utp": utp, "enable_outgoing_utp": utp,
        "enable_incoming_tcp": not utp, "enable_outgoing_tcp": not utp,
        # 所有 peer 都在 127.0.0.1（qBittorrent 預設關閉）。
        "allow_multiple_connections_per_ip": True,
        "in_enc_policy": policy, "out_enc_policy": policy, "allowed_enc_level": 2,
        "hashing_threads": 1, "aio_threads": 10, "file_pool_size": 100, "checking_mem_usage": 32 * 64,
        "max_queued_disk_bytes": 100 * MIB,
        "send_buffer_watermark": 4 * MIB, "send_buffer_low_watermark": 128 << 10, "send_buffer_watermark_factor": 100,
        "max_out_request_queue": 500, "max_allowed_in_request_queue": 2000,
        "connection_speed": 30, "unchoke_slots_limit": 20,
        "alert_mask": lt.alert.category_t.status_notification,
    })


def add(s, cfg, seed_mode):
    p = lt.add_torrent_params()
    p.ti = lt.torrent_info(cfg["torrent"])
    p.save_path = cfg["dir"]
    p.flags &= ~(lt.torrent_flags.auto_managed | lt.torrent_flags.paused)
    if seed_mode:
        p.flags |= lt.torrent_flags.seed_mode
    h = s.add_torrent(p)
    # session 的上限不管本機的 peer，torrent 的才管。
    h.set_upload_limit(cfg["upload_limit"])
    return h


def say(**event):
    print(json.dumps(event), flush=True)


def main():
    cfg = json.loads(sys.argv[1])
    if cfg["role"] == "seed":
        sessions = [session(cfg) for _ in range(cfg["sessions"])]
        handles = [add(s, cfg, True) for s in sessions]
        assert len(handles) == len(sessions)
        say(event="ready", ports=[s.listen_port() for s in sessions])
        for _ in sys.stdin:
            say(event="cpu", cpu=time.process_time())
        return
    s = session(cfg)
    say(event="ready", ports=[s.listen_port()])
    if not sys.stdin.readline():
        return
    start, cpu = time.monotonic(), time.process_time()
    h = add(s, cfg, False)
    for peer in cfg["peers"]:
        host, port = peer.rsplit(":", 1)
        h.connect_peer((host, int(port)))
    # 完成時會有 alert，馬上醒來；50 毫秒只是保險。
    while not h.status().is_seeding:
        s.wait_for_alert(50)
        s.pop_alerts()
    say(event="done", seconds=time.monotonic() - start, cpu=time.process_time() - cpu)
    sys.stdin.read()


main()
