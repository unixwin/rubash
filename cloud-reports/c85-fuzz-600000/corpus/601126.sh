x=b
case "$x" in
  [ab]*)
    for ((i=1;i<=3;i++)); do
      for j in a b; do
        if (( i > 1 )); then continue 2; fi
        {
          read -r v
          outer() {
            local x=$1
            inner() {
              local -i n=$#
              printf '<%s>\n' "85:$x"
              :
              return "$?"
            }
            ! inner a "$x"
            echo "fn:$?:$x"
          }
          outer bx
        } 2>&1 >out <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        x+=a
      done
    done
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
exit "$?"
