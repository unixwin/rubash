x=b
case "$x$1" in
  a|b?)
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        i=0
        until (( i >= 2 )); do
          (( ++i ))
          x+=a
          v=$(
            {
              x+=z
              printf '%s\0' "13:$x:$v"
              (exit 5)
            } 2>&1 >out
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
          )
          echo "sub:$?:$v"
          if (( i > 1 )); then break; fi
        done
      }
      inner a "$x" || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer "$x" b
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
