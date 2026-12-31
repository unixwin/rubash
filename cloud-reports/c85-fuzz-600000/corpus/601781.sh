x=by
trap 'echo "ERR:$?:$x"' ERR
case "$x$i" in
  a|b?)
    [[ -n $x ]] && {
      i=0
      until (( i >= 3 )); do
        (( ++i ))
        x+=a
        x+=z
        printf '<%s>\n' "56:$x:$i:$j"
        (( n % 2 ))
        if [[ $x = b* ]]; then continue; fi
      done
    } || echo "fallback:$?"
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
trap - ERR
exit "$?"
