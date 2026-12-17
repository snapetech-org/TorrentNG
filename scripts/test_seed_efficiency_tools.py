#!/usr/bin/env python3
"""Offline regression tests for build attribution and paired qualification."""
import copy
import gzip
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))

import compare_seed_affinity as affinity
import compare_seed_memory as memory
import native_seed_pgo as pgo
import seed_efficiency_tools as tools


def experiment(control, candidate, *, clean=True):
    runs = []
    for label, values in (("control", control), ("candidate", candidate)):
        for index, value in enumerate(values):
            runs.append({"name": label, "round": index + 1, "binary_sha256": label,
                         "transfer": {"verified": True, "bytes": 1024**3},
                         "payload_cpu_seconds_user_system": value,
                         "active_peak_pss_bytes": value * 1024,
                         "active_peak_anonymous_bytes": value * 512})
    return {"status": "complete", "runs": runs,
            "build_manifests": {name: {"dirty": not clean, "binary_sha256": name}
                                for name in ("control", "candidate")}}


class QualificationTests(unittest.TestCase):
    def test_tree_identity_survives_commit_metadata_changes_but_source_edits_do_not(self):
        with tempfile.TemporaryDirectory() as directory:
            repo = Path(directory)
            def git(*args):
                return tools.command("git", "-c", "user.name=Manifest Test", "-c",
                                     "user.email=manifest@example.invalid", *args, cwd=repo)
            git("init", "-q")
            (repo / "Cargo.toml").write_text("original source")
            git("add", "Cargo.toml")
            git("commit", "-qm", "local metadata")
            original = tools.source_provenance(repo)
            git("commit", "--amend", "-qm", "published metadata")
            published = tools.source_provenance(repo)
            self.assertNotEqual(original["source_commit"], published["source_commit"])
            self.assertEqual(original["source_tree"], published["source_tree"])
            self.assertEqual(original["source_digest"], published["source_digest"])
            self.assertFalse(published["dirty"])
            (repo / "Cargo.toml").write_text("changed source")
            dirty = tools.source_provenance(repo)
            self.assertEqual(dirty["source_tree"], published["source_tree"])
            self.assertNotEqual(dirty["source_digest"], published["source_digest"])
            self.assertTrue(dirty["dirty"])

    def test_dependency_source_edits_make_the_entire_manifest_dirty(self):
        source = {"dirty": False, "source_commit": "app", "source_tree": "app-tree"}
        dependency = {"dirty": True, "source_commit": "lib", "source_tree": "lib-tree"}
        with patch.object(tools, "source_provenance", side_effect=[source, dependency]), \
                patch.object(tools, "sha256", return_value="hash"), \
                patch.object(tools, "command", return_value="compiler"):
            result = tools.manifest("/binary", "/app", kind="rtorrent",
                                    dependency_repos={"libtorrent": "/libtorrent"})
        self.assertTrue(result["dirty"])
        self.assertEqual(result["dependency_sources"]["libtorrent"], dependency)

    def test_runtime_shared_library_must_still_match_the_manifest(self):
        with tempfile.TemporaryDirectory() as directory:
            binary, library = Path(directory) / "app", Path(directory) / "lib.so"
            binary.write_bytes(b"app")
            library.write_bytes(b"library")
            data = {"format": "torrentng-build-manifest-v1", "kind": "rtorrent",
                    "source_digest": "source", "binary_sha256": tools.sha256(binary),
                    "shared_libraries_sha256": {str(library): tools.sha256(library)}}
            tools.verify_manifest(data, binary)
            library.write_bytes(b"changed")
            with self.assertRaisesRegex(ValueError, "shared library differs"):
                tools.verify_manifest(data, binary)
            library.unlink()
            with self.assertRaisesRegex(ValueError, "shared library differs"):
                tools.verify_manifest(data, binary)

    def test_training_can_use_an_older_clean_checkout_without_copying_tools(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "older checkout"
            source.mkdir()
            output = root / "training"
            corpus = root / "corpus.json"
            corpus.write_text(json.dumps({"training": [{"mib": 16, "mib_per_second": 4,
                "peers": 1, "window": 16, "pattern": "sequential"}]}))
            profdata = root / "lib/rustlib/test-host/bin/llvm-profdata"
            profdata.parent.mkdir(parents=True)
            profdata.touch()

            def fake_run(argv, **kwargs):
                if argv[0] == "cargo":
                    self.assertEqual(kwargs["cwd"], source)
                    self.assertTrue(kwargs["env"]["RUSTFLAGS"].endswith(" -Copt-level=3"))
                    binary = output / "instrumented/release/torrentngd"
                    binary.parent.mkdir(parents=True)
                    binary.write_bytes(b"instrumented daemon")
                elif argv[0] == profdata:
                    Path(argv[3]).write_bytes(b"profile")
                else:
                    self.assertEqual(argv[1], pgo.PROBE)
                    (output / "raw/daemon-test.profraw").write_bytes(b"raw")

            argv = ["native_seed_pgo.py", "train", "--repo", str(source),
                    "--output", str(output), "--corpus", str(corpus), "--opt-level", "3"]
            with patch.object(sys, "argv", argv), patch.dict(os.environ, {}, clear=True), \
                    patch.object(pgo, "run", side_effect=fake_run), \
                    patch.object(pgo, "source_digest", return_value="source") as digest, \
                    patch.object(pgo, "manifest", return_value={}) as manifest, \
                    patch.object(pgo, "command", side_effect=[str(root), "host: test-host"]), \
                    patch("builtins.print"):
                pgo.main()
                self.assertTrue(all(call.args == (source,) for call in digest.call_args_list))
                self.assertEqual(manifest.call_args.args[1], source)
                self.assertEqual(manifest.call_args.kwargs["optimization_level"], "3")
            self.assertEqual(list(source.iterdir()), [], "the source checkout stays untouched")
            self.assertTrue((output / "seed.profdata.manifest.json").is_file())

    def test_validate_cli_passes_the_selected_source_checkout(self):
        source = Path("/source/baseline")
        argv = ["native_seed_pgo.py", "validate", "--repo", str(source), "--profile", "seed.profdata"]
        with patch.object(sys, "argv", argv), patch.object(pgo, "validate_profile") as validate:
            pgo.main()
            validate.assert_called_once_with(Path("seed.profdata"), source, "default", "s")

    def test_optimization_flags_and_legacy_profile_identity(self):
        self.assertEqual(pgo.optimization_flags("s"), "")
        self.assertEqual(pgo.optimization_flags("3"), " -Copt-level=3")
        for invalid in ("2", "z", 3, None, "3 -Ctarget-cpu=native"):
            with self.assertRaises(ValueError): pgo.optimization_flags(invalid)
        with tempfile.TemporaryDirectory() as directory:
            profile = Path(directory) / "seed.profdata"
            profile.write_bytes(b"profile")
            sidecar = Path(str(profile) + ".manifest.json")
            data = {"source_digest": "source", "rustc": "compiler", "profile_sha256": tools.sha256(profile)}
            sidecar.write_text(json.dumps(data))
            with patch.object(pgo, "source_digest", return_value="source"), patch.object(pgo, "command", return_value="compiler"):
                pgo.validate_profile(profile)
                with self.assertRaisesRegex(ValueError, "optimization_level"):
                    pgo.validate_profile(profile, optimization_level="3")
                data["optimization_level"] = "3"
                sidecar.write_text(json.dumps(data))
                pgo.validate_profile(profile, optimization_level="3")
                with self.assertRaisesRegex(ValueError, "optimization_level"):
                    pgo.validate_profile(profile)

    def test_explicit_opt_level_does_not_allow_inherited_training_overrides(self):
        for overrides in ({"CARGO_PROFILE_RELEASE_OPT_LEVEL": "3"}, {"RUSTFLAGS": "-Copt-level=3"}, {"CARGO_ENCODED_RUSTFLAGS": ""}):
            with self.subTest(overrides=overrides), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                corpus = root / "corpus.json"
                corpus.write_text('{"training": []}')
                argv = ["native_seed_pgo.py", "train", "--output", str(root / "output"), "--corpus", str(corpus), "--opt-level", "3"]
                with patch.object(sys, "argv", argv), patch.dict(os.environ, overrides, clear=True), patch.object(pgo, "source_digest", return_value="source"), patch.object(pgo, "run") as run:
                    with self.assertRaises(SystemExit): pgo.main()
                    run.assert_not_called()

    def test_mapped_training_exercises_activation_and_buffered_fallback(self):
        workloads = [{"mib": 16, "peers": 1, "environment": {"TNG_SEED_DRIVER": "1"}}]
        self.assertEqual(pgo.training_workloads({"training": workloads}, "default"), workloads)
        variants = pgo.training_workloads({"training": workloads}, "seed-mmap")
        self.assertEqual([w["environment"]["TNG_SEED_MMAP"] for w in variants], ["0", "1"])
        self.assertTrue(all(w["environment"]["TNG_SEED_DRIVER"] == "1" for w in variants))
        self.assertEqual(pgo.feature_identity("seed-mmap,full-compat,default,seed-mmap"),
                         "full-compat,seed-mmap")
        for bad in ("", "seed-mmap --release", "x/y", ",seed-mmap"):
            with self.assertRaises(ValueError): pgo.feature_identity(bad)

    def test_paired_ratios_not_ratio_of_unrelated_medians(self):
        result = tools.paired_analysis(experiment([1, 100, 101], [2, 50, 202]),
                                       "control", "candidate", minimum_rounds=3)
        metric = result["metrics"]["cpu_seconds_per_gib"]
        self.assertEqual(metric["paired_ratios"], [2, .5, 2])
        self.assertEqual(metric["paired_median"], 2)
        self.assertEqual(result["resource_gate"], "inconclusive_or_regression")

    def test_joint_gate_requires_both_resources_and_clean_provenance(self):
        report = experiment([10] * 10, [9] * 10)
        self.assertEqual(tools.paired_analysis(report, "control", "candidate")["resource_gate"], "pass")
        report["runs"][-1]["active_peak_pss_bytes"] *= 2
        # Repeat the memory regression in all candidate rounds.
        for run in report["runs"][10:]: run["active_peak_pss_bytes"] = 11 * 1024
        self.assertNotEqual(tools.paired_analysis(report, "control", "candidate")["resource_gate"], "pass")
        report = experiment([10] * 10, [9] * 10, clean=False)
        self.assertFalse(tools.paired_analysis(report, "control", "candidate")["clean_provenance"])

    def test_incomplete_mismatched_instrumented_and_rebuilt_runs_fail_closed(self):
        original = experiment([10] * 10, [9] * 10)
        with self.assertRaises(ValueError): tools.paired_analysis(original, "control", "control")
        mutations = [lambda r: r.update(status="running"),
                     lambda r: r["runs"].pop(),
                     lambda r: r["runs"][0].update(diagnostic_run=True),
                     lambda r: r["runs"][0].update(binary_sha256="different"),
                     lambda r: r["runs"][0]["transfer"].update(verified=False),
                     lambda r: r["runs"][0]["transfer"].update(bytes=123),
                     lambda r: r["runs"].append(copy.deepcopy(r["runs"][0]))]
        for mutation in mutations:
            with self.subTest(mutation=mutation):
                report = copy.deepcopy(original)
                mutation(report)
                with self.assertRaises(ValueError): tools.paired_analysis(report, "control", "candidate")

    def test_concurrent_cpu_normalization_uses_transferred_bytes(self):
        report = experiment([10] * 10, [9] * 10)
        for run in report["runs"]: run["transfer"]["bytes"] *= 3
        result = tools.paired_analysis(report, "control", "candidate")
        self.assertAlmostEqual(result["metrics"]["cpu_seconds_per_gib"]["paired_median"], .9)

    def test_every_position_is_balanced_in_each_full_block(self):
        orders = tools.balanced_orders(5, 15, 42)
        self.assertEqual(orders, tools.balanced_orders(5, 15, 42))
        for start in range(0, 15, 5):
            for position in range(5):
                self.assertEqual(sorted(order[position] for order in orders[start:start + 5]), list(range(5)))
        with self.assertRaises(ValueError): tools.balanced_orders(0, 1, 0)

    def test_binary_and_profile_hash_mismatches_are_rejected(self):
        with tempfile.TemporaryDirectory() as directory:
            binary = Path(directory) / "binary"
            binary.write_bytes(b"a")
            data = {"format": "torrentng-build-manifest-v1", "binary_sha256": tools.sha256(binary),
                    "source_digest": "source", "cargo_lock_sha256": "lock"}
            tools.verify_manifest(data, binary)
            binary.write_bytes(b"b")
            with self.assertRaises(ValueError): tools.verify_manifest(data, binary)
            profile = Path(directory) / "seed.profdata"
            profile.write_bytes(b"profile")
            metadata = {"source_digest": "source", "rustc": "compiler", "profile_sha256": tools.sha256(profile)}
            Path(str(profile) + ".manifest.json").write_text(json.dumps(metadata))
            with patch.object(pgo, "source_digest", return_value="source"), patch.object(pgo, "command", return_value="compiler"):
                pgo.validate_profile(profile)
                with self.assertRaisesRegex(ValueError, "features"):
                    pgo.validate_profile(profile, features="seed-mmap")
                compressed = Path(str(profile) + ".gz")
                with gzip.open(compressed, "wb") as stream: stream.write(profile.read_bytes())
                Path(str(compressed) + ".manifest.json").write_text(json.dumps(metadata))
                pgo.validate_profile(compressed)
                profile.write_bytes(b"changed")
                with self.assertRaises(ValueError): pgo.validate_profile(profile)
            with patch.object(pgo, "source_digest", return_value="different"):
                with self.assertRaises(ValueError): pgo.validate_profile(profile)


class AffinityTests(unittest.TestCase):
    def test_each_cpu_and_order_is_balanced_within_placements(self):
        pool = "1,3,4,11"
        trials = list(affinity.schedule(pool, 99))
        self.assertEqual(len(trials), 8)
        self.assertEqual([mask for _, name, mask, _, _ in trials if name == "single"], pool.split(","))
        positions = {}
        for offset in range(0, len(trials), 2):
            group = trials[offset:offset+2]
            self.assertEqual({trial[3] for trial in group}, {99 + offset // 2})
            self.assertEqual({trial[1] for trial in group}, {"single", "pool"})
            for i, (_, name, mask, seed, order) in enumerate(group):
                if name == "pool":
                    self.assertEqual(mask, pool)
                for j, label in enumerate(order):
                    positions.setdefault((name, label), []).append(2 * i + j)
        self.assertEqual(len(positions), 4)
        for sequence in positions.values():
            self.assertEqual(sorted(sequence), list(range(4)))

    def test_rejects_partial_or_repeated_cpu_pools_and_seed_overflow(self):
        for mask in ("1,2,3", "1,1,2,3", "0,1,2,3,4", "0,1,2,02", "0-3"):
            with self.assertRaises(ValueError):
                list(affinity.schedule(mask, 0))
        for bad in (-1, 2**64-3):
            with self.assertRaises(ValueError):
                list(affinity.schedule("1,2,3,4", bad))

    def test_affinity_must_match_actual_process_sampler_and_launch_order(self):
        rows = [dict(client=label, round=1, position=idx, case=14, client_cpus="3",
                     pages_before={"resident": 2, "total": 2},
                     cpu_steal={"ticks_by_cpu": {"3": 0}})
                for idx, label in enumerate(affinity.LABELS, 1)]
        digests = dict.fromkeys(affinity.LABELS, "digest")
        with patch.object(affinity, "check_row"), patch.object(affinity, "report"):
            affinity.check_pair(rows, 14, affinity.LABELS, "3", 42, digests)
            for change in (dict(client_cpus="2"), dict(position=1), dict(round=2),
                           dict(cpu_steal={"ticks_by_cpu": {"3": 0, "4": 0}}),
                           dict(pages_before={"resident": 1, "total": 2})):
                with self.assertRaises(ValueError):
                    affinity.check_pair([rows[0], dict(rows[1], **change)], 14, affinity.LABELS, "3", 42, digests)


class MemoryComparisonTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        root = Path(self.tmp.name)
        self.build = root / "orig"
        self.trained = root / "trained"
        self.rt = root / "rtorrent"
        self.rt.write_bytes(b"rtorrent")
        for owner, folder in enumerate((self.build, self.trained)):
            folder.mkdir()
            (folder / "ordinary").write_bytes(b"same")
            (folder / "torrentngd").write_bytes(folder.name.encode())
            (folder / "function-order.txt").write_text(folder.name)
            order = tools.sha256(folder / "function-order.txt")
            program = tools.sha256(folder / "torrentngd")
            ordinary = tools.sha256(folder / "ordinary")
            training = [{"peers": 1}, {"peers": 2, "upload_limit": 4096}]
            if owner:
                training[1]["environment"] = {"TNG_UPLOAD_PEER_OWNER": "1"}
            (folder / "manifest.json").write_text(json.dumps(dict(
                format="torrentng-compact-seed-v1", link="ordered-relr", workspace_digest="src",
                ordinary_sha256=ordinary, sha256=program, rustc="same", train_peer_owner=bool(owner))))
            (folder / "comparison.json").write_text(json.dumps({
                "format": "torrentng-layout-comparison-v1", "ordinary_sha256": ordinary,
                "ordered-relr_sha256": program, "required_planner_sha256": "planner",
                "planner_order_sha256": order, "selected_sha256": order}))
            (folder / "function-order.txt.manifest.json").write_text(json.dumps(dict(
                format="torrentng-exact-layout-v1", input_binary_sha256="planner",
                order_sha256=order, partitions=[{"symbols_sha256": "a"}], training=training)))

    def test_isolates_cache_and_scheduler_on_the_exact_same_file(self):
        self.assertEqual(set(memory.inputs(self.build, self.trained, self.rt, "layout")),
                         {"build", "trained", "rt"})
        self.assertEqual(set(memory.inputs(self.build, None, None, "cache")), {"build"})
        self.assertEqual(memory.treatments("cache", "warm"), {"selective": "build", "lean": "build"})
        self.assertEqual(memory.treatments("confirmation", "capped"),
                         dict(selective="trained", lean="trained", small="trained", rt="rt"))
        self.assertEqual(memory.treatments("confirmation", "warm"),
                         dict(selective="trained", lean="trained", original="build", rt="rt"))
        with self.assertRaises(ValueError):
            memory.inputs(self.build, None, self.rt, "cache")

    def test_rejects_wrong_training_flag_and_unmatched_workload(self):
        path = self.trained / "function-order.txt.manifest.json"
        original = json.loads(path.read_text())
        for key, value in (("environment", {}), ("peers", 5), ("upload_limit", 0)):
            profile = copy.deepcopy(original)
            profile["training"][1][key] = value
            path.write_text(json.dumps(profile))
            with self.assertRaises(ValueError):
                memory.inputs(self.build, self.trained, self.rt, "layout")

    def test_rejects_source_and_order_drift(self):
        path = self.trained / "manifest.json"
        original = json.loads(path.read_text())
        path.write_text(json.dumps(dict(original, workspace_digest="changed")))
        with self.assertRaisesRegex(ValueError, "matched code"):
            memory.inputs(self.build, self.trained, self.rt, "confirmation")
        path.write_text(json.dumps(original))
        (self.trained / "function-order.txt").write_text("modified")
        with self.assertRaisesRegex(ValueError, "provenance"):
            memory.inputs(self.build, self.trained, self.rt, "layout")

    def test_ready_trials_separate_runtime_effects_from_build_drift(self):
        import shutil
        arms = memory.treatments("ready-screen", "short")
        self.assertEqual(arms, dict(control="build", write="build", turn="build", rt="rt"))
        self.assertEqual(set(memory.inputs(self.trained, None, self.rt, "ready-screen")), {"build", "rt"})
        previous = self.trained.parent / "reference"
        shutil.copytree(self.trained, previous)
        for mode in ("ready-write", "ready-turn", "ready-reclaim", "ready-image", "ready-pulse"):
            self.assertEqual(list(memory.treatments(mode, "capped")),
                             ["control", mode.removeprefix("ready-"), "reference", "rt"])
            with self.assertRaises(ValueError):
                memory.inputs(self.trained, None, self.rt, mode)
            with self.assertRaises(ValueError):
                memory.inputs(self.trained, None, self.rt, mode, previous)
        (previous / "torrentngd").write_bytes(b"older")
        meta = previous / "manifest.json"
        data = json.loads(meta.read_text())
        data["sha256"] = tools.sha256(previous / "torrentngd")
        meta.write_text(json.dumps(data))
        record = previous / "comparison.json"
        record.write_text(json.dumps({**json.loads(record.read_text()), "ordered-relr_sha256": data["sha256"]}))
        self.assertEqual(set(memory.inputs(self.trained, None, self.rt, "ready-write", previous)),
                         {"build", "reference", "rt"})
        for field in ("rustc", "train_peer_owner"):
            meta.write_text(json.dumps({**data, field: "different"}))
            with self.assertRaises(ValueError):
                memory.inputs(self.trained, None, self.rt, "ready-turn", previous)
        with self.assertRaises(ValueError):
            memory.inputs(self.build, None, self.rt, "ready-screen")

    def test_progress_uses_the_archived_collect_recipe(self):
        mode = "ready-progress"
        self.assertEqual(list(memory.treatments(mode, "capped")), ["progress", "pulse", "collect", "rt"])
        self.assertEqual(memory.READY[mode] + 17, 1725017)
        with self.assertRaises(ValueError):
            memory.inputs(self.trained, None, self.rt, mode, ordinary=True)
        with self.assertRaises(ValueError):
            memory.progress_origin(self.trained)
        archive = memory.PULSE_ARCHIVE
        build = json.loads((archive / "build.json").read_text())
        path = self.trained / "manifest.json"
        path.write_text(json.dumps(build))
        corpus = json.loads((archive.parents[1] / "benchmarks/seed-rate-corpus.json").read_text())
        training = corpus["training"]
        for item in training:
            if item["peers"] > 1 and item.get("upload_limit", 0):
                item.setdefault("environment", {})["TNG_UPLOAD_PEER_OWNER"] = "1"
        profile = self.trained / "function-order.txt.manifest.json"
        profile.write_text(json.dumps(dict(partitions=[{}] * 4, training=training)))
        self.assertEqual(memory.progress_origin(self.trained), "archived")
        path.write_text(json.dumps(dict(build, sha256="different")))
        self.assertEqual(memory.progress_origin(self.trained), "rebuilt")
        for field in ("workspace_digest", "rustc"):
            path.write_text(json.dumps({**build, field: "changed"}))
            with self.assertRaises(ValueError):
                memory.progress_origin(self.trained)
        row = dict(client="progress", case=17, round=1, position=1, bytes=268435456,
                   request_seed=1725017, fixture_sha256="2f128a75e151a7abd5edddf61004140e9b8211839ea9e3879c71bb691d1284a9")
        env = json.loads((archive / "profiles.json").read_text())["runtime"]["collect"]
        row["runtime_overrides"] = dict(env, TNG_STORAGE_BACKEND="pread", TNG_UPLOAD_PROGRESS="window")
        memory.check_progress_replay([row])
        for patch_row in (dict(position=4), dict(request_seed=1), dict(fixture_sha256="wrong"),
                          dict(runtime_overrides=env)):
            with self.assertRaises(ValueError):
                memory.check_progress_replay([{**row, **patch_row}])

    def test_socket_refill_requires_uninterrupted_threshold_on_the_same_executable(self):
        self.assertEqual(memory.treatments("ready-collect", "capped"),
                         {"control": "build", "pulse": "build", "collect": "build", "rt": "rt"})
        files = memory.inputs(self.trained, None, self.rt, "ready-collect")
        self.assertEqual(set(files), {"build", "rt"})
        with self.assertRaises(ValueError):
            memory.inputs(self.trained, None, self.rt, "ready-collect", self.build)
        env = dict(memory.seed_profile(8)[1], GLIBC_TUNABLES="glibc.malloc.tcache_count=1",
                   TNG_UPLOAD_TURN_WAKE="pulse")
        del env["TNG_UPLOAD_REFILL_WAIT"]
        row = dict(client="collect", scatter=8, rcvlowat=8, binary_sha256="hash", verified=True, seed=42, request_seed=42,
                   round=1, kind="torrentngd", runtime_overrides=env, turn_pulse=True, ramp_slow=False,
                   overlap_refill=False, refill_wait=False, peer_owner=False, tcache_count=1,
                   diagnostic=False, native_api=False, peer_cache_mib=None)
        memory.check_row(row, "hash", 42)
        for change in (dict(overlap_refill=True), dict(refill_wait=True), dict(turn_pulse=False),
                       dict(runtime_overrides=dict(env, TNG_UPLOAD_REFILL_WAIT="overlap"))):
            with self.assertRaises(ValueError):
                memory.check_row({**row, **change}, "hash", 42)

        progress = dict(row, client="progress", window_progress=True,
                        storage={"peer_read_nowait_hits_total": 100},
                        runtime_overrides=dict(env, TNG_UPLOAD_PROGRESS="window", TNG_STORAGE_BACKEND="pread"))
        memory.check_row(progress, "hash", 42, progress_trial=True)
        for change in (dict(client="collect"), dict(storage={}), dict(window_progress=False),
                       dict(runtime_overrides=env), dict(scatter=16)):
            with self.assertRaises(ValueError):
                memory.check_row({**progress, **change}, "hash", 42, progress_trial=True)
        self.assertEqual(memory.treatments("ready-gather", "capped"),
                         dict(collect="build", gather="build", previous="reference", rt="rt"))
        memory.check_row(dict(row, client="previous"), "hash", 42)
        self.assertEqual(memory.treatments("ready-split", "capped"),
                         dict(collect="build", split="build", previous="reference", rt="rt"))
        split = dict(row, client="split", scatter=16, rcvlowat=8,
                     runtime_overrides=dict(env, TNG_STORAGE_SCATTER_READS="16"))
        memory.check_row(split, "hash", 42)
        self.assertEqual(memory.treatments("ready-pair", "capped"),
                         dict(split="build", pair="build", previous="reference", rt="rt"))
        pair = dict(split, client="pair", pair_frames=True,
                    runtime_overrides=dict(split["runtime_overrides"], TNG_STORAGE_SCATTER_FRAMES="pair"))
        memory.check_row(pair, "hash", 42)
        self.assertEqual(memory.treatments("ready-bounded", "capped"),
                         dict(collect="build", pair="build", bounded="build", rt="rt"))
        bounded = dict(pair, client="bounded", single_wide=True,
                       runtime_overrides=dict(pair["runtime_overrides"], TNG_UPLOAD_WIDE_GRANTS="1"))
        memory.check_row(bounded, "hash", 42)
        for change in (dict(single_wide=False), dict(pair_frames=False), dict(client="pair"),
                       dict(runtime_overrides=pair["runtime_overrides"])):
            with self.assertRaises(ValueError):
                memory.check_row({**bounded, **change}, "hash", 42)
        self.assertEqual(memory.treatments("ready-widths", "capped"),
                         dict(collect="build", split="build", pair="build", rt="rt"))
        self.assertEqual(set(memory.inputs(self.trained, None, self.rt, "ready-widths")), {"build", "rt"})
        with self.assertRaises(ValueError):
            memory.inputs(self.trained, None, self.rt, "ready-widths", self.build)
        for label in ("collect", "previous"):
            for patch in (dict(scatter=16), dict(rcvlowat=16)):
                with self.assertRaises(ValueError):
                    memory.check_row(dict(row, client=label, **patch), "hash", 42)
        for change in (dict(pair_frames=False), dict(scatter=8), dict(rcvlowat=16),
                       dict(runtime_overrides=split["runtime_overrides"]), dict(client="split")):
            with self.assertRaises(ValueError):
                memory.check_row({**pair, **change}, "hash", 42)
        for change in (dict(rcvlowat=16), dict(scatter=8), dict(runtime_overrides=env), dict(gather_refill=True)):
            with self.assertRaises(ValueError):
                memory.check_row({**split, **change}, "hash", 42)
        arms = memory.treatments("ready-cycle-grid", "capped")
        self.assertEqual(list(arms), ["collect", "cycle", "credit", "combined_credit"])
        self.assertEqual(set(memory.inputs(self.trained, None, None, "ready-cycle-grid")), {"build"})
        self.assertEqual(set(memory.inputs(self.trained, None, self.rt, "ready-timing")), {"build", "rt"})
        for label in arms:
            cycle, credit = label in ("cycle", "combined_credit"), label in ("credit", "combined_credit")
            overrides = dict(env, TNG_UPLOAD_TURN_WAKE="cycle" if cycle else "pulse")
            if credit:
                overrides["TNG_UPLOAD_REFILL_WAIT"] = "credit"
            trial = dict(row, client=label, turn_pulse=not cycle, turn_cycle=cycle,
                         credit_refill=credit, runtime_overrides=overrides)
            memory.check_row(trial, "hash", 42)
            for change in (dict(turn_cycle=not cycle), dict(credit_refill=not credit),
                           dict(runtime_overrides=dict(overrides, TNG_UPLOAD_TURN_WAKE="next")),
                           dict(overlap_refill=True), dict(scatter=16)):
                with self.assertRaises(ValueError):
                    memory.check_row({**trial, **change}, "hash", 42)
        timing = "ready-pair-timing"
        self.assertEqual(list(memory.treatments(timing, "capped")),
                         ["pair", "pair_credit", "pair_combined", "rt"])
        self.assertEqual(set(memory.inputs(self.trained, None, self.rt, timing)), {"build", "rt"})
        with self.assertRaises(ValueError):
            memory.inputs(self.trained, None, None, timing)
        with self.assertRaises(ValueError):
            memory.check_row(pair, "hash", 42, paired_pread=True)
        forced = dict(pair["runtime_overrides"], TNG_STORAGE_BACKEND="pread")
        memory.check_row(dict(pair, runtime_overrides=forced), "hash", 42, paired_pread=True)
        mode = "ready-pair-grid"
        binary = Path(sys.executable).resolve()
        self.assertEqual(memory.inputs(binary, None, None, mode, ordinary=True),
                         {"build": (binary, tools.sha256(binary))})
        for invalid, rt in (("ready-cycle-grid", None), (mode, self.rt)):
            with self.assertRaises(ValueError):
                memory.inputs(binary, None, rt, invalid, ordinary=True)
        self.assertEqual(set(memory.inputs(self.trained, None, None, mode)), {"build"})
        self.assertEqual(list(memory.treatments(mode, "capped")),
                         ["pair", "pair_cycle", "pair_credit", "pair_combined"])
        for label, cycle, credit in (("pair_cycle", True, False), ("pair_credit", False, True),
                                     ("pair_combined", True, True)):
            overrides = dict(pair["runtime_overrides"], TNG_UPLOAD_TURN_WAKE="cycle" if cycle else "pulse")
            if credit:
                overrides["TNG_UPLOAD_REFILL_WAIT"] = "credit"
            trial = dict(pair, client=label, turn_pulse=not cycle, turn_cycle=cycle,
                         credit_refill=credit, runtime_overrides=overrides)
            memory.check_row(trial, "hash", 42)
            for change in (dict(scatter=8), dict(rcvlowat=16), dict(pair_frames=False),
                           dict(turn_cycle=not cycle), dict(credit_refill=not credit),
                           dict(runtime_overrides=pair["runtime_overrides"])):
                with self.assertRaises(ValueError):
                    memory.check_row({**trial, **change}, "hash", 42)
        gather = dict(row, client="gather", gather_refill=True,
                      runtime_overrides=dict(env, TNG_UPLOAD_REFILL_WAIT="gather"))
        memory.check_row(gather, "hash", 42)
        for change in (dict(runtime_overrides=env), dict(gather_refill=False), dict(overlap_refill=True),
                       dict(client="collect"), dict(client="previous"), dict(turn_pulse=False)):
            with self.assertRaises(ValueError):
                memory.check_row({**gather, **change}, "hash", 42)

    def test_refill_grid_keeps_one_executable_and_identifies_each_factor(self):
        arms = memory.treatments("refill-grid", "capped")
        self.assertEqual(list(arms), ["control", "pulse", "ramp", "both"])
        self.assertEqual(set(arms.values()), {"build"})
        self.assertEqual(set(memory.inputs(self.trained, None, None, "refill-grid")), {"build"})
        with self.assertRaises(ValueError):
            memory.inputs(self.trained, None, self.rt, "refill-grid")
        for label in arms:
            pulse, ramp = label in ("pulse", "both"), label in ("ramp", "both")
            env = dict(memory.seed_profile(8)[1], GLIBC_TUNABLES="glibc.malloc.tcache_count=1")
            if pulse:
                env["TNG_UPLOAD_TURN_WAKE"] = "pulse"
            if ramp:
                env["TNG_STORAGE_PEER_READ_NOWAIT"] = "hybrid-ramp"
            row = dict(client=label, binary_sha256="hash", verified=True, seed=42, request_seed=42,
                       round=1, kind="torrentngd", runtime_overrides=env, turn_pulse=pulse, ramp_slow=ramp,
                       peer_owner=False, tcache_count=1, diagnostic=False, native_api=False, peer_cache_mib=None)
            memory.check_row(row, "hash", 42)
            for mutation in (dict(turn_pulse=not pulse), dict(ramp_slow=not ramp),
                             dict(runtime_overrides=dict(env, TNG_STORAGE_PEER_READ_NOWAIT="hybrid"))):
                with self.assertRaises(ValueError):
                    memory.check_row({**row, **mutation}, "hash", 42)

    def test_ready_trials_reject_undeclared_settings(self):
        env = dict(memory.seed_profile(8)[1], GLIBC_TUNABLES="glibc.malloc.tcache_count=1")
        for client in ("control", "write", "turn", "reference", "pulse"):
            mode = client if client in ("write", "turn") else None
            overrides = dict(env, TNG_UPLOAD_READY=mode) if mode else env
            if client == "pulse":
                overrides = dict(env, TNG_UPLOAD_TURN_WAKE="pulse")
            row = dict(client=client, binary_sha256="hash", verified=True, seed=42, request_seed=43,
                       round=2, kind="torrentngd", runtime_overrides=overrides, ready_path=mode, turn_pulse=client == "pulse",
                       peer_owner=False, tcache_count=1, diagnostic=False, native_api=False, peer_cache_mib=None)
            memory.check_row(row, "hash", 42)
            with self.assertRaises(ValueError):
                memory.check_row(dict(row, turn_pulse=client != "pulse"), "hash", 42)
            with self.assertRaises(ValueError):
                memory.check_row(dict(row, ready_path="other"), "hash", 42)
            with self.assertRaises(ValueError):
                memory.check_row(dict(row, runtime_overrides=dict(overrides, TNG_UPLOAD_READY="other")), "hash", 42)

    def test_reclaim_is_independent_and_declared(self):
        env = dict(memory.seed_profile(8)[1], GLIBC_TUNABLES="glibc.malloc.tcache_count=1")
        current = dict(env, TNG_DAEMON_TEXT_RECLAIM="seed")
        row = dict(client="reclaim", binary_sha256="hash", verified=True, seed=42, request_seed=43,
                   round=2, kind="torrentngd", runtime_overrides=current, ready_path=None,
                   peer_owner=False, seed_reclaim=True, tcache_count=1, diagnostic=False,
                   native_api=False, peer_cache_mib=None)
        memory.check_row(row, "hash", 42)
        for invalid in (dict(client="control"), dict(seed_reclaim=False), dict(runtime_overrides=env),
                        dict(runtime_overrides=dict(current, TNG_UPLOAD_READY="turn"))):
            with self.assertRaises(ValueError):
                memory.check_row(dict(row, **invalid), "hash", 42)

    def test_combined_changes_only_turns_after_image_reclaim(self):
        self.assertEqual(memory.treatments("ready-combined", "capped"),
                         dict(image="build", combined="build", reference="reference", rt="rt"))
        env = dict(memory.seed_profile(8)[1], GLIBC_TUNABLES="glibc.malloc.tcache_count=1",
                   TNG_DAEMON_TEXT_RECLAIM="image")
        row = dict(client="image", binary_sha256="hash", verified=True, seed=42, request_seed=43,
                   round=2, kind="torrentngd", runtime_overrides=env, ready_path=None, peer_owner=False,
                   image_reclaim=True, seed_reclaim=False, tcache_count=1, diagnostic=False,
                   native_api=False, peer_cache_mib=None)
        memory.check_row(row, "hash", 42)
        for invalid in (dict(client="combined"), dict(image_reclaim=False), dict(seed_reclaim=True)):
            with self.assertRaises(ValueError):
                memory.check_row(dict(row, **invalid), "hash", 42)
        memory.check_row(dict(row, client="combined", ready_path="turn",
                              runtime_overrides=dict(env, TNG_UPLOAD_READY="turn")), "hash", 42)

    def test_ready_memory_reports_absolute_regression_even_when_rtorrent_grows(self):
        def row(label, kib):
            return dict(client=label, peak_kib=dict(Pss=kib, Anonymous=3000, Pss_File=kib-3000, Rss=kib+500))
        rows = [row("reclaim", 10240), row("reference", 10000), row("rt", 12000)]
        metrics = {"peak_pss_mib": {"candidate_over": {"rt": {"median_ratio": 10240 / 12000},
                                                       "reference": {"median_ratio": 1.024}}}}
        observed = memory.baseline_memory(rows, metrics, ["reclaim", "reference", "rt"],
                                          memory.PEAK_TARGETS["warm"], 1.02, candidate="reclaim")
        self.assertEqual(observed["exceeded"], ["median reclaim peak PSS"])
        self.assertEqual(observed["paired_build_ratio"], 1.024)

    def test_rejects_hidden_ownership_or_allocator_changes(self):
        env = dict(memory.seed_profile(8)[1], GLIBC_TUNABLES="glibc.malloc.tcache_count=1")
        row = dict(client="lean", binary_sha256="hash", verified=True, seed=42, request_seed=43,
                   round=2, kind="torrentngd", runtime_overrides=env, peer_owner=False, tcache_count=1,
                   diagnostic=False, native_api=False, peer_cache_mib=None)
        memory.check_row(row, "hash", 42)
        for field, value in (("runtime_overrides", dict(env, TNG_UPLOAD_PEER_OWNER="1")),
                             ("peer_owner", True), ("tcache_count", 0), ("diagnostic", True),
                             ("verified", False), ("request_seed", 42), ("binary_sha256", "other")):
            with self.assertRaises(ValueError):
                memory.check_row(dict(row, **{field: value}), "hash", 42)


if __name__ == "__main__":
    unittest.main()
