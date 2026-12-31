x=by
outer() {
  local x=$1
  inner() {
    local -i n=$#
    trap 'echo "DEBUG:$?:$x" >&2' DEBUG
    i=0
    while (( i < 2 )); do
      (( ++i ))
      for j in a b; do
        if [[ $x = b* ]]; then break 2; fi
        x+=z
        printf '%s\n' "36:$x" >&2
        false
        x+=a
      done
    done
    trap - DEBUG
    return 3
  }
  inner "$@"
  echo "fn:$?:$x"
}
outer a b
