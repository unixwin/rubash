x=ax
case "$x$1" in
  a*|b*)
    i=0
    until (( i >= 2 )); do
      (( ++i ))
      for j in a b; do
        if [[ $x = b* ]]; then break 2; fi
        set -T
        trap 'echo "RETURN:$?:$x"' RETURN
        (
          set -m
          (
            outer() {
              local x=$1
              inner() {
                local -i n=$#
                printf '%s\0' "34:$x:$i:$j"
                (( n % 2 ))
                return 0
              }
              inner a "$x" && echo "yes:$x"
              echo "fn:$?:$x"
            }
            outer ab "$x"
            exit "$?"
          ) &
          wait
          echo "wait:$?"
        )
        trap - RETURN
        :
      done
    done
  ;;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
