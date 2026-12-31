"""Audit C84's files and compare a full run.py replay with the original run."""
import json
import sys
from collections import Counter
from hashlib import sha256
from pathlib import Path

from generate import CORPUS, HERE, SEEDS, derive
from run import FIELDS


def validate(path, seeds):
    data = json.loads(path.read_bytes())
    rows = data["cases"]
    if [r["seed"] for r in rows] != list(seeds):
        raise ValueError(f"{path}: unexpected seed sequence")
    sources = set()
    for r in rows:
        seed = r["seed"]
        src = (CORPUS / f"{seed}.sh").read_bytes()
        if src in sources or sha256(src).hexdigest() != r["sha256"]:
            raise ValueError(f"{seed}: duplicate or wrong hash")
        sources.add(src)
        generated, features = derive(seed)
        if generated != src or r.get("features", features) != features:
            raise ValueError(f"{seed}: derivation mismatch")
        for side in ("rubash", "bash"):
            for field in ("stdout", "stderr"):
                r[side][field].encode("latin1")
        diff = [k for k in FIELDS if r["rubash"][k] != r["bash"][k]]
        if diff != r["diff"] or r["verdict"] != ("DIVERGENCE" if diff else "MATCH"):
            raise ValueError(f"{seed}: incorrect comparison")
    return data


def counts(rows):
    return {
        "verdicts": dict(Counter(r["verdict"] for r in rows)),
        "inclusive": {k: sum(k in r["diff"] for r in rows) for k in FIELDS},
        "exclusive": dict(Counter("+".join(r["diff"]) or "match" for r in rows)),
    }


def audit(replay):
    if {p.name for p in CORPUS.iterdir()} != {f"{s}.sh" for s in SEEDS}:
        raise ValueError("Unexpected corpus entries")
    path = HERE / "results.json"
    old = validate(path, SEEDS)
    earlier = validate(HERE / "first-run-deltas.json", [500454, 500626])
    new = validate(replay, SEEDS)
    if not old["environment"] == new["environment"] == earlier["environment"]:
        raise ValueError("Environment metadata differs")
    # Record whole changed rows, with no normalization, so the exact replay
    # can be reconstructed with run.record and the other rows from results.json.
    return {
        "original_sha256": sha256(path.read_bytes()).hexdigest(),
        "replay_sha256": sha256(replay.read_bytes()).hexdigest(),
        "original": counts(old["cases"]),
        "replay": counts(new["cases"]),
        "changed_rows": [b for a, b in zip(old["cases"], new["cases"]) if a != b],
    }


if __name__ == "__main__":
    print(json.dumps(audit(Path(sys.argv[1])), indent=2))
