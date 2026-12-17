import gzip
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import build_compact_seed as compact
import compare_compact_seed as compare
import native_seed_function_order as layout
import seed_layout_pair as pair
from seed_efficiency_tools import sha256


class FunctionOrderTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.binary, self.profile, self.bolt = [self.root / name for name in ("app", "seed.fdata", "bolt")]
        for path in (self.binary, self.profile, self.bolt):
            path.write_bytes(path.name.encode())
        self.bolt.chmod(0o755)
        self.build = {"format": "torrentng-build-manifest-v1", "kind": "torrentngd",
                      "source_digest": "source", "source_commit": "commit", "source_tree": "tree",
                      "dirty": False, "rustc": "compiler", "features": "default",
                      "cargo_lock_sha256": "lock", "profile_sha256": "pgo",
                      "binary": str(self.binary), "binary_sha256": sha256(self.binary)}
        self.training = {"format": "torrentng-bolt-experiment-v1",
                         "input_binary_sha256": sha256(self.binary),
                         "profile_sha256": sha256(self.profile), "pgo_profile_sha256": "pgo",
                         "tool_sha256": sha256(self.bolt), "training": [{"mib": 16, "peers": 1}]}
        self.build_path, self.training_path = self.root / "build.json", self.root / "training.json"
        self.order = self.root / "order.txt"
        self.sidecar = Path(str(self.order) + ".manifest.json")

    def generate(self):
        self.build_path.write_text(json.dumps(self.build))
        self.training_path.write_text(json.dumps(self.training))
        def planner(argv, **kwargs):
            output = next(arg.split("=", 1)[1] for arg in argv if arg.startswith("-generate-function-order="))
            Path(output).write_text("hot/1\nwarm\nhot/2\n")
        with patch.object(layout.subprocess, "run", side_effect=planner), \
                patch.object(layout, "command", side_effect=lambda *args:
                             "0000 t hot\n0010 T warm" if args[0] == "nm" else "BOLT version"):
            return layout.generate(self.binary, self.build_path, self.profile,
                                   self.training_path, self.order, self.bolt)

    def validate(self, build_manifest=None, symbols="0000 t hot\n0010 T warm", features="default", optimization_level="s"):
        with patch.object(layout, "validate_profile", return_value={
                "rustc": "compiler", "profile_sha256": "pgo"}), \
                patch.object(layout, "source_digest", return_value="source"), \
                patch.object(layout, "command", return_value=symbols):
            return layout.validate(self.order, self.root, self.root / "pgo.profdata", build_manifest, features, optimization_level)

    @unittest.skipUnless(sys.platform.startswith("linux"), "Linux layout tooling")
    def test_versioned_driver_finds_its_own_instrumentation_runtime(self):
        prefix = self.root / "llvm-19"
        target = prefix / "bin/llvm-bolt"
        alias = self.root / "bin/llvm-bolt-19"
        for path in (target, alias):
            path.parent.mkdir(parents=True)
        target.touch()
        alias.symlink_to(Path("../llvm-19/bin/llvm-bolt"))
        self.assertEqual(layout.instrumentation_driver(str(alias)), str(alias))
        library = prefix / "lib/libbolt_rt_instr.a"
        library.parent.mkdir()
        library.touch()
        self.assertEqual(layout.instrumentation_driver(str(alias)), str(target.resolve()))
        self.assertEqual(layout.instrumentation_driver(str(self.bolt)), str(self.bolt))
        (self.root / "lib").mkdir()
        (self.root / "lib/libbolt_rt_instr.a").touch()
        self.assertEqual(layout.instrumentation_driver(str(alias)), str(alias))

    def test_exploratory_pair_filters_only_exact_defined_text_symbols(self):
        self.generate()
        names, info = pair.select(self.order, "0001 T warm\n0002 D hot\n0005 t hot_extra")
        self.assertEqual(names, ["warm"])
        self.assertEqual((info["ranked"], info["matched"]), (2, 1))
        with self.assertRaisesRegex(ValueError, "No ranked"):
            pair.select(self.order, "0001 t unrelated")
        self.order.write_text("other\n")
        with self.assertRaisesRegex(ValueError, "training manifest"):
            pair.select(self.order, "0001 T other")

    def test_train_and_pack_keep_ordinary_and_experimental_links_separate(self):
        self.generate()
        out = self.root / "trained"
        args = ["a.o", "-o", str(self.root / "executable")]
        def link(argv, **kwargs):
            dest = Path(argv[argv.index("-o") + 1])
            bits = bytes([any("symbol-ordering-file" in flag for flag in argv),
                          "-Wl,-z,pack-relative-relocs" in argv, "-Wl,--emit-relocs" in argv])
            dest.write_bytes(bits)
        def train(planner, folder, bolt, merge, cpus, count, train_removal, train_recheck, train_peer_owner):
            self.assertTrue(train_peer_owner)
            self.assertTrue(train_removal)
            self.assertTrue(train_recheck)
            self.assertEqual(count, 2)
            self.assertEqual(planner.read_bytes(), bytes([0, 0, 1]))
            metadata = json.loads(self.sidecar.read_text())
            metadata.update(format="torrentng-exact-layout-v1", input_binary_sha256=sha256(planner))
            self.sidecar.write_text(json.dumps(metadata))
            return self.order
        def inspect(argv, **kwargs):
            return "0 t hot\n1 T warm" if argv[0] == "nm" else "(RELR) GLIBC_ABI_DT_RELR"
        with patch.object(pair.shutil, "which", return_value="cc"), \
                patch.object(pair.subprocess, "check_output", side_effect=inspect), \
                patch.object(pair.subprocess, "run", side_effect=link), \
                patch.object(layout, "train_exact", side_effect=train):
            pair.link_pair(args, None, out, train_parts=2, packed=True, train_removal=True, train_recheck=True,
                           train_peer_owner=True)
        for ordered, name in enumerate(["ordinary", "ordered"]):
            self.assertEqual((out / name).read_bytes(), bytes([ordered, 0, 0]))
            self.assertEqual((out / (name + "-relr")).read_bytes(), bytes([ordered, 1, 0]))
        self.assertEqual((self.root / "executable").read_bytes(), bytes([0, 0, 0]))
        for order, count in [(None, None), (self.order, 2)]:
            with self.assertRaisesRegex(ValueError, "exclusively"):
                pair.link_pair(args, order, out, train_parts=count)

    def test_packed_links_require_both_dynamic_table_and_loader_marker(self):
        for info in ["(RELR)", "GLIBC_ABI_DT_RELR", ""]:
            with patch.object(pair.subprocess, "check_output", return_value=info):
                with self.assertRaisesRegex(ValueError, "loader ABI"):
                    pair.verify_packed(self.binary)

    def test_partitions_keep_aliases_and_number_local_symbols(self):
        table = "0001 t local\n0001 T alias\n0002 t local\n0003 T another\n0004 R data"
        self.assertEqual(layout.symbol_partitions(table, 2),
                         [["local/1", "alias", "another"], ["local/2"]])
        for count in (-1, 0, 4, 17):
            with self.assertRaises(ValueError):
                layout.symbol_partitions(table, count)

    def test_standalone_layout_is_not_a_pgoprofile_order(self):
        self.generate()
        metadata = json.loads(self.sidecar.read_text())
        metadata["format"] = "torrentng-exact-layout-v1"
        self.sidecar.write_text(json.dumps(metadata))
        with self.assertRaisesRegex(ValueError, "manifest|function order|format"):
            layout.validate(self.order, self.root, self.profile)

    def test_exact_order_requires_a_matching_relocation_link(self):
        self.generate()
        info = json.loads(self.sidecar.read_text())
        info.update(format="torrentng-exact-layout-v1", input_binary_sha256=sha256(self.binary))
        self.sidecar.write_text(json.dumps(info))
        table = "0000 T warm\n0001 t hot"
        with self.assertRaisesRegex(ValueError, "all ranked"):
            pair.select(self.order, "0000 T warm")
        def link(argv, **kwargs):
            target = Path(argv[argv.index("-o") + 1])
            target.write_bytes(self.binary.read_bytes() if "-Wl,--emit-relocs" in argv else b"linked")
        args = ["a.o", "-fuse-ld=lld", "-o", str(self.root / "regular")]
        with patch.object(pair.shutil, "which", return_value="cc"), \
                patch.object(pair.subprocess, "check_output", return_value=table), \
                patch.object(pair.subprocess, "run", side_effect=link):
            pair.link_pair(args, self.order, self.root / "match")
            self.assertTrue((self.root / "match/ordered").exists())
            self.binary.write_bytes(b"other objects")
            with self.assertRaisesRegex(ValueError, "Different linker inputs"):
                pair.link_pair(args, self.order, self.root / "stale")
            self.assertFalse((self.root / "stale/ordered").exists())

    def test_exact_layout_merges_and_identifies_each_control_profile(self):
        def tool(argv, **kwargs):
            if "--no-threads" in argv:
                order = next(a.split("=", 1)[1] for a in argv if a.startswith("-generate-function-order="))
                Path(order).write_text("main\nsecond\n")
            else:
                self.assertEqual([Path(p).name for p in argv[1:]], ["recheck", "recheck"])
                kwargs["stdout"].write("merged")

        def control(run, binary, folder, cpus, profile, merge, action):
            combined = folder / action
            combined.write_text(profile.read_text() + action)
            return combined, {"parent_sha256": sha256(profile)}

        with patch.object(layout, "command", return_value="0001 T main\n0002 T second\n"), \
                patch.object(layout, "collect_profile", return_value=(self.binary, self.profile)), \
                patch.object(layout, "merge_control", side_effect=control) as extra, \
                patch.object(layout.subprocess, "run", side_effect=tool):
            order = layout.train_exact(self.binary, self.root / "new", str(self.bolt), str(self.bolt),
                                       "1-4", 2, train_removal=True, train_recheck=True)
        self.assertEqual(extra.call_count, 4)
        record = json.loads(Path(str(order) + ".manifest.json").read_text())
        for index, part in enumerate(record["partitions"]):
            self.assertEqual(part["detach"]["parent_sha256"], sha256(self.profile))
            folder = order.parent / f"part-{index}"
            self.assertEqual(part["recheck"]["parent_sha256"], sha256(folder / "detach"))
            self.assertEqual(part["profile_sha256"], sha256(folder / "recheck"))

    def test_recheck_training_requires_the_list_and_exact_reads_and_always_stops(self):
        import native_seed_cpu_ram_probe as seed
        import native_seed_recheck as checks
        import native_seed_sweep as sweep
        size = 32 * 2**20
        for delta in (-1, 0, 1):
            proc, log = Mock(returncode=0), Mock()
            item = dict(process=proc, log=log, api_port=123)
            with patch.object(seed, "make_fixture", return_value=(self.binary, None, b"key", "abc")), \
                    patch.object(seed, "start_client", return_value=item), \
                    patch.object(checks, "prime_native") as listing, patch.object(checks, "recheck") as check, \
                    patch.object(sweep, "storage_delta", return_value={"backend_bytes_read_total": size+delta}), \
                    patch.object(layout, "sha256", return_value="abc"):
                args = (self.binary, self.root, "1-4", "recheck")
                if delta:
                    with self.assertRaisesRegex(RuntimeError, "Backend reads"):
                        layout.train_control(*args)
                else:
                    proof = layout.train_control(*args)
                    self.assertTrue(proof["native_listing"])
                    self.assertEqual(proof["backend_bytes"], size)
                listing.assert_called_once_with(123, b"key")
                check.assert_called_once_with(item, b"key", size)
                proc.terminate.assert_called_once()
                log.close.assert_called_once()
        with self.assertRaisesRegex(ValueError, "Recheck profiling"):
            pair.link_pair([], self.order, self.root / "candidate", train_recheck=True)

    def test_removal_profile_requires_fresh_single_nonempty_sample(self):
        raw = self.root / "raw"
        raw.mkdir()
        (raw / "transfer.fdata").write_text("other")
        def train(files):
            def fake(*args):
                for index, text in enumerate(files):
                    (raw / f"extra.fdata.{index}").write_text(text)
                return {"mib": 32}
            return fake

        def merge(argv, stdout):
            self.assertEqual(argv[1], self.profile)
            self.assertEqual(argv[2].read_text(), "detach")
            stdout.write("combined")

        for n, files in enumerate(([], [""], ["a", "b"], ["detach"])):
            for path in raw.glob("extra*"):
                path.unlink()
            with patch.object(layout, "train_control", side_effect=train(files)):
                args = (merge, self.binary, self.root, None, self.profile, "merge", "detach")
                if n < 3:
                    with self.assertRaises(ValueError):
                        layout.merge_control(*args)
                else:
                    profile, meta = layout.merge_control(*args)
                    self.assertEqual(profile.read_text(), "combined")
                    self.assertEqual(meta["parent_sha256"], sha256(self.profile))
                    self.assertEqual(meta["removal_sha256"], sha256(raw / "extra.fdata.0"))
        self.assertEqual((raw / "transfer.fdata").read_text(), "other")

    def test_extra_training_rejects_an_existing_layout_before_linking(self):
        with self.assertRaisesRegex(ValueError, "requires training"):
            pair.link_pair([], self.order, self.root / "candidate", train_removal=True)

    def test_exact_order_requires_nonempty_profiles_for_every_workload(self):
        def run(argv, **kwargs):
            if "-instrument" in argv:
                (self.root / "raw/sample.fdata").write_text("one")
        with self.assertRaisesRegex(ValueError, "per training daemon"):
            layout.collect_profile(run, self.binary, self.root, [{"mib": 1, "mib_per_second": 1,
                "peers": 1, "window": 1, "pattern": "random"}] * 2, self.bolt, self.bolt, None)

    def test_exploratory_layout_relinks_same_objects_and_keeps_original(self):
        self.generate()
        output = self.root / "pair"
        normal = self.root / "bin"
        args = ["a.o", "b.o", "-fuse-ld=lld", "-o", str(normal)]
        calls = []

        def link(argv, **kwargs):
            Path(argv[argv.index("-o") + 1]).write_bytes(b"ordered" if calls else b"ordinary")
            calls.append(argv)

        with patch.object(pair.shutil, "which", return_value="cc"), \
                patch.object(pair.subprocess, "check_output", return_value="0000 T warm\n0001 t hot"), \
                patch.object(pair.subprocess, "run", side_effect=link):
            pair.link_pair(args, self.order, output)
            with self.assertRaises(FileExistsError):
                pair.link_pair(args, self.order, output)
            with self.assertRaisesRegex(ValueError, "layout options"):
                pair.link_pair([*args, "-Wl,--symbol-ordering-file=old"], self.order, output)
        self.assertEqual(calls[0], ["cc", *args])
        self.assertEqual(calls[1][:-2], calls[0][:-1])
        self.assertEqual(calls[1][-1], "-Wl,--symbol-ordering-file=" + str(output / "selected.txt"))
        self.assertEqual((output / "selected.txt").read_text(), "hot\nwarm\n")
        record = json.loads((output / "comparison.json").read_text())
        self.assertEqual(record["ordinary_sha256"], sha256(normal))
        self.assertEqual(record["ordinary_sha256"], sha256(output / "ordinary"))
        self.assertEqual(record["ordered_sha256"], sha256(output / "ordered"))
        self.assertNotEqual(record["ordinary_sha256"], record["ordered_sha256"])

    def test_feature_sets_are_canonical_and_remain_bound_to_the_build(self):
        self.build["features"] = "seed-mmap,default,full-compat,seed-mmap"
        data = self.generate()
        self.assertEqual(data["features"], "full-compat,seed-mmap")
        self.validate(self.build_path, features="seed-mmap,full-compat")
        with self.assertRaisesRegex(ValueError, "features"):
            self.validate(features="default")

    def test_optimization_level_binds_training_order_and_output_build(self):
        self.build["optimization_level"] = "3"
        with self.assertRaisesRegex(ValueError, "optimization_level"):
            self.generate()  # legacy training means s, never 3
        self.training["optimization_level"] = "3"
        result = self.generate()
        self.assertEqual(result["optimization_level"], "3")
        with self.assertRaisesRegex(ValueError, "optimization_level"):
            self.validate()
        self.validate(self.build_path, optimization_level="3")
        build = json.loads(self.build_path.read_text())
        del build["optimization_level"]
        self.build_path.write_text(json.dumps(build))
        with self.assertRaisesRegex(ValueError, "optimization_level"):
            self.validate(self.build_path, optimization_level="3")

    def test_legacy_order_is_only_size_optimized(self):
        result = self.generate()
        del result["optimization_level"]
        self.sidecar.write_text(json.dumps(result))
        self.validate()
        with self.assertRaisesRegex(ValueError, "optimization_level"):
            self.validate(optimization_level="3")

    def test_generation_preserves_rank_and_binds_training_inputs(self):
        data = self.generate()
        self.assertEqual(self.order.read_text(), "hot\nwarm\n")
        self.assertEqual(data["function_count"], 2)
        self.assertEqual(data["input_binary_sha256"], sha256(self.binary))
        self.assertEqual(data["bolt_profile_sha256"], sha256(self.profile))
        self.assertEqual(self.validate()["order_sha256"], sha256(self.order))

    def test_unknown_or_empty_symbol_order_is_rejected(self):
        for lines in (["missing/1"], [], [" "]):
            with self.subTest(lines=lines), self.assertRaises(ValueError):
                layout.normalize_order(lines, "0000 T known")

    def test_changed_training_artifacts_are_rejected(self):
        for key in ("input_binary_sha256", "profile_sha256", "pgo_profile_sha256", "tool_sha256"):
            with self.subTest(key=key):
                original = self.training[key]
                self.training[key] = "changed"
                with self.assertRaisesRegex(ValueError, key):
                    self.generate()
                self.training[key] = original
        self.assertFalse(self.order.exists())

    def test_dirty_or_changed_binary_cannot_generate_an_order(self):
        self.build["dirty"] = True
        with self.assertRaisesRegex(ValueError, "clean TorrentNG"):
            self.generate()
        self.build["dirty"] = False
        self.binary.write_bytes(b"replacement")
        with self.assertRaisesRegex(ValueError, "binary hash"):
            self.generate()

    def test_changed_source_compiler_profile_features_or_order_are_rejected(self):
        data = self.generate()
        for key in ("source_digest", "rustc", "pgo_profile_sha256", "features"):
            with self.subTest(key=key):
                self.sidecar.write_text(json.dumps({**data, key: "changed"}))
                with self.assertRaisesRegex(ValueError, key):
                    self.validate()
        self.sidecar.write_text(json.dumps(data))
        self.order.write_text("warm\nhot\n")
        with self.assertRaisesRegex(ValueError, "differs from its manifest"):
            self.validate()

    def test_output_manifest_records_only_a_matching_build(self):
        self.generate()
        self.validate(self.build_path)
        result = json.loads(self.build_path.read_text())
        self.assertEqual(result["function_order"]["order_sha256"], sha256(self.order))
        self.assertIn("--symbol-ordering-file=" + str(self.order), result["binary_link_args"][-1])
        self.build["profile_sha256"] = "different-profile"
        self.build_path.write_text(json.dumps(self.build))
        with self.assertRaisesRegex(ValueError, "output build differs"):
            self.validate(self.build_path)

    def test_existing_order_outputs_are_not_overwritten(self):
        self.generate()
        before = self.order.read_bytes()
        with self.assertRaisesRegex(ValueError, "new paths"):
            self.generate()
        self.assertEqual(self.order.read_bytes(), before)

    def test_output_must_still_contain_the_ordered_function_names(self):
        self.generate()
        with self.assertRaisesRegex(ValueError, "ordered symbol is absent"):
            self.validate(self.build_path, symbols="0000 T unrelated")
        self.assertNotIn("function_order", json.loads(self.build_path.read_text()))

    def test_training_keeps_build_outputs_out_of_daemon_profiles(self):
        source_profile = self.root / "pgo.profdata.gz"
        source_profile.write_bytes(gzip.compress(b"pgo-data"))
        unpacked = self.root / "pgo.profdata"
        unpacked.write_bytes(b"pgo-data")
        target, output = self.root / "target", self.root / "training"
        merge_tool = self.root / "merge"
        merge_tool.write_bytes(b"merge-tool")
        merge_tool.chmod(0o755)
        corpus = self.root / "corpus.json"
        workloads = [{"mib": 16, "mib_per_second": 4, "peers": 1, "window": window,
                      "pattern": "sequential"} for window in (8, 16)]
        corpus.write_text(json.dumps({"training": workloads}))
        calls = []
        def run(argv, **kwargs):
            argv = list(map(str, argv))
            calls.append(argv)
            if argv[0] == "cargo":
                self.assertEqual(kwargs["env"]["RUSTFLAGS"], "-Cprofile-use=" + str(
                    target / ("torrentng-seed-" + sha256(unpacked) + ".profdata")) + " -Copt-level=3")
                binary = target / "release/torrentngd"
                binary.parent.mkdir(parents=True)
                binary.write_bytes(b"built")
                # This must not enter the daemon instrumentation profile merge.
                (target / "build-script.fdata").write_text("unrelated")
            elif "-instrument" in argv:
                Path(argv[argv.index("-o") + 1]).write_bytes(b"instrumented")
            elif argv[0] == sys.executable:
                index = sum(call[0] == sys.executable for call in calls)
                (output / f"raw/profile.fdata.{index}").write_text("daemon")
            elif argv[0] == str(merge_tool):
                self.assertEqual(len(argv), 3)
                self.assertTrue(all(Path(path).parent == output / "raw" for path in argv[1:]))
                kwargs["stdout"].write("merged profile")
            else:
                raw = next(arg.split("=", 1)[1] for arg in argv if arg.startswith("-generate-function-order="))
                Path(raw).write_text("hot/1\n")
        def build_manifest(binary, repo, profile, features="default", optimization_level="s"):
            return {**self.build, "binary": str(binary), "binary_sha256": sha256(binary),
                    "features": features, "optimization_level": optimization_level,
                    "profile_sha256": sha256(profile)}
        with patch.dict(os.environ, {}, clear=True), \
                patch.object(layout, "validate_profile", return_value={"profile_sha256": sha256(unpacked)}), \
                patch.object(layout, "source_provenance", return_value={"dirty": False, "source_digest": "source"}), \
                patch.object(layout, "source_digest", return_value="source"), \
                patch.object(layout, "manifest", side_effect=build_manifest), \
                patch.object(layout.subprocess, "run", side_effect=run), \
                patch.object(layout, "command", side_effect=lambda *args:
                             "0000 t hot" if args[0] == "nm" else "BOLT version"):
            order = layout.train(source_profile, self.root, output, target, corpus,
                                 self.bolt, merge_tool, "0-1", optimization_level="3")
        self.assertEqual(order.read_text(), "hot\n")
        probes = [call for call in calls if call[0] == sys.executable]
        self.assertEqual(len(probes), len(workloads))
        self.assertTrue(all(call[-2:] == ["--client-cpus", "0-1"] for call in probes))
        sidecar = json.loads(Path(str(order) + ".manifest.json").read_text())
        self.assertEqual(sidecar["pgo_profile_sha256"], sha256(unpacked))
        self.assertEqual(sidecar["training_corpus"], workloads)
        self.assertEqual(sidecar["optimization_level"], "3")

    def test_explicit_opt_level_rejects_inherited_layout_overrides(self):
        for overrides in ({"CARGO_PROFILE_RELEASE_OPT_LEVEL": "3"}, {"RUSTFLAGS": "-Copt-level=3"}, {"CARGO_ENCODED_RUSTFLAGS": ""}):
            with self.subTest(overrides=overrides), patch.dict(os.environ, overrides, clear=True), patch.object(layout, "validate_profile", return_value={}), patch.object(layout, "source_provenance", return_value={"dirty": False}), patch.object(layout.subprocess, "run") as run:
                with self.assertRaisesRegex(ValueError, "overrides"):
                    layout.train(self.profile, self.root, self.root / "unused", None, self.root / "corpus", self.bolt, self.bolt, optimization_level="3")
                run.assert_not_called()

    def test_build_script_keeps_default_path_and_resolves_order_before_chdir(self):
        # Exercise the real shell control flow with compiler/tool stubs. Real
        # ELF/profile identity checks are covered above and by the recorded run.
        bindir = self.root / "bin"
        bindir.mkdir()
        stub = "#!" + sys.executable + "\n" + '''import json,os,sys
from pathlib import Path
name=Path(sys.argv[0]).name
with open(os.environ['CALL_LOG'],'a') as f: f.write(json.dumps({'name':name,'args':sys.argv[1:],'rustflags':os.environ.get('RUSTFLAGS')})+'\\n')
if name=='cargo':
 p=Path(sys.argv[sys.argv.index('--target-dir')+1])/'release/torrentngd'
 p.parent.mkdir(parents=True,exist_ok=True);p.write_bytes(b'compiled')
'''
        for name in ("cargo", "rustc", "python3"):
            path = bindir / name
            path.write_text(stub)
            path.chmod(0o755)
        (self.root / "source repo").mkdir()
        (self.root / "orders").mkdir()
        (self.root / "orders/seed order.txt").write_text("hot\n")
        (self.root / "orders/seed order.txt.manifest.json").write_text("{}")
        profile = self.root / "pgo.profdata"
        profile.write_bytes(b"profile")
        log = self.root / "calls.jsonl"
        environment = {k: v for k, v in os.environ.items()
                       if not k.startswith("CARGO_PROFILE_") and k not in {
                           "RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "RUSTC", "RUSTC_WRAPPER",
                           "RUSTC_WORKSPACE_WRAPPER", "CARGO_BUILD_RUSTC", "CARGO_BUILD_RUSTFLAGS"}}
        environment.update(PATH=str(bindir) + os.pathsep + os.environ["PATH"], CALL_LOG=str(log))
        script = Path(__file__).resolve().parent / "build_native_pgo_release.sh"
        for optional in ([], ["orders/seed order.txt"], ["", "seed-mmap"],
                         ["orders/seed order.txt", "seed-mmap"], ["", "seed-mmap", "3"],
                         ["orders/seed order.txt", "seed-mmap", "3"]):
            log.write_text("")
            subprocess.run(["bash", str(script), "pgo.profdata", "target", "source repo", *optional],
                           cwd=self.root, env=environment, check=True, capture_output=True, text=True)
            calls = [json.loads(line) for line in log.read_text().splitlines()]
            cargo = next(call["args"] for call in calls if call["name"] == "cargo")
            has_order = bool(optional and optional[0])
            self.assertEqual(cargo[1], "rustc" if has_order else "build")
            if len(optional) >= 2:
                self.assertEqual(cargo[cargo.index("--features") + 1], "seed-mmap")
                for call in calls:
                    if call["name"] == "python3":
                        args = call["args"]
                        self.assertEqual(args[args.index("--features") + 1], "seed-mmap")
            else:
                self.assertNotIn("--features", cargo)
            level = optional[2] if len(optional) == 3 else "s"
            flags = next(call["rustflags"] for call in calls if call["name"] == "cargo")
            self.assertEqual("-Copt-level=3" in flags, level == "3")
            for call in calls:
                if call["name"] == "python3":
                    self.assertEqual(call["args"][call["args"].index("--opt-level") + 1], level)
            if has_order:
                absolute = str(self.root / "orders/seed order.txt")
                staged = str(self.root / "target" / ("torrentng-seed-order-" +
                             sha256(self.root / "orders/seed order.txt") + ".txt"))
                self.assertIn("-Clink-arg=-Wl,--symbol-ordering-file=" + staged, cargo)
                validations = [call["args"] for call in calls if call["name"] == "python3"
                               and "native_seed_function_order.py" in call["args"][0]]
                self.assertEqual(len(validations), 2)
                self.assertEqual([args[args.index("--order") + 1] for args in validations],
                                 [absolute, staged])
        old_flags = next(call["rustflags"] for call in calls if call["name"] == "cargo")
        old_order = next(arg for arg in cargo if "--symbol-ordering-file=" in arg)
        profile.write_bytes(b"retrained profile at the same input path")
        (self.root / "orders/seed order.txt").write_text("warm\nhot\n")
        log.write_text("")
        subprocess.run(["bash", str(script), "pgo.profdata", "target", "source repo",
                        "orders/seed order.txt", "seed-mmap", "3"],
                       cwd=self.root, env=environment, check=True, capture_output=True, text=True)
        calls = [json.loads(line) for line in log.read_text().splitlines()]
        compiled = next(call for call in calls if call["name"] == "cargo")
        self.assertNotEqual(old_flags, compiled["rustflags"])
        self.assertNotIn(old_order, compiled["args"])
        self.assertIn(sha256(profile), compiled["rustflags"])
        log.write_text("")
        result = subprocess.run(["bash", str(script), "pgo.profdata", "target", "source repo"],
                                cwd=self.root, env={**environment, "CARGO_ENCODED_RUSTFLAGS": ""},
                                capture_output=True, text=True)
        self.assertEqual(result.returncode, 2)
        self.assertIn("unset RUSTFLAGS and CARGO_ENCODED_RUSTFLAGS", result.stderr)
        self.assertEqual(log.read_text(), "")
        for extra, override, message in [
            (["", "default", "2"], {}, "OPT_LEVEL must be s or 3"),
            (["", "default", "3"], {"CARGO_PROFILE_RELEASE_OPT_LEVEL": "3"}, "unset CARGO_PROFILE"),
            (["", "default", "3"], {"RUSTFLAGS": "-Copt-level=3"}, "unset RUSTFLAGS"),
        ]:
            result = subprocess.run(["bash", str(script), "pgo.profdata", "target", "source repo", *extra], cwd=self.root, env={**environment, **override}, capture_output=True, text=True)
            self.assertEqual(result.returncode, 2)
            self.assertIn(message, result.stderr)
            self.assertEqual(log.read_text(), "")


class CompactSeedTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.pair = self.root / "links"
        self.training = self.pair / "training"
        self.training.mkdir(parents=True)
        order = self.training / "function-order.txt"
        order.write_bytes(b"one\ntwo\n")
        (self.pair / "selected.txt").write_bytes(order.read_bytes())
        for name in ["ordered", "ordered-relr", "ordinary", "planner"]:
            (self.pair / name).write_bytes(name.encode())
        profile = dict(format="torrentng-exact-layout-v1", partitions=[{}, {}], function_count=2,
                       order_sha256=sha256(order), input_binary_sha256=sha256(self.pair / "planner"))
        (self.training / "function-order.txt.manifest.json").write_text(json.dumps(profile))
        record = dict(format="torrentng-layout-comparison-v1", matched=2, ranked=2,
                      planner_order_sha256=sha256(order), selected_sha256=sha256(order),
                      required_planner_sha256=sha256(self.pair / "planner"))
        for name in ["ordinary", "ordered", "ordered-relr"]:
            record[name + "_sha256"] = sha256(self.pair / name)
        (self.pair / "comparison.json").write_text(json.dumps(record))

    def test_choose_only_the_requested_link_and_verify_the_extra_abi(self):
        with patch.object(compact, "verify_packed") as packed:
            self.assertEqual(compact.check_links(self.pair, False)[0], "ordered")
            packed.assert_not_called()
            self.assertEqual(compact.check_links(self.pair, True)[0], "ordered-relr")
            packed.assert_called_once_with(self.pair / "ordered-relr")
        for name in ["ordinary", "ordered", "ordered-relr", "planner", "selected.txt",
                     "training/function-order.txt"]:
            path = self.pair / name
            old = path.read_bytes()
            path.write_bytes(b"changed")
            with self.assertRaises(ValueError, msg=name):
                compact.check_links(self.pair, name == "ordered-relr")
            path.write_bytes(old)

    def test_compact_training_cannot_inherit_a_stale_selection(self):
        source = dict(TNG_LAYOUT_ORDER="old", TNG_LAYOUT_RELR="1", TNG_LAYOUT_CPUS="6",
                      TNG_LAYOUT_TRAIN_DETACH="1", PATH="keep")
        env = compact.training_env(source, self.pair, "bolt", "merge", None, False)
        self.assertEqual(env, dict(PATH="keep", TNG_LAYOUT_BOLT="bolt", TNG_LAYOUT_MERGE="merge",
                                   TNG_LAYOUT_PAIR=str(self.pair), TNG_LAYOUT_TRAIN_PARTS="2",
                                   TNG_LAYOUT_RELR="0"))
        self.assertEqual(source["TNG_LAYOUT_ORDER"], "old")

    def test_optional_recheck_requires_matching_fresh_profiles_in_every_partition(self):
        inherited = {"TNG_LAYOUT_TRAIN_RECHECK": "1"}
        ordinary = compact.training_env(inherited, self.pair, "bolt", "merge", None, False)
        self.assertNotIn("TNG_LAYOUT_TRAIN_RECHECK", ordinary)
        active = compact.training_env({}, self.pair, "bolt", "merge", None, False, train_recheck=True)
        self.assertEqual(active["TNG_LAYOUT_TRAIN_RECHECK"], "1")
        sidecar = self.training / "function-order.txt.manifest.json"
        profile = json.loads(sidecar.read_text())
        for i, entry in enumerate(profile["partitions"]):
            with self.assertRaisesRegex(ValueError, "Unexpected recheck"):
                compact.check_links(self.pair, False, train_recheck=True)
            folder = self.training / f"part-{i}"
            (folder / "raw").mkdir(parents=True)
            for path in ("seed.fdata", "with-recheck.fdata", "raw/profile.fdata.1"):
                (folder / path).write_text(path + str(i))
            entry.update(profile_sha256=sha256(folder / "with-recheck.fdata"),
                         recheck=dict(mib=32, native_listing=True, backend_bytes=32 * 2**20,
                                      parent_sha256=sha256(folder / "seed.fdata"),
                                      recheck_sha256=sha256(folder / "raw/profile.fdata.1")))
            sidecar.write_text(json.dumps(profile))
        compact.check_links(self.pair, False, train_recheck=True)
        with self.assertRaisesRegex(ValueError, "Unexpected recheck"):
            compact.check_links(self.pair, False)
        (self.training / "part-0/raw/profile.fdata.1").write_text("changed")
        with self.assertRaisesRegex(ValueError, "Incomplete recheck"):
            compact.check_links(self.pair, False, train_recheck=True)

    def test_owner_training_is_explicit_and_must_match_the_workloads(self):
        key = "TNG_LAYOUT_TRAIN_PEER_OWNER"
        self.assertNotIn(key, compact.training_env({key: "1"}, self.pair, "bolt", "merge", None, False))
        active = compact.training_env({}, self.pair, "bolt", "merge", None, False, train_peer_owner=True)
        self.assertEqual(active[key], "1")
        with self.assertRaisesRegex(ValueError, "peer owner training"):
            compact.check_links(self.pair, False, train_peer_owner=True)
        with self.assertRaisesRegex(ValueError, "current link"):
            pair.link_pair([], self.pair, self.pair, train_peer_owner=True)
        corpus = json.loads((compact.ROOT / "certification/benchmarks/seed-rate-corpus.json").read_text())
        recorded = layout.layout_workloads(corpus, True)
        for old, new in zip(corpus["training"], recorded):
            self.assertNotIn("TNG_UPLOAD_PEER_OWNER", old.get("environment", {}))
            if old["peers"] > 1 and old.get("upload_limit", 0):
                self.assertEqual(new["environment"]["TNG_UPLOAD_PEER_OWNER"], "1")
            else:
                self.assertEqual(new, old)
        sidecar = self.training / "function-order.txt.manifest.json"
        profile = json.loads(sidecar.read_text())
        profile["training"] = recorded
        sidecar.write_text(json.dumps(profile))
        compact.check_links(self.pair, False, train_peer_owner=True)
        with self.assertRaisesRegex(ValueError, "Unexpected peer owner"):
            compact.check_links(self.pair, False)

    def test_compact_training_requires_exact_partition_count(self):
        env = compact.training_env({"TNG_LAYOUT_TRAIN_PARTS": "2"}, self.pair,
                                   "bolt", "merge", None, False, 4)
        self.assertEqual(env["TNG_LAYOUT_TRAIN_PARTS"], "4")
        with self.assertRaisesRegex(ValueError, "inconsistent"):
            compact.check_links(self.pair, False, 4)
        for parts in (0, 17):
            with self.assertRaisesRegex(ValueError, "training partitions"):
                compact.build(self.root / "invalid", "bolt", "merge", parts=parts)
        self.assertFalse((self.root / "invalid").exists())

    def test_publish_only_matching_daemons_and_remove_training_files(self):
        versions = ["torrentngd 1", "torrentngd 2"]
        drivers = []

        def fake_compile(args, cwd, env, check):
            driver = Path(args[-1].split("=", 1)[1])
            self.assertEqual(driver.resolve(), compact.ROOT / "scripts/seed_layout_pair.py")
            self.assertNotIn(driver, drivers)
            drivers.append(driver)
            import shutil
            shutil.copytree(self.pair, env["TNG_LAYOUT_PAIR"])

        with patch.object(compact.platform, "machine", return_value="x86_64"), \
                patch.object(compact.sys, "platform", "linux"), \
                patch.object(compact.shutil, "which", return_value="tool"), \
                patch.object(compact, "command", return_value="tag"), \
                patch.object(compact, "source_digest", return_value="frozen"), \
                patch.object(compact.subprocess, "run", side_effect=fake_compile), \
                patch.object(compact, "daemon_version", side_effect=versions + versions[:1]*2):
            with self.assertRaisesRegex(ValueError, "versions differ"):
                compact.build(self.root / "failed", "bolt", "merge")
            self.assertEqual(list((self.root / "failed").iterdir()), [])
            exe = compact.build(self.root / "ok", "bolt", "merge")
            self.assertEqual(exe.read_bytes(), b"ordered")
            self.assertEqual((exe.parent / "ordinary").read_bytes(), b"ordinary")
            self.assertEqual(json.loads((exe.parent / "manifest.json").read_text())["sha256"], sha256(exe))
            with self.assertRaises(FileExistsError):
                compact.build(exe.parent, "bolt", "merge")
        self.assertEqual(len(drivers), 2)
        self.assertTrue(all(not driver.exists() for driver in drivers))


class LocalComparisonTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        for name in ("ordinary", "torrentngd"):
            executable = self.root / name
            executable.write_bytes(name.encode())
            executable.chmod(0o700)
        self.manifest = dict(format="torrentng-compact-seed-v1",
                             ordinary_sha256=sha256(self.root / "ordinary"),
                             sha256=sha256(self.root / "torrentngd"))
        (self.root / "manifest.json").write_text(json.dumps(self.manifest))

    def test_distinct_allowed_cpu_groups(self):
        self.assertEqual(compare.cpu_sets({8, 2}), ("2", "8"))
        self.assertEqual(compare.cpu_sets(range(9)), ("1,2,3,4", "5,6,7,8"))
        with self.assertRaises(ValueError):
            compare.cpu_sets([1])

    def test_manifest_pins_both_daemons(self):
        self.assertEqual(compare.check_build(self.root)[1], self.manifest)
        for name in ("ordinary", "torrentngd"):
            exe = self.root / name
            exe.write_bytes(b"changed")
            with self.assertRaises(ValueError):
                compare.check_build(self.root)
            exe.write_bytes(name.encode())

    def test_profile_execs_only_a_matching_packed_binary(self):
        import run_compact_seed as launcher
        with patch.dict(os.environ, {"TNG_CONFIG": "user settings", "MALLOC_ARENA_MAX": "8"}), \
                patch.object(os, "execve") as execute:
            with self.assertRaisesRegex(ValueError, "pack-relocations"):
                launcher.launch(self.root, [])
            self.manifest["link"] = "ordered-relr"
            (self.root / "manifest.json").write_text(json.dumps(self.manifest))
            launcher.launch(self.root, ["--config", "path with spaces"])
            execute.assert_called_once()
            exe, argv, env = execute.call_args.args
            self.assertEqual(exe, str(self.root.resolve() / "torrentngd"))
            self.assertEqual(argv, [exe, "--config", "path with spaces"])
            self.assertEqual(env["TNG_CONFIG"], "user settings")
            self.assertEqual(env["MALLOC_ARENA_MAX"], "1")
            self.assertEqual(env["TNG_DAEMON_TEXT_RECLAIM"], "1")
            self.assertEqual(os.environ["MALLOC_ARENA_MAX"], "8")
            (self.root / "torrentngd").write_bytes(b"wrong")
            with self.assertRaisesRegex(ValueError, "does not match"):
                launcher.launch(self.root, [])
            execute.assert_called_once()

    def test_ready_launch_preserves_unrelated_tunables_and_unset_profile(self):
        import run_compact_seed as launcher
        self.manifest["link"] = "ordered-relr"
        (self.root / "manifest.json").write_text(json.dumps(self.manifest))
        old = "glibc.malloc.tcache_count=7:glibc.malloc.trim_threshold=65536:glibc.malloc.tcache_count=2"
        with patch.dict(os.environ, {"GLIBC_TUNABLES": old}, clear=True), patch.object(os, "execve") as run:
            launcher.launch(self.root, [], 8)
            default = run.call_args.args[-1]
            self.assertNotIn("TNG_UPLOAD_READY", default)
            self.assertEqual(default["GLIBC_TUNABLES"], old)
            launcher.launch(self.root, [], 8, seed_reclaim=True)
            self.assertEqual(run.call_args.args[-1], {**default, "TNG_DAEMON_TEXT_RECLAIM": "seed"})
            launcher.launch(self.root, [], 8, image_reclaim=True)
            self.assertEqual(run.call_args.args[-1], {**default, "TNG_DAEMON_TEXT_RECLAIM": "image"})
            with self.assertRaises(ValueError):
                launcher.launch(self.root, [], 8, image_reclaim=True, seed_reclaim=True)
            for mode, count in (("turn", 1), ("write", 0)):
                launcher.launch(self.root, [], 8, ready=mode, tcache_count=count)
                self.assertEqual(run.call_args.args[-1], {**default, "TNG_UPLOAD_READY": mode,
                    "GLIBC_TUNABLES": f"glibc.malloc.trim_threshold=65536:glibc.malloc.tcache_count={count}"})
            for invalid in (dict(tcache_count=-1), dict(tcache_count=8), dict(ready="invalid")):
                with self.assertRaises(ValueError):
                    launcher.launch(self.root, [], 8, **invalid)
            self.assertEqual(os.environ["GLIBC_TUNABLES"], old)
            self.assertEqual(run.call_count, 5)

    def test_peer_owner_leaves_rate_wakes_and_ordinary_launch_unchanged(self):
        import run_compact_seed as launcher
        self.manifest["link"] = "ordered-relr"
        (self.root / "manifest.json").write_text(json.dumps(self.manifest))
        with patch.object(os, "execve") as execute, patch.dict(os.environ, {}, clear=True):
            launcher.launch(self.root, [], 8, peer_owner=True)
            shared = execute.call_args.args[2]
            launcher.launch(self.root, [], 8)
            normal = execute.call_args.args[2]
            self.assertNotIn("TNG_UPLOAD_PEER_OWNER", normal)
            self.assertEqual(normal["TNG_UPLOAD_TURN_WAKE"], "next")
            self.assertEqual(shared, {**normal, "TNG_UPLOAD_PEER_OWNER": "1"})

    def test_launcher_ramp_preserves_confirmation_for_the_next_run(self):
        import run_compact_seed as launcher
        self.manifest["link"] = "ordered-relr"
        (self.root / "manifest.json").write_text(json.dumps(self.manifest))
        with patch.object(os, "execve") as execute:
            launcher.launch(self.root, [], 8, ramp_slow=True)
            ramp = execute.call_args.args[2]
            launcher.launch(self.root, [], 8)
            normal = execute.call_args.args[2]
            self.assertEqual(normal["TNG_STORAGE_PEER_READ_NOWAIT"], "hybrid-confirm")
            self.assertEqual(ramp, {**normal, "TNG_STORAGE_PEER_READ_NOWAIT": "hybrid-ramp"})

    @unittest.skipUnless(sys.platform == "linux", "Linux private copies")
    def test_storage_crossover_isolates_profiles_and_rejects_policy_drift(self):
        from argparse import Namespace
        args = Namespace(build=self.root, baseline=True, repeats=4, tuned=False, isolate_storage=True, seed=0,
                         workload="capped", turn_deadline=False, round_progress=False, group_blocks=8,
                         compare_wakes=None, cpu_steal=False, device_counters=False,
                         rtorrent=self.root / "rtorrent", output=self.root / "trial")
        for flags in (dict(group_blocks=16), dict(reference_build=self.root)):
            with self.assertRaisesRegex(ValueError, "isolate-storage"):
                compare.compare(Namespace(**{**vars(args), **flags}))
        args.rtorrent.write_bytes(b"rt")
        args.rtorrent.chmod(0o700)
        self.manifest["link"] = "ordered-relr"
        (self.root / "manifest.json").write_text(json.dumps(self.manifest))

        # Seed validation is independent of the optional rTorrent installation.
        with patch.object(compare, "find_spec", return_value=True):
            for bad in (-1, 2**64 - 3):
                with self.assertRaisesRegex(ValueError, "64-bit seed"):
                    compare.compare(Namespace(**{**vars(args), "seed": bad}))

        def drift(cmd, check):
            self.assertEqual(cmd[cmd.index("--seed")+1], "0")
            copies = {arg.split("=")[0]: Path(arg.split(":", 1)[1]) for arg in cmd if "=torrentngd:" in arg}
            self.assertEqual(set(copies), {"selective", "compact", "batch"})
            self.assertEqual(len(set(copies.values())), 1)
            self.assertIn("--balanced-pairs", cmd)
            for flag, labels in (("--confirm-slow", {"selective", "batch"}), ("--ramp-slow", {"compact"}),
                                 ("--turn-batch", {"batch"}), ("--text-reclaim", set(copies))):
                self.assertEqual({cmd[i+1] for i, arg in enumerate(cmd) if arg == flag}, labels)
            row = dict(client="compact", binary_sha256=self.manifest["sha256"], ramp_slow=False)
            (args.output / "raw.jsonl").write_text(json.dumps(row))

        with patch.object(compare.os, "sched_getaffinity", return_value={0, 1}), \
                patch.object(compare, "find_spec", return_value=True), \
                patch.object(compare.subprocess, "run", side_effect=drift):
            with self.assertRaisesRegex(ValueError, "storage pause policy"):
                compare.compare(args)

    def test_cycle_replaces_the_implicit_next_turn(self):
        opts = compare.client_options("cycle", "exe", 17, True, group_blocks=8, turn_cycle=True, socket_refill=True)
        self.assertEqual([k for k in opts if "turn" in k], ["--turn-cycle"])
        self.assertNotIn("--overlap-refill", opts)
        for option in ("turn_pulse", "turn_batch", "turn_deadline", "turn_round", "round_progress"):
            with self.assertRaises(ValueError):
                compare.client_options("cycle", "exe", 17, True, group_blocks=8, turn_cycle=True, **{option: True})
        for name, tuned in (("cycle", False), ("rt", True)):
            with self.assertRaises(ValueError):
                compare.client_options(name, "exe", 17, tuned, turn_cycle=True)

    def test_launch_batch_is_explicit_and_does_not_change_the_shared_profile(self):
        import run_compact_seed as launcher
        self.manifest["link"] = "ordered-relr"
        (self.root / "manifest.json").write_text(json.dumps(self.manifest))
        with patch.object(os, "execve") as execute:
            with self.assertRaisesRegex(ValueError, "group-blocks 8"):
                launcher.launch(self.root, [], 16, turn_batch=True)
            execute.assert_not_called()
            launcher.launch(self.root, ["--version"], 8, turn_batch=True)
            batch = execute.call_args.args[2]
            launcher.launch(self.root, ["--version"], 8)
            normal = execute.call_args.args[2]
            self.assertEqual(normal["TNG_UPLOAD_TURN_WAKE"], "next")
            self.assertEqual(batch, {**normal, "TNG_UPLOAD_TURN_WAKE": "batch"})
            launcher.launch(self.root, ["--version"], 8, turn_pulse=True)
            self.assertEqual(execute.call_args.args[2], {**normal, "TNG_UPLOAD_TURN_WAKE": "pulse"})
            with patch.dict(os.environ, TNG_UPLOAD_REFILL_WAIT="overlap"):
                launcher.launch(self.root, [], 8, turn_pulse=True, socket_refill=True)
                overrides = execute.call_args.args[2]
                self.assertNotIn("TNG_UPLOAD_REFILL_WAIT", overrides)
                self.assertEqual(overrides["TNG_UPLOAD_TURN_WAKE"], "pulse")
                self.assertEqual(os.environ["TNG_UPLOAD_REFILL_WAIT"], "overlap")
                launcher.launch(self.root, [], 8, turn_cycle=True, credit_refill=True)
                self.assertEqual(execute.call_args.args[2], {**normal, "TNG_UPLOAD_TURN_WAKE": "cycle",
                                                             "TNG_UPLOAD_REFILL_WAIT": "credit"})
                for other in (dict(turn_pulse=True), dict(turn_batch=True),
                              dict(socket_refill=True), dict(gather_refill=True)):
                    with self.assertRaises(ValueError):
                        launcher.launch(self.root, [], 8, turn_cycle=True, credit_refill=True, **other)
                launcher.launch(self.root, [], 8, turn_pulse=True, gather_refill=True)
                self.assertEqual(execute.call_args.args[2]["TNG_UPLOAD_REFILL_WAIT"], "gather")
                launcher.launch(self.root, [], 16, turn_pulse=True, socket_refill=True, receive_blocks=8)
                split = execute.call_args.args[2]
                self.assertEqual((split["TNG_STORAGE_SCATTER_READS"], split["TNG_UPLOAD_RCVLOWAT"]), ("16", "8"))
                self.assertNotIn("TNG_UPLOAD_REFILL_WAIT", split)
                for requested, expected in (("auto", "pread"), ("uring", "uring")):
                    with patch.dict(os.environ, TNG_STORAGE_BACKEND=requested):
                        launcher.launch(self.root, [], 16, pair_frames=True)
                        self.assertEqual(execute.call_args.args[2]["TNG_STORAGE_BACKEND"], expected)
                        launcher.launch(self.root, [], 16)
                        self.assertEqual(execute.call_args.args[2]["TNG_STORAGE_BACKEND"], requested)
                with self.assertRaises(ValueError):
                    launcher.launch(self.root, [], 16, receive_blocks=0)
                with self.assertRaises(ValueError):
                    launcher.launch(self.root, [], 8, socket_refill=True, gather_refill=True)
            with self.assertRaises(ValueError):
                launcher.launch(self.root, [], 8, turn_batch=True, turn_pulse=True)
            self.assertEqual((batch["TNG_STORAGE_SCATTER_READS"], batch["TNG_UPLOAD_RCVLOWAT"]), ("8", "8"))

    @unittest.skipUnless(sys.platform == "linux", "Linux private copies")
    def test_profile_baseline_requires_balanced_packed_trial_and_runtime_evidence(self):
        from argparse import Namespace
        args = Namespace(build=self.root, baseline=True, repeats=4, tuned=False,
                         workload="capped", turn_deadline=False, round_progress=False,
                         compare_wakes=None, cpu_steal=False, device_counters=False,
                         rtorrent=None, output=self.root / "trial")
        with self.assertRaisesRegex(ValueError, "--rtorrent"):
            compare.compare(args)
        args.rtorrent = self.root / "rtorrent"
        args.rtorrent.write_bytes(b"rt")
        args.rtorrent.chmod(0o700)
        args.repeats = 6
        with self.assertRaisesRegex(ValueError, "multiple of four"):
            compare.compare(args)
        args.repeats = 4
        with self.assertRaisesRegex(ValueError, "pack-relocations"):
            compare.compare(args)
        self.manifest["link"] = "ordered-relr"
        (self.root / "manifest.json").write_text(json.dumps(self.manifest))

        def drift(cmd, check):
            self.assertIn("--balanced-pairs", cmd)
            for opt in ("--one-arena", "--text-reclaim", "--next-turn", "--verify-chunks"):
                self.assertEqual({cmd[i+1] for i, arg in enumerate(cmd) if arg == opt},
                                 {"ordinary", "compact"})
            copies = [Path(arg.split(":", 1)[1]) for arg in cmd if "=torrentngd:" in arg]
            self.assertEqual(len(copies), 3)
            self.assertTrue(copies[0].samefile(copies[2]))
            self.assertFalse(copies[1].samefile(copies[2]))
            row = dict(client="compact", binary_sha256=self.manifest["sha256"],
                       runtime_overrides={**compare.seed_profile(16)[1], "MALLOC_ARENA_MAX": "2"})
            (args.output / "raw.jsonl").write_text(json.dumps(row))

        with patch.object(compare.os, "sched_getaffinity", return_value={0, 1}), \
                patch.object(compare, "find_spec", return_value=True), \
                patch.object(compare.subprocess, "run", side_effect=drift):
            with self.assertRaisesRegex(ValueError, "runtime profile"):
                compare.compare(args)

    def test_saved_build_gets_the_same_profile_and_its_own_verified_executable(self):
        from argparse import Namespace
        reference = self.root / "previous"
        reference.mkdir()
        for name in ("ordinary", "torrentngd"):
            (reference / name).write_bytes(("old-" + name).encode())
            (reference / name).chmod(0o700)
        self.manifest["link"] = "ordered-relr"
        (self.root / "manifest.json").write_text(json.dumps(self.manifest))
        old = dict(self.manifest, sha256=sha256(reference / "torrentngd"),
                   ordinary_sha256=sha256(reference / "ordinary"))
        (reference / "manifest.json").write_text(json.dumps(old))
        args = Namespace(build=self.root, baseline=True, repeats=4, tuned=False, reference_build=reference,
                         workload="capped", turn_deadline=False, round_progress=False, group_blocks=8,
                         compare_wakes=None, cpu_steal=False, device_counters=False,
                         rtorrent=self.root / "rtorrent", output=self.root / "trial")
        args.rtorrent.write_bytes(b"rt")
        args.rtorrent.chmod(0o700)

        def drift(cmd, check):
            copies = {arg.split("=")[0]: Path(arg.split(":", 1)[1]) for arg in cmd if "=torrentngd:" in arg}
            self.assertEqual(set(copies), {"ordinary", "compact", "reference"})
            self.assertEqual(sha256(copies["reference"]), old["sha256"])
            self.assertFalse(copies["compact"].samefile(copies["reference"]))
            for opt in ("--one-arena", "--text-reclaim", "--next-turn", "--verify-chunks"):
                self.assertEqual({cmd[i+1] for i, arg in enumerate(cmd) if arg == opt}, set(copies))
            self.assertEqual(cmd.count("reference=8"), 2)
            row = dict(client="reference", binary_sha256=old["sha256"], runtime_overrides=compare.seed_profile(16)[1])
            (args.output / "raw.jsonl").write_text(json.dumps(row))

        with patch.object(compare.os, "sched_getaffinity", return_value={0, 1}), \
                patch.object(compare, "find_spec", return_value=True), \
                patch.object(compare.subprocess, "run", side_effect=drift):
            with self.assertRaisesRegex(ValueError, "runtime profile"):
                compare.compare(args)
        (reference / "torrentngd").write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "compact executable"):
            compare.compare(args)

    @unittest.skipUnless(sys.platform == "linux", "Linux private copies")
    def test_candidate_wake_shares_compact_file_and_checks_both_policies(self):
        from argparse import Namespace
        args = Namespace(build=self.root, baseline=True, repeats=4, tuned=False, candidate_wake="round",
                         workload="evicted", turn_deadline=False, round_progress=False, group_blocks=8,
                         compare_wakes=None, cpu_steal=False, device_counters=False,
                         rtorrent=self.root / "rtorrent")
        with self.assertRaisesRegex(ValueError, "needs --reference-build"):
            compare.compare(args)
        self.manifest["link"] = "ordered-relr"
        (self.root / "manifest.json").write_text(json.dumps(self.manifest))
        args.reference_build = self.root
        args.rtorrent.write_bytes(b"rt")
        args.rtorrent.chmod(0o700)

        def drift(cmd, check):
            copies = {arg.split("=")[0]: Path(arg.split(":", 1)[1]) for arg in cmd if "=torrentngd:" in arg}
            self.assertEqual(set(copies), {"selective", "compact", "reference"})
            self.assertTrue(copies["compact"].samefile(copies["selective"]))
            self.assertFalse(copies["compact"].samefile(copies["reference"]))
            self.assertEqual(cmd[cmd.index("--case") + 1], "11")
            self.assertEqual(cmd[cmd.index("--read-checkpoint-mib") + 1], "4")
            owner = args.candidate_wake == "owner"
            flag = "--peer-owner" if owner else "--turn-" + args.candidate_wake
            self.assertEqual([cmd[i+1] for i, arg in enumerate(cmd) if arg == "--next-turn"],
                             ["selective", "compact", "reference"] if owner else ["selective", "reference"])
            self.assertEqual([cmd[i+1] for i, arg in enumerate(cmd) if arg == flag], ["compact"])
            self.assertEqual(cmd.count("--text-reclaim"), 3)
            env = compare.seed_profile(8)[1]
            if wrong != "compact":
                if owner:
                    env["TNG_UPLOAD_PEER_OWNER"] = "1"
                else:
                    env["TNG_UPLOAD_TURN_WAKE"] = args.candidate_wake
            row = dict(client=wrong, binary_sha256=self.manifest["sha256"], runtime_overrides=env)
            (args.output / "raw.jsonl").write_text(json.dumps(row))

        with patch.object(compare.os, "sched_getaffinity", return_value={0, 1}), \
                patch.object(compare, "find_spec", return_value=True), \
                patch.object(compare.subprocess, "run", side_effect=drift):
            for wake in ("round", "deadline", "batch", "owner"):
                args.candidate_wake = wake
                for wrong in ("selective", "compact", "reference"):
                    args.output = self.root / (wake + wrong)
                    with self.subTest(wake=wake, wrong=wrong), self.assertRaisesRegex(ValueError, "runtime profile"):
                        compare.compare(args)

    def test_batch_is_only_a_tuned_eight_block_upload_policy(self):
        arms = dict(label="pulse", exe="daemon", case=17, tuned=True, turn_pulse=True, group_blocks=8)
        opts = compare.client_options(**arms)
        self.assertEqual(opts[2:4], ["--turn-pulse", "pulse"])
        collect = compare.client_options(**arms, socket_refill=True)
        i = opts.index("--overlap-refill")
        self.assertEqual(collect, opts[:i] + opts[i+2:])
        split = compare.client_options(**{**arms, "group_blocks": 16}, socket_refill=True, receive_blocks=8)
        self.assertEqual(split[-4:], ["--scatter", "pulse=16", "--rcvlowat", "pulse=8"])
        with self.assertRaises(ValueError):
            compare.client_options(**arms, receive_blocks=1)
        self.assertNotIn("--next-turn", opts)
        for change in (dict(label="rt"), dict(tuned=False), dict(turn_round=True),
                       dict(turn_deadline=True), dict(turn_batch=True)):
            with self.assertRaises(ValueError):
                compare.client_options(**{**arms, **change})
        options = compare.client_options("compact", "daemon", 17, True, turn_batch=True, group_blocks=8)
        self.assertEqual(options[2:4], ["--turn-batch", "compact"])
        self.assertNotIn("--next-turn", options)
        for changes in (dict(turn_round=True), dict(turn_deadline=True), dict(group_blocks=16),
                        dict(tuned=False), dict(label="rt")):
            args = dict(label="compact", exe="daemon", case=17, tuned=True, turn_batch=True, group_blocks=8)
            with self.assertRaisesRegex(ValueError, "Batch trials"):
                compare.client_options(**{**args, **changes})

    def test_warm_storage_warning_keeps_costly_runs_and_skips_evicted_cases(self):
        def row(trial, reads, cache="warm-file-pages"):
            return dict(client="compact", round=trial, bytes=1024, cpu_ns=trial * 1000,
                        process=dict(read_bytes=reads, major_faults=trial), workload=dict(cache=cache))

        rows = [row(1, 1024), row(2, 3072), row(3, 4096, "drop-file-pages")]
        original = compare.aggregate_cpu(rows, ["compact"])
        self.assertEqual(compare.warm_read_overruns(rows), [
            dict(client="compact", trial=2, process_read_bytes=3072,
                 verified_bytes=1024, ratio=3, major_faults=2)])
        self.assertEqual(compare.aggregate_cpu(rows, ["compact"]), original)
        for bad in (-1, True, None):
            with self.assertRaisesRegex(ValueError, "process counters"):
                compare.warm_read_overruns([row(1, bad)])

    def test_aggregate_cpu_counts_expensive_runs(self):
        rows = [dict(client="compact", cpu_ns=n*10**9, bytes=1 << 30) for n in (1, 1, 10)]
        rows.append(dict(client="rt", cpu_ns=6*10**9, bytes=2 << 30))
        self.assertEqual(compare.aggregate_cpu(rows, ("compact", "rt")), {"compact": 4.0, "rt": 3.0})
        with self.assertRaisesRegex(ValueError, "Missing payload CPU"):
            compare.aggregate_cpu(rows, ("reference",))

    def test_saved_build_limit_is_independent_of_rtorrent(self):
        from argparse import Namespace
        args = Namespace(repeats=4, round_progress=False, baseline=True, max_build_ratio=1.02)
        with self.assertRaisesRegex(ValueError, "requires --reference-build"):
            compare.compare(args)
        args.reference_build = self.root
        args.baseline = False
        with self.assertRaisesRegex(ValueError, "requires --baseline"):
            compare.compare(args)
        args.baseline = True
        args.max_build_ratio = float("nan")
        with self.assertRaisesRegex(ValueError, "positive, finite"):
            compare.compare(args)
        rows = [dict(client=label, peak_kib=dict(Pss=10240, Rss=14848, Pss_File=6144, Anonymous=4096))
                for label in ("compact", "reference")]
        scores = dict(peak_pss_mib=dict(candidate_over=dict(rt=dict(median_ratio=1.01),
                                                           reference=dict(median_ratio=1.05))))
        result = compare.baseline_memory(rows, scores, ["compact", "reference"], 10, 1.02, 1.04)
        self.assertEqual(result["exceeded"], ["paired PSS ratio to reference build"])
        self.assertEqual(result["paired_build_ratio"], 1.05)
        self.assertEqual(result["paired_pss_ratio"], 1.01)

    def test_smaller_storage_groups_keep_the_receive_threshold_reachable(self):
        old, before = compare.seed_profile(16)
        new, after = compare.seed_profile(8)
        self.assertNotEqual(old, new)
        self.assertEqual(after, {**before, "TNG_STORAGE_SCATTER_READS": "8", "TNG_UPLOAD_RCVLOWAT": "8"})
        opts = compare.client_options("compact", "exe", 17, True, group_blocks=8)
        self.assertEqual(opts[opts.index("--scatter") + 1], "compact=8")
        self.assertEqual(opts[opts.index("--rcvlowat") + 1], "compact=8")
        with self.assertRaises(ValueError):
            compare.seed_profile(0)

    def test_absolute_memory_and_reference_drift_are_separate_checks(self):
        from argparse import Namespace
        for baseline, limit in [(False, 10), (True, float("nan")), (True, 0), (True, float("inf"))]:
            with self.assertRaisesRegex(ValueError, "positive, finite"):
                compare.compare(Namespace(repeats=4, round_progress=False, baseline=baseline, max_pss_mib=limit))
        rows = [dict(client="compact", peak_kib=dict(Pss=peak, Rss=14848, Pss_File=6144, Anonymous=4096))
                for peak in (9216, 11264)]
        scores = dict(peak_pss_mib=dict(candidate_over=dict(rt=dict(median_ratio=1.09))))

        def check(mib, ratio):
            return compare.baseline_memory(rows, scores, ["compact"], mib, ratio)["exceeded"]

        self.assertEqual(check(10, 1.09), [])
        self.assertEqual(check(9.9, None), ["median compact peak PSS"])
        self.assertEqual(check(None, 1.02), ["paired PSS ratio to rTorrent"])
        self.assertEqual(len(check(9.9, 1.02)), 2)
        del rows[1]["peak_kib"]["Anonymous"]
        with self.assertRaisesRegex(ValueError, "Anonymous"):
            check(None, None)

    def test_check_rtorrent_dependency_before_launch(self):
        from argparse import Namespace
        args = Namespace(build=self.root, round_progress=False, repeats=1, rtorrent=self.root / "rtorrent", compare_wakes=None)
        with patch.object(compare, "find_spec", return_value=None):
            with self.assertRaisesRegex(ValueError, "defusedxml"):
                compare.compare(args)

    def test_shared_round_keeps_the_same_tuning_and_excludes_other_wake_modes(self):
        base = compare.client_options("a", "exe", 17, True)
        combined = compare.client_options("a", "exe", 17, True, round_progress=True)
        self.assertEqual(base[2:4], ["--next-turn", "a"])
        self.assertEqual(combined[2:6], ["--turn-round", "a", "--window-progress", "a"])
        self.assertEqual(base[4:], combined[6:])
        for label, tuned, single in [("rt", True, False), ("a", False, False), ("a", True, True)]:
            with self.assertRaises(ValueError):
                compare.client_options(label, "exe", 17, tuned, single, round_progress=True)

    def test_deadline_trial_does_not_enable_other_tuning_or_change_the_reference(self):
        for label in ("compact", "ordinary"):
            stock = compare.client_options(label, "exe", 17, False, True)
            self.assertEqual(stock[2:], ["--turn-deadline", label])
            tuned = compare.client_options(label, "exe", 17, True, True)
            self.assertIn("--turn-deadline", tuned)
            self.assertIn("--overlap-refill", tuned)
            self.assertNotIn("--next-turn", tuned)
            self.assertIn("--next-turn", compare.client_options(label, "exe", 17, True))
        self.assertEqual(compare.client_options("rt", "exe", 17, True, True),
                         ["--client", "rt=rtorrent:exe"])

    def test_refill_isolation_rejects_incomplete_or_uncapped_runs(self):
        from argparse import Namespace
        for workload, n, tuned in [("warm", 4, True), ("capped", 6, True), ("short", 8, False)]:
            with self.assertRaisesRegex(ValueError, "multiple of four"):
                compare.compare(Namespace(workload=workload, repeats=n, tuned=tuned,
                                          isolate_refills="compact", round_progress=False))

    def test_refill_order_checks_the_observed_launch_sequence(self):
        from native_seed_sweep import run_order
        labels = ["base", "round", "pack", "rt"]
        rows = [dict(round=trial, position=pos, client=labels[index])
                for _, trial, pos, index, _ in run_order([17], 4, 4, 7, balanced_pairs=True)]
        compare.check_refill_order(rows, labels, 4, 24)
        rows[0]["client"], rows[1]["client"] = rows[1]["client"], rows[0]["client"]
        with self.assertRaisesRegex(ValueError, "balanced launch"):
            compare.check_refill_order(rows, labels, 4, 24)

    @unittest.skipUnless(sys.platform == "linux", "Linux private copies")
    def test_refill_isolation_shares_one_copy_and_keeps_the_progress_arm_separate(self):
        from argparse import Namespace
        args = Namespace(build=self.root, workload="capped", tuned=True, repeats=4,
                         device_counters=False, turn_deadline=False, compare_wakes=None,
                         cpu_steal=True, round_progress=False, isolate_refills="compact")

        def fake_sweep(cmd, check):
            self.assertIn("--balanced-pairs", cmd)
            copies = {k: Path(v) for k, v in (item.split("=torrentngd:")
                      for item in cmd if "=torrentngd:" in item)}
            self.assertEqual(len(set(copies.values())), 1)
            self.assertEqual(sha256(copies["base"]), self.manifest["sha256"])
            def clients(flag):
                return sorted(cmd[i+1] for i, x in enumerate(cmd) if x == flag)
            self.assertEqual(clients("--turn-round"), ["pack", "round"])
            if args.rtorrent:
                self.assertEqual(clients("--next-turn"), ["base"])
                self.assertEqual(clients("--window-progress"), ["pack"])
                self.assertEqual(sum("=rtorrent:" in opt for opt in cmd), 1)
            else:
                self.assertEqual(clients("--next-turn"), ["base", "window"])
                self.assertEqual(clients("--window-progress"), ["pack", "window"])
            row = dict(client="round", binary_sha256=self.manifest["sha256"],
                       next_turn=True, turn_round=True, window_progress=True)
            (args.output / "raw.jsonl").write_text(json.dumps(row))

        with patch.object(compare.os, "sched_getaffinity", return_value={0, 1}), \
                patch.object(compare, "find_spec", return_value=object()), \
                patch.object(compare.subprocess, "run", side_effect=fake_sweep):
            for rt in (None, self.root / "ordinary"):
                args.rtorrent = rt
                args.output = self.root / ("vs-rt" if rt else "factor")
                with self.assertRaisesRegex(ValueError, "Unexpected wake mode"):
                    compare.compare(args)

    @unittest.skipUnless(sys.platform == "linux", "Linux private copies")
    def test_same_link_wake_trial_requires_both_the_hash_and_the_selected_mode(self):
        from argparse import Namespace
        args = Namespace(build=self.root, round_progress=False, workload="capped", rtorrent=None, tuned=True, repeats=1,
                         device_counters=False, turn_deadline=False, cpu_steal=True)

        def fake_sweep(cmd, check):
            self.assertEqual(cmd.count("--cpu-steal"), 1)
            self.assertEqual(cmd[cmd.index("--turn-deadline") + 1], "deadline")
            self.assertEqual(cmd[cmd.index("--next-turn") + 1], "selective")
            copies = [Path(opt.split(":", 1)[1]) for opt in cmd if "=torrentngd:" in opt]
            self.assertEqual(len(set(copies)), 2)
            key = "sha256" if args.compare_wakes == "compact" else "ordinary_sha256"
            self.assertEqual({sha256(cp) for cp in copies}, {self.manifest[key]})
            bad = dict(client="selective", binary_sha256=sha256(copies[0]),
                       next_turn=True, turn_deadline=True)
            (args.output / "raw.jsonl").write_text(json.dumps(bad))

        with patch.object(compare.os, "sched_getaffinity", return_value={0, 1}), \
                patch.object(compare.subprocess, "run", side_effect=fake_sweep):
            for link in ("ordinary", "compact"):
                args.compare_wakes = link
                args.output = self.root / ("trial-" + link)
                with self.assertRaisesRegex(ValueError, "Unexpected wake mode"):
                    compare.compare(args)

    @unittest.skipUnless(sys.platform == "linux", "Linux private copies")
    def test_combined_progress_requires_matching_records_for_both_binaries(self):
        from argparse import Namespace
        args = Namespace(build=self.root, workload="capped", rtorrent=None, tuned=False, repeats=1,
                         device_counters=False, turn_deadline=False, compare_wakes=None, cpu_steal=False,
                         round_progress=True, output=self.root / "combined")
        with self.assertRaisesRegex(ValueError, "needs --tuned"):
            compare.compare(args)
        args.tuned = True

        def fake_sweep(cmd, check):
            for flag in ("--turn-round", "--window-progress"):
                self.assertEqual(sorted(cmd[i+1] for i, x in enumerate(cmd) if x == flag), ["compact", "ordinary"])
            self.assertNotIn("--next-turn", cmd)
            row = dict(client="compact", binary_sha256=self.manifest["sha256"],
                       next_turn=True, turn_round=True, window_progress=False)
            (args.output / "raw.jsonl").write_text(json.dumps(row))

        with patch.object(compare.os, "sched_getaffinity", return_value={0, 1}), \
                patch.object(compare.subprocess, "run", side_effect=fake_sweep):
            with self.assertRaisesRegex(ValueError, "progress policy"):
                compare.compare(args)

    def test_apply_tuning_to_both_links_and_only_them(self):
        for label in ("compact", "ordinary"):
            for case in (12, 14, 17):
                self.assertEqual(len(compare.client_options(label, "exe", case, False)), 2)
                opts = compare.client_options(label, "exe", case, True)
                self.assertIn("--hybrid-nowait", opts)
                self.assertIn(f"{label}=16", opts)
                self.assertEqual("--text-reclaim" in opts, case == 12)
        self.assertEqual(compare.client_options("rt", "exe", 12, True), ["--client", "rt=rtorrent:exe"])

    @unittest.skipUnless(sys.platform == "linux", "Linux private copies")
    def test_reject_changed_copy_or_row_and_keep_failed_run(self):
        from argparse import Namespace
        args = Namespace(build=self.root, round_progress=False, workload="short", rtorrent=None, tuned=False,
                         repeats=1, output=self.root / "trial", device_counters=False, turn_deadline=False,
                         compare_wakes=None, cpu_steal=False)
        def fake_sweep(cmd, check):
            for label in ("compact", "ordinary"):
                arg = next(s for s in cmd if s.startswith(label + "="))
                exe = Path(arg.split(":", 1)[1])
                self.assertEqual(exe.parent.name, label)
                self.assertTrue(exe.is_relative_to(args.output))
            (args.output / "raw.jsonl").write_text('{"client":"compact","binary_sha256":"wrong"}\n')

        with patch.object(compare.os, "sched_getaffinity", return_value={0, 1}), \
                patch.object(compare.subprocess, "run", side_effect=fake_sweep) as run:
            args.output = self.root / "unexpected\ncommand"
            with self.assertRaisesRegex(ValueError, "simple output path"):
                compare.compare(args)
            self.assertFalse(args.output.exists())
            args.output = self.root / "trial"
            with patch.object(compare, "private_executable", return_value=("copy", "changed")):
                with self.assertRaisesRegex(ValueError, "changed while preparing"):
                    compare.compare(args)
                run.assert_not_called()
            args.output = self.root / "trial2"
            with self.assertRaisesRegex(ValueError, "unexpected executable"):
                compare.compare(args)
            self.assertEqual(list(args.output.iterdir()), [args.output / "raw.jsonl"])
            with self.assertRaises(FileExistsError):
                compare.compare(args)
            run.assert_called_once()


if __name__ == "__main__":
    unittest.main()
