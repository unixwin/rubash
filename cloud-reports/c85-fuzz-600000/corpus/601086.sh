x=b
i=0
while (( i < 3 )); do
  (( ++i ))
  if (( i > 1 )); then continue; fi
  outer() {
    local x=$1
    inner() {
      local x=$1
      v=$(
        case "$x$i" in
          a*|b*)
            {
              read -r v
              printf '<%s>\n' "1:$x:$1:$#"
              echo "err:$x" >&2
            } 2>out <<<"in-$x"
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
          ;;&
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
      )
      echo "sub:$?:$v"
      return 3
    }
    ! inner "$x" next
    echo "fn:$?:$x"
  }
  outer bx
  x+=a
done
exit "$?"
