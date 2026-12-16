"""Check the sparse transfer workload and its byte oracle."""
from pathlib import Path
import struct
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import native_seed_sparse as sparse
import native_seed_cpu_ram_probe as seed


class SparseTransfers(unittest.TestCase):
    def test_matched_regions_without_repeated_pieces(self):
        order = sparse.sparse_blocks(29)
        self.assertEqual(order, sparse.sparse_blocks(29))
        self.assertNotEqual(order, sparse.sparse_blocks(30))
        self.assertTrue(all(0 <= i * seed.BLOCK < sparse.PIECES * seed.PIECE for i in order))
        self.assertEqual(len({i * seed.BLOCK // seed.PIECE for i in order}), sparse.REQUESTS)
        self.assertEqual(len(order), sparse.REQUESTS)

    def test_response_requires_matching_block_once(self):
        data = b"a" * seed.BLOCK
        index = seed.PIECE // seed.BLOCK
        frame = struct.pack(">BII", 7, 1, 0) + data
        pending = {index: data, index + 1: data}
        for bad in (b"", frame[:-1], frame[:-1] + b"x", struct.pack(">BII", 7, 0, seed.PIECE) + data,
                    struct.pack(">BII", 7, 1, 1) + data, struct.pack(">BII", 7, 0, 0) + data):
            with self.assertRaises(ValueError):
                sparse.take_response(bad, pending)
        self.assertEqual(sparse.take_response(frame, pending), index)
        with self.assertRaises(ValueError):
            sparse.take_response(frame, pending)
        self.assertEqual(pending, {index + 1: data})
