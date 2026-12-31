"""Collect live, read-only ownership hints. Never emits tracker URLs or names."""
import argparse
import json
import time
import re
import socket
import sys
from defusedxml import ElementTree
from urllib.request import build_opener, ProxyHandler, HTTPRedirectHandler

LIMIT = 128 * 1024 * 1024


class LocalOnly(HTTPRedirectHandler):
    def redirect_request(self, *args):
        raise ValueError("Refusing API redirect")


def exact(value, length):
    if not isinstance(value, str) or not re.fullmatch(r"[a-fA-F0-9]{%d}" % length, value):
        raise ValueError("Missing full identity")
    if int(value, 16) == 0:
        raise ValueError("Zero identity")
    return value.lower()


def qbit(port):
    api = build_opener(ProxyHandler({}), LocalOnly())
    base = f"http://127.0.0.1:{port}/api/v2/"

    def get(route):
        with api.open(base + route, timeout=45) as response:
            data = response.read(LIMIT + 1)
            if len(data) > LIMIT:
                raise ValueError("Oversized API response")
            return data

    version = get("app/webapiVersion").decode().strip()
    rows = json.loads(get("torrents/info"))
    result = {}
    for row in rows:
        key = exact(row["hash"], 40)
        if key in result:
            raise ValueError("Duplicate qBittorrent client ID")
        identities = [exact(row[name], size) for name, size in
                      (("infohash_v1", 40), ("infohash_v2", 64)) if row.get(name)]
        if not identities:
            raise ValueError("qBittorrent supplied no full identity")
        state = row["state"]
        result[key] = dict(hashes=identities, state=state, complete=row["amount_left"] == 0,
                           forced=row["force_start"], automatic=row["auto_tmm"],
                           active=state in {"uploading", "stalledUP", "forcedUP",
                                            "downloading", "stalledDL", "forcedDL"})
    return version, result


def rtorrent(path):
    fields = ("", "main", "d.hash=", "d.is_active=", "d.complete=", "d.state=")
    params = "".join(f"<param><value><string>{field}</string></value></param>" for field in fields)
    body = ("<methodCall><methodName>d.multicall2</methodName><params>" +
            params + "</params></methodCall>").encode()
    headers = b"CONTENT_LENGTH\0" + str(len(body)).encode() + b"\0SCGI\0" + (
        b"1\0REQUEST_METHOD\0POST\0REQUEST_URI\0/RPC2\0")
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(45)
        client.connect(path)
        client.sendall(str(len(headers)).encode() + b":" + headers + b"," + body)
        with client.makefile("rb") as stream:
            data = stream.read(LIMIT + 1)
    if len(data) > LIMIT:
        raise ValueError("Oversized RPC response")
    root = ElementTree.fromstring(data.split(b"\r\n\r\n", 1)[1], forbid_dtd=True)
    rows = root.find("./params/param/value/array/data")
    if rows is None:
        raise ValueError("Missing rTorrent inventory")
    result = {}
    for row in rows:
        fields = row.findall("./array/data/value")
        if len(fields) != 4 or any(len(field) != 1 for field in fields):
            raise ValueError("Unexpected rTorrent record")
        key = fields[0][0].text
        active, complete, state = (int(field[0].text) for field in fields[1:])
        key = exact(key, 40)
        if key in result or any(x not in (0, 1) for x in (state, active, complete)):
            raise ValueError("Unexpected rTorrent response")
        result[key] = dict(active=bool(active), complete=bool(complete), state=state)
    return result


def reconcile(report, qb, rt):
    aliases = {}
    for key, owner in qb.items():
        for alias in owner["hashes"]:
            if alias in aliases:
                raise ValueError("Ambiguous qBittorrent identity")
            aliases[alias] = key
    matched_qb, matched_rt = set(), set()
    for item in report["items"]:
        identities = {h for h in item["identity"].values() if h}
        qids = {aliases[h] for h in identities if h in aliases}
        rids = identities.intersection(rt)
        matched_qb.update(qids)
        matched_rt.update(rids)
        owners = [qb[k] for k in qids] + [rt[k] for k in rids]
        item["active"] = sum(o["active"] for o in owners)
        item["session_decision"] = item["decision"]
        if item["decision"] == "existing":
            continue
        if item["active"] > 1:
            item["decision"] = "multiple_active"
        elif (len(qids) != item["sources"].count("QBittorrent") or
              len(rids) != item["sources"].count("RTorrent") or
              any(set(qb[k]["hashes"]) != identities for k in qids)):
            item["decision"] = "unmatched"
        elif not all(o["complete"] for o in owners):
            item["decision"] = "incomplete"
    report["live"] = dict(qb=len(qb), rt=len(rt), at=int(time.time()),
                          unmatched_qb=len(qb.keys() - matched_qb),
                          unmatched_rt=len(rt.keys() - matched_rt))
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--qbit-port", type=int, required=True)
    parser.add_argument("--scgi-socket", required=True)
    parser.add_argument("--inventory", type=argparse.FileType("r"))
    args = parser.parse_args()
    version, qb = qbit(args.qbit_port)
    rt = rtorrent(args.scgi_socket)
    if args.inventory:
        json.dump(reconcile(json.load(args.inventory), qb, rt), sys.stdout)
    else:
        json.dump(dict(webapi=version, qb=qb, rt=rt), sys.stdout)


if __name__ == "__main__":
    main()
