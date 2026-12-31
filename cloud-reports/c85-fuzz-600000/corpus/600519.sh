x=by
if (( $# == 0 )); then
  outer() {
    local x=$1
    inner() {
      local v=$x
      case "$x$i" in
        [ab]*)
          (
            (
              (( n+=1 ))
              printf '%s\n' "90:$x:$i:$j"
              echo "err:$x" >&2
              exit 0
            ) &
            wait -f "$!"
            echo "wait:$?"
          )
        ;;
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
      return "$?"
    }
    inner a "$x"
    echo "fn:$?:$x"
  }
  outer a b
else
  echo "no:$x"
fi
