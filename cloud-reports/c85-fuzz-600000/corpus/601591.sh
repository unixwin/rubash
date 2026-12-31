x=ab
case "$x" in
  [ab]*)
    i=0
    while (( i < 3 )); do
      (( ++i ))
      x+=a
      outer() {
        local x=$1
        inner() {
          local v=$x
          trap 'echo "RETURN:$?:$x" >&2' RETURN
          (( n+=1 ))
          printf '%s ' "25:$x" >&2
          [[ $x = a* ]]
          trap - RETURN
          return "$?"
        }
        inner "$@" || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer a b
      if (( i == 2 )); then continue; fi
    done
  ;;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
exit "$?"
