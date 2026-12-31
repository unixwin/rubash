x=by
set -E
trap 'echo "ERR:$?:$x" >&2' ERR
outer() {
  local x=$1
  inner() {
    local x=$1
    [[ -n $x ]] && {
      for ((i=1;i<=2;i++)); do
        printf '%s\0' "73:$x"
        (( n % 2 ))
        if (( i > 1 )); then continue; fi
        :
      done
    } || echo "fallback:$?"
    return 0
  }
  inner a "$x"
  echo "fn:$?:$x"
}
outer a b
trap - ERR
