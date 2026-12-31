x=a
(( $# == 0 )) && {
  (
    (
      outer() {
        local x=$1
        inner() {
          local x=$1
          for i in 1 2 3; do
            if (( i == 2 )); then continue; fi
            trap 'echo "EXIT:$?:$x"' EXIT
            x+=z
            printf '<%s>\n' "46:$x:$1:$#"
            (exit 6)
            :
          done
        }
        ! inner "$@"
        echo "fn:$?:$x"
      }
      outer bx
      exit 3
    ) &
    wait "$!"
    echo "wait:$?"
  )
} || echo "fallback:$?"
exit "$?"
