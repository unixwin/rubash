#!/usr/bin/env bash
# Exercise selection and partial TAP handling without running the full suite.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/own-suite" "$tmp/upstream/bin"
cp "$here/run-own-suite.sh" "$tmp/own-suite/"
cat >"$tmp/upstream/bin/bats" <<'STUB'
#!/usr/bin/env bash
if [[ ${TERM-} == dumb && ${LC_ALL-} == C.UTF-8 ]]; then
  case ${!#} in
    */load.bats) printf '1..2\nok 1 first\nok 1 duplicate\n'; exit 0 ;;
    */warnings.bats) printf '1..1\nok 1 first\nBail out! broken\n'; exit 0 ;;
  esac
fi
case ${!#} in
  */bats.bats)
    if [[ $* == *--filter* ]]; then
      printf '1..1\nok 1 filtered\n'
    else
      printf '1..2\nok 1 first\n'
      exit 124
    fi ;;
  */suite.bats) printf '1..2\nok 1 prefix\n' ;;
  */bats_pipe.bats) printf '1..1\nnot ok 1 failure\n# details\n'; exit 1 ;;
  *) printf '1..1\nok 1 normal\n' ;;
esac
STUB
chmod +x "$tmp/upstream/bin/bats"
bash "$tmp/own-suite/run-own-suite.sh" "$BASH" "$tmp/default"
bash "$tmp/own-suite/run-own-suite.sh" --full "$BASH" "$tmp/full"
[[ $(grep -c filtered "$tmp/default") == 2 ]]
[[ $(wc -l <"$tmp/default") == 10 ]]
[[ $(wc -l <"$tmp/full") == 16 ]]
grep -q $'^bats.bats\tfirst\tok\t-' "$tmp/full"
grep -q $'^bats.bats\t<incomplete>\ttimeout\trc=124 seen=1 plan=2' "$tmp/full"
grep -q $'^suite.bats\t<incomplete>\terror\trc=0 seen=1 plan=2' "$tmp/full"
grep -q $'^bats_pipe.bats\tfailure\tnot-ok\tdetails' "$tmp/full"
grep -q $'^load.bats\t<incomplete>\terror\trc=0 seen=2 plan=2' "$tmp/full"
grep -q $'^warnings.bats\t<incomplete>\terror\trc=0 seen=1 plan=1' "$tmp/full"
