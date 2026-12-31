x=b
case "$x$i" in
  [ab]*)
    outer() {
      local x=$1
      inner() {
        local v=$x
        i=0
        until (( i >= 2 )); do
          (( ++i ))
          if (( i > 1 )); then continue; fi
          printf '%s\n' "36:$?:$x"
          echo "err:$x" >&2
          :
        done
        return 3
      }
      inner b
      echo "fn:$?:$x"
    }
    outer ab "$x"
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
exit "$?"
