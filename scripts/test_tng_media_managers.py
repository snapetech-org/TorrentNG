"""Offline import checks with disposable Sonarr/Radarr profiles and genuine downloads."""

import contextlib
import hashlib
import os
import secrets
import sqlite3
import subprocess
import tempfile
import threading
import time
import unittest
from http.server import HTTPServer
from pathlib import Path
from unittest.mock import patch

from practice_download import Session, Tracker, encode, port, wait_for


class Media:
    def __init__(self, app, root):
        import requests

        self.app = app
        self.root = root
        self.key = secrets.token_hex(16)
        self.port = port()
        self.data = root / "config"
        self.data.mkdir(parents=True)
        self.db = self.data / (app.lower() + ".db")
        self.binary = Path(os.environ[app.upper() + "_BIN"]).resolve(strict=True)
        (self.data / "config.xml").write_text(f"""<Config>
<BindAddress>127.0.0.1</BindAddress>
<Port>{self.port}</Port>
<ApiKey>{self.key}</ApiKey>
<AuthenticationMethod>Forms</AuthenticationMethod>
<AuthenticationRequired>Enabled</AuthenticationRequired>
<AnalyticsEnabled>False</AnalyticsEnabled>
<UpdateAutomatically>False</UpdateAutomatically>
<LaunchBrowser>False</LaunchBrowser>
<InstanceName>{self.app}</InstanceName>
<LogLevel>info</LogLevel>
</Config>""")
        self.session = requests.Session()
        self.session.trust_env = False
        self.session.headers["X-Api-Key"] = self.key

    def api(self, path, data=None, method=None):
        res = self.session.request(
            method or ("GET" if data is None else "POST"),
            f"http://127.0.0.1:{self.port}/api/v3/" + path,
            json=data,
            timeout=35,
            allow_redirects=False,
        )
        res.raise_for_status()
        return res.json() if res.content else None

    @contextlib.contextmanager
    def run(self):
        import requests

        env = {k: v for k, v in os.environ.items() if k in ("PATH", "LANG", "LC_ALL", "LD_LIBRARY_PATH")}
        env.update(
            HOME=str(self.root),
            TMPDIR=str(self.root),
            NO_PROXY="localhost,127.0.0.1",
            DOTNET_PROCESSOR_COUNT="2",
        )
        for k in ("HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"):
            env[k] = "http://127.0.0.1:1"
        with (self.root / "out.log").open("a") as f:
            p = subprocess.Popen(
                [str(self.binary), "-nobrowser", f"-data={self.data}"],
                stdin=subprocess.DEVNULL,
                stdout=f,
                stderr=subprocess.STDOUT,
                env=env,
                cwd=self.root,
            )
            try:
                for i in range(200):
                    if p.poll() is not None:
                        raise RuntimeError("Exited unexpectedly")
                    try:
                        self.version = self.api("system/status")["version"]
                        break
                    except requests.exceptions.ConnectionError:
                        time.sleep(0.2)
                else:
                    raise RuntimeError("timeout")
                yield
            finally:
                p.terminate()
                try:
                    p.wait(12)
                except subprocess.TimeoutExpired:
                    p.kill()
                    p.wait()

    def populate(self):
        path = self.root / "library" / "TorrentNG Practice (2025)"
        path.mkdir(parents=True)
        # Only local catalogue metadata, before the real app is restarted.
        with contextlib.closing(sqlite3.connect(self.db)) as db, db:
            if self.app == "Sonarr":
                db.execute(
                    """insert into Series(Id,TvdbId,TvRageId,Title,TitleSlug,CleanTitle,Status,Images,Path,Monitored,SeasonFolder,Runtime,SeriesType,UseSceneNumbering,Year,Seasons,QualityProfileId,Tags,TvMazeId,OriginalLanguage,Added,SortTitle)
                values(1,987654,0,'TorrentNG Practice','torrentng-practice','torrentngpractice',1,'[]',?,1,1,2,0,0,2025,'[{"seasonNumber":1,"monitored":true}]',1,'[]',0,1,datetime('now'),'torrentngpractice')""",
                    (str(path),),
                )
                db.execute("""insert into Episodes(Id,SeriesId,SeasonNumber,EpisodeNumber,Title,EpisodeFileId,Monitored,AirDateUtc,AirDate,Images,UnverifiedSceneNumbering,TvdbId,Runtime)
                values(1,1,1,1,'Practice',0,1,'2025-01-01 00:00:00','2025-01-01','[]',0,987654,2)""")
            else:
                db.execute("""insert into MovieMetadata(Id,TmdbId,Images,Genres,Title,SortTitle,CleanTitle,OriginalTitle,CleanOriginalTitle,OriginalLanguage,Status,Runtime,Year,Recommendations)
                values(1,987654,'[]','[]','TorrentNG Practice','torrentngpractice','torrentngpractice','TorrentNG Practice','torrentngpractice',1,3,2,2025,'[]')""")
                db.execute(
                    """insert into Movies(Id,Path,Monitored,QualityProfileId,Added,Tags,MovieFileId,MinimumAvailability,MovieMetadataId)
                values(1,?,1,1,datetime('now'),'[]',0,0,1)""",
                    (str(path),),
                )
        return path

    def command(self, name, **fields):
        job = self.api("command", dict(name=name, **fields))

        def done():
            result = self.api("command/" + str(job["id"]))
            if result["status"] == "failed":
                raise RuntimeError(result.get("message"))
            return result["status"] == "completed"

        wait_for(done, name)

    def connect(self, receiver, category):
        dl = next(
            d for d in self.api("downloadclient/schema") if d["implementation"].lower() == "qbittorrent"
        )
        values = {
            "host": "127.0.0.1",
            "port": receiver.api_port,
            "username": "torrentng",
            "password": receiver.token,
            "movieCategory": category,
            "tvCategory": category,
        }
        for f in dl["fields"]:
            if f["name"] in values:
                f["value"] = values[f["name"]]
        dl.update(
            name="TorrentNG", enable=True, removeCompletedDownloads=False, removeFailedDownloads=False
        )
        self.api("downloadclient/test", dl)
        self.api("downloadclient", dl)


