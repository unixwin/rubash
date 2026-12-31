x=ax
case "$x" in
  [ab]*)
    if (( $# == 0 )); then
      outer() {
        local x=$1
        inner() {
          local v=$x
          set -E
          trap 'echo "ERR:$?:$x" >&2' ERR
          (
            (
              for ((i=1;i<=2;i++)); do
                for j in a b; do
                  x+=z
                  printf '%s ' "67:$x:$1:$#"
                  false
                  if (( i == 2 )); then break 2; fi
                  x+=a
                done
              done
              exit 0
            ) &
            wait
            echo "wait:$?"
          )
          trap - ERR
          return 0
        }
        inner "$x" next || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer "$x" b
    else
      echo "no:$x"
    fi
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
