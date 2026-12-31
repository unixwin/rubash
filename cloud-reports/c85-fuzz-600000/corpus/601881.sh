x=by
! false && {
  {
    read -r v
    outer() {
      local x=$1
      inner() {
        local v=$x
        v=$(
          case "$x" in
            [ab]*)
              x+=z
              printf '<%s>\n' "13:$x:$v" >&2
              echo "err:$x" >&2
            ;;&
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
        )
        echo "sub:$?:$v"
      }
      inner "$x" next && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer bx
  } &>out <<<"in-$x"
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
} || echo "fallback:$?"
echo "end:$?:$x"
