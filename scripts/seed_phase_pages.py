"""Phase overlap for the launched ELF binary on Linux. Record file offsets only."""
from pathlib import Path
import os
import struct


def file_pages(mapping, entries, page_size):
    """Translate present PTEs to file offsets, ignoring physical address fields."""
    extent, _, offset, *_ = mapping.split()
    lo, hi = [int(n, 16) for n in extent.split("-")]
    if len(entries) * page_size != (hi - lo) * 8:
        raise RuntimeError("Incomplete pagemap snapshot")
    base = int(offset, 16) // page_size
    return {base + index for index, (entry,) in enumerate(struct.iter_unpack("=Q", entries))
            if entry & (1 << 63)}


def resident(proc, page_size):
    exe = (proc / "exe").stat()
    pages = set()
    with (proc / "pagemap").open("rb") as pagemap:
        for mapping in (proc / "maps").read_text().splitlines():
            region, perms, _, dev, inode, *_ = mapping.split()
            if "x" not in perms or int(inode) != exe.st_ino:
                continue
            if os.makedev(*[int(v, 16) for v in dev.split(":")]) != exe.st_dev:
                continue
            lo, hi = [int(n, 16) for n in region.split("-")]
            pagemap.seek((lo // page_size) * 8)
            pages.update(file_pages(mapping, pagemap.read((hi - lo) // page_size * 8), page_size))
    if not pages:
        raise RuntimeError("No resident executable pages observed")
    return pages


class PhasePages:
    """Accumulate phase membership without recording process addresses or PFNs."""
    def __init__(self):
        self.page_size = os.sysconf("SC_PAGE_SIZE")
        self.members = {}
        self.samples = {}

    def observe(self, label, pid):
        proc = Path("/proc") / str(pid)
        pages = resident(proc, self.page_size)
        for page in pages:
            self.members.setdefault(page, []).append(label)
        memory = {}
        for line in (proc / "smaps_rollup").read_text().splitlines():
            key, _, value = line.partition(":")
            if key in ("Anonymous", "Pss", "Pss_File", "Rss"):
                memory[key] = int(value.split()[0])
        self.samples[label] = dict(resident_pages=len(pages),
            new_pages=sum(self.members[p] == [label] for p in pages), process_kib=memory)

    def summary(self):
        # Consecutive offsets with identical observed membership are one run.
        runs = []
        for page, phases in sorted(self.members.items()):
            if runs and runs[-1][0] + runs[-1][1] == page and runs[-1][2] == phases:
                runs[-1][1] += 1
            else:
                runs.append([page, 1, phases])
        return dict(page_size=self.page_size, samples=self.samples, distinct_pages=len(self.members),
                    file_page_runs=runs)
