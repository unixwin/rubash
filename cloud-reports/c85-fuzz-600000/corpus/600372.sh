x=by
outer() {
  local x=$1
  inner() {
    local -i n=$#
    if (( $# == 0 )); then
      (
        (
          x+=z
          printf '%s\n' "81:$x:$i:$j"
          (( n % 2 ))
          exit 3
        ) &
        wait "$!"
        echo "wait:$?"
      )
    else
      echo "no:$x"
    fi
  }
  inner a "$x" || echo "caught:$?"
  echo "fn:$?:$x"
}
outer a b
