x=ab
outer() {
  local x=$1
  inner() {
    local v=$x
    [[ $x = a* ]] && {
      {
        v=$(
          (
            set -m
            (
              case "$x" in
                a|b?)
                  x+=z
                  printf '%s\0' "38:$x:$v"
                  echo "err:$x" >&2
                ;&
                b*|*a) echo "also:$?:$x" ;&
                *) echo "other:$x" ;;
              esac
              exit 0
            ) &
            wait -n -p who
            echo "wait:$?:${who:+set}"
          )
        )
        echo "sub:$?:$v"
      } 3>out 2>&1 >&3
      echo "fd:$?"
      cat out
    } || echo "fallback:$?"
  }
  ! inner a "$x"
  echo "fn:$?:$x"
}
outer ab "$x"
