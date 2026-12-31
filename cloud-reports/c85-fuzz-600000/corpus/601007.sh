x=ax
if (( $# == 0 )); then
  case "$x$1" in
    [ab]*)
      {
        i=0
        until (( i >= 2 )); do
          (( ++i ))
          for j in a b; do
            echo "iter:$?:$i"
            outer() {
              local x=$1
              inner() {
                local -i n=$#
                v=$(
                  printf '%s ' "84:$x"
                  echo "err:$x" >&2
                )
                echo "sub:$?:$v"
                return "$?"
              }
              ! inner "$x" next
              echo "fn:$?:$x"
            }
            outer "$x" b
            if [[ $x = b* ]]; then continue 2; fi
          done
        done
      } &>out
      echo "fd:$?"
      cat out
    ;&
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
else
  echo "no:$x"
fi
echo "end:$?:$x"
