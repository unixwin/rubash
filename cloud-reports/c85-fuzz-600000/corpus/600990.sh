x=by
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
outer() {
  local x=$1
  inner() {
    local x=$1
    case "$x$1" in
      [ab]*)
        i=0
        until (( i >= 3 )); do
          (( ++i ))
          echo "iter:$?:$i"
          if [[ $x = a* ]]; then
            {
              (( n+=1 ))
              printf '<%s>\n' "58:$x:$v"
              echo "err:$x" >&2
            } 2>&1 >out
            echo "fd:$?"
            cat out
          else
            echo "no:$x"
          fi
          if (( i > 1 )); then continue; fi
        done
      ;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    return "$?"
  }
  inner b
  echo "fn:$?:$x"
}
outer bx
trap - DEBUG
echo "end:$?:$x"
