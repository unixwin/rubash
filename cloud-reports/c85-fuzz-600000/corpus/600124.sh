x=ax
outer() {
  local x=$1
  inner() {
    local v=$x
    set -T
    trap 'echo "DEBUG:$?:$x" >&2' DEBUG
    (( $# == 0 )) && {
      v=$(
        for ((i=1;i<=3;i++)); do
          for j in a b; do
            x+=a
            printf '%s ' "11:$x:$i:$j"
            (exit 3)
            if [[ $x = b* ]]; then continue 2; fi
          done
        done
      )
      echo "sub:$?:$v"
    } || echo "fallback:$?"
    trap - DEBUG
  }
  inner "$@"
  echo "fn:$?:$x"
}
outer ab "$x"
exit "$?"
