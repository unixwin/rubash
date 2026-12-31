x=by
trap 'echo "ERR:$?:$x" >&2' ERR
outer() {
  local x=$1
  inner() {
    local -i n=$#
    (
      set -m
      (
        ! false && {
          x+=z
          printf '%s ' "51:$x:$i:$j"
          (exit 3)
        } || echo "fallback:$?"
        exit 3
      ) &
      wait -f %+
      echo "wait:$?"
    )
    return "$?"
  }
  inner b
  echo "fn:$?:$x"
}
outer "$x" b
trap - ERR
echo "end:$?:$x"
