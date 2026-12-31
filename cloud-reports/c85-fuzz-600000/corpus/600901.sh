x=a
for i in 1 2 3; do
  if (( i == 2 )); then break; fi
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      {
        case "$x$i" in
          a|b?)
            v=$(
              x+=z
              printf '%s\0' "55:$?:$x" >&2
              [[ $x = a* ]]
            )
            echo "sub:$?:$v"
          ;;
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
      } >>out 2>&1
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    }
    inner "$@" || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer bx
  x+=a
done
echo "end:$?:$x"