class MediaIntegration(unittest.TestCase):
    def test_sonarr(self):
        self.exercise("Sonarr")

    def test_radarr(self):
        self.exercise("Radarr")

    def exercise(self, app):
        if not os.environ.get(app.upper() + "_BIN") or not os.environ.get("TORRENTNGD_BIN"):
            self.skipTest("Set " + app.upper() + "_BIN and TORRENTNGD_BIN")
        with (
            patch.dict(
                os.environ,
                {"NO_PROXY": "127.0.0.1", "no_proxy": "127.0.0.1", "QBITTORRENTAPI_API_KEY": ""},
            ),
            tempfile.TemporaryDirectory() as temp,
            HTTPServer(("127.0.0.1", 0), Tracker) as tracker,
        ):
            threading.Thread(target=tracker.serve_forever, daemon=True).start()
            try:
                self.rehearse(app, Path(temp), tracker)
            finally:
                tracker.shutdown()

    def rehearse(self, app, root, tracker):
        import qbittorrentapi

        manager = Media(app, root)
        with manager.run():
            print(app, manager.version)
        library = manager.populate()
        daemon = Path(os.environ["TORRENTNGD_BIN"]).resolve(strict=True)
        seed, receiver = Session(root / "seed"), Session(root / "receiver")
        tracker.peers = {seed.peer: [], receiver.peer: []}
        tv = app == "Sonarr"
        category = app.lower()
        target = receiver.data / "incoming"
        target.mkdir()
        name = "TorrentNG.Practice." + ("S01E01" if tv else "2025") + ".720p.WEB-DL.H264-TNG.mkv"
        subprocess.run(
            [
                "ffmpeg",
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=blue:s=1280x720:r=5",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440",
                "-t",
                "100",
                "-c:v",
                "libx264",
                "-threads",
                "2",
                "-preset",
                "ultrafast",
                "-c:a",
                "aac",
                str(seed.data / name),
            ],
            check=True,
            timeout=45,
        )
        payload = (seed.data / name).read_bytes()
        size = 65536
        info = {
            "name": name,
            "length": len(payload),
            "piece length": size,
            "private": 1,
            "pieces": b"".join(
                # nosemgrep: python.lang.security.insecure-hash-algorithms.insecure-hash-algorithm-sha1 -- BEP 3 requires SHA-1 for BitTorrent v1 piece hashes or info hashes; this is protocol interoperability, not a security digest.
                hashlib.sha1(payload[i : i + size], usedforsecurity=False).digest()
                for i in range(0, len(payload), size)
            ),
        }
        raw = encode({"announce": f"http://127.0.0.1:{tracker.server_port}/announce", "info": info})
        with seed.run(daemon), receiver.run(daemon), manager.run():
            key = seed.add(raw)
            uri = "/api/v1/torrents/" + key
            seed.call(uri + "/recheck", "POST")
            wait_for(lambda: seed.call(uri)["amount_left"] == 0, "seed recheck")
            seed.call(uri + "/start", "POST")
            wait_for(lambda: tracker.peers[seed.peer], "local tracker")
            client = qbittorrentapi.Client(
                host=f"http://127.0.0.1:{receiver.api_port}",
                username="test",
                password=receiver.token,
                FORCE_SCHEME_FROM_HOST=True,
                REQUESTS_ARGS={"timeout": 8, "allow_redirects": False},
            )
            client.auth_log_in()
            client.torrents_create_category(name=category, save_path=str(target))
            manager.connect(receiver, category)
            alias = root / "mapped"
            alias.symlink_to(target, target_is_directory=True)
            manager.api(
                "remotepathmapping",
                {"host": "127.0.0.1", "remotePath": str(target) + "/", "localPath": str(alias) + "/"},
            )
            from tng_ops import API
            from tng_targets import manager_check, manager_reader

            manager_get = manager_reader(f"http://127.0.0.1:{manager.port}", manager.key)
            torrent_api = API(f"http://127.0.0.1:{receiver.api_port}", receiver.token)
            diagnostic = manager_check(torrent_api, manager_get, "TorrentNG")
            self.assertEqual(diagnostic["status"], "ok", diagnostic)
            self.assertTrue(diagnostic["mapped"] and diagnostic["manager_sees_folder"])
            self.assertNotIn(str(root), str(diagnostic))
            self.assertNotIn(manager.key, str(diagnostic))
            self.assertNotIn(receiver.token, str(diagnostic))
            self.assertEqual(manager_check(torrent_api, manager_get, "Missing")["status"], "review")
            config = manager.api("config/naming")
            config["renameEpisodes" if tv else "renameMovies"] = True
            manager.api("config/naming/" + str(config["id"]), config, "PUT")
            client.torrents_add(
                torrent_files={"practice.torrent": raw},
                category=category,
                save_path=str(target),
                is_stopped=True,
            )
            manager.command("RefreshMonitoredDownloads")
            rows = manager.api("queue?includeUnknownSeriesItems=true&includeUnknownMovieItems=true")[
                "records"
            ]
            row = next(r for r in rows if r["downloadId"].lower() == key)
            self.assertEqual(row["status"], "paused")
            self.assertEqual(row["seriesId" if tv else "movieId"], 1)
            client.torrents_start(torrent_hashes=[key])
            wait_for(lambda: receiver.call(uri)["amount_left"] == 0, "transfer")
            manager.command("RefreshMonitoredDownloads")

            def imported():
                return manager.api("episodefile?seriesId=1" if tv else "moviefile?movieId=1")

            result = wait_for(imported, "library import", 15)
            dest = library / result[0]["relativePath"]
            self.assertEqual(dest.read_bytes(), payload)
            self.assertEqual((target / name).read_bytes(), payload)
            self.assertNotEqual(dest.name, name)
            history = manager.api("history")["records"]
            self.assertTrue(
                any(
                    r.get("downloadId", "").lower() == key
                    and r["eventType"] == "downloadFolderImported"
                    and r["data"]["droppedPath"] == str(alias / name)
                    for r in history
                )
            )
            client.torrents_delete(torrent_hashes=[key], delete_files=False)
            wait_for(lambda: not client.torrents_info(torrent_hashes=[key]), "removal")
            self.assertEqual(dest.read_bytes(), payload)
            self.assertEqual((target / name).read_bytes(), payload)
            client.auth_log_out()


if __name__ == "__main__":
    unittest.main()
