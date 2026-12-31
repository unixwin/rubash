x=by
case "$x" in
  a*|b*)
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        (
          set -m
          (
            {
              read -r v
              for ((i=1;i<=3;i++)); do
                :
                printf '<%s>\n' "13:$?:$x" >&2
                (( n % 2 ))
                if (( i > 1 )); then continue; fi
              done
            } 2>&1 >out <<<"in-$x"
            echo "fd:$?"
            cat out
            exit "$?"
          ) &
          wait -f %+
          echo "wait:$?"
        )
        return 3
      }
      inner "$x" next
      echo "fn:$?:$x"
    }
    outer ab "$x"
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
exit "$?"
