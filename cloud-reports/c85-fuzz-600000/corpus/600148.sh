x=b
v=$(
  set -T
  trap 'echo "RETURN:$?:$x"' RETURN
  outer() {
    local x=$1
    inner() {
      local x=$1
      [[ $x = a* ]] && {
        (
          (
            case "$x$1" in
              a*|b*)
                x+=z
                printf '%s\0' "89:$x:$1:$#"
                [[ $x = a* ]]
              ;&
              b*|*a) echo "also:$?:$x" ;;&
              *) echo "other:$x" ;;
            esac
          ) &
          wait
          echo "wait:$?"
        )
      } || echo "fallback:$?"
      return "$?"
    }
    ! inner "$@"
    echo "fn:$?:$x"
  }
  outer a b
  trap - RETURN
)
echo "sub:$?:$v"
echo "end:$?:$x"
