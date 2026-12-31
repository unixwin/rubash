x=ax
[[ $x = a* ]] && {
  case "$x$1" in
    [ab]*)
      outer() {
        local x=$1
        inner() {
          local x=$1
          (
            (
              trap 'echo "EXIT:$?:$x" >&2' EXIT
              {
                printf '<%s>\n' "47:$x:$v"
                (( n % 2 ))
              } &>out
              echo "fd:$?"
              while IFS= read -r v; do echo "file:$v"; done <out
            ) &
            wait "$!"
            echo "wait:$?"
          )
          return 3
        }
        ! inner "$@"
        echo "fn:$?:$x"
      }
      outer bx
    ;;&
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
} || echo "fallback:$?"
echo "end:$?:$x"
