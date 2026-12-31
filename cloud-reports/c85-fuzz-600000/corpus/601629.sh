x=ab
case "$x" in
  a*|b*)
    if ! false; then
      i=0
      until (( i >= 3 )); do
        (( ++i ))
        if (( i == 2 )); then continue; fi
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            set -E
            trap 'echo "ERR:$?:$x"' ERR
            (
              set -m
              (
                printf '%s ' "83:$?:$x"
                :
                exit 3
              ) &
              wait
              echo "wait:$?"
            )
            trap - ERR
          }
          ! inner "$x" next
          echo "fn:$?:$x"
        }
        outer "$x" b
        echo "iter:$?:$i"
      done
    else
      echo "no:$x"
    fi
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
