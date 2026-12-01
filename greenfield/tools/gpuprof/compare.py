#!/usr/bin/env python3
"""Compare GPU profiles: multi-frame summary of one run, or A/B of two runs.

Usage: compare.py <runA> [runB] --names names.tsv [--top N]

Loads every profiled frame with frames.py, classifies each op by the title's
shader names (the same classes.py as attr.py), and reports the mean per frame.
With two runs, reports A, B and B-A for every class, family and pass, sorted by
the size of the change. All times are serialised upper bounds from gpuprof marks.
Pass numbers are assigned per frame from the op sequence, so pass-level deltas
are only meaningful when both runs profiled the same scene at the same point.
"""
import collections
import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from frames import load_frames
from classes import label

args = sys.argv[1:]


def opt(name, default):
    if name in args:
        i = args.index(name)
        v = args[i + 1]
        del args[i:i + 2]
        return v
    return default


names_path = opt('--names', 'names.tsv')
top = int(opt('--top', '20'))
runs = [a for a in args if not a.startswith('--')]
if not runs or len(runs) > 2:
    raise SystemExit(__doc__)

names = {}
for line in open(names_path):
    stage, h, n = line.rstrip('\n').split('\t')
    names[h] = re.sub(r'_[0-9a-f]{8}(_Wrapped)?$', '', n)


def summarize(run):
    """Return (frames, totals, classes, families, passes) with times in microseconds/frame."""
    frames = load_frames(run)
    if not frames:
        raise SystemExit(f'{run}: no profiled frames (touch <run>/shot.gpuprof during a run)')
    totals = []
    marked = []
    by_cl = collections.defaultdict(float)
    by_fam = collections.defaultdict(float)
    by_pass = collections.defaultdict(float)
    for f in frames:
        total = 0.0
        for _, _, _, ps, pipe, us in f['ops']:
            cl, fam = label(f['pipe'].get(pipe, []), names)
            total += us
            by_cl[cl] += us
            by_fam[fam] += us
            by_pass[ps] += us
        totals.append(total)
        # The op spans leave the sync class out; it is a real GPU cost (barriers
        # and descriptor copies), so keep it beside the ops rather than dropping it.
        sync = 0.0
        for line in f.get('classes', []):
            m = re.search(r'gpuprof class sync: .*: ([0-9.]+) ms,', line)
            if m:
                sync += float(m.group(1)) * 1000
        marked.append(total + sync)
    n = len(frames)
    return n, totals, marked, {k: v / n for k, v in by_cl.items()}, \
        {k: v / n for k, v in by_fam.items()}, {k: v / n for k, v in by_pass.items()}


A = summarize(runs[0])
if len(runs) == 1:
    n, totals, marked, cls, fam, passes = A
    print(f'{runs[0]}: {n} profiled frames; op spans {min(totals)/1e3:.2f}-{max(totals)/1e3:.2f} ms, mean {sum(totals)/n/1e3:.2f} ms/frame')
    print(f'  with barriers + descriptor copies: {sum(marked)/n/1e3:.2f} ms/frame')
    for title, src in [('class', cls), ('family', fam), ('pass', passes)]:
        print(f'\nmean ms/frame by {title}:')
        for k, v in sorted(src.items(), key=lambda x: -x[1])[:top]:
            print(f'  {v/1e3:7.2f}  {k}')
else:
    B = summarize(runs[1])
    print(f'A {runs[0]}: {A[0]} frames, {sum(A[1])/A[0]/1e3:.2f} ms/frame op spans ({sum(A[2])/A[0]/1e3:.2f} with sync)')
    print(f'B {runs[1]}: {B[0]} frames, {sum(B[1])/B[0]/1e3:.2f} ms/frame op spans ({sum(B[2])/B[0]/1e3:.2f} with sync)')
    delta = sum(B[1]) / B[0] - sum(A[1]) / A[0]
    print(f'B-A total: {delta/1e3:+.2f} ms/frame ({100*delta/(sum(A[1])/A[0]):+.1f}%)')
    dsync = sum(B[2]) / B[0] - sum(A[2]) / A[0]
    print(f'B-A with sync: {dsync/1e3:+.2f} ms/frame')
    for i, title in [(3, 'class'), (4, 'family'), (5, 'pass')]:
        keys = set(A[i]) | set(B[i])
        rows = []
        for k in keys:
            a, b = A[i].get(k, 0.0), B[i].get(k, 0.0)
            rows.append((b - a, k, a, b))
        print(f'\n{title}: largest changes (B-A):')
        if title == 'pass':
            print('  (pass numbers are per-frame: compare only the same scene point)')
        for d, k, a, b in sorted(rows, key=lambda x: -abs(x[0]))[:top]:
            print(f'  {d/1e3:+7.2f} ms  A {a/1e3:6.2f}  B {b/1e3:6.2f}  {k}')
