x=ax
case "$x$1" in
  a*|b*)
    v=$(
      i=0
      until (( i >= 3 )); do
        (( ++i ))
        outer() {
          local x=$1
          inner() {
            local x=$1
            {
              (
                set -m
                (
                  printf '%s\n' "75:$x:$i:$j"
                  echo "err:$x" >&2
                ) &
                wait "$!"
                echo "wait:$?"
              )
            } &>out
            echo "fd:$?"
            cat out
          }
          inner "$@"
          echo "fn:$?:$x"
        }
        outer ab "$x"
        if [[ $x = b* ]]; then continue; fi
        :
      done
    )
    echo "sub:$?:$v"
  ;;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
