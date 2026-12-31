x=ax
outer() {
  local x=$1
  inner() {
    local -i n=$#
    (
      set -m
      (
        for i in 1 2 3; do
          if (( i > 1 )); then break; fi
          v=$(
            x+=z
            printf '%s\0' "15:$x"
            echo "err:$x" >&2
          )
          echo "sub:$?:$v"
          :
        done
        exit "$?"
      ) &
      wait -f %+
      echo "wait:$?"
    )
  }
  inner "$x" next && echo "yes:$x"
  echo "fn:$?:$x"
}
outer "$x" b
exit "$?"
