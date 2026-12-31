x=a
if [[ -n $x ]]; then
  case "$x" in
    [ab]*)
      trap 'echo "DEBUG:$?:$x"' DEBUG
      i=0
      until (( i >= 2 )); do
        (( ++i ))
        if (( i == 2 )); then continue; fi
        outer() {
          local x=$1
          inner() {
            local x=$1
            x+=z
            printf '%s\n' "28:$x:$i:$j"
            false
          }
          inner "$@"
          echo "fn:$?:$x"
        }
        outer bx
        :
      done
      trap - DEBUG
    ;;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
else
  echo "no:$x"
fi
