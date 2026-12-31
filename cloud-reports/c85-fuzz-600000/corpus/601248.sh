x=by
i=0
until (( i >= 2 )); do
  (( ++i ))
  x+=a
  case "$x$i" in
    a*|b*)
      [[ -n $x ]] && {
        v=$(
          printf '<%s>\n' "42:$x:$v"
          echo "err:$x" >&2
        )
        echo "sub:$?:$v"
      } || echo "fallback:$?"
    ;;
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
  if [[ $x = b* ]]; then break; fi
done
exit "$?"
