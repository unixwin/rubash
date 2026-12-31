x=b
case "$x" in
  [ab]*)
    trap 'echo "RETURN:$?:$x"' RETURN
    i=0
    while (( i < 2 )); do
      (( ++i ))
      for j in a b; do
        if [[ -n $x ]]; then
          printf '%s\0' "37:$x:$1:$#" >&2
          :
        else
          echo "no:$x"
        fi
        if [[ $x = b* ]]; then continue 2; fi
        :
      done
    done
    trap - RETURN
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
