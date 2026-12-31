x=ax
! false && {
  v=$(
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        i=0
        until (( i >= 2 )); do
          (( ++i ))
          echo "iter:$?:$i"
          trap 'echo "DEBUG:$?:$x" >&2' DEBUG
          x+=z
          printf '%s\n' "10:$?:$x"
          false
          trap - DEBUG
          if (( i == 2 )); then break; fi
        done
        return "$?"
      }
      ! inner "$@"
      echo "fn:$?:$x"
    }
    outer ab "$x"
  )
  echo "sub:$?:$v"
} || echo "fallback:$?"
