"""Replay C105 reductions and their controls using C84's case.sh fixture."""
import argparse
import json
from collections import Counter
from concurrent.futures import ProcessPoolExecutor

from audit import validate
from run import CORPUS, HERE, SEEDS, compare, init_worker


def check_case(case):
    name = case["id"]
    result = compare(case["script"].encode("ascii"), check_syntax=True)
    if any(result[k] != case[k] for k in ("diff", "rubash", "bash")):
        raise ValueError(f"{name}: raw observation changed: {result!r}")
    check_match(name, case["control"].encode("ascii"))
    return result


def check_match(label, script):
    result = compare(script, check_syntax=True)
    if result["diff"]:
        raise ValueError(f"{label}: control still differs: {result!r}")


def check_original(item):
    seed, edits = item
    source = (CORPUS / f"{seed}.sh").read_text(encoding="ascii")
    for old, new in edits:
        if not old or old not in source:
            raise ValueError(f"{seed}: expected {old!r} in source")
        source = source.replace(old, new)
    check_match(seed, source.encode("ascii"))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("case", nargs="?", help="one reduction ID or seed, e.g. A01 or 500010")
    args = parser.parse_args()
    evidence = json.loads((HERE / "reductions.json").read_bytes())
    cases = evidence["cases"]
    controls = evidence["original_controls"]
    rows = validate(HERE / "results.json", SEEDS)["cases"]
    divergent = {r["seed"]: r for r in rows if r["diff"]}
    covered = Counter(s for c in cases for s in c["seeds"])
    if covered != Counter(divergent.keys()) or set(controls) != set(map(str, divergent)):
        raise ValueError("Expected one reduction and control per divergent seed")
    for key in ("id", "script"):
        if len({c[key] for c in cases}) != len(cases):
            raise ValueError(f"Duplicate {key}")
    for c in cases:
        for s in c["seeds"]:
            row = divergent[s]
            if c["diff"] != row["diff"] or any(
                c[k]["status"] != row[k]["status"] for k in ("rubash", "bash")
            ):
                raise ValueError(f"{s}: reduction changed differing fields or exit codes")
    if args.case:
        cases = [c for c in cases if args.case == c["id"] or args.case in map(str, c["seeds"])]
        if not cases:
            parser.error("Unknown case ID or divergent seed")
    selected = {str(s): controls[str(s)] for c in cases for s in c["seeds"]}
    with ProcessPoolExecutor(4, initializer=init_worker) as pool:
        results = list(pool.map(check_case, cases))
        list(pool.map(check_original, selected.items()))
    if args.case:
        print(json.dumps({"script": cases[0]["script"], **results[0]}, indent=2))
    print(f"{len(cases)} exact reductions, {len(cases)} matching reduced controls, "
          f"{len(selected)} matching original controls")


if __name__ == "__main__":
    main()
