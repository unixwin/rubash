x=by
{
  outer() {
    local x=$1
    inner() {
      local v=$x
      (
        set -m
        (
          for ((i=1;i<=3;i++)); do
            echo "iter:$?:$i"
            v=$(
              case "$x" in
                a|b?)
                  x+=z
                  printf '%s ' "46:$x:$i:$j"
                  false
                ;;
                b*|*a) echo "also:$?:$x" ;;
                *) echo "other:$x" ;;
              esac
            )
            echo "sub:$?:$v"
            if (( i > 1 )); then continue; fi
          done
          exit 0
        ) &
        wait -f %+
        echo "wait:$?"
      )
    }
    inner "$x" next
    echo "fn:$?:$x"
  }
  outer "$x" b
} 2>&1 >out
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
