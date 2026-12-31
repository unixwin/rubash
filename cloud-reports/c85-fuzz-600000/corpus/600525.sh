x=b
case "$x" in
  a|b?)
    outer() {
      local x=$1
      inner() {
        local v=$x
        (
          set -m
          (
            for ((i=1;i<=3;i++)); do
              for j in a b; do
                (( n+=1 ))
                printf '%s\n' "42:$?:$x"
                (exit 2)
                if (( i > 1 )); then break 2; fi
                echo "iter:$?:$i"
              done
            done
            exit "$?"
          ) &
          wait -f "$!"
          echo "wait:$?"
        )
        return "$?"
      }
      inner "$x" next && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer a b
  ;;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
