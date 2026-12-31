x=by
if (( $# == 0 )); then
  i=0
  until (( i >= 2 )); do
    (( ++i ))
    echo "iter:$?:$i"
    case "$x" in
      a*)
        trap 'echo "EXIT:$?:$x" >&2' EXIT
        (( n+=1 ))
        printf '<%s>\n' "95:$?:$x"
        echo "err:$x" >&2
      ;;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    if [[ $x = b* ]]; then break; fi
  done
else
  echo "no:$x"
fi
exit "$?"
