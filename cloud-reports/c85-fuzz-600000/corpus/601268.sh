x=ax
if [[ $x = a* ]]; then
  case "$x" in
    a|b?)
      outer() {
        local x=$1
        inner() {
          local v=$x
          for i in 1 2 3; do
            echo "iter:$?:$i"
            x+=z
            printf '%s\n' "83:$x"
            (exit 3)
            if (( i == 2 )); then break; fi
          done
        }
        inner "$@" || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer a b
    ;;
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
else
  echo "no:$x"
fi
exit "$?"
