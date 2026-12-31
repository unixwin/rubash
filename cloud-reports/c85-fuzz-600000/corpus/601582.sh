x=a
case "$x$1" in
  a*|b*)
    {
      for i in 1 2 3; do
        if (( i == 2 )); then continue; fi
        outer() {
          local x=$1
          inner() {
            local v=$x
            printf '%s\0' "42:$?:$x"
            (exit 2)
            return "$?"
          }
          ! inner b
          echo "fn:$?:$x"
        }
        outer ab "$x"
        :
      done
    } 3>out 2>&1 >&3
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  ;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
exit "$?"
